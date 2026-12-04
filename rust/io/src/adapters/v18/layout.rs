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

//! The layout of V18 (IP-05; requirement BL-ST-13): **every group, dataset and attribute name of the version, and nowhere else.**
//!
//! V18 is a **work in progress** (decision F15): it is established with the capture software and this file is its normative description until `docs/layouts/v18.md` replaces
//! it. It is an `.lbl` archive whose HDF5 member holds the build log; the images, the logs and the machine configuration are archive members and are not named here.
//!
//! ```text
//! /Build                                        the mount: attrs File_Version = 18, Build_ID, ... , Sample_Period, Build_Complete
//!   /Lasers/Laser_N                             attrs: the laser's own (bit resolutions, offsets, wavelength, ...), kept as they are
//!     /Corrections                              Correction_File (uint8), Inverse_Correction_Data (float64 257x257x2), Power_Calibration/ (kept as they are)
//!     /Monitoring_Data/Layer_M                  attrs Start_Laser_Time, End_Laser_Time (microseconds)
//!         Actual_X Actual_Y Actual_Z Commanded_X Commanded_Y Commanded_Z   int32, or uint32 in the delta coding (hdf5::delta); only for the axes the machine has
//!         Power (float32, volts)  State (uint8)
//!   /Sensors/<name>                             a flat name; one group for each OPC UA signal
//!     /Calibration_Data                         attrs Output_units, ... (optional)
//!     /Monitoring_Data                          ONE set of columns for the whole build, sorted by Source_Ts (decision F29)
//!         Source_Ts (uint64 ns)  Value (text)  Layer_Id (uint32 label)  Ts_Index (uint64, first Source_Ts of each chunk)
//!         /Layer_Index                          Label First_Row Last_Row Count: where the rows that carry each layer's label are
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
/// The sample period of the lasers, in seconds: one value for the whole build, because the lasers of a build do not differ (decision of 2026-12-01). The fixture has none.
pub const SAMPLE_PERIOD: &str = "Sample_Period";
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

/// The attributes of the mount that the build level reads. Every other attribute of the mount is kept in the build's `extra`. **`Capture_Software_*` are not here**: the Model has no
/// place for the software that made a capture yet, so they are kept in `extra` as they are (the writer sets them, and the reader must not lose them).
pub const TYPED_ON_THE_MOUNT: [&str; 14] = [
    MARKER,
    BUILD_ID,
    DATE,
    USERNAME,
    ALLOY,
    PROJECT_ID,
    NUMBER_OF_PARTS,
    LAYER_QUANTITY,
    SAMPLE_PERIOD,
    LAYER_THICKNESS,
    LAYER_THICKNESS_UNITS,
    SOURCE_MCF_NAME,
    SOURCE_MCF_HASH,
    BUILD_COMPLETE,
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
/// The times of a laser's first and last **stored** sample in a layer, as integers: microseconds, UTC, on **ClearBox's computer clock** (not the FPGA's). Every sample between the
/// bookends is stored, so a sample's time is `Start_Laser_Time + index x Sample_Period`. A laser that stored no samples in the layer has neither attribute. (The fixture's values are
/// the whole capture of the layer, idle time included: that is the older meaning, and V18 does not use it.)
pub const START_LASER_TIME: &str = "Start_Laser_Time";
pub const END_LASER_TIME: &str = "End_Laser_Time";
/// The attributes of a laser's group in a layer that the laser level reads.
pub const TYPED_ON_A_LASER: [&str; 2] = [START_LASER_TIME, END_LASER_TIME];
/// What a laser's group holds besides its layers: its calibration and corrections, kept as they are.
pub const CORRECTIONS: &str = "Corrections";
pub const CORRECTION_FILE: &str = "Correction_File";
pub const INVERSE_CORRECTION_DATA: &str = "Inverse_Correction_Data";
pub const POWER_CALIBRATION: &str = "Power_Calibration";
pub const DERIVATION_EQUATION_CONSTANTS: &str = "Derivation_Equation_Constants";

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

/// The group of the mount that holds the sensors, one group for each, named for the signal. **The names are flat** (no `/`): the fixture's are `Chamber_Oxygen_Sensor_OPCUA`.
pub const SENSORS: &str = "Sensors";
/// The group of a sensor that describes it: attributes such as `Output_units`. A command sensor has none.
pub const CALIBRATION_DATA: &str = "Calibration_Data";
pub const OUTPUT_UNITS: &str = "Output_units";
/// The group of a sensor that holds its records, all of the build's, sorted by the source time.
pub const SENSOR_RECORDS: &str = "Monitoring_Data";
/// The time the source (the PLC) stamped each record with: `uint64` nanoseconds since the epoch.
pub const SOURCE_TS: &str = "Source_Ts";
/// The value of each record, as text exactly as the fixture stores it (`918`, `18.405`, `True`): variable-length UTF-8. A record with no value is the empty text.
pub const VALUE: &str = "Value";
/// The layer that each record was assigned to (0 for before the build): a label, stored as written. It is the writer's to assign; the reader does not derive it from the time.
pub const LAYER: &str = "Layer_Id";
/// The first source time of each chunk of the records: what a time range is found with, without reading the times.
pub const TS_INDEX: &str = "Ts_Index";
/// The group of `Monitoring_Data` that says where the records of each layer are.
pub const LAYER_INDEX: &str = "Layer_Index";
/// The layer label that a row of the layer index is about. It is named apart from the per-record [`LAYER`] column, which is as long as the records are, because this one has a row for each *distinct* label.
pub const LABEL: &str = "Label";
pub const FIRST_ROW: &str = "First_Row";
pub const LAST_ROW: &str = "Last_Row";
/// How many records carry the layer's label (rows between the first and the last can carry another label: a record that arrived late).
pub const COUNT: &str = "Count";
/// The layer label of the records that belong to no layer: those of before the build.
pub const NO_LAYER: u32 = 0;
/// What a sensor's `Monitoring_Data` holds that the reader reads; anything else in it is kept in the build's `extra`.
pub const READ_IN_SENSOR_RECORDS: [&str; 5] = [SOURCE_TS, VALUE, LAYER, TS_INDEX, LAYER_INDEX];
/// What a sensor's `Layer_Index` holds that the reader reads; anything else in it is kept in the build's `extra`.
pub const READ_IN_LAYER_INDEX: [&str; 4] = [LABEL, FIRST_ROW, LAST_ROW, COUNT];
