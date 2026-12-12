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
use build_log_model::{Axis, CapturedEncoding, ChannelKind};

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
pub const ACTUAL_FOCUS: &str = "Actual_Focus";
pub const COMMANDED_X: &str = "Commanded_X";
pub const COMMANDED_Y: &str = "Commanded_Y";
pub const COMMANDED_Z: &str = "Commanded_Z";
pub const COMMANDED_FOCUS: &str = "Commanded_Focus";
/// The laser's power: `float32`, volts.
pub const POWER: &str = "Power";
/// The laser's state: `uint8`.
pub const STATE: &str = "State";

/// The axes a laser's columns can hold, in the order of the columns.
pub const AXES: [Axis; 4] = [Axis::X, Axis::Y, Axis::Z, Axis::Focus];

/// The position channels (`int32`, bits), in the order that they are written: the actual stream of each axis in the order of [`AXES`], then the commanded stream of each. A laser has only
/// those of the axes its machine has. The slot of an actual stream is the axis's place in [`AXES`], and of a commanded one that plus the number of axes.
pub const POSITIONS: [&str; 8] = [
    ACTUAL_X,
    ACTUAL_Y,
    ACTUAL_Z,
    ACTUAL_FOCUS,
    COMMANDED_X,
    COMMANDED_Y,
    COMMANDED_Z,
    COMMANDED_FOCUS,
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
            ACTUAL_FOCUS,
            ChannelKind::ActualPosition { axis: Axis::Focus },
        ),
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
        position(
            COMMANDED_FOCUS,
            ChannelKind::CommandedPosition { axis: Axis::Focus },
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

// ---------------------------------------------------------------- the attributes of a laser (the vocabulary: docs/layouts/v18-members.md, section 3)
//
// A laser's `Attributes` hold these and no others; the writer refuses a name that is not here (decision C12: what V18 stores beyond the fixture is discussed first).
// A number that has a unit has it in the attribute of the same name with this suffix.

/// The suffix of the attribute that holds the unit of a number.
pub const UNITS_SUFFIX: &str = "_units";

pub const SCAN_HEAD_OFFSET_X: &str = "Scan_Head_Offset_X";
pub const SCAN_HEAD_OFFSET_Y: &str = "Scan_Head_Offset_Y";
pub const SCAN_HEAD_ROTATION: &str = "Scan_Head_Rotation";
/// The scan head's distance to the build plane. It is what V17 called `Scanner_Offset_Z`, with the value copied: the name changed, and the number did not.
pub const NOMINAL_WORKING_DISTANCE: &str = "Nominal_Working_Distance";
pub const SCAN_HEAD_FIELD_SIZE_X: &str = "Scan_Head_Field_Size_X";
pub const SCAN_HEAD_FIELD_SIZE_Y: &str = "Scan_Head_Field_Size_Y";
pub const SCAN_HEAD_FIELD_SIZE_Z: &str = "Scan_Head_Field_Size_Z";
pub const WAVELENGTH: &str = "Wavelength";
pub const POWER_MIN_ACTUAL: &str = "Power_Min_Actual";
pub const POWER_MAX_ACTUAL: &str = "Power_Max_Actual";
/// The scanner card's timing offsets: whole numbers of samples, as recorded; their unit is not stated.
pub const ACTUAL_POSITION_TIMING_OFFSET: &str = "Actual_Position_Timing_Offset";
pub const COMMANDED_POSITION_TIMING_OFFSET: &str = "Commanded_Position_Timing_Offset";
/// The protocol of the link to the scanner card (`SL2-100`, `XY2-100E`): one for the laser, which every axis shares.
pub const COMMUNICATION_PROTOCOL: &str = "Communication_Protocol";
/// The two protocols the Model names; any other text is kept as it is written.
pub const PROTOCOL_SL2_100: &str = "SL2-100";
pub const PROTOCOL_XY2_100: &str = "XY2-100";
pub const BEAM_WAIST_MAJOR: &str = "Beam_Waist_Major";
pub const BEAM_WAIST_MINOR: &str = "Beam_Waist_Minor";
pub const BEAM_WAIST_OFFSET_Z: &str = "Beam_Waist_Offset_Z";
pub const M2_MAJOR: &str = "M2_Major";
pub const M2_MINOR: &str = "M2_Minor";
pub const MAJOR_AXIS_ANGLE: &str = "Major_Axis_Angle";
pub const RAYLEIGH_LENGTH_MAJOR: &str = "Rayleigh_Length_Major";
pub const RAYLEIGH_LENGTH_MINOR: &str = "Rayleigh_Length_Minor";
pub const THERMAL_LENSING_FOCAL_PLANE_SHIFT: &str = "Thermal_Lensing_Focal_Plane_Shift";
pub const THERMAL_LENSING_THRESHOLD: &str = "Thermal_Lensing_Threshold";
/// A flag: 1 for a test that passed, 0 for one that did not.
pub const THERMAL_LENSING_TEST_PASSED: &str = "Thermal_Lensing_Test_Passed";

/// Read, never written: the first form of V18 (and ClearBox Capture up to rc.10) had one Rayleigh length for the laser, and one bit resolution for every axis of the laser.
pub const LEGACY_RAYLEIGH_LENGTH: &str = "Rayleigh_Length";
pub const LEGACY_ACTUAL_BIT_RESOLUTION: &str = "Actual_Bit_Resolution";
pub const LEGACY_COMMANDED_BIT_RESOLUTION: &str = "Commanded_Bit_Resolution";

/// The attributes a writer may be handed for a laser.
pub const LASER_ATTRIBUTES: &[&str] = &[
    SCAN_HEAD_OFFSET_X,
    SCAN_HEAD_OFFSET_Y,
    SCAN_HEAD_ROTATION,
    NOMINAL_WORKING_DISTANCE,
    SCAN_HEAD_FIELD_SIZE_X,
    SCAN_HEAD_FIELD_SIZE_Y,
    SCAN_HEAD_FIELD_SIZE_Z,
    WAVELENGTH,
    POWER_MIN_ACTUAL,
    POWER_MAX_ACTUAL,
    ACTUAL_POSITION_TIMING_OFFSET,
    COMMANDED_POSITION_TIMING_OFFSET,
    COMMUNICATION_PROTOCOL,
    BEAM_WAIST_MAJOR,
    BEAM_WAIST_MINOR,
    BEAM_WAIST_OFFSET_Z,
    M2_MAJOR,
    M2_MINOR,
    MAJOR_AXIS_ANGLE,
    RAYLEIGH_LENGTH_MAJOR,
    RAYLEIGH_LENGTH_MINOR,
    THERMAL_LENSING_FOCAL_PLANE_SHIFT,
    THERMAL_LENSING_THRESHOLD,
    THERMAL_LENSING_TEST_PASSED,
];

/// Whether a laser attribute is in the vocabulary: a name of it, or the unit of one.
pub fn is_laser_attribute(name: &str) -> bool {
    LASER_ATTRIBUTES.contains(&name)
        || name
            .strip_suffix(UNITS_SUFFIX)
            .is_some_and(|base| LASER_ATTRIBUTES.contains(&base))
}

/// How an axis is named in an axis entry of [`LaserJson`]: the letter or the word, and no other spelling.
pub fn axis_name(axis: Axis) -> Option<&'static str> {
    match axis {
        Axis::X => Some("X"),
        Axis::Y => Some("Y"),
        Axis::Z => Some("Z"),
        Axis::Focus => Some("Focus"),
        _ => None,
    }
}

/// The axis an entry names, or `None` for a name this version of the layout does not define.
pub fn axis_from_name(name: &str) -> Option<Axis> {
    match name {
        "X" => Some(Axis::X),
        "Y" => Some(Axis::Y),
        "Z" => Some(Axis::Z),
        "Focus" => Some(Axis::Focus),
        _ => None,
    }
}

/// How the bits of a stream's values are read, as an axis entry names it.
pub fn encoding_name(encoding: CapturedEncoding) -> Option<&'static str> {
    match encoding {
        CapturedEncoding::Unsigned => Some("Unsigned"),
        CapturedEncoding::TwosComplement => Some("TwosComplement"),
        CapturedEncoding::OffsetBinary => Some("OffsetBinary"),
        _ => None,
    }
}

/// The encoding an entry names; any other text is not an encoding the reader knows, and is `Unknown`.
pub fn encoding_from_name(name: &str) -> CapturedEncoding {
    match name {
        "Unsigned" => CapturedEncoding::Unsigned,
        "TwosComplement" => CapturedEncoding::TwosComplement,
        "OffsetBinary" => CapturedEncoding::OffsetBinary,
        _ => CapturedEncoding::Unknown,
    }
}

// ---------------------------------------------------------------- the camera frames, the grid and the power equation

/// The folder of the camera frames: `images/<camera>/layer_<NNNNN>/<phase>.png`, appended as they arrive (8-bit or 16-bit grayscale PNG).
pub const IMAGES_FOLDER: &str = "images/";
const IMAGE_LAYER_FOLDER: &str = "layer_";
const IMAGE_EXTENSION: &str = ".png";
/// The two phases of a layer's frames, as the member names spell them.
const IMAGE_PRE: &str = "pre";
const IMAGE_POST: &str = "post";
/// The same two phases as the Model's image channels name them (V17's names, so a consumer finds the phase the same way in either version).
pub const PHASE_PRE_EXPOSURE: &str = "Pre_Exposure";
pub const PHASE_POST_EXPOSURE: &str = "Post_Exposure";

/// A camera frame's place in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMember {
    pub camera: String,
    pub layer: u32,
    /// The phase as a channel names it: [`PHASE_PRE_EXPOSURE`] or [`PHASE_POST_EXPOSURE`].
    pub phase: &'static str,
}

/// The place a member name says it is, or `None` for any other name.
pub fn parse_image_member(name: &str) -> Option<ImageMember> {
    let rest = name.strip_prefix(IMAGES_FOLDER)?;
    let mut parts = rest.split('/');
    let camera = parts.next().filter(|c| !c.is_empty())?;
    let layer = parts
        .next()?
        .strip_prefix(IMAGE_LAYER_FOLDER)?
        .parse::<u32>()
        .ok()?;
    let file = parts.next()?.strip_suffix(IMAGE_EXTENSION)?;
    if parts.next().is_some() {
        return None;
    }
    let phase = match file {
        IMAGE_PRE => PHASE_PRE_EXPOSURE,
        IMAGE_POST => PHASE_POST_EXPOSURE,
        _ => return None,
    };
    Some(ImageMember {
        camera: camera.to_string(),
        layer,
        phase,
    })
}

/// The name of the member that holds a frame.
pub fn image_member(camera: &str, layer: u32, phase: &str) -> Option<String> {
    let file = match phase {
        PHASE_PRE_EXPOSURE => IMAGE_PRE,
        PHASE_POST_EXPOSURE => IMAGE_POST,
        _ => return None,
    };
    Some(format!(
        "{IMAGES_FOLDER}{camera}/{IMAGE_LAYER_FOLDER}{layer:05}/{file}{IMAGE_EXTENSION}"
    ))
}

/// The name a laser's inverse correction grid goes by (the key of its entry in [`CorrectionsJson`]).
pub const GRID_INVERSE: &str = "Inverse_Correction_Data";
/// The attribute of a laser's power calibration that names its algorithm, and the two algorithms the Model knows.
pub const ALGORITHM_TYPE: &str = "Algorithm_Type";
pub const ALGORITHM_LINEAR: &str = "LINEAR";
pub const ALGORITHM_POLYNOMIAL: &str = "POLYNOMIAL";
/// The text of the equation, and the units of what goes in and what comes out.
pub const ALGORITHM_EQUATION: &str = "Algorithm_Equation";
pub const INPUT_UNITS: &str = "Input_units";
pub const OUTPUT_UNITS: &str = "Output_units";
pub const VOLTS: &str = "Volts";
pub const WATTS: &str = "Watts";
/// How the Model's two named equations read.
pub const EQUATION_LINEAR_TEXT: &str = "W = a*V + b";
pub const EQUATION_POLYNOMIAL_FIRST: &str = "W = c0";
/// Where a laser's correction file is kept in the parameters' remainder: the member that holds it, and the attributes of its document.
pub const CORRECTION_FILE_MEMBER_KEY: &str = "Correction_File/Member";

/// The key of one attribute of the correction file's document in the parameters' remainder.
pub fn correction_file_attribute(name: &str) -> String {
    format!("Correction_File/{name}")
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
    /// The machine's serial number, copied from the machine configuration so that the build log has it on its own. Absent in files made before it was stored.
    #[serde(
        rename = "Machine_Serial",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub machine_serial: String,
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
    /// The axes the laser's scanner has, each with what decodes its streams: the columns of its members are `Actual_<Axis>` and `Commanded_<Axis>`. **This is the laser's
    /// list of position channels.**
    #[serde(rename = "Axes", default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<AxisJson>,
    /// The position channels it has, by their names (`Actual_X`, ...). Read only when there are no `Axes`: the first form of this list, which files made up to ClearBox Capture
    /// rc.10 have. It is not written.
    #[serde(rename = "Channels", default, skip_serializing_if = "Vec::is_empty")]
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

impl LaserJson {
    /// The names of the position columns the laser's members have: those of its `Axes`, or, in a file that has none, its `Channels`.
    pub fn position_columns(&self) -> Vec<String> {
        if self.axes.is_empty() {
            return self.channels.clone();
        }
        let mut names = Vec::new();
        for (actual, pick) in [(true, 0), (false, 1)] {
            for entry in &self.axes {
                let stream = if pick == 0 {
                    &entry.actual
                } else {
                    &entry.commanded
                };
                if let (Some(_), Some(axis)) = (stream, axis_from_name(&entry.axis)) {
                    if let Some(name) = position_column(actual, axis) {
                        names.push(name.to_string());
                    }
                }
            }
        }
        names
    }
}

/// The column of a position channel: actual or commanded, of an axis this layout has columns for.
pub fn position_column(actual: bool, axis: Axis) -> Option<&'static str> {
    match (actual, axis) {
        (true, Axis::X) => Some(ACTUAL_X),
        (true, Axis::Y) => Some(ACTUAL_Y),
        (true, Axis::Z) => Some(ACTUAL_Z),
        (true, Axis::Focus) => Some(ACTUAL_FOCUS),
        (false, Axis::X) => Some(COMMANDED_X),
        (false, Axis::Y) => Some(COMMANDED_Y),
        (false, Axis::Z) => Some(COMMANDED_Z),
        (false, Axis::Focus) => Some(COMMANDED_FOCUS),
        _ => None,
    }
}

/// One axis of a laser's scanner: its actual and its commanded stream, each with its own bit resolution, and the axis's smoothing.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AxisJson {
    #[serde(rename = "Axis")]
    pub axis: String,
    #[serde(rename = "Actual", default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<StreamJson>,
    #[serde(rename = "Commanded", default, skip_serializing_if = "Option::is_none")]
    pub commanded: Option<StreamJson>,
    #[serde(rename = "Smoothing", default, skip_serializing_if = "Option::is_none")]
    pub smoothing: Option<SmoothingJson>,
}

/// What decodes one stream: the bits the hardware delivered, and how they are read. Either may be unknown.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct StreamJson {
    #[serde(
        rename = "Bit_Resolution",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub bit_resolution: Option<u8>,
    #[serde(rename = "Encoding", default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
}

/// How an axis's actual position is smoothed. The kernel is text (`GAUSSIAN` is the only one so far) and its parameter is in microseconds.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct SmoothingJson {
    #[serde(rename = "Kernel", default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
    #[serde(
        rename = "Parameters",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub parameters: Option<f64>,
}

/// What a laser was calibrated with.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CorrectionsJson {
    #[serde(
        rename = "Correction_File",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub correction_file: Option<CorrectionFileJson>,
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
    /// What the grid's nodes and values are, as the writer decided it (decision Q9). Absent in a file written before it.
    #[serde(rename = "Meaning", default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<GridMeaningJson>,
}

/// A grid's meaning as `build.json` spells it. Every value is a word, so a later meaning is read as unrecorded by this version rather than refused.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GridMeaningJson {
    /// `galvo_codes` or `field_mm`.
    #[serde(rename = "Nodes")]
    pub nodes: String,
    /// The bits of the codes, when the nodes are codes.
    #[serde(rename = "Bits", default, skip_serializing_if = "Option::is_none")]
    pub bits: Option<u32>,
    /// `absolute_mm` or `displacement_mm`.
    #[serde(rename = "Values")]
    pub values: String,
    /// `file_axis_0_is_x`.
    #[serde(rename = "Axes")]
    pub axes: String,
    /// `vision_guess` or `supplied`.
    #[serde(rename = "Decided_By")]
    pub decided_by: String,
    /// With `vision_guess`: the forward grid's largest finite absolute value, and the threshold it was compared with.
    #[serde(
        rename = "Forward_Max_Abs",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub forward_max_abs: Option<f64>,
    #[serde(rename = "Threshold", default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
}

const NODES_GALVO_CODES: &str = "galvo_codes";
const NODES_FIELD_MM: &str = "field_mm";
const VALUES_ABSOLUTE_MM: &str = "absolute_mm";
const VALUES_DISPLACEMENT_MM: &str = "displacement_mm";
const AXES_FILE_AXIS_0_IS_X: &str = "file_axis_0_is_x";
const DECIDED_VISION_GUESS: &str = "vision_guess";
const DECIDED_SUPPLIED: &str = "supplied";

impl GridMeaningJson {
    /// The meaning as `build.json` spells it.
    pub fn of(meaning: &build_log_model::GridMeaning) -> Self {
        use build_log_model::{GridDecision, GridNodes, GridValues};
        let (nodes, bits) = match meaning.nodes {
            GridNodes::GalvoCodes { bits } => (NODES_GALVO_CODES, Some(bits)),
            GridNodes::FieldMm => (NODES_FIELD_MM, None),
            _ => ("", None),
        };
        let values = match meaning.values {
            GridValues::AbsoluteMm => VALUES_ABSOLUTE_MM,
            GridValues::DisplacementMm => VALUES_DISPLACEMENT_MM,
            _ => "",
        };
        let (decided_by, forward_max_abs, threshold) = match meaning.decided_by {
            GridDecision::VisionGuess {
                forward_max_abs,
                threshold,
            } => (DECIDED_VISION_GUESS, Some(forward_max_abs), Some(threshold)),
            _ => (DECIDED_SUPPLIED, None, None),
        };
        GridMeaningJson {
            nodes: nodes.to_string(),
            bits,
            values: values.to_string(),
            axes: AXES_FILE_AXIS_0_IS_X.to_string(),
            decided_by: decided_by.to_string(),
            forward_max_abs,
            threshold,
        }
    }

    /// The meaning it spells, or `None` for words this version does not know (a later writer's), which a reader then takes as unrecorded.
    pub fn meaning(&self) -> Option<build_log_model::GridMeaning> {
        use build_log_model::{GridDecision, GridMeaning, GridNodes, GridValues};
        let nodes = match (self.nodes.as_str(), self.bits) {
            (NODES_GALVO_CODES, Some(bits)) => GridNodes::GalvoCodes { bits },
            (NODES_FIELD_MM, _) => GridNodes::FieldMm,
            _ => return None,
        };
        let values = match self.values.as_str() {
            VALUES_ABSOLUTE_MM => GridValues::AbsoluteMm,
            VALUES_DISPLACEMENT_MM => GridValues::DisplacementMm,
            _ => return None,
        };
        if self.axes != AXES_FILE_AXIS_0_IS_X {
            return None;
        }
        let mut meaning = GridMeaning::new(nodes, values);
        meaning.decided_by = match (
            self.decided_by.as_str(),
            self.forward_max_abs,
            self.threshold,
        ) {
            (DECIDED_VISION_GUESS, Some(forward_max_abs), Some(threshold)) => {
                GridDecision::VisionGuess {
                    forward_max_abs,
                    threshold,
                }
            }
            (DECIDED_SUPPLIED, _, _) => GridDecision::Given,
            _ => return None,
        };
        Some(meaning)
    }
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
