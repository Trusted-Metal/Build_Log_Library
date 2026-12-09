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

//! The layout of V18 (requirement BL-ST-13): **every name of the version, and nowhere else**: the members of its `.lbl` archive, the columns of its Parquet members, the keys of its
//! JSON members and the columns of its index (`docs/layouts/v18-members.md`, normative).
//!
//! V18 is a **work in progress** (decision F15). Its first form, an archive whose build log was one HDF5 member (`docs/layouts/v18.md`, superseded), is no longer read; of its names
//! only the marker remains, because every version declares one.

use crate::toolkit::lasers::ChannelSpec;
use build_log_model::{Axis, ChannelKind};

/// The mount and the marker of V18's first form, an HDF5 file: an HDF5 file that carries them is refused as unsupported.
pub const MOUNT: &str = "Build";
pub const MARKER: &str = "File_Version";

/// The software that made the capture: its name, its version, and a display string. The Model has no place for them, so a reader keeps them in the build's `extra`.
pub const CAPTURE_SOFTWARE_NAME: &str = "Capture_Software_Name";
pub const CAPTURE_SOFTWARE_VERSION: &str = "Capture_Software_Version";
pub const CAPTURE_SOFTWARE: &str = "Capture_Software";

/// What a laser's key in the Model starts with; the laser's number, in digits, follows it (`Laser_1`), as V18's first form named a laser's group.
pub const LASER_PREFIX: &str = "Laser_";

// ---------------------------------------------------------------- the channels of a laser (the columns of a laser member)

pub const ACTUAL_X: &str = "Actual_X";
pub const ACTUAL_Y: &str = "Actual_Y";
pub const ACTUAL_Z: &str = "Actual_Z";
pub const COMMANDED_X: &str = "Commanded_X";
pub const COMMANDED_Y: &str = "Commanded_Y";
pub const COMMANDED_Z: &str = "Commanded_Z";
/// The laser's power: `float32`, volts.
pub const POWER: &str = "Power";
/// The laser's state: `uint8`.
pub const STATE: &str = "State";

/// The six position channels (`int32`, bits), in the order that they are written; a laser has only those of the axes its machine has.
pub const POSITIONS: [&str; 6] = [
    ACTUAL_X,
    ACTUAL_Y,
    ACTUAL_Z,
    COMMANDED_X,
    COMMANDED_Y,
    COMMANDED_Z,
];

/// The channels of a laser, in the order that they are listed.
pub fn channel_specs() -> Vec<ChannelSpec> {
    let position = |dataset, kind| ChannelSpec {
        group: "",
        dataset,
        kind,
        unit: Some("bits"),
    };
    vec![
        ChannelSpec {
            group: "",
            dataset: POWER,
            kind: ChannelKind::LaserPower,
            unit: Some("V"),
        },
        ChannelSpec {
            group: "",
            dataset: STATE,
            kind: ChannelKind::LaserState,
            unit: None,
        },
        position(ACTUAL_X, ChannelKind::ActualPosition { axis: Axis::X }),
        position(ACTUAL_Y, ChannelKind::ActualPosition { axis: Axis::Y }),
        position(ACTUAL_Z, ChannelKind::ActualPosition { axis: Axis::Z }),
        position(
            COMMANDED_X,
            ChannelKind::CommandedPosition { axis: Axis::X },
        ),
        position(
            COMMANDED_Y,
            ChannelKind::CommandedPosition { axis: Axis::Y },
        ),
        position(
            COMMANDED_Z,
            ChannelKind::CommandedPosition { axis: Axis::Z },
        ),
    ]
}

// ---------------------------------------------------------------- the sensors (OPC UA): the columns of a sensor chunk and of the consolidated member

/// The time the source (the PLC) stamped each record with: `uint64` nanoseconds since the epoch.
pub const SOURCE_TS: &str = "Source_Ts";
/// The value of each record, as text (`918`, `18.405`, `True`): UTF-8. A record with no value is the empty text.
pub const VALUE: &str = "Value";
/// The layer that each record was assigned to (0 for before the build): a label, stored as written. It is the writer's to assign; the reader does not derive it from the time.
pub const LAYER: &str = "Layer_Id";
/// The layer label of the records that belong to no layer: those of before the build.
pub const NO_LAYER: u32 = 0;
// ---------------------------------------------------------------- the members of the archive (container version 2, docs/layouts/v18-members.md)
//
// ```text
// mimetype, lbl-header.json                                   the container's (build-log-archive)
// <machine configuration and other members of the start>      as the writer is given them
// build/build.json                                            BuildJson: the build level, the lasers, the sensors' calibration
// build/lasers/laser_N/corrections/...                        the correction file and the inverse grid, as bytes
// build/lasers/laser_N/layer_LLLLL.parquet                    one laser's samples in one layer: the channels above, as columns
// build/sensors/chunk_CCCCCC.parquet                          sensor records: Sensor_Name, Source_Ts, Value, Layer_Id
// build/layers/layer_LLLLL.json                               LayerRecord, written last: the layer is complete
// build/sensors/by_sensor.parquet                             every sensor record, by sensor and time, at the end
// build/end.json                                              EndJson, at a clean end only
// build/index.parquet                                         one row per data member
// ```

/// The version of the build log in the header (`file_version`).
pub const FILE_VERSION_NUMBER: u64 = 18;
/// The member that holds the build level, and the header's key that names it.
pub const BUILD_MEMBER: &str = "build/build.json";
pub const HEADER_BUILD_MEMBER: &str = "Build_Member";
/// The header's key that names the machine configuration's member.
pub const HEADER_MACHINE_CONFIG_MEMBER: &str = "Machine_Config_Member";
/// The member written at a clean end.
pub const END_MEMBER: &str = "build/end.json";
/// The index of the data members, written at the end and at a recovery.
pub const INDEX_MEMBER: &str = "build/index.parquet";
/// Every sensor record again, sorted by sensor and time, written at the end and at a recovery.
pub const BY_SENSOR_MEMBER: &str = "build/sensors/by_sensor.parquet";
/// Where a layer record's name starts: every member under it is one.
pub const LAYER_RECORD_FOLDER: &str = "build/layers/";
/// The column of a sensor chunk that names the sensor of a record.
pub const SENSOR_NAME: &str = "Sensor_Name";

/// The keys of a laser member's footer that say what it is, so that a member taken out of the archive still does.
pub const FOOTER_FILE_VERSION: &str = "lbl.file_version";
pub const FOOTER_BUILD_ID: &str = "lbl.build_id";
pub const FOOTER_LAYER: &str = "lbl.layer";
pub const FOOTER_LASER: &str = "lbl.laser";
pub const FOOTER_CHUNK: &str = "lbl.chunk";

/// The columns of the index, one row per data member.
pub const INDEX_KIND: &str = "Member_Kind";
pub const INDEX_LAYER: &str = "Layer_Number";
pub const INDEX_LASER: &str = "Laser_Number";
pub const INDEX_CHUNK: &str = "Chunk_Number";
pub const INDEX_NAME: &str = "Member_Name";
pub const INDEX_OFFSET: &str = "Data_Offset";
pub const INDEX_SIZE: &str = "Data_Size";
pub const INDEX_ROWS: &str = "Row_Count";
pub const INDEX_SHA256: &str = "SHA256";
pub const INDEX_CRCS: &str = "Column_CRC32";
pub const INDEX_START: &str = "Start_Laser_Time_Us";
pub const INDEX_END: &str = "End_Laser_Time_Us";
pub const INDEX_TS_MIN: &str = "Source_Ts_Min";
pub const INDEX_TS_MAX: &str = "Source_Ts_Max";
pub const INDEX_LAYER_ID_MIN: &str = "Layer_Id_Min";
pub const INDEX_LAYER_ID_MAX: &str = "Layer_Id_Max";
pub const INDEX_FOOTER: &str = "Parquet_Footer";
/// A sensor chunk's places (its entry's `places`), as JSON.
pub const INDEX_PLACES: &str = "Sensor_Places";
/// The content digest's leaves of the member, as JSON: a laser member's by channel, a sensor chunk's one leaf as a JSON text; empty for the consolidated member.
pub const INDEX_LEAVES: &str = "Content_Leaves";

/// What a row of the index is about.
pub const KIND_LASER: u8 = 0;
pub const KIND_CHUNK: u8 = 1;
pub const KIND_BY_SENSOR: u8 = 2;
/// An attachment (an image, a log, the machine configuration): a row of the index with its place and its SHA-256.
pub const KIND_ATTACHMENT: u8 = 3;
/// The folder of the attachment records: `build/attachments/batch_NNNNNN.json`.
pub const ATTACHMENT_RECORD_FOLDER: &str = "build/attachments/";

/// `build/lasers/laser_N/layer_LLLLL.parquet`.
pub fn laser_member(laser: u32, layer: u32) -> String {
    format!("build/lasers/laser_{laser}/layer_{layer:05}.parquet")
}

/// `build/sensors/chunk_CCCCCC.parquet`.
pub fn sensor_chunk_member(chunk: u32) -> String {
    format!("build/sensors/chunk_{chunk:06}.parquet")
}

/// `build/layers/layer_LLLLL.json`.
pub fn layer_record_member(layer: u32) -> String {
    format!("{LAYER_RECORD_FOLDER}layer_{layer:05}.json")
}

/// The correction file of a laser, byte for byte.
pub fn correction_file_member(laser: u32) -> String {
    format!("build/lasers/laser_{laser}/corrections/correction_file")
}

/// The inverse correction grid of a laser: little-endian `float64`, its shape in [`BuildJson`].
pub fn inverse_correction_member(laser: u32) -> String {
    format!("build/lasers/laser_{laser}/corrections/inverse_correction_data.f64le")
}

/// A value of an attribute that a writer is handed and stores as it is: a whole number, a number or text.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum JsonAttr {
    Int(i64),
    Float(f64),
    Text(String),
}

/// `build/build.json`: what was a `/Build` attribute of V18 as HDF5, under the same names, but `Layer_Quantity` and `Build_Complete` (they are known at the end, in [`EndJson`]).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BuildJson {
    #[serde(rename = "Build_ID")]
    pub build_id: String,
    #[serde(rename = "Date")]
    pub date: String,
    #[serde(rename = "Username")]
    pub username: String,
    #[serde(rename = "Alloy")]
    pub alloy: String,
    #[serde(rename = "Project_ID")]
    pub project_id: String,
    #[serde(rename = "Number_of_Parts")]
    pub number_of_parts: i32,
    #[serde(rename = "Layer_Thickness")]
    pub layer_thickness: f32,
    #[serde(rename = "Layer_Thickness_units")]
    pub layer_thickness_units: String,
    #[serde(rename = "Source_MCF_Name")]
    pub source_mcf_name: String,
    #[serde(rename = "Source_MCF_Configuration_Hash")]
    pub source_mcf_hash: String,
    #[serde(rename = "Capture_Software_Name")]
    pub software_name: String,
    #[serde(rename = "Capture_Software_Version")]
    pub software_version: String,
    #[serde(rename = "Capture_Software")]
    pub software: String,
    #[serde(rename = "Sample_Period")]
    pub sample_period_s: f64,
    #[serde(rename = "Lasers")]
    pub lasers: Vec<LaserJson>,
    /// The sensors whose calibration was known at the start, by name.
    #[serde(rename = "Sensors", default)]
    pub sensors: std::collections::BTreeMap<String, SensorJson>,
}

/// A laser in [`BuildJson`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LaserJson {
    #[serde(rename = "Number")]
    pub number: u32,
    /// The position channels it has, by their names (`Actual_X`, ...): the columns of its members.
    #[serde(rename = "Channels")]
    pub channels: Vec<String>,
    /// Its own attributes, as they were given.
    #[serde(rename = "Attributes", default)]
    pub attributes: std::collections::BTreeMap<String, JsonAttr>,
    #[serde(
        rename = "Corrections",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub corrections: Option<CorrectionsJson>,
}

/// What a laser was calibrated with.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CorrectionsJson {
    #[serde(rename = "Correction_File")]
    pub correction_file: CorrectionFileJson,
    #[serde(
        rename = "Inverse_Correction_Data",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub inverse: Option<InverseJson>,
    #[serde(
        rename = "Power_Calibration",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub power: Option<PowerCalibrationJson>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CorrectionFileJson {
    /// The member that holds the file, byte for byte.
    #[serde(rename = "Member")]
    pub member: String,
    #[serde(rename = "Attributes", default)]
    pub attributes: std::collections::BTreeMap<String, JsonAttr>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct InverseJson {
    /// The member that holds the grid: little-endian `float64`, row-major.
    #[serde(rename = "Member")]
    pub member: String,
    #[serde(rename = "Shape")]
    pub shape: [usize; 3],
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PowerCalibrationJson {
    #[serde(rename = "Attributes", default)]
    pub attributes: std::collections::BTreeMap<String, JsonAttr>,
    /// The constants of the equation, by name, in order.
    #[serde(rename = "Derivation_Equation_Constants", default)]
    pub constants: Vec<(String, f64)>,
}

/// A sensor's calibration in [`BuildJson`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SensorJson {
    #[serde(rename = "Output_units")]
    pub output_units: String,
}

/// The CRC-32 of one column chunk of a Parquet member: the column, where its bytes start in the member, how many there are.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColumnCrc {
    pub column: String,
    pub start: u64,
    pub len: u64,
    pub crc: u32,
}

/// `build/layers/layer_LLLLL.json`: written after every member of its layer, it makes the layer complete.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LayerRecord {
    pub layer: u32,
    /// When the layer ended, in microseconds since the epoch (UTC), on the writer's clock.
    pub ended_utc: i64,
    /// The lasers that stored samples in the layer: the others have no member.
    pub lasers: Vec<LaserEntry>,
    /// The sensor chunks closed since the last layer record.
    pub sensor_chunks: Vec<ChunkEntry>,
}

/// One laser's member in a [`LayerRecord`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LaserEntry {
    pub laser: u32,
    pub member: String,
    /// Where the member's data starts in the file that wrote it (a hint: see `member_at`).
    pub offset: u64,
    pub size: u64,
    pub sha256: String,
    pub crcs: Vec<ColumnCrc>,
    pub rows: u64,
    /// The laser's window: its first and last stored sample, microseconds, UTC, on ClearBox's computer clock.
    pub start_laser_time: i64,
    pub end_laser_time: i64,
    /// How many samples had the laser on.
    pub on_rows: u64,
    /// The smallest and largest value of each position channel, by name.
    pub bbox: std::collections::BTreeMap<String, [i32; 2]>,
    /// The content digest's leaf of each channel (`crate::digest::sample_key`), by the channel's name, in hex.
    #[serde(default)]
    pub leaves: std::collections::BTreeMap<String, String>,
}

/// A sensor chunk in a [`LayerRecord`] or in [`EndJson`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChunkEntry {
    pub chunk: u32,
    pub member: String,
    pub offset: u64,
    pub size: u64,
    pub sha256: String,
    pub crcs: Vec<ColumnCrc>,
    pub rows: u64,
    /// The smallest and largest source time of its records.
    pub source_ts: [u64; 2],
    /// The smallest and largest layer label of its records.
    pub layer_id: [u32; 2],
    /// How many records of each sensor carry each layer label, so that a reader knows the places of every sensor without reading a record.
    #[serde(default)]
    pub places: std::collections::BTreeMap<String, std::collections::BTreeMap<u32, u64>>,
    /// The content digest's leaf of its records (`crate::digest::chunk_key`: the set of them, which has no order), in hex.
    #[serde(default)]
    pub leaf: String,
}

/// `build/end.json`: how the build ended. **Absent** after a crash.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EndJson {
    #[serde(rename = "Layer_Quantity")]
    pub layer_quantity: u32,
    #[serde(rename = "Build_Complete")]
    pub build_complete: u8,
    pub ended_utc: i64,
    /// The sensor chunks closed after the last layer record.
    pub sensor_chunks: Vec<ChunkEntry>,
    /// The content digest of the build as it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<DigestJson>,
}

/// The content digest in [`EndJson`]: the build-level leaves and the root over every leaf of the build (`crate::digest`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DigestJson {
    pub version: u32,
    /// The leaf of the build's description.
    pub meta: String,
    /// The leaf of each attachment (the machine configuration, other members of the start, the lasers' correction files), by its member's name.
    pub attachments: std::collections::BTreeMap<String, String>,
    pub root: String,
}

/// Whether a member holds the build's data (a laser member or a sensor chunk): it belongs to the build only once a layer record (or `build/end.json`) lists it.
pub fn is_data_member(name: &str) -> bool {
    (name.starts_with("build/lasers/laser_") && name.ends_with(".parquet"))
        || name.starts_with("build/sensors/chunk_")
}

/// The name of the attachment record of batch `seq`.
pub fn attachment_record_member(seq: u32) -> String {
    format!("{ATTACHMENT_RECORD_FOLDER}batch_{seq:06}.json")
}

/// The batch that an attachment record's name is for: `build/attachments/batch_NNNNNN.json` and nothing else.
pub fn batch_of_attachment_record(name: &str) -> Option<u32> {
    let digits = name
        .strip_prefix(ATTACHMENT_RECORD_FOLDER)?
        .strip_prefix("batch_")?
        .strip_suffix(".json")?;
    if digits.len() < 6 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Whether a name is the build's own (under `build/`): an attachment may not take one.
pub fn is_build_member(name: &str) -> bool {
    name.starts_with("build/")
}

/// `build/attachments/batch_NNNNNN.json`: written after the members of a batch of attachments, it makes them complete, as a layer record makes a layer complete.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttachmentRecord {
    pub batch: u32,
    /// When it was written, in microseconds since the epoch (UTC), on the writer's clock.
    pub attached_utc: i64,
    pub members: Vec<AttachmentEntry>,
}

/// One member of an [`AttachmentRecord`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AttachmentEntry {
    pub member: String,
    /// Where its data starts in the file that wrote it (a hint, not used by the library).
    pub offset: u64,
    pub size: u64,
    pub sha256: String,
}

/// The layer that a layer record's name is for: `build/layers/layer_LLLLL.json` and nothing else.
pub fn layer_of_record(name: &str) -> Option<u32> {
    let digits = name
        .strip_prefix(LAYER_RECORD_FOLDER)?
        .strip_prefix("layer_")?
        .strip_suffix(".json")?;
    if digits.len() < 5 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
