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

//! The V18 writer: a build, written as it is captured, into the working file of an `.lbl` archive. **Provisional**: the registry's writer surface is IP-08's, so this is the adapter's
//! own writer, which IP-08 will wrap; it holds what the V18 format notes decided about writing, and the benchmarks measured.
//!
//! What it does, and why:
//!
//! * **The laser data is written in whole chunks** (decision F31): the samples of a laser wait in memory until a chunk is full, so that no chunk is written twice and no chunk is
//!   compressed when a dataset closes. The last, partial chunk of a layer is written once, when the layer ends. **The six position channels are delta + zigzag coded** (decision F33,
//!   [`crate::hdf5::delta`]) with the run restarting at every chunk, shuffled and deflated; power and state are deflated without shuffle (on real laser power shuffle makes it larger,
//!   decision F30 as amended).
//! * **Each sensor is one set of columns for the whole build** (decision F29), created when its first record arrives: `Source_Ts`, `Value` (text), `Layer_Id` and the chunk index
//!   `Ts_Index`. Records are appended as they arrive and sorted by their source time **once, at the end, and only for the sensors that received any out of order**; the layer index
//!   (`Layer_Index`) is made at the end from the labels.
//! * **A record's layer is a label, kept as recorded** (it is not derived from the time), and 0 means before the build.
//! * **Every laser sample between a laser's bookends is stored.** Samples are written as they arrive; the idle run at the end of a layer is only known to be trailing when the layer ends, and
//!   [`BuildWriter::discard_trailing`] drops it then.
//! * **A value is stored as text**, as the fixture stores it: a number is the shortest text that reads back as the same number, a flag is `True` or `False`, and no value is the empty
//!   text. The writer takes typed values and formats them, so that the text is one form for one value.
//! * **`flush` is mandatory for a crash to be survivable** (decision F32): a file that is killed without a flush may not open at all; with one, it opens and holds everything up to the
//!   flush. It also writes each sensor's partial chunk, so that a crash does not lose every record since the last full chunk.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use build_log_model::{Error, ErrorKind, Violation};
use hdf5::types::{FixedAscii, VarLenUnicode};
use hdf5::{Dataset, File, Group, H5Type, Location};

use super::layout;
use crate::container::create_working_file;
use crate::hdf5::delta;
use crate::hdf5::from_binding;

/// The marker's value: the version of the file.
const FILE_VERSION: i32 = 18;

fn invalid(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(what)],
    })
}

/// Turns the binding's result into the library's.
trait Wrap<T> {
    fn w(self) -> Result<T, Error>;
}

impl<T> Wrap<T> for hdf5::Result<T> {
    fn w(self) -> Result<T, Error> {
        self.map_err(|e| from_binding("writing a V18 build", e))
    }
}

/// An attribute that the writer is handed and writes as it is: the caller names it, so that no name of the file is spelled here but the layout's.
#[derive(Debug, Clone, PartialEq)]
pub enum Attr {
    Int(i32),
    Float(f64),
    Text(String),
}

/// What a laser was calibrated with, written as the fixture has it under the laser's `Corrections`.
#[derive(Debug, Clone, Default)]
pub struct CorrectionSet {
    /// The scan field correction file, byte for byte, and what is known about the document.
    pub file: Vec<u8>,
    pub file_attributes: Vec<(String, Attr)>,
    /// The inverse correction grid: `float64` of `inverse_shape`, row-major.
    pub inverse: Vec<f64>,
    pub inverse_shape: [usize; 3],
    /// How a power in volts becomes watts.
    pub power: Option<PowerCalibration>,
}

#[derive(Debug, Clone, Default)]
pub struct PowerCalibration {
    pub attributes: Vec<(String, Attr)>,
    /// The constants of the equation, by name, in order.
    pub constants: Vec<(String, f64)>,
}

/// Which position channels a laser has, in the order of the datasets: actual X, Y, Z, then commanded X, Y, Z. **A channel that the machine does not have is not written**: a machine with an
/// f-theta lens and no Z axis has no Z channels, and its layers hold no Z dataset. The caller says which exist, from the scanner configuration of the machine configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionChannels {
    pub actual: [bool; 3],
    pub commanded: [bool; 3],
}

impl PositionChannels {
    /// A scanner with X and Y axes only (an f-theta lens).
    pub const XY: PositionChannels = PositionChannels {
        actual: [true, true, false],
        commanded: [true, true, false],
    };
    /// A scanner with X, Y and Z axes, each measured and commanded.
    pub const XYZ: PositionChannels = PositionChannels {
        actual: [true; 3],
        commanded: [true; 3],
    };

    /// Whether the channel `k` exists: 0 to 2 are actual X, Y, Z, and 3 to 5 are commanded X, Y, Z.
    pub fn has(&self, k: usize) -> bool {
        if k < 3 {
            self.actual[k]
        } else {
            self.commanded[k - 3]
        }
    }
}

#[derive(Debug, Clone)]
pub struct LaserInfo {
    pub number: u32,
    /// Which position channels the laser has.
    pub channels: PositionChannels,
    /// The laser's own attributes (bit resolutions, scan head offset, wavelength, ...), written as they are.
    pub attributes: Vec<(String, Attr)>,
    pub corrections: Option<CorrectionSet>,
}

impl LaserInfo {
    pub fn new(number: u32, channels: PositionChannels) -> Self {
        LaserInfo {
            number,
            channels,
            attributes: Vec::new(),
            corrections: None,
        }
    }
}

/// What a build says about itself, written once when the file is made.
#[derive(Debug, Clone, Default)]
pub struct BuildInfo {
    pub build_id: String,
    pub date: String,
    pub username: String,
    pub alloy: String,
    pub project_id: String,
    pub number_of_parts: i32,
    pub layer_thickness: f32,
    pub layer_thickness_units: String,
    /// The machine configuration the build was captured with: its name, and its hash (a mismatch with the sealed machine configuration is a defect).
    pub source_mcf_name: String,
    pub source_mcf_hash: String,
    /// The software that makes the capture, for example `ClearBox Capture` and `1.0.2-rc.7`.
    pub software_name: String,
    pub software_version: String,
    /// The sample period of the lasers, in seconds: one for the whole build.
    pub sample_period_s: f64,
    pub lasers: Vec<LaserInfo>,
}

/// How the writer lays the data out. The defaults are the ones that the benchmarks measured.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Samples in a chunk of a laser's channel, and the length of a run of the delta coding. 10,000 (about 40 KB of `int32`).
    pub laser_chunk: usize,
    /// Records in a chunk of a sensor's columns. 4,096.
    pub sensor_chunk: usize,
    /// The deflate level. 3: gzip 6 does not leave enough headroom for four lasers at 100 kHz on one writer thread.
    pub gzip: u8,
    /// Write the position channels in the delta coding.
    pub encode: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            laser_chunk: 10_000,
            sensor_chunk: 4_096,
            gzip: 3,
            encode: true,
        }
    }
}

/// Some samples of one laser in one layer, of one length: the position channels that the laser has, and its power and state.
#[derive(Debug, Clone, Copy)]
pub struct LaserBlock<'a> {
    /// Actual X, Y, Z, then Commanded X, Y, Z. `Some` for exactly the channels that the laser has.
    pub positions: [Option<&'a [i32]>; 6],
    pub power: &'a [f32],
    pub state: &'a [u8],
}

/// One laser's window in one layer: the times of its first and last stored sample, on ClearBox's computer clock, in microseconds (UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaserWindow {
    pub laser: u32,
    pub start_us: i64,
    pub end_us: i64,
}

/// One value of a record, as the source gave it. It is stored as text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecordValue<'a> {
    /// No value: stored as the empty text.
    Null,
    F64(f64),
    I64(i64),
    Bool(bool),
    Str(&'a str),
    /// Raw bytes: stored as their lowercase hexadecimal text.
    Bytes(&'a [u8]),
}

impl RecordValue<'_> {
    /// The text that is stored. The live feed's digest covers this same text, so the forms are fixed: null is empty; a flag is `True` or `False`; an integer is decimal; a double is `NaN`, `inf`, `-inf`, `-0` or the shortest decimal that reads
    /// back as the same number, with no exponent; a string is itself; bytes are lowercase hex.
    fn text(&self) -> String {
        match self {
            RecordValue::Null => String::new(),
            RecordValue::F64(v) => v.to_string(),
            RecordValue::I64(v) => v.to_string(),
            RecordValue::Bool(true) => "True".to_string(),
            RecordValue::Bool(false) => "False".to_string(),
            RecordValue::Str(v) => (*v).to_string(),
            RecordValue::Bytes(v) => v.iter().map(|b| format!("{b:02x}")).collect(),
        }
    }
}

/// One OPC UA record of a sensor.
#[derive(Debug, Clone, Copy)]
pub struct SensorRecord<'a> {
    pub sensor: &'a str,
    /// The layer that the record is assigned to; 0 for before the build.
    pub layer: u32,
    pub source_ts_ns: u64,
    pub value: RecordValue<'a>,
}

/// What a sensor says about itself, for its `Calibration_Data`.
#[derive(Debug, Clone, Default)]
pub struct Calibration {
    pub output_units: String,
}

// ---------------------------------------------------------------- datasets

#[derive(Clone, Copy)]
struct Filters {
    gzip: u8,
    shuffle: bool,
    fletcher32: bool,
}

/// A chunked dataset that grows from nothing. The chunk cache is about two chunks (decision F31): libhdf5's default of 1 MiB would keep written chunks uncompressed until the dataset
/// closes and compress them all at once.
fn growing<T: H5Type>(
    group: &Group,
    name: &str,
    chunk: usize,
    filters: Filters,
) -> Result<Dataset, Error> {
    let builder = group.new_dataset::<T>().chunk(chunk).shape(0..);
    let builder = if filters.shuffle {
        builder.shuffle()
    } else {
        builder
    };
    let builder = if filters.gzip > 0 {
        builder.deflate(filters.gzip)
    } else {
        builder
    };
    let builder = if filters.fletcher32 {
        builder.fletcher32()
    } else {
        builder
    };
    builder
        .chunk_cache(521, chunk * std::mem::size_of::<T>() * 2, 0.75)
        .create(name)
        .w()
}

/// A dataset of a whole column, for a table that is written once at the end.
fn column<T: H5Type>(group: &Group, name: &str, data: &[T]) -> Result<(), Error> {
    let ds = group
        .new_dataset::<T>()
        .shape(data.len())
        .create(name)
        .w()?;
    if !data.is_empty() {
        ds.write(data).w()?;
    }
    Ok(())
}

fn text_attr(at: &Location, name: &str, value: &str) -> Result<(), Error> {
    let text: VarLenUnicode = value.parse().map_err(|_| {
        invalid(format!(
            "the text of `{name}` holds a character that cannot be stored"
        ))
    })?;
    at.new_attr::<VarLenUnicode>()
        .create(name)
        .and_then(|a| a.write_scalar(&text))
        .w()
}

fn scalar_attr<T: H5Type>(at: &Location, name: &str, value: T) -> Result<(), Error> {
    at.new_attr::<T>()
        .create(name)
        .and_then(|a| a.write_scalar(&value))
        .w()
}

fn put_attributes(at: &Location, attributes: &[(String, Attr)]) -> Result<(), Error> {
    for (name, value) in attributes {
        match value {
            Attr::Int(v) => scalar_attr(at, name, *v)?,
            Attr::Float(v) => scalar_attr(at, name, *v)?,
            Attr::Text(v) => text_attr(at, name, v)?,
        }
    }
    Ok(())
}

fn append<T: H5Type>(ds: &Dataset, at: usize, data: &[T]) -> Result<(), Error> {
    ds.resize(at + data.len()).w()?;
    ds.write_slice(data, at..at + data.len()).w()
}

#[derive(H5Type, Clone, Debug)]
#[repr(C)]
struct Constant {
    name: FixedAscii<64>,
    value: f64,
}

fn write_corrections(laser: &Group, corrections: &CorrectionSet) -> Result<(), Error> {
    let group = laser.create_group(layout::CORRECTIONS).w()?;
    let file = group
        .new_dataset::<u8>()
        .shape(corrections.file.len())
        .create(layout::CORRECTION_FILE)
        .w()?;
    if !corrections.file.is_empty() {
        file.write(&corrections.file).w()?;
    }
    put_attributes(&file, &corrections.file_attributes)?;
    let [a, b, c] = corrections.inverse_shape;
    if corrections.inverse.len() != a * b * c {
        return Err(invalid(
            "the inverse correction grid does not fill its shape",
        ));
    }
    if !corrections.inverse.is_empty() {
        let grid = group
            .new_dataset::<f64>()
            .shape([a, b, c])
            .create(layout::INVERSE_CORRECTION_DATA)
            .w()?;
        grid.write_raw(&corrections.inverse).w()?;
    }
    if let Some(power) = &corrections.power {
        let p = group.create_group(layout::POWER_CALIBRATION).w()?;
        put_attributes(&p, &power.attributes)?;
        let rows: Vec<Constant> = power
            .constants
            .iter()
            .map(|(name, value)| {
                Ok(Constant {
                    name: FixedAscii::from_ascii(name.as_bytes()).map_err(|_| {
                        invalid("a constant's name is not ASCII of 64 bytes or fewer")
                    })?,
                    value: *value,
                })
            })
            .collect::<Result<_, Error>>()?;
        let ds = p
            .new_dataset::<Constant>()
            .shape(rows.len())
            .create(layout::DERIVATION_EQUATION_CONSTANTS)
            .w()?;
        if !rows.is_empty() {
            ds.write(&rows).w()?;
        }
    }
    Ok(())
}

fn child(parent: &Group, name: &str) -> Result<Group, Error> {
    if parent.link_exists(name) {
        parent.group(name).w()
    } else {
        parent.create_group(name).w()
    }
}

// ---------------------------------------------------------------- the laser data

struct LaserState {
    number: u32,
    channels: PositionChannels,
    /// The datasets of the open layer: six positions (`None` for a channel the laser does not have), power, state.
    open: Vec<Option<Dataset>>,
    positions: [Vec<i32>; 6],
    power: Vec<f32>,
    state: Vec<u8>,
    /// Samples written to the datasets of the open layer.
    written: usize,
    /// The laser's samples in the open layer have been trimmed, and no more can be appended to them.
    closed: bool,
}

impl LaserState {
    fn new(number: u32, channels: PositionChannels) -> Self {
        LaserState {
            number,
            channels,
            open: Vec::new(),
            positions: Default::default(),
            power: Vec::new(),
            state: Vec::new(),
            written: 0,
            closed: false,
        }
    }
}

// ---------------------------------------------------------------- the sensors

struct Columns {
    ts: Dataset,
    value: Dataset,
    layer: Dataset,
    index: Dataset,
}

#[derive(Default)]
struct Pending {
    ts: Vec<u64>,
    layer: Vec<u32>,
    value: Vec<VarLenUnicode>,
}

struct Sensor {
    records: Group,
    columns: Columns,
    rows: usize,
    pending: Pending,
    max_ts: u64,
    unsorted: bool,
}

/// The writer of one build.
pub struct BuildWriter {
    file: File,
    path: PathBuf,
    options: Options,
    lasers: Vec<LaserState>,
    sensors: BTreeMap<String, Sensor>,
    calibrations: BTreeMap<String, Calibration>,
    open_layer: Option<u32>,
    layers_ended: usize,
}

impl BuildWriter {
    /// Creates the working file at `path` (which must not exist) and writes the build level.
    pub fn create(
        path: impl AsRef<Path>,
        info: &BuildInfo,
        options: Options,
    ) -> Result<Self, Error> {
        if options.laser_chunk == 0 || options.sensor_chunk == 0 {
            return Err(invalid("a chunk holds at least one sample"));
        }
        let file = create_working_file(path.as_ref())?;
        let build = file.create_group(layout::MOUNT).w()?;
        scalar_attr(&build, layout::MARKER, FILE_VERSION)?;
        for (name, value) in [
            (layout::BUILD_ID, &info.build_id),
            (layout::DATE, &info.date),
            (layout::USERNAME, &info.username),
            (layout::ALLOY, &info.alloy),
            (layout::PROJECT_ID, &info.project_id),
            (layout::LAYER_THICKNESS_UNITS, &info.layer_thickness_units),
            (layout::SOURCE_MCF_NAME, &info.source_mcf_name),
            (layout::SOURCE_MCF_HASH, &info.source_mcf_hash),
            (layout::CAPTURE_SOFTWARE_NAME, &info.software_name),
            (layout::CAPTURE_SOFTWARE_VERSION, &info.software_version),
        ] {
            text_attr(&build, name, value)?;
        }
        text_attr(
            &build,
            layout::CAPTURE_SOFTWARE,
            &format!("{} v{}", info.software_name, info.software_version),
        )?;
        scalar_attr(&build, layout::NUMBER_OF_PARTS, info.number_of_parts)?;
        scalar_attr(&build, layout::LAYER_THICKNESS, info.layer_thickness)?;
        scalar_attr(&build, layout::SAMPLE_PERIOD, info.sample_period_s)?;
        // a build is not complete until `finish` says so: a file that is left as it is, by a crash, never reads as complete
        scalar_attr(&build, layout::BUILD_COMPLETE, 0u8)?;
        let lasers_group = build.create_group(layout::LASERS).w()?;
        let mut lasers = Vec::new();
        for laser in &info.lasers {
            let group = lasers_group
                .create_group(&format!("{}{}", layout::LASER_PREFIX, laser.number))
                .w()?;
            put_attributes(&group, &laser.attributes)?;
            if let Some(corrections) = &laser.corrections {
                write_corrections(&group, corrections)?;
            }
            group.create_group(layout::MONITORING_DATA).w()?;
            lasers.push(LaserState::new(laser.number, laser.channels));
        }
        build.create_group(layout::SENSORS).w()?;
        Ok(BuildWriter {
            file,
            path: path.as_ref().to_path_buf(),
            options,
            lasers,
            sensors: BTreeMap::new(),
            calibrations: BTreeMap::new(),
            open_layer: None,
            layers_ended: 0,
        })
    }

    fn mount(&self) -> Result<Group, Error> {
        self.file.group(layout::MOUNT).w()
    }

    fn filters(&self, shuffle: bool) -> Filters {
        Filters {
            gzip: self.options.gzip,
            shuffle,
            fletcher32: true,
        }
    }

    // ---------------------------------------------------------------- the lasers

    /// Starts a layer: makes the datasets of every laser in it. A layer is open until [`BuildWriter::end_layer`].
    pub fn begin_layer(&mut self, layer: u32) -> Result<(), Error> {
        if layer == layout::NO_LAYER {
            return Err(invalid(
                "layer 0 is the label of before the build, not a layer",
            ));
        }
        if let Some(open) = self.open_layer {
            return Err(invalid(format!("layer {open} is still open")));
        }
        let chunk = self.options.laser_chunk;
        let coordinates = self.filters(true);
        let plain = self.filters(false);
        let lasers = child(&self.mount()?, layout::LASERS)?;
        for state in &mut self.lasers {
            let group = lasers
                .group(&format!("{}{}", layout::LASER_PREFIX, state.number))
                .w()?
                .group(layout::MONITORING_DATA)
                .w()?
                .create_group(&format!("{}{layer}", layout::LAYER_PREFIX))
                .w()?;
            state.open.clear();
            for (k, name) in layout::POSITIONS.into_iter().enumerate() {
                if !state.channels.has(k) {
                    state.open.push(None);
                } else if self.options.encode {
                    let ds = growing::<u32>(&group, name, chunk, coordinates)?;
                    delta::mark(&ds, chunk)?;
                    state.open.push(Some(ds));
                } else {
                    state
                        .open
                        .push(Some(growing::<i32>(&group, name, chunk, coordinates)?));
                }
            }
            state
                .open
                .push(Some(growing::<f32>(&group, layout::POWER, chunk, plain)?));
            state
                .open
                .push(Some(growing::<u8>(&group, layout::STATE, chunk, plain)?));
            state.written = 0;
            state.closed = false;
        }
        self.open_layer = Some(layer);
        Ok(())
    }

    /// Drops the last `n` samples of one laser in the open layer, and **ends that laser's samples for the layer**: no more can be appended to it. ClearBox keeps every sample between the
    /// first and the last that matter (decision of 2026-12-01), and the idle run at the end of a layer is only known to be trailing once the layer ends; it writes the samples as they come and
    /// trims that run here. The samples that remain decode as they did: a coded run decodes from its own start, so cutting its end changes nothing before it.
    pub fn discard_trailing(&mut self, laser: u32, n: usize) -> Result<(), Error> {
        if self.open_layer.is_none() {
            return Err(invalid("no layer is open"));
        }
        let state = self
            .lasers
            .iter_mut()
            .find(|l| l.number == laser)
            .ok_or_else(|| invalid(format!("the build has no laser {laser}")))?;
        if state.closed {
            return Err(invalid(format!(
                "laser {laser} has been trimmed in this layer already"
            )));
        }
        let buffered = state.power.len();
        let total = state.written + buffered;
        if n > total {
            return Err(invalid(format!(
                "laser {laser} holds {total} samples in this layer, and {n} were asked to be dropped"
            )));
        }
        let from_buffer = n.min(buffered);
        for positions in &mut state.positions {
            positions.truncate(positions.len().saturating_sub(from_buffer));
        }
        state.power.truncate(buffered - from_buffer);
        state.state.truncate(buffered - from_buffer);
        let from_datasets = n - from_buffer;
        if from_datasets > 0 {
            let keep = state.written - from_datasets;
            for dataset in state.open.iter().flatten() {
                dataset.resize(keep).w()?;
            }
            state.written = keep;
        }
        state.closed = true;
        Ok(())
    }

    /// Samples of one laser in the open layer. They are written in whole chunks as they accumulate.
    pub fn append_laser(&mut self, laser: u32, block: &LaserBlock<'_>) -> Result<(), Error> {
        if self.open_layer.is_none() {
            return Err(invalid("no layer is open"));
        }
        let n = block.power.len();
        let chunk = self.options.laser_chunk;
        let encode = self.options.encode;
        let state = self
            .lasers
            .iter_mut()
            .find(|l| l.number == laser)
            .ok_or_else(|| invalid(format!("the build has no laser {laser}")))?;
        if state.closed {
            return Err(invalid(format!(
                "laser {laser} has been trimmed in this layer, and no more samples can be appended to it"
            )));
        }
        if block.state.len() != n {
            return Err(invalid(
                "the channels of a block hold different numbers of samples",
            ));
        }
        for (k, samples) in block.positions.iter().enumerate() {
            match samples {
                Some(samples) if !state.channels.has(k) => {
                    return Err(invalid(format!(
                        "laser {laser} has no position channel {k}, and a block gave samples for it"
                    )));
                }
                None if state.channels.has(k) => {
                    return Err(invalid(format!(
                        "laser {laser} has position channel {k}, and a block gave no samples for it"
                    )));
                }
                Some(samples) if samples.len() != n => {
                    return Err(invalid(
                        "the channels of a block hold different numbers of samples",
                    ));
                }
                _ => {}
            }
        }
        for (buffer, samples) in state.positions.iter_mut().zip(block.positions) {
            if let Some(samples) = samples {
                buffer.extend_from_slice(samples);
            }
        }
        state.power.extend_from_slice(block.power);
        state.state.extend_from_slice(block.state);
        let ready = state.power.len() / chunk * chunk;
        if ready > 0 {
            write_laser(state, ready, chunk, encode)?;
        }
        Ok(())
    }

    /// Ends the open layer with **one window for every laser that stored samples**: the same start and end on ClearBox's computer clock (microseconds, UTC). For a layer in which the lasers
    /// were active over different periods use [`BuildWriter::end_layer_windows`], which is what V18 means by the window: see there.
    pub fn end_layer(&mut self, layer: u32, start_us: i64, end_us: i64) -> Result<(), Error> {
        let windows: Vec<LaserWindow> = self
            .lasers
            .iter()
            .filter(|l| l.written + l.power.len() > 0)
            .map(|l| LaserWindow {
                laser: l.number,
                start_us,
                end_us,
            })
            .collect();
        self.end_layer_windows(layer, &windows)
    }

    /// Ends the open layer: writes the partial chunk that remains, and **each laser's own window**: the times, on ClearBox's computer clock (microseconds, UTC), of the first and of the last
    /// sample that laser stored in this layer. Every sample between them is stored, so a sample's time is `start + index × Sample_Period`, and the lasers play back in step by time.
    ///
    /// A laser that stored samples needs a window, and one that stored none (it never fired in the layer, or every sample was dropped as trailing) gets none and writes no attributes. A window
    /// for a laser the build does not have, a laser given two, or one that ends before it starts, is an error, **raised before anything is written**.
    pub fn end_layer_windows(&mut self, layer: u32, windows: &[LaserWindow]) -> Result<(), Error> {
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
        for state in &self.lasers {
            let stored = state.written + state.power.len();
            if stored > 0 && !windows.iter().any(|w| w.laser == state.number) {
                return Err(invalid(format!(
                    "laser {} stored {stored} samples in layer {layer} and was given no window",
                    state.number
                )));
            }
        }
        let chunk = self.options.laser_chunk;
        let encode = self.options.encode;
        let lasers = child(&self.mount()?, layout::LASERS)?;
        for state in &mut self.lasers {
            let rest = state.power.len();
            if rest > 0 {
                write_laser(state, rest, chunk, encode)?;
            }
            if let Some(w) = windows.iter().find(|w| w.laser == state.number) {
                let group = lasers
                    .group(&format!("{}{}", layout::LASER_PREFIX, state.number))
                    .w()?
                    .group(layout::MONITORING_DATA)
                    .w()?
                    .group(&format!("{}{layer}", layout::LAYER_PREFIX))
                    .w()?;
                scalar_attr(&group, layout::START_LASER_TIME, w.start_us)?;
                scalar_attr(&group, layout::END_LASER_TIME, w.end_us)?;
            }
            state.open.clear();
        }
        self.open_layer = None;
        self.layers_ended += 1;
        Ok(())
    }

    // ---------------------------------------------------------------- the sensors

    /// Gives a sensor a `Calibration_Data` group, before its first record. A sensor that is not given one has none, as the fixture's command sensors have none.
    pub fn declare_sensor(&mut self, name: &str, calibration: Calibration) -> Result<(), Error> {
        check_sensor_name(name)?;
        if self.sensors.contains_key(name) {
            return Err(invalid(format!(
                "the sensor `{name}` has records already: declare it before its first"
            )));
        }
        self.calibrations.insert(name.to_string(), calibration);
        Ok(())
    }

    fn start_sensor(&mut self, name: &str) -> Result<(), Error> {
        check_sensor_name(name)?;
        let chunk = self.options.sensor_chunk;
        let filters = self.filters(true);
        let group = child(&self.mount()?, layout::SENSORS)?
            .create_group(name)
            .w()?;
        if let Some(calibration) = self.calibrations.get(name) {
            let c = group.create_group(layout::CALIBRATION_DATA).w()?;
            text_attr(&c, layout::OUTPUT_UNITS, &calibration.output_units)?;
        }
        let records = group.create_group(layout::SENSOR_RECORDS).w()?;
        let columns = Columns {
            ts: growing::<u64>(&records, layout::SOURCE_TS, chunk, filters)?,
            // variable-length text lives in the global heap: the filters would only touch the pointers
            value: growing::<VarLenUnicode>(
                &records,
                layout::VALUE,
                chunk,
                Filters {
                    gzip: 0,
                    shuffle: false,
                    fletcher32: false,
                },
            )?,
            layer: growing::<u32>(&records, layout::LAYER, chunk, filters)?,
            index: growing::<u64>(&records, layout::TS_INDEX, 1024, self.filters(false))?,
        };
        self.sensors.insert(
            name.to_string(),
            Sensor {
                records,
                columns,
                rows: 0,
                pending: Pending::default(),
                max_ts: 0,
                unsorted: false,
            },
        );
        Ok(())
    }

    /// One OPC UA record. It is kept until a chunk of its sensor is full.
    pub fn record(&mut self, r: &SensorRecord<'_>) -> Result<(), Error> {
        if !self.sensors.contains_key(r.sensor) {
            self.start_sensor(r.sensor)?;
        }
        let chunk = self.options.sensor_chunk;
        let sensor = self.sensors.get_mut(r.sensor).expect("it was just started");
        let text: VarLenUnicode = r
            .value
            .text()
            .parse()
            .map_err(|_| invalid("a value holds a character that cannot be stored"))?;
        if r.source_ts_ns < sensor.max_ts {
            sensor.unsorted = true;
        }
        sensor.max_ts = sensor.max_ts.max(r.source_ts_ns);
        let p = &mut sensor.pending;
        p.ts.push(r.source_ts_ns);
        p.layer.push(r.layer);
        p.value.push(text);
        // whole chunks only, kept aligned with the chunk index even after a partial flush
        loop {
            let room = chunk - sensor.rows % chunk;
            if sensor.pending.ts.len() < room {
                break;
            }
            flush_sensor(sensor, room, chunk)?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- the rest

    /// Writes what the sensors hold in partial chunks, and flushes the file to the operating system. **Call it at least once a layer** (decision F32): a file that is killed without
    /// a flush may not open at all, and one that was flushed opens and holds everything up to it.
    pub fn flush(&mut self) -> Result<(), Error> {
        let chunk = self.options.sensor_chunk;
        for sensor in self.sensors.values_mut() {
            let n = sensor.pending.ts.len();
            if n > 0 {
                flush_sensor(sensor, n, chunk)?;
            }
        }
        self.file.flush().w()
    }

    /// Ends the build: sorts the sensors that need it, writes the layer indexes, and marks the build complete (or not: a build that ended in a loss or a recovery says so).
    /// Returns the path of the working file, which is ready to be sealed into an archive.
    pub fn finish(mut self, complete: bool) -> Result<PathBuf, Error> {
        if let Some(open) = self.open_layer {
            return Err(invalid(format!("layer {open} is still open")));
        }
        self.flush()?;
        let chunk = self.options.sensor_chunk;
        for sensor in self.sensors.values_mut() {
            if sensor.unsorted {
                sort_sensor(sensor, chunk)?;
            }
            write_layer_index(sensor)?;
        }
        let mount = self.mount()?;
        scalar_attr(&mount, layout::LAYER_QUANTITY, self.layers_ended as i32)?;
        mount
            .attr(layout::BUILD_COMPLETE)
            .w()?
            .write_scalar(&u8::from(complete))
            .w()?;
        self.file.flush().w()?;
        Ok(self.path.clone())
    }
}

/// A sensor's name is one name of the group of the sensors: no `/`, and not empty.
fn check_sensor_name(name: &str) -> Result<(), Error> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(invalid(format!(
            "`{name}` is not a sensor name: it needs text with no `/`"
        )));
    }
    Ok(())
}

/// Writes the first `n` buffered samples of a laser to the datasets of the open layer (`n` is a whole number of chunks unless it is the end of the layer).
fn write_laser(state: &mut LaserState, n: usize, chunk: usize, encode: bool) -> Result<(), Error> {
    let at = state.written;
    for (k, ds) in state.open[..6].iter().enumerate() {
        let Some(ds) = ds else {
            continue;
        };
        let samples: Vec<i32> = state.positions[k].drain(..n).collect();
        if encode {
            let mut coded = Vec::with_capacity(n);
            delta::encode(&samples, chunk, &mut coded)?;
            append(ds, at, &coded)?;
        } else {
            append(ds, at, &samples)?;
        }
    }
    let power: Vec<f32> = state.power.drain(..n).collect();
    if let Some(ds) = &state.open[6] {
        append(ds, at, &power)?;
    }
    let flags: Vec<u8> = state.state.drain(..n).collect();
    if let Some(ds) = &state.open[7] {
        append(ds, at, &flags)?;
    }
    state.written += n;
    Ok(())
}

/// Writes the first `n` buffered records of a sensor.
fn flush_sensor(sensor: &mut Sensor, n: usize, chunk: usize) -> Result<(), Error> {
    let at = sensor.rows;
    let c = &sensor.columns;
    let p = &mut sensor.pending;
    append(&c.ts, at, &p.ts[..n])?;
    append(&c.layer, at, &p.layer[..n])?;
    append(&c.value, at, &p.value[..n])?;
    if at % chunk == 0 {
        append(&c.index, at / chunk, &p.ts[..1])?;
    }
    p.ts.drain(..n);
    p.layer.drain(..n);
    p.value.drain(..n);
    sensor.rows += n;
    Ok(())
}

/// Sorts a sensor's records by source time (a stable sort, so records with one time keep their order) and rebuilds its chunk index.
fn sort_sensor(sensor: &mut Sensor, chunk: usize) -> Result<(), Error> {
    let c = &sensor.columns;
    let ts = c.ts.read_raw::<u64>().w()?;
    let mut order: Vec<usize> = (0..ts.len()).collect();
    order.sort_by_key(|&i| (ts[i], i));
    fn reorder<T: Clone + H5Type>(ds: &Dataset, order: &[usize]) -> Result<(), Error> {
        let all = ds.read_raw::<T>().w()?;
        let sorted: Vec<T> = order.iter().map(|&i| all[i].clone()).collect();
        ds.write(&sorted).w()
    }
    reorder::<u64>(&c.ts, &order)?;
    reorder::<u32>(&c.layer, &order)?;
    reorder::<VarLenUnicode>(&c.value, &order)?;
    let sorted = c.ts.read_raw::<u64>().w()?;
    let index: Vec<u64> = sorted.iter().step_by(chunk).copied().collect();
    c.index.resize(index.len()).w()?;
    if !index.is_empty() {
        c.index.write(&index).w()?;
    }
    sensor.unsorted = false;
    Ok(())
}

/// The layer index of a sensor: for each label, its first row, its last row and the number of rows that carry it.
fn write_layer_index(sensor: &Sensor) -> Result<(), Error> {
    let mut seen: BTreeMap<u32, (u64, u64, u64)> = BTreeMap::new();
    let step = 1 << 20;
    let mut at = 0;
    while at < sensor.rows {
        let end = (at + step).min(sensor.rows);
        let labels = sensor.columns.layer.read_slice_1d::<u32, _>(at..end).w()?;
        for (k, label) in labels.iter().enumerate() {
            let row = (at + k) as u64;
            let e = seen.entry(*label).or_insert((row, row, 0));
            e.1 = row;
            e.2 += 1;
        }
        at = end;
    }
    let group = sensor.records.create_group(layout::LAYER_INDEX).w()?;
    column(
        &group,
        layout::LABEL,
        &seen.keys().copied().collect::<Vec<_>>(),
    )?;
    column(
        &group,
        layout::FIRST_ROW,
        &seen.values().map(|v| v.0).collect::<Vec<_>>(),
    )?;
    column(
        &group,
        layout::LAST_ROW,
        &seen.values().map(|v| v.1).collect::<Vec<_>>(),
    )?;
    column(
        &group,
        layout::COUNT,
        &seen.values().map(|v| v.2).collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::RecordValue;

    /// The live feed's digest (`clearbox-feed`, `canonical_text`) covers the text that this writer stores. These are the cases its conformance vectors share, so the two cannot drift apart without a test failing on one side.
    #[test]
    fn the_stored_text_of_a_value_is_what_the_live_feed_digests() {
        let cases: [(RecordValue, &str); 14] = [
            (RecordValue::Null, ""),
            (RecordValue::Bool(true), "True"),
            (RecordValue::Bool(false), "False"),
            (RecordValue::I64(-42), "-42"),
            (RecordValue::I64(i64::MIN), "-9223372036854775808"),
            (RecordValue::F64(0.1), "0.1"),
            (RecordValue::F64(1e21), "1000000000000000000000"),
            (RecordValue::F64(-0.0), "-0"),
            (RecordValue::F64(f64::NAN), "NaN"),
            (RecordValue::F64(f64::INFINITY), "inf"),
            (RecordValue::F64(f64::NEG_INFINITY), "-inf"),
            (RecordValue::Str("abc"), "abc"),
            (RecordValue::Str(""), ""),
            (RecordValue::Bytes(&[0, 255, 16]), "00ff10"),
        ];
        for (value, text) in cases {
            assert_eq!(value.text(), text, "{value:?}");
        }
    }
}
