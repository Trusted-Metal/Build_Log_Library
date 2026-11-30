//! The layout of V18 (IP-05; requirement BL-ST-13): **every group, dataset and attribute name of the version, and nowhere else.**
//!
//! V18 is a **work in progress** (decision F15): it is established with the capture software and this file is its normative description until `docs/layouts/v18.md` replaces
//! it. It is an `.lbl` archive whose HDF5 member holds the build log; the images, the logs and the machine configuration are archive members and are not named here.
//!
//! ```text
//! /Build                                        the mount: attrs File_Version = 18, Build_ID, ... , Build_Complete
//!   /Lasers/Laser_N                             attrs Sample_Period (seconds)
//!     /Monitoring_Data/Layer_M                  attrs Start_Laser_Time, End_Laser_Time (microseconds)
//!         Actual_X Actual_Y Actual_Z Commanded_X Commanded_Y Commanded_Z   int32, or uint32 in the delta coding (hdf5::delta)
//!         Power (float32, volts)  State (uint8)
//!   /Sensors/<path>                             a sensor is the group that holds Monitoring_Data; the groups above it are folders of its path (`Chamber/Temp_C`)
//!                                               attrs Value_Type (float64, int64, boolean or utf8)
//!     /Monitoring_Data                          ONE set of columns for the whole build, sorted by Source_Ts (decision F29)
//!         Source_Ts Server_Ts (uint64 ns)  Sensor_Value (typed)  Quality (uint32)  Layer_Id (uint32 label)  Flags (uint8)  Ts_Index (uint64, first Source_Ts of each chunk)
//!     /Layer_Index                              Layer_Id First_Row Last_Row Count: where the rows that carry each layer's label are
//!   /Clock_Offsets                              Layer_Id Fpga_Ns Plc_Ns: both clocks at the start of each layer (they share no hardware clock)
//!   /Images/Index  /Loss                        the index of the image members, and the acquisition loss events
//! ```
//!
//! Every path is **relative to the mount** (decision D04-9).

use crate::toolkit::lasers::ChannelSpec;
use build_log_model::{Axis, ChannelKind};

/// The mount: the group that holds the build, and carries the marker.
pub const MOUNT: &str = "Build";
/// The marker, an attribute of the mount: the version of the file. It is the version itself, so it is read by the dispatcher and is not kept.
pub const MARKER: &str = "File_Version";

// ---------------------------------------------------------------- the attributes of the mount that the build level types

pub const BUILD_ID: &str = "Build_ID";
pub const DATE: &str = "Date";
pub const USERNAME: &str = "Username";
pub const ALLOY: &str = "Alloy";
pub const PROJECT_ID: &str = "Project_ID";
pub const NUMBER_OF_PARTS: &str = "Number_of_Parts";
pub const LAYER_QUANTITY: &str = "Layer_Quantity";
/// The layer thickness of the build; its unit is in [`LAYER_THICKNESS_UNITS`].
pub const LAYER_THICKNESS: &str = "Layer_Thickness";
pub const LAYER_THICKNESS_UNITS: &str = "Layer_Thickness_units";
/// The name of the machine configuration this build was captured with, and its hash.
pub const SOURCE_MCF_NAME: &str = "Source_MCF_Name";
pub const SOURCE_MCF_HASH: &str = "Source_MCF_Configuration_Hash";
/// Whether the build was marked finished: a flag, 0 or 1. A build that was never finished (a crash, a recovery) says 0 and must never read as complete.
pub const BUILD_COMPLETE: &str = "Build_Complete";
/// The software that made the capture: its name, its version, and a display string.
pub const CAPTURE_SOFTWARE_NAME: &str = "Capture_Software_Name";
pub const CAPTURE_SOFTWARE_VERSION: &str = "Capture_Software_Version";
pub const CAPTURE_SOFTWARE: &str = "Capture_Software";

/// The attributes of the mount that the build level reads. Every other attribute of the mount is kept in the build's `extra`.
pub const TYPED_ON_THE_MOUNT: [&str; 16] = [
    MARKER,
    BUILD_ID,
    DATE,
    USERNAME,
    ALLOY,
    PROJECT_ID,
    NUMBER_OF_PARTS,
    LAYER_QUANTITY,
    LAYER_THICKNESS,
    LAYER_THICKNESS_UNITS,
    SOURCE_MCF_NAME,
    SOURCE_MCF_HASH,
    BUILD_COMPLETE,
    CAPTURE_SOFTWARE_NAME,
    CAPTURE_SOFTWARE_VERSION,
    CAPTURE_SOFTWARE,
];

/// The groups of the mount that are read by what is typed, and so are not kept as they are. The clock readings and the image index are not typed (the Model has no place for
/// them yet), so they are kept in the build's `extra` as they are.
pub const READ_ON_THE_MOUNT: [&str; 2] = [LASERS, SENSORS];

// ---------------------------------------------------------------- the lasers

/// The group of the mount that holds the lasers, one group for each.
pub const LASERS: &str = "Lasers";
/// What the name of a laser's group starts with; the laser's number, in digits, follows it.
pub const LASER_PREFIX: &str = "Laser_";
/// The group of a laser that holds its layers, one group for each.
pub const MONITORING_DATA: &str = "Monitoring_Data";
/// What the name of a layer's group starts with; the layer's id, in digits, follows it.
pub const LAYER_PREFIX: &str = "Layer_";
/// The start and the end of a laser's stream in a layer, as integers: microseconds on the laser's (the FPGA's) clock.
pub const START_LASER_TIME: &str = "Start_Laser_Time";
pub const END_LASER_TIME: &str = "End_Laser_Time";
/// The attributes of a laser's group in a layer that the laser level reads.
pub const TYPED_ON_A_LASER: [&str; 2] = [START_LASER_TIME, END_LASER_TIME];
/// The sample period of a laser, an attribute of the laser's own group: seconds.
pub const SAMPLE_PERIOD: &str = "Sample_Period";

pub const ACTUAL_X: &str = "Actual_X";
pub const ACTUAL_Y: &str = "Actual_Y";
pub const ACTUAL_Z: &str = "Actual_Z";
pub const COMMANDED_X: &str = "Commanded_X";
pub const COMMANDED_Y: &str = "Commanded_Y";
pub const COMMANDED_Z: &str = "Commanded_Z";
pub const POWER: &str = "Power";
pub const STATE: &str = "State";

/// The six position channels, in the order that they are written.
pub const POSITIONS: [&str; 6] = [
    ACTUAL_X,
    ACTUAL_Y,
    ACTUAL_Z,
    COMMANDED_X,
    COMMANDED_Y,
    COMMANDED_Z,
];

/// The channels of a laser, in the order that they are listed. They are datasets of the laser's group in the layer itself (no group of channels between).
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

// ---------------------------------------------------------------- the sensors (OPC UA)

/// The group of the mount that holds the sensors, one group for each, named for the signal.
pub const SENSORS: &str = "Sensors";
/// The type of a sensor's values: an attribute of the sensor's group, one of the words below.
pub const VALUE_TYPE: &str = "Value_Type";
pub const TYPE_F64: &str = "float64";
pub const TYPE_I64: &str = "int64";
pub const TYPE_BOOL: &str = "boolean";
pub const TYPE_STR: &str = "utf8";
/// The group of a sensor that holds its records, all of the build's, sorted by the source time.
pub const SENSOR_RECORDS: &str = "Monitoring_Data";
/// The time the source (the PLC) stamped each record with, and the time the server did: `uint64` nanoseconds since the epoch.
pub const SOURCE_TS: &str = "Source_Ts";
pub const SERVER_TS: &str = "Server_Ts";
pub const VALUE: &str = "Sensor_Value";
/// The OPC UA status code of each record.
pub const QUALITY: &str = "Quality";
/// The layer the machine said each record belongs to (0 for before the build): a label, kept as recorded. It is not derived from the time.
pub const LAYER: &str = "Layer_Id";
/// Flags of a record: bit 0 says the value was null (and `Sensor_Value` holds the type's zero).
pub const FLAGS: &str = "Flags";
pub const FLAG_NULL: u8 = 1;
/// The first source time of each chunk of the records: what a time range is found with, without reading the times.
pub const TS_INDEX: &str = "Ts_Index";
/// The group of a sensor that says where the records of each layer are.
pub const LAYER_INDEX: &str = "Layer_Index";
pub const INDEX_LAYER: &str = "Layer_Id";
pub const FIRST_ROW: &str = "First_Row";
pub const LAST_ROW: &str = "Last_Row";
/// How many records carry the layer's label (rows between the first and the last can carry another label: a record that arrived late).
pub const COUNT: &str = "Count";
/// The layer label of the records that belong to no layer: those of before the build.
pub const NO_LAYER: u32 = 0;

// ---------------------------------------------------------------- the two clocks

/// The group of the mount that says what each clock read at the start of each layer: the laser's (the FPGA's) and the PLC's. They share no hardware clock.
pub const CLOCK_OFFSETS: &str = "Clock_Offsets";
pub const CLOCK_LAYER: &str = "Layer_Id";
pub const FPGA_NS: &str = "Fpga_Ns";
pub const PLC_NS: &str = "Plc_Ns";

// ---------------------------------------------------------------- the images (members of the archive) and the loss events

/// The group of the mount that indexes the image members of the archive, by layer, phase and camera.
pub const IMAGES: &str = "Images";
pub const IMAGE_INDEX: &str = "Index";
pub const IMAGE_LAYER: &str = "Layer_Id";
pub const IMAGE_PHASE: &str = "Phase";
pub const IMAGE_CAMERA: &str = "Camera";
pub const IMAGE_MEMBER: &str = "Member";
pub const IMAGE_WIDTH: &str = "Width";
pub const IMAGE_HEIGHT: &str = "Height";
pub const IMAGE_BYTES: &str = "Size_Bytes";
pub const IMAGE_CRC32: &str = "Crc32";
pub const IMAGE_TS: &str = "Source_Ts";

/// The group of the mount that holds the acquisition loss events.
pub const LOSS: &str = "Loss";
pub const LOSS_LAYER: &str = "Layer_Id";
pub const LOSS_LASER: &str = "Laser";
pub const LOSS_FROM: &str = "From_Index";
pub const LOSS_TO: &str = "To_Index";
pub const LOSS_TS: &str = "Ts_Ns";
pub const LOSS_SOURCE: &str = "Source";
pub const LOSS_DETAIL: &str = "Detail";
