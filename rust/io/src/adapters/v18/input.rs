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

//! What a V18 writer is handed: the build's identity, its lasers and their corrections, blocks of laser samples, each laser's window in a layer, and sensor records.
//! The HDF5 writer ([`super::write`]) and the members writer ([`super::members`]) take the same.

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
    pub fn text(&self) -> String {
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
