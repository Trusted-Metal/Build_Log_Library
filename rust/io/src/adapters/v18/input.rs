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

use build_log_model::{Axis, CapturedEncoding};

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

/// Which position channels a laser has, in the order of the datasets: the actual stream of X, Y, Z and Focus, then the commanded stream of each. **A channel that the machine does not have is not written**: a
/// machine with an f-theta lens and no Z axis has no Z channels, and its layers hold no Z dataset. The caller says which exist, from the scanner configuration of the machine configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionChannels {
    pub actual: [bool; 4],
    pub commanded: [bool; 4],
}

impl PositionChannels {
    /// A scanner with X and Y axes only (an f-theta lens).
    pub const XY: PositionChannels = PositionChannels {
        actual: [true, true, false, false],
        commanded: [true, true, false, false],
    };
    /// A scanner with X, Y and Z axes, each measured and commanded.
    pub const XYZ: PositionChannels = PositionChannels {
        actual: [true, true, true, false],
        commanded: [true, true, true, false],
    };
    /// A scanner with X, Y, Z and Focus axes, each measured and commanded.
    pub const XYZ_FOCUS: PositionChannels = PositionChannels {
        actual: [true; 4],
        commanded: [true; 4],
    };

    /// Whether the channel `k` exists: 0 to 3 are actual X, Y, Z, Focus, and 4 to 7 are commanded X, Y, Z, Focus.
    pub fn has(&self, k: usize) -> bool {
        if k < 4 {
            self.actual[k]
        } else {
            self.commanded[k - 4]
        }
    }
}
/// What decodes one stream of an axis: the bits the hardware delivered and how they are read. Either may be unknown, and then it is not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamInfo {
    pub bit_resolution: Option<u8>,
    pub encoding: Option<CapturedEncoding>,
}

/// How an axis's actual position is smoothed: the kernel (`GAUSSIAN` is the only one so far) and its parameter, in microseconds. The library only carries it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SmoothingInfo {
    pub kernel: Option<String>,
    pub parameters: Option<f64>,
}

/// One axis of a laser's scanner. A stream that is `None` does not exist: the machine does not record it, and its layers hold no column for it.
#[derive(Debug, Clone, PartialEq)]
pub struct AxisInfo {
    pub axis: Axis,
    pub actual: Option<StreamInfo>,
    pub commanded: Option<StreamInfo>,
    pub smoothing: Option<SmoothingInfo>,
}

impl AxisInfo {
    /// An axis that records both of its streams, with nothing known of how they are decoded.
    pub fn both(axis: Axis) -> Self {
        AxisInfo {
            axis,
            actual: Some(StreamInfo::default()),
            commanded: Some(StreamInfo::default()),
            smoothing: None,
        }
    }
}
#[derive(Debug, Clone)]
pub struct LaserInfo {
    pub number: u32,
    /// The axes the laser's scanner has, with what decodes each stream. **This says which position channels the laser has** ([`LaserInfo::channels`]).
    pub axes: Vec<AxisInfo>,
    /// The laser's own attributes (scan head offset, wavelength, beam, ...), written as they are. A name that is not in the layout's vocabulary is refused.
    pub attributes: Vec<(String, Attr)>,
    pub corrections: Option<CorrectionSet>,
}

impl LaserInfo {
    /// A laser with the axes that `channels` says it has, and nothing known of how their streams are decoded.
    pub fn new(number: u32, channels: PositionChannels) -> Self {
        let axes = super::layout::AXES
            .into_iter()
            .enumerate()
            .filter(|(k, _)| channels.has(*k) || channels.has(k + 4))
            .map(|(k, axis)| AxisInfo {
                axis,
                actual: channels.has(k).then(StreamInfo::default),
                commanded: channels.has(k + 4).then(StreamInfo::default),
                smoothing: None,
            })
            .collect();
        LaserInfo {
            number,
            axes,
            attributes: Vec::new(),
            corrections: None,
        }
    }

    /// The position channels the axes have. An axis that this layout has no column for is not here (the writer refuses it).
    pub fn channels(&self) -> PositionChannels {
        let mut channels = PositionChannels {
            actual: [false; 4],
            commanded: [false; 4],
        };
        for entry in &self.axes {
            let Some(k) = super::layout::AXES.iter().position(|a| *a == entry.axis) else {
                continue;
            };
            channels.actual[k] = entry.actual.is_some();
            channels.commanded[k] = entry.commanded.is_some();
        }
        channels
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
    /// The machine's serial number, copied from the machine configuration so that the build log has it on its own. Empty where it is not known.
    pub machine_serial: String,
    /// The sample period of the lasers, in seconds: one for the whole build.
    pub sample_period_s: f64,
    pub lasers: Vec<LaserInfo>,
}

/// Some samples of one laser in one layer, of one length: the position channels that the laser has, and its power and state.
#[derive(Debug, Clone, Copy)]
pub struct LaserBlock<'a> {
    /// Actual X, Y, Z, Focus, then Commanded X, Y, Z, Focus. `Some` for exactly the channels that the laser has.
    pub positions: [Option<&'a [i32]>; 8],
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
