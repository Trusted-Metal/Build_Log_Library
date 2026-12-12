// Copyright (c) 2026 Trusted Metal. All Rights Reserved.
//
// This source code is licensed under a proprietary Consortium Shared-Source License.
//
// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly
// limited to active corporate members of America Makes in good standing.
// Redistribution to the general public or non-members is strictly prohibited.
// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.
//
// See the accompanying LICENSE file for the full terms of this agreement.

//! The V18 writer of **per-layer members** (`docs/layouts/v18-members.md`): the build written as it is captured into an archive that grows as the build runs, readable at every
//! layer end. It takes what the HDF5 writer ([`super::write`]) takes ([`super::input`]) and is called the same way, so a capture changes little to use it.
//!
//! * **Start.** [`BuildWriter::create`] creates the archive (it must not exist) with `mimetype`, `lbl-header.json`, the machine configuration and the other members of the start
//!   ([`Start`]), `build/build.json` and each laser's corrections, and syncs it.
//! * **Each layer.** [`BuildWriter::begin_layer`] opens one Parquet member per laser; [`BuildWriter::append_laser`] encodes samples as they come; [`BuildWriter::discard_trailing`]
//!   drops the idle run at the end; [`BuildWriter::end_layer_windows`] closes each laser's member (none for a laser that stored no sample), the sensor chunk, and appends the
//!   **layer record**, which makes the layer complete, then syncs ([`Options::sync_each_layer`]).
//! * **Sensors.** [`BuildWriter::record`] buffers each OPC UA record, labelled as the caller says, into the current chunk; a chunk is closed at each layer end, or when it is full
//!   ([`Options::sensor_chunk_records`], [`Options::sensor_chunk_age`]). A value is stored as the same text as before ([`RecordValue`]).
//! * **End.** [`BuildWriter::finish`] writes `build/end.json`, the consolidated sensor member, the index, the manifest and the central directory. Images and logs are added after
//!   with `append_members`.
//! * **Crash.** [`recover`] keeps the file up to its last complete layer (or its `end.json`, if the finish was interrupted after it), and ends it the same way, without `end.json` if it
//!   had none: the file then reads as a build that did not end. What a crash loses is the layer in progress.

mod chunk;
mod contents;
mod finish;
mod images;
mod index;
mod laser;
mod leaves;
mod live;
mod neutral;
mod parameters;
mod pq;
mod read;
mod sensors;
mod source;
mod verify;
mod walk;

pub(crate) use neutral::create as create_writer;
pub use source::MembersSource;

/// The deep check of a finished archive of per-layer members: every member's bytes, every leaf of the content digest recomputed from the decoded values, the root, the index
/// against the layer records and the consolidated sensor member against the chunks.
pub fn check_content(
    archive: &std::sync::Arc<build_log_archive::FileArchive>,
    context: &build_log_model::ReadContext,
) -> Result<crate::digest::ContentCheck, Error> {
    verify::check_content(archive, context)
}

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use build_log_archive::{
    ExpectedMember, GrowingArchive, LblHeader, Manifest, MemberSource, SealMember,
    CONTAINER_VERSION,
};
use build_log_model::{Error, ErrorKind, Violation};
use serde_json::json;

use super::input::{
    Attr, AxisInfo, BuildInfo, Calibration, LaserBlock, LaserInfo, LaserWindow, PositionChannels,
    SensorRecord, StreamInfo,
};
use super::layout::{
    self, AttachmentEntry, AttachmentRecord, BuildJson, ChunkEntry, EndJson, JsonAttr, LaserEntry,
    LaserJson, LayerRecord, SensorJson,
};
use chunk::ChunkBuffer;
use finish::{End, Ending};
use laser::LaserMember;
use pq::sha256_hex;

fn invalid(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(what)],
    })
}

/// How the writer lays the data out. The defaults are the ones the benchmark of `tooling/member-bench` measured.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Options {
    /// Samples in a data page of a laser member: the unit a range of samples is read in. 10,000 (0.1 s at 100 kHz).
    pub page_rows: usize,
    /// The zstd level of every member. 3.
    pub zstd_level: i32,
    /// Write each page's minimum and maximum (the column index), so a reader can skip pages by value. On: 0.4% of the size, no measurable time.
    pub page_statistics: bool,
    /// Samples of each laser held back unencoded, so that trimming the end of a layer costs nothing up to this many. 200,000 (2 s at 100 kHz; 5.8 MB a laser).
    pub trim_holdback: usize,
    /// Records at which a sensor chunk is closed before its layer ends. 65,536.
    pub sensor_chunk_records: usize,
    /// How long a sensor chunk stays open before it is closed, if its layer has not ended. 10 s.
    pub sensor_chunk_age: Duration,
    /// Records in a row group of the consolidated sensor member. 16,384.
    pub by_sensor_rows: usize,
    /// Sync the file (an fsync) at every layer end, so that a layer survives a power cut. On: 2 to 3 ms a layer.
    pub sync_each_layer: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            page_rows: 10_000,
            zstd_level: 3,
            page_statistics: true,
            trim_holdback: 200_000,
            sensor_chunk_records: 65_536,
            sensor_chunk_age: Duration::from_secs(10),
            by_sensor_rows: 16_384,
            sync_each_layer: true,
        }
    }
}

/// What goes in the archive at the start, besides the build: the machine configuration, other members (a runtime configuration), and the sensors whose calibration is known.
#[derive(Debug, Clone, Default)]
pub struct Start {
    /// The machine configuration the build is captured with; the header and the manifest name it.
    pub machine_config: Option<SealMember>,
    /// Other members, in order.
    pub members: Vec<SealMember>,
    /// The sensors' calibration, by name, for `build/build.json`.
    pub sensors: Vec<(String, Calibration)>,
}

/// What the manifest says when the build ends.
#[derive(Debug, Clone, Default)]
pub struct Finish {
    /// Nothing more will be appended (no images or logs to come).
    pub final_archive: bool,
    /// The members (or folders, ending in `/`) the archive is expected to hold once it is final, each present or skipped with a reason.
    pub expected: Vec<ExpectedMember>,
}

/// What [`BuildWriter::finish`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FinishReport {
    pub path: PathBuf,
    /// The layers the file holds.
    pub layers: u32,
    pub complete: bool,
    pub members: usize,
    pub archive_len: u64,
}

/// What [`recover`] found and kept.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecoveryReport {
    pub path: PathBuf,
    /// The complete layers it kept.
    pub layers: u32,
    /// Whether the build had ended (its `end.json` was written before the interruption).
    pub ended: bool,
    /// The bytes that were cut off: the layer in progress, and a member that was not whole.
    pub cut_bytes: u64,
    pub members: usize,
    pub archive_len: u64,
}

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

fn json_attrs(attributes: &[(String, Attr)]) -> std::collections::BTreeMap<String, JsonAttr> {
    attributes
        .iter()
        .map(|(name, value)| {
            let v = match value {
                Attr::Int(v) => JsonAttr::Int(i64::from(*v)),
                Attr::Float(v) => JsonAttr::Float(*v),
                Attr::Text(v) => JsonAttr::Text(v.clone()),
            };
            (name.clone(), v)
        })
        .collect()
}

/// What a laser is handed must be something this layout can store: only the axes it has columns for, once each, with at least one stream; and only the attributes of its
/// vocabulary (decision C12), each with a unit only where it has a number.
fn check_laser(laser: &LaserInfo) -> Result<(), Error> {
    for (k, entry) in laser.axes.iter().enumerate() {
        let Some(name) = layout::axis_name(entry.axis) else {
            return Err(invalid(format!(
                "laser {} has the axis {:?}, which this layout has no columns for",
                laser.number, entry.axis
            )));
        };
        if laser.axes[..k].iter().any(|other| other.axis == entry.axis) {
            return Err(invalid(format!(
                "laser {} has the axis {name} twice",
                laser.number
            )));
        }
        for stream in entry.actual.iter().chain(entry.commanded.iter()) {
            if let Some(bits) = stream.bit_resolution {
                if !(1..=32).contains(&bits) {
                    return Err(invalid(format!(
                        "the axis {name} of laser {} has a bit resolution of {bits}, which does not fit a stored int32 position",
                        laser.number
                    )));
                }
            }
        }
        if entry.actual.is_none() && entry.commanded.is_none() {
            return Err(invalid(format!(
                "the axis {name} of laser {} has neither an actual nor a commanded stream",
                laser.number
            )));
        }
    }
    if let Some(c) = &laser.corrections {
        let [a, b, d] = c.inverse_shape;
        // the absent grid is the shape [0, 0, 0] and no values; any other shape must be filled exactly
        if a.checked_mul(b).and_then(|n| n.checked_mul(d)) != Some(c.inverse.len()) {
            return Err(invalid(format!(
                "the inverse correction grid of laser {} does not fill its shape",
                laser.number
            )));
        }
    }
    for (name, _) in &laser.attributes {
        if !layout::is_laser_attribute(name) {
            return Err(invalid(format!(
                "`{name}` is not an attribute of a laser in this layout (docs/layouts/v18-members.md, section 3)"
            )));
        }
    }
    check_finite(laser)
}

/// What goes into `build.json` is JSON, which has no NaN and no infinity: a number that is not finite would be written as `null` (or fail the write after the file was made), so it is refused here.
/// The correction grid is binary and keeps its NaNs.
fn check_finite(laser: &LaserInfo) -> Result<(), Error> {
    let number = laser.number;
    let finite = |what: &str, value: f64| {
        if value.is_finite() {
            Ok(())
        } else {
            Err(invalid(format!(
                "laser {number}: {what} is not a finite number, which JSON cannot hold"
            )))
        }
    };
    for (name, value) in &laser.attributes {
        if let Attr::Float(v) = value {
            finite(&format!("`{name}`"), *v)?;
        }
    }
    for entry in &laser.axes {
        if let Some(p) = entry.smoothing.as_ref().and_then(|s| s.parameters) {
            finite("a smoothing parameter", p)?;
        }
    }
    if let Some(c) = &laser.corrections {
        for (name, value) in &c.file_attributes {
            if let Attr::Float(v) = value {
                finite(&format!("`{name}` of the correction file"), *v)?;
            }
        }
        if let Some(p) = &c.power {
            for (name, value) in &p.attributes {
                if let Attr::Float(v) = value {
                    finite(&format!("`{name}` of the power calibration"), *v)?;
                }
            }
            for (name, value) in &p.constants {
                finite(&format!("the constant `{name}`"), *value)?;
            }
        }
    }
    Ok(())
}

fn stream_json(stream: &StreamInfo) -> layout::StreamJson {
    layout::StreamJson {
        bit_resolution: stream.bit_resolution,
        encoding: stream
            .encoding
            .and_then(layout::encoding_name)
            .map(str::to_string),
    }
}

fn axes_json(axes: &[AxisInfo]) -> Vec<layout::AxisJson> {
    axes.iter()
        .filter_map(|entry| {
            Some(layout::AxisJson {
                axis: layout::axis_name(entry.axis)?.to_string(),
                actual: entry.actual.as_ref().map(stream_json),
                commanded: entry.commanded.as_ref().map(stream_json),
                smoothing: entry.smoothing.as_ref().map(|s| layout::SmoothingJson {
                    kernel: s.kernel.clone(),
                    parameters: s.parameters,
                }),
            })
        })
        .collect()
}

/// A sensor's name is one name, with no `/`.
fn check_sensor_name(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(invalid(format!(
            "`{name}` is not a sensor name: it needs text with no `/`"
        )));
    }
    Ok(())
}

fn writer_name() -> String {
    format!("build-log-io {}", env!("CARGO_PKG_VERSION"))
}

fn append_source(
    archive: &mut GrowingArchive,
    member: &SealMember,
) -> Result<build_log_archive::Member, Error> {
    match &member.source {
        MemberSource::Bytes(bytes) => archive.append(&member.name, bytes),
        MemberSource::File(path) => archive.append_file(&member.name, path),
    }
}

/// The entry of an attachment record for a member just appended.
fn attachment_entry(m: &build_log_archive::Member, sha256: String) -> AttachmentEntry {
    AttachmentEntry {
        member: m.name.clone(),
        offset: m.data_offset,
        size: m.size,
        sha256,
    }
}

/// Whether `name` can be an attachment's: a member's name (text, no leading `/`, no `\`, no `..`, no trailing `/`) that is neither the archive's own nor the build's.
fn check_attachment_name(name: &str) -> Result<(), Error> {
    let bad = name.is_empty()
        || name.starts_with('/')
        || name.ends_with('/')
        || name.contains('\\')
        || name
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..");
    if bad {
        return Err(invalid(format!(
            "`{name}` is not a member's name: it needs text, with no leading or trailing `/`, no `\\` and no `.` or `..`"
        )));
    }
    if layout::is_build_member(name)
        || [
            build_log_archive::MIMETYPE_MEMBER,
            build_log_archive::HEADER_MEMBER,
            build_log_archive::MANIFEST_MEMBER,
        ]
        .contains(&name)
    {
        return Err(invalid(format!(
            "`{name}` is a name the archive or the build keeps for itself"
        )));
    }
    Ok(())
}

/// The content digest's leaf of an attachment: the SHA-256 of its bytes, in hex.
fn source_sha256(member: &SealMember) -> Result<String, Error> {
    use sha2::Digest;
    match &member.source {
        MemberSource::Bytes(bytes) => Ok(sha256_hex(bytes)),
        MemberSource::File(path) => {
            let what = format!("reading `{}` to hash it", path.display());
            let mut file = std::fs::File::open(path).map_err(|e| pq::parquet_error(&what, e))?;
            let mut hash = sha2::Sha256::new();
            let mut buffer = vec![0u8; 1 << 20];
            loop {
                let n = std::io::Read::read(&mut file, &mut buffer)
                    .map_err(|e| pq::parquet_error(&what, e))?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
            Ok(crate::digest::to_hex(&hash.finalize().into()))
        }
    }
}

struct LaserSlot {
    number: u32,
    channels: PositionChannels,
    open: Option<LaserMember>,
}

/// The writer of one build.
pub struct BuildWriter {
    archive: GrowingArchive,
    options: Options,
    build_id: String,
    machine_config: Option<String>,
    attachments: Vec<String>,
    /// The content digest's leaf of the build's description, and of each attachment by name (hex).
    meta_leaf: crate::digest::Leaf,
    attachment_leaves: std::collections::BTreeMap<String, String>,
    /// Every attachment that a record lists, in order, and how many records there are.
    attachment_entries: Vec<AttachmentEntry>,
    batches: u32,
    lasers: Vec<LaserSlot>,
    open_layer: Option<u32>,
    records: Vec<LayerRecord>,
    chunk: ChunkBuffer,
    chunks: u32,
    pending: Vec<ChunkEntry>,
}

impl BuildWriter {
    /// Creates the archive at `path` (which must not exist) and writes the start: the header, the members of `start`, `build/build.json` and the lasers' corrections. It is synced
    /// before this returns.
    pub fn create(
        path: impl AsRef<Path>,
        info: &BuildInfo,
        start: &Start,
        options: Options,
    ) -> Result<Self, Error> {
        if options.page_rows == 0
            || options.sensor_chunk_records == 0
            || options.by_sensor_rows == 0
        {
            return Err(invalid(
                "a page, a sensor chunk and a row group hold at least one row",
            ));
        }
        if !info.sample_period_s.is_finite() || !info.layer_thickness.is_finite() {
            return Err(invalid(
                "the sample period and the layer thickness are finite numbers, which JSON can hold",
            ));
        }
        for (k, laser) in info.lasers.iter().enumerate() {
            if info.lasers[..k].iter().any(|l| l.number == laser.number) {
                return Err(invalid(format!(
                    "the build has laser {} twice",
                    laser.number
                )));
            }
        }
        for laser in &info.lasers {
            check_laser(laser)?;
        }
        for (name, _) in &start.sensors {
            check_sensor_name(name)?;
        }
        let mut header = LblHeader::new(CONTAINER_VERSION, layout::FILE_VERSION_NUMBER);
        header.build_id = (!info.build_id.is_empty()).then(|| info.build_id.clone());
        header.writer = Some(writer_name());
        header.other.insert(
            layout::HEADER_BUILD_MEMBER.to_string(),
            json!(layout::BUILD_MEMBER),
        );
        if let Some(m) = &start.machine_config {
            header.other.insert(
                layout::HEADER_MACHINE_CONFIG_MEMBER.to_string(),
                json!(m.name),
            );
        }
        let mut archive = GrowingArchive::create(path, &header)?;
        let mut attachment_leaves = std::collections::BTreeMap::new();
        let mut start_entries = Vec::new();
        for m in start.machine_config.iter().chain(&start.members) {
            let sha = source_sha256(m)?;
            let appended = append_source(&mut archive, m)?;
            attachment_leaves.insert(m.name.clone(), sha.clone());
            start_entries.push(attachment_entry(&appended, sha));
        }
        let mut lasers_json = Vec::new();
        for laser in &info.lasers {
            let corrections = match &laser.corrections {
                None => None,
                Some(c) => {
                    let [a, b, d] = c.inverse_shape;
                    if a.checked_mul(b).and_then(|n| n.checked_mul(d)) != Some(c.inverse.len()) {
                        return Err(invalid(
                            "the inverse correction grid does not fill its shape",
                        ));
                    }
                    // a laser can have a power equation and no correction file: no empty member is made to stand for one
                    let correction_file = if c.file.is_empty() {
                        None
                    } else {
                        let file_member = layout::correction_file_member(laser.number);
                        let appended = archive.append(&file_member, &c.file)?;
                        attachment_leaves.insert(file_member.clone(), sha256_hex(&c.file));
                        start_entries.push(attachment_entry(&appended, sha256_hex(&c.file)));
                        Some(layout::CorrectionFileJson {
                            member: file_member,
                            attributes: json_attrs(&c.file_attributes),
                        })
                    };
                    let inverse = if c.inverse.is_empty() {
                        None
                    } else {
                        let member = layout::inverse_correction_member(laser.number);
                        let bytes: Vec<u8> =
                            c.inverse.iter().flat_map(|v| v.to_le_bytes()).collect();
                        let appended = archive.append(&member, &bytes)?;
                        attachment_leaves.insert(member.clone(), sha256_hex(&bytes));
                        start_entries.push(attachment_entry(&appended, sha256_hex(&bytes)));
                        Some(layout::InverseJson {
                            member,
                            shape: c.inverse_shape,
                            meaning: c.inverse_meaning.as_ref().map(layout::GridMeaningJson::of),
                        })
                    };
                    Some(layout::CorrectionsJson {
                        correction_file,

                        inverse,
                        power: c.power.as_ref().map(|p| layout::PowerCalibrationJson {
                            attributes: json_attrs(&p.attributes),
                            constants: p.constants.clone(),
                        }),
                    })
                }
            };
            lasers_json.push(LaserJson {
                number: laser.number,
                axes: axes_json(&laser.axes),
                channels: Vec::new(),
                attributes: json_attrs(&laser.attributes),
                corrections,
            });
        }
        let build = BuildJson {
            build_id: info.build_id.clone(),
            date: info.date.clone(),
            username: info.username.clone(),
            alloy: info.alloy.clone(),
            project_id: info.project_id.clone(),
            number_of_parts: info.number_of_parts,
            layer_thickness: info.layer_thickness,
            layer_thickness_units: info.layer_thickness_units.clone(),
            source_mcf_name: info.source_mcf_name.clone(),
            source_mcf_hash: info.source_mcf_hash.clone(),
            software_name: info.software_name.clone(),
            software_version: info.software_version.clone(),
            software: format!("{} v{}", info.software_name, info.software_version),
            sample_period_s: info.sample_period_s,
            machine_serial: info.machine_serial.clone(),
            lasers: lasers_json,
            sensors: start
                .sensors
                .iter()
                .map(|(name, c)| {
                    (
                        name.clone(),
                        SensorJson {
                            output_units: c.output_units.clone(),
                        },
                    )
                })
                .collect(),
        };
        let build_bytes = serde_json::to_vec_pretty(&build).expect("build.json always serializes");
        let meta_leaf = crate::digest::meta_leaf(&leaves::meta_of(&build_bytes)?);
        archive.append(layout::BUILD_MEMBER, &build_bytes)?;
        let batches = u32::from(!start_entries.is_empty());
        if batches == 1 {
            let record = AttachmentRecord {
                batch: 1,
                attached_utc: now_us(),
                members: start_entries.clone(),
            };
            archive.append(
                &layout::attachment_record_member(1),
                &serde_json::to_vec(&record).expect("an attachment record always serializes"),
            )?;
        }
        archive.sync()?;
        Ok(BuildWriter {
            archive,
            options,
            build_id: info.build_id.clone(),
            machine_config: start.machine_config.as_ref().map(|m| m.name.clone()),
            attachments: start.members.iter().map(|m| m.name.clone()).collect(),
            meta_leaf,
            attachment_leaves,
            attachment_entries: start_entries,
            batches,
            lasers: info
                .lasers
                .iter()
                .map(|l| LaserSlot {
                    number: l.number,
                    channels: l.channels(),
                    open: None,
                })
                .collect(),
            open_layer: None,
            records: Vec::new(),
            chunk: ChunkBuffer::default(),
            chunks: 0,
            pending: Vec::new(),
        })
    }

    /// The path of the archive.
    pub fn path(&self) -> &Path {
        self.archive.path()
    }

    fn keys(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                layout::FOOTER_FILE_VERSION,
                layout::FILE_VERSION_NUMBER.to_string(),
            ),
            (layout::FOOTER_BUILD_ID, self.build_id.clone()),
        ]
    }

    // ---------------------------------------------------------------- the lasers

    /// Starts a layer: one member for every laser, filled as samples come. A layer is open until [`BuildWriter::end_layer`].
    pub fn begin_layer(&mut self, layer: u32) -> Result<(), Error> {
        if layer == layout::NO_LAYER {
            return Err(invalid(
                "layer 0 is the label of before the build, not a layer",
            ));
        }
        if let Some(open) = self.open_layer {
            return Err(invalid(format!("layer {open} is still open")));
        }
        if self.records.iter().any(|r| r.layer == layer) {
            return Err(invalid(format!("layer {layer} was written already")));
        }
        for slot in &mut self.lasers {
            let mut keys = vec![
                (
                    layout::FOOTER_FILE_VERSION,
                    layout::FILE_VERSION_NUMBER.to_string(),
                ),
                (layout::FOOTER_BUILD_ID, self.build_id.clone()),
            ];
            keys.push((layout::FOOTER_LAYER, layer.to_string()));
            keys.push((layout::FOOTER_LASER, slot.number.to_string()));
            slot.open = Some(LaserMember::new(&self.options, slot.channels, keys)?);
        }
        self.open_layer = Some(layer);
        Ok(())
    }

    fn slot(&mut self, laser: u32) -> Result<&mut LaserSlot, Error> {
        if self.open_layer.is_none() {
            return Err(invalid("no layer is open"));
        }
        self.lasers
            .iter_mut()
            .find(|l| l.number == laser)
            .ok_or_else(|| invalid(format!("the build has no laser {laser}")))
    }

    /// Samples of one laser in the open layer.
    pub fn append_laser(&mut self, laser: u32, block: &LaserBlock<'_>) -> Result<(), Error> {
        let slot = self.slot(laser)?;
        let channels = slot.channels;
        let member = slot
            .open
            .as_mut()
            .expect("an open layer has a member for every laser");
        if member.is_trimmed() {
            return Err(invalid(format!(
                "laser {laser} has been trimmed in this layer, and no more samples can be appended to it"
            )));
        }
        let n = block.power.len();
        if block.state.len() != n {
            return Err(invalid(
                "the channels of a block hold different numbers of samples",
            ));
        }
        for (k, samples) in block.positions.iter().enumerate() {
            match samples {
                Some(_) if !channels.has(k) => {
                    return Err(invalid(format!(
                        "laser {laser} has no position channel {k}, and a block gave samples for it"
                    )))
                }
                None if channels.has(k) => {
                    return Err(invalid(format!(
                        "laser {laser} has position channel {k}, and a block gave no samples for it"
                    )))
                }
                Some(samples) if samples.len() != n => {
                    return Err(invalid(
                        "the channels of a block hold different numbers of samples",
                    ))
                }
                _ => {}
            }
        }
        member.append(block)
    }

    /// Drops the last `n` samples of one laser in the open layer, and **ends that laser's samples for the layer**: the idle run at the end of a layer, which is only known to be trailing
    /// when the layer ends.
    pub fn discard_trailing(&mut self, laser: u32, n: usize) -> Result<(), Error> {
        let slot = self.slot(laser)?;
        let member = slot
            .open
            .as_mut()
            .expect("an open layer has a member for every laser");
        if member.is_trimmed() {
            return Err(invalid(format!(
                "laser {laser} has been trimmed in this layer already"
            )));
        }
        let total = member.rows();
        if n > total {
            return Err(invalid(format!(
                "laser {laser} holds {total} samples in this layer, and {n} were asked to be dropped"
            )));
        }
        member.discard(n);
        Ok(())
    }

    /// Ends the open layer with **one window for every laser that stored samples**. See [`BuildWriter::end_layer_windows`].
    pub fn end_layer(&mut self, layer: u32, start_us: i64, end_us: i64) -> Result<(), Error> {
        let windows: Vec<LaserWindow> = self
            .lasers
            .iter()
            .filter(|l| l.open.as_ref().is_some_and(|m| m.rows() > 0))
            .map(|l| LaserWindow {
                laser: l.number,
                start_us,
                end_us,
            })
            .collect();
        self.end_layer_windows(layer, &windows)
    }

    /// Ends the open layer: closes and appends each laser's member with **its own window** (the times, on ClearBox's computer clock, of its first and last stored sample), closes and
    /// appends the sensor chunk, appends the layer record (the layer is complete from then on) and syncs. A laser that stored no sample has no member and needs no window. A window for a
    /// laser the build does not have, two for one laser, one that ends before it starts, or none for a laser that stored samples, is an error, **raised before anything is written**.
    pub fn end_layer_windows(&mut self, layer: u32, windows: &[LaserWindow]) -> Result<(), Error> {
        self.end_layer_at(layer, windows, None)
    }

    /// [BuildWriter::end_layer_windows] with the time the layer ended, when the caller knows it (a conversion gives the original one); None stamps the time of writing.
    pub fn end_layer_at(
        &mut self,
        layer: u32,
        windows: &[LaserWindow],
        ended_utc: Option<i64>,
    ) -> Result<(), Error> {
        if self.open_layer != Some(layer) {
            return Err(invalid(format!("layer {layer} is not the open layer")));
        }
        for (k, w) in windows.iter().enumerate() {
            if !self.lasers.iter().any(|l| l.number == w.laser) {
                return Err(invalid(format!(
                    "a window was given for laser {}, which the build does not have",
                    w.laser
                )));
            }
            if windows[..k].iter().any(|other| other.laser == w.laser) {
                return Err(invalid(format!(
                    "laser {} was given two windows in layer {layer}",
                    w.laser
                )));
            }
            if w.end_us < w.start_us {
                return Err(invalid(format!(
                    "laser {}'s window ends ({}) before it starts ({})",
                    w.laser, w.end_us, w.start_us
                )));
            }
        }
        for slot in &self.lasers {
            let stored = slot.open.as_ref().map_or(0, LaserMember::rows);
            if stored > 0 && !windows.iter().any(|w| w.laser == slot.number) {
                return Err(invalid(format!(
                    "laser {} stored {stored} samples in layer {layer} and was given no window",
                    slot.number
                )));
            }
        }
        let ended_utc = ended_utc.unwrap_or_else(now_us);
        let mut lasers = Vec::new();
        for k in 0..self.lasers.len() {
            let number = self.lasers[k].number;
            let Some(member) = self.lasers[k].open.take() else {
                continue;
            };
            let Some(closed) = member.close()? else {
                continue;
            };
            let w = windows
                .iter()
                .find(|w| w.laser == number)
                .expect("checked above");
            let name = layout::laser_member(number, layer);
            let sha256 = sha256_hex(&closed.closed.bytes);
            let m = self.archive.append(&name, &closed.closed.bytes)?;
            lasers.push(LaserEntry {
                laser: number,
                member: name,
                offset: m.data_offset,
                size: m.size,
                sha256,
                crcs: closed.closed.crcs,
                rows: closed.rows,
                start_laser_time: w.start_us,
                end_laser_time: w.end_us,
                on_rows: closed.on_rows,
                bbox: closed.bbox,
                leaves: closed.leaves,
            });
        }
        self.close_chunk()?;
        let record = LayerRecord {
            layer,
            ended_utc,
            lasers,
            sensor_chunks: std::mem::take(&mut self.pending),
        };
        self.archive.append(
            &layout::layer_record_member(layer),
            &serde_json::to_vec(&record).expect("a layer record always serializes"),
        )?;
        self.records.push(record);
        self.open_layer = None;
        if self.options.sync_each_layer {
            self.archive.sync()?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- the sensors

    /// One OPC UA record, labelled with the layer the caller assigns (0 for before the build).
    pub fn record(&mut self, r: &SensorRecord<'_>) -> Result<(), Error> {
        check_sensor_name(r.sensor)?;
        self.chunk
            .push(r.sensor, r.source_ts_ns, r.layer, r.value.text());
        if self.chunk.is_full(&self.options) {
            self.close_chunk()?;
        }
        Ok(())
    }

    /// Closes the sensor chunk being filled, if it holds anything, and appends it; the next layer record lists it.
    fn close_chunk(&mut self) -> Result<(), Error> {
        if self.chunk.is_empty() {
            return Ok(());
        }
        let number = self.chunks + 1;
        let mut keys = self.keys();
        keys.push((layout::FOOTER_CHUNK, number.to_string()));
        let Some(c) = self.chunk.close(&self.options, keys)? else {
            return Ok(());
        };
        let name = layout::sensor_chunk_member(number);
        let sha256 = sha256_hex(&c.closed.bytes);
        let m = self.archive.append(&name, &c.closed.bytes)?;
        self.chunks = number;
        self.pending.push(ChunkEntry {
            chunk: number,
            member: name,
            offset: m.data_offset,
            size: m.size,
            sha256,
            crcs: c.closed.crcs,
            rows: c.rows,
            source_ts: c.source_ts,
            layer_id: c.layer_id,
            places: c.places,
            leaf: c.leaf,
        });
        Ok(())
    }

    // ---------------------------------------------------------------- attachments

    /// Appends `members` (images, logs: anything that is not the build's data) whole, at any moment before the end, a layer open or not, then the attachment record that lists
    /// them with their SHA-256; from then a reader sees them, and a recovery keeps them. A member is never replaced: a name the archive holds, a name of the build's (under
    /// `build/`) or the archive's own, or the same name twice, is refused, and then nothing is appended. A file is read twice: once to hash it, once to copy it in.
    pub fn attach(&mut self, members: &[SealMember]) -> Result<(), Error> {
        if members.is_empty() {
            return Ok(());
        }
        let mut names = std::collections::BTreeSet::new();
        for m in members {
            check_attachment_name(&m.name)?;
            if self.attachment_leaves.contains_key(&m.name) || !names.insert(m.name.as_str()) {
                return Err(invalid(format!(
                    "the archive already holds `{}`: a member is never replaced",
                    m.name
                )));
            }
        }
        let mut entries = Vec::new();
        for m in members {
            let sha = source_sha256(m)?;
            let appended = append_source(&mut self.archive, m)?;
            entries.push(attachment_entry(&appended, sha));
        }
        let batch = self.batches + 1;
        let record = AttachmentRecord {
            batch,
            attached_utc: now_us(),
            members: entries.clone(),
        };
        self.archive.append(
            &layout::attachment_record_member(batch),
            &serde_json::to_vec(&record).expect("an attachment record always serializes"),
        )?;
        self.batches = batch;
        for e in entries {
            self.attachment_leaves
                .insert(e.member.clone(), e.sha256.clone());
            self.attachments.push(e.member.clone());
            self.attachment_entries.push(e);
        }
        if self.options.sync_each_layer {
            self.archive.sync()?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- the rest

    /// Syncs what was appended (an fsync). Every layer end does so already unless [`Options::sync_each_layer`] is off.
    pub fn flush(&mut self) -> Result<(), Error> {
        self.archive.sync()
    }

    /// Ends the build: closes the last sensor chunk, writes `build/end.json` (`Build_Complete` is `complete`: a build that stopped or failed says 0), the consolidated sensor member, the
    /// index, the manifest and the central directory.
    pub fn finish(mut self, complete: bool, finish: &Finish) -> Result<FinishReport, Error> {
        if let Some(open) = self.open_layer {
            return Err(invalid(format!("layer {open} is still open")));
        }
        self.close_chunk()?;
        let layers = self.records.len() as u32;
        let sensor_chunks = std::mem::take(&mut self.pending);
        let mut all = leaves::declared_leaves(&self.records, &sensor_chunks)?;
        leaves::add_build_leaves(&mut all, &self.meta_leaf, &self.attachment_leaves)?;
        let end = EndJson {
            layer_quantity: layers,
            build_complete: u8::from(complete),
            ended_utc: now_us(),
            sensor_chunks,
            digest: Some(layout::DigestJson {
                version: crate::digest::VERSION,
                meta: crate::digest::to_hex(&self.meta_leaf),
                attachments: self.attachment_leaves.clone(),
                root: crate::digest::to_hex(&crate::digest::root(&all)),
            }),
        };
        let mut manifest = Manifest::new(CONTAINER_VERSION);
        manifest.machine_config = self.machine_config.clone();
        manifest.attachments = self.attachments.clone();
        manifest.created_by = Some(writer_name());
        manifest.schema_version = Some(i64::from(layout::FILE_VERSION_NUMBER as u32));
        manifest.final_state = Some(finish.final_archive);
        manifest.expected = finish.expected.clone();
        let path = self.archive.path().to_path_buf();
        let ended = finish::finish(
            self.archive,
            Ending {
                records: &self.records,
                attachments: &self.attachment_entries,
                end: End::Write(end),
                manifest,
                options: &self.options,
                build_id: self.build_id.clone(),
            },
        )?;
        Ok(FinishReport {
            path,
            layers,
            complete,
            members: ended.members,
            archive_len: ended.archive_len,
        })
    }
}

/// Ends an archive whose writer was interrupted: keeps it up to its last complete layer (or up to its `end.json`, if the build had ended), cuts the rest, and writes the
/// consolidated sensor member, the index, the manifest (not final) and the central directory. Without an `end.json` the file reads as a build that did not end.
pub fn recover(path: impl AsRef<Path>, options: &Options) -> Result<RecoveryReport, Error> {
    let path = path.as_ref();
    chunk::remove_temps(path);
    let recovered = GrowingArchive::recover(path, |_, found| {
        let mut keep = 2;
        let mut seen_record = false;
        for (k, m) in found.iter().enumerate().skip(2) {
            // a layer record, the end and an attachment record each make what is before them complete; a sensor chunk of the layer in progress before a kept attachment
            // record stays in the file, and no record lists it
            if m.name == layout::END_MEMBER
                || m.name.starts_with(layout::LAYER_RECORD_FOLDER)
                || layout::batch_of_attachment_record(&m.name).is_some()
            {
                seen_record = true;
                keep = k + 1;
            } else if !seen_record && !layout::is_data_member(&m.name) {
                // the members of the start, before any layer
                keep = k + 1;
            }
        }
        Ok(keep)
    })?;
    let archive = recovered.archive;
    let reader = std::fs::File::open(path)
        .map_err(|e| pq::parquet_error(&format!("reading `{}`", path.display()), e))?;
    let read_json = |m: &build_log_archive::Member| -> Result<Vec<u8>, Error> {
        let mut bytes = vec![0u8; m.size as usize];
        build_log_archive::ReadAt::read_exact_at(&reader, m.data_offset, &mut bytes)
            .map_err(|e| pq::parquet_error(&format!("reading `{}`", m.name), e))?;
        Ok(bytes)
    };
    let mut records: Vec<LayerRecord> = Vec::new();
    let mut attachments: Vec<AttachmentEntry> = Vec::new();
    let mut end: Option<EndJson> = None;
    for m in archive.members() {
        if layout::batch_of_attachment_record(&m.name).is_some() {
            let record: AttachmentRecord = serde_json::from_slice(&read_json(m)?).map_err(|e| {
                pq::corrupt(format!("`{}` is not an attachment record: {e}", m.name))
            })?;
            attachments.extend(record.members);
        } else if m.name.starts_with(layout::LAYER_RECORD_FOLDER) {
            records
                .push(serde_json::from_slice(&read_json(m)?).map_err(|e| {
                    pq::corrupt(format!("`{}` is not a layer record: {e}", m.name))
                })?);
        } else if m.name == layout::END_MEMBER {
            end = Some(
                serde_json::from_slice(&read_json(m)?)
                    .map_err(|e| pq::corrupt(format!("`{}` is not readable: {e}", m.name)))?,
            );
        }
    }
    drop(reader);
    let header = archive.header().clone();
    let mut manifest = Manifest::new(CONTAINER_VERSION);
    manifest.machine_config = header
        .other
        .get(layout::HEADER_MACHINE_CONFIG_MEMBER)
        .and_then(|v| v.as_str())
        .map(str::to_string);
    manifest.created_by = Some(writer_name());
    manifest.schema_version = Some(i64::from(layout::FILE_VERSION_NUMBER as u32));
    manifest.final_state = Some(false);
    manifest.attachments = attachments
        .iter()
        .map(|a| a.member.clone())
        .filter(|n| manifest.machine_config.as_deref() != Some(n.as_str()))
        .filter(|n| !layout::is_build_member(n))
        .collect();
    let ended = end.is_some();
    let layers = records.len() as u32;
    let finished = finish::finish(
        archive,
        Ending {
            records: &records,
            attachments: &attachments,
            end: end.map_or(End::Absent, End::Written),
            manifest,
            options,
            build_id: header.build_id.clone().unwrap_or_default(),
        },
    )?;
    Ok(RecoveryReport {
        path: path.to_path_buf(),
        layers,
        ended,
        cut_bytes: recovered.cut_bytes,
        members: finished.members,
        archive_len: finished.archive_len,
    })
}
