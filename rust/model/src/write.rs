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

//! The version-neutral writer (IP-08; decisions C4, C5 and C8 of `docs/raw-contract-and-conversion.md`): what a capture, or a conversion, hands a build log to write, in the Model's
//! own terms, and the trait that a version's writer implements.
//!
//! * **Layer:** the Model: plain types and one trait, no I/O, and nothing that names a column, a member or an attribute of any file.
//! * **Constructed by:** the caller (`BuildSpec`, `LaserSpec`, `AxisSpec`, `RawBlock`, `LayerEnd`, `SensorRecord`, `WriteMember` and the rest of what is handed over); the library (`WriteReport`).
//! * **Requirement:** the stable interface across versions (BL-VA); BL-AR-03 (a consumer never names a version).
//!
//! # What this module claims, and what it does not
//!
//! * **The input is the raw contract.** A laser's samples are handed over as a [`RawBlock`]: the axes the scanner has, each with its actual and its commanded stream, the power in volts
//!   and the state. A [`RawLaser`] that a reader gave can be turned into the blocks of the same shape ([`RawLaser::blocks`]), so that a conversion moves what a read returned.
//! * **A laser is described by the Model's own parameters** ([`LaserParameters`]), the same type a reader fills. A version writes the values it has a place for and reports the names of
//!   the rest ([`WriteReport::not_written`], and [`BuildWrite::not_written`] from the start), so that a conversion can tell what it lost without a second list.
//! * **A version that cannot store something refuses it**, with a `ValidationError` raised before anything is written, and never drops it silently. What a version simply has no
//!   place for (a parameter) is reported, not refused: that is the difference between a value that cannot be stored and one that was never going to be.
//! * **A writer is a trait object**, made by the registry for a version ([`WriterFn`]): the caller names a version by its key and nothing else of it.

use std::path::{Path, PathBuf};

use crate::channel::{Axis, CapturedWidth};
use crate::error::Error;
use crate::grids::GridData;
use crate::identity::{LaserKey, LayerId};
use crate::meta::BuildIdentity;
use crate::params::LaserParameters;
use crate::raw::{RawAxis, RawLaser, Smoothing};
use crate::units::Quantity;

/// Where the bytes of a member come from.
// closed: bytes in memory, or a file that is copied in
// bulk-container: the bytes of a member held in memory
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteSource {
    Bytes(Vec<u8>),
    File(PathBuf),
}

/// A file to put in the build log besides the build's data: the machine configuration, a runtime configuration, a camera frame, a log. Its name is a path with `/` and no leading slash.
// constructed-by: caller-options
// bulk-container: the bytes of a member, in memory or by the path of a file
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteMember {
    pub name: String,
    pub source: WriteSource,
}

impl WriteMember {
    pub fn new(name: impl Into<String>, source: WriteSource) -> Self {
        WriteMember {
            name: name.into(),
            source,
        }
    }

    pub fn bytes(name: impl Into<String>, bytes: Vec<u8>) -> Self {
        WriteMember {
            name: name.into(),
            source: WriteSource::Bytes(bytes),
        }
    }

    pub fn file(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        WriteMember {
            name: name.into(),
            source: WriteSource::File(path.into()),
        }
    }
}

/// What a sensor says about itself.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SensorSpec {
    pub output_units: String,
}

/// What decodes one stream of an axis: how many bits the hardware delivered it in, and how they are read. `None` where it is not known: nothing is guessed.
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct StreamSpec {
    pub captured: Option<CapturedWidth>,
}

impl StreamSpec {
    pub fn new(captured: Option<CapturedWidth>) -> Self {
        StreamSpec { captured }
    }
}

/// One axis of a laser's scanner. A stream that is `None` does not exist: the machine does not record it, and a layer holds nothing for it.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct AxisSpec {
    pub axis: Axis,
    pub actual: Option<StreamSpec>,
    pub commanded: Option<StreamSpec>,
    pub smoothing: Option<Smoothing>,
}

impl AxisSpec {
    /// An axis with no stream yet: the caller says which it records.
    pub fn new(axis: Axis) -> Self {
        AxisSpec {
            axis,
            actual: None,
            commanded: None,
            smoothing: None,
        }
    }

    /// An axis that records both of its streams, with nothing known of how they are decoded.
    pub fn both(axis: Axis) -> Self {
        AxisSpec {
            axis,
            actual: Some(StreamSpec::default()),
            commanded: Some(StreamSpec::default()),
            smoothing: None,
        }
    }
}

/// What a laser was calibrated with, beyond the numbers of its parameters.
// constructed-by: caller-options
// bulk-container: the bytes of the correction file and the values of the inverse grid
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct CorrectionSpec {
    /// The scan field correction file, byte for byte.
    pub file: Vec<u8>,
    /// What the file's document says of itself, as text, by name.
    pub file_attributes: Vec<(String, String)>,
    /// The inverse correction grid, `float64`, as the reader gives it.
    pub inverse: Option<GridData>,
    /// What the inverse grid's nodes and values are (decision Q9): decide it with [`GridMeaning::guess_like_vision`](crate::GridMeaning::guess_like_vision) from the forward grid, which the file
    /// does not keep. `None` writes the grid with its meaning unrecorded.
    pub inverse_meaning: Option<crate::GridMeaning>,
}

/// One laser of the build: its key, the axes its scanner has, what its calibration says (the Model's [`LaserParameters`]) and what it was corrected with. The equation from volts to watts
/// is the parameters' `light_source.volts_to_watts`.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LaserSpec {
    pub key: LaserKey,
    pub axes: Vec<AxisSpec>,
    pub parameters: LaserParameters,
    pub corrections: Option<CorrectionSpec>,
}

impl LaserSpec {
    pub fn new(key: LaserKey, axes: Vec<AxisSpec>) -> Self {
        LaserSpec {
            key,
            axes,
            parameters: LaserParameters::new(),
            corrections: None,
        }
    }
}

/// What is written when a build log is made: the build's identity, its lasers, what goes in beside the data, and the sensors known at the start.
// constructed-by: caller-options
// bulk-container: holds the members that go in the file at the start
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct BuildSpec {
    pub identity: BuildIdentity,
    pub layer_thickness: Option<Quantity>,
    pub machine_serial: Option<String>,
    /// The software that makes the capture, and its version.
    pub software_name: String,
    pub software_version: String,
    /// The sample period, in seconds: one for the whole build.
    pub sample_period_s: f64,
    pub lasers: Vec<LaserSpec>,
    /// The machine configuration the build is captured with, if there is one: the build log carries it and does not read it.
    pub machine_config: Option<WriteMember>,
    /// Other members that belong with the start, in order.
    pub members: Vec<WriteMember>,
    /// The sensors whose calibration is known at the start, by name.
    pub sensors: Vec<(String, SensorSpec)>,
}

impl BuildSpec {
    pub fn new(identity: BuildIdentity, sample_period_s: f64) -> Self {
        BuildSpec {
            identity,
            layer_thickness: None,
            machine_serial: None,
            software_name: String::new(),
            software_version: String::new(),
            sample_period_s,
            lasers: Vec::new(),
            machine_config: None,
            members: Vec::new(),
            sensors: Vec::new(),
        }
    }
}

/// The samples of one axis in a [`RawBlock`]: only the streams the axis records.
// constructed-by: caller-options
// bulk-container: borrowed samples of one axis
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct AxisBlock<'a> {
    pub axis: Axis,
    pub actual: Option<&'a [i32]>,
    pub commanded: Option<&'a [i32]>,
}

impl<'a> AxisBlock<'a> {
    pub fn new(axis: Axis, actual: Option<&'a [i32]>, commanded: Option<&'a [i32]>) -> Self {
        AxisBlock {
            axis,
            actual,
            commanded,
        }
    }
}

/// Some samples of one laser in the open layer, of one length: the axes it has, its power (volts) and its state. **Exactly the streams the laser was described with are given.**
// constructed-by: caller-options
// bulk-container: borrowed samples of one laser
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct RawBlock<'a> {
    pub laser: &'a LaserKey,
    pub axes: &'a [AxisBlock<'a>],
    pub power: &'a [f32],
    pub state: &'a [u8],
}

impl<'a> RawBlock<'a> {
    pub fn new(
        laser: &'a LaserKey,
        axes: &'a [AxisBlock<'a>],
        power: &'a [f32],
        state: &'a [u8],
    ) -> Self {
        RawBlock {
            laser,
            axes,
            power,
            state,
        }
    }
}

impl RawAxis {
    /// The samples of this axis as a block's axis, borrowed from the stream the reader gave.
    pub fn block(&self) -> AxisBlock<'_> {
        AxisBlock::new(
            self.axis,
            self.actual.as_ref().map(|s| s.values.as_slice()),
            self.commanded.as_ref().map(|s| s.values.as_slice()),
        )
    }
}

impl RawLaser {
    /// The axes of this laser as the blocks a writer takes, borrowed from what the reader gave: what a read returns is what a write is handed.
    pub fn blocks(&self) -> Vec<AxisBlock<'_>> {
        self.axes.iter().map(RawAxis::block).collect()
    }
}

/// One laser's window in one layer: the times, on the capture computer's clock in microseconds (UTC), of its first and last stored sample.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerWindow {
    pub laser: LaserKey,
    pub start_us: i64,
    pub end_us: i64,
}

impl LayerWindow {
    pub fn new(laser: LaserKey, start_us: i64, end_us: i64) -> Self {
        LayerWindow {
            laser,
            start_us,
            end_us,
        }
    }
}

/// How a layer ends: one window for every laser that stored samples, and the time the layer ended. **A conversion gives the layer's original end time** (`ended_utc`); a capture leaves it
/// `None` and the writer stamps the time it writes.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerEnd {
    pub layer: LayerId,
    pub windows: Vec<LayerWindow>,
    /// When the layer ended, in microseconds since the epoch (UTC), if the caller knows it.
    pub ended_utc: Option<i64>,
}

impl LayerEnd {
    pub fn new(layer: LayerId, windows: Vec<LayerWindow>) -> Self {
        LayerEnd {
            layer,
            windows,
            ended_utc: None,
        }
    }

    pub fn with_ended_utc(mut self, ended_utc: i64) -> Self {
        self.ended_utc = Some(ended_utc);
        self
    }
}

/// One value of a sensor record, as the source gave it. It is stored as text, in the forms of [`RecordValue::text`].
// closed: a record's value is nothing, a number, a flag, text or bytes, and a writer matches on which
// bulk-container: a record's value, which may be a run of bytes, borrowed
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
    /// The text that is stored. The live feed's digest covers this same text, so the forms are fixed: null is empty; a flag is `True` or `False`; an integer is decimal; a double is `NaN`,
    /// `inf`, `-inf`, `-0` or the shortest decimal that reads back as the same number, with no exponent; a string is itself; bytes are lowercase hex.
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

/// One record of a sensor (OPC UA), labelled with the layer the caller assigns (0 for before the build).
// constructed-by: caller-options
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SensorRecord<'a> {
    pub sensor: &'a str,
    pub layer: u32,
    /// The time the source stamped the record with, in nanoseconds since the epoch.
    pub source_ts_ns: u64,
    pub value: RecordValue<'a>,
}

impl<'a> SensorRecord<'a> {
    pub fn new(sensor: &'a str, layer: u32, source_ts_ns: u64, value: RecordValue<'a>) -> Self {
        SensorRecord {
            sensor,
            layer,
            source_ts_ns,
            value,
        }
    }
}

/// A member, or a folder (a name that ends in `/`), that the finished build log is expected to hold: present, or skipped with the reason.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExpectedItem {
    pub name: String,
    pub skipped: Option<String>,
}

impl ExpectedItem {
    pub fn new(name: impl Into<String>, skipped: Option<String>) -> Self {
        ExpectedItem {
            name: name.into(),
            skipped,
        }
    }

    pub fn present(name: impl Into<String>) -> Self {
        ExpectedItem {
            name: name.into(),
            skipped: None,
        }
    }

    pub fn skipped(name: impl Into<String>, reason: impl Into<String>) -> Self {
        ExpectedItem {
            name: name.into(),
            skipped: Some(reason.into()),
        }
    }
}

/// What the build log says when the build ends.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct FinishSpec {
    /// Nothing more will be attached (no images or logs to come).
    pub final_archive: bool,
    /// What the file is expected to hold once it is final.
    pub expected: Vec<ExpectedItem>,
}

/// What [`BuildWrite::finish`] wrote.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteReport {
    pub path: PathBuf,
    /// The layers the file holds.
    pub layers: u32,
    pub complete: bool,
    pub members: usize,
    pub archive_len: u64,
    /// The names of the parameters (as [`LaserParameters::values`] spells them, with the laser's number) that this version has no place for, and so did not write.
    pub not_written: Vec<String>,
}

impl WriteReport {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        WriteReport {
            path: path.into(),
            layers: 0,
            complete: false,
            members: 0,
            archive_len: 0,
            not_written: Vec::new(),
        }
    }
}

/// What the registry's writer needs besides the build: how much to hold back and when to sync. Every field has a default for a capture; a version ignores what it does not use.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteOptions {
    /// Sync the file at every layer end, so that a layer survives a power cut.
    pub sync_each_layer: bool,
    /// Samples of each laser held back unencoded, so that trimming the end of a layer costs nothing up to this many. `None`: the version's own default.
    pub trim_holdback: Option<usize>,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions {
            sync_each_layer: true,
            trim_holdback: None,
        }
    }
}

/// A writer of one build log, made by the registry for a version. A layer is begun, filled by [`BuildWrite::append`], and ended with its windows; sensor records and attachments can come at any time;
/// [`BuildWrite::finish`] ends the file.
pub trait BuildWrite: Send {
    /// The path of the file being written.
    fn path(&self) -> &Path;

    /// The names of the parameters that this version has no place for, known from the start. They are also in the report of [`BuildWrite::finish`].
    fn not_written(&self) -> &[String];

    /// Starts a layer. Errors: `ValidationError` for a layer that is open, was written already, or is not a layer.
    fn begin_layer(&mut self, layer: LayerId) -> Result<(), Error>;

    /// Samples of one laser in the open layer. **A block that gives a stream the laser was not described with, or lacks one it was, is a `ValidationError`**, as are channels of different lengths.
    fn append(&mut self, block: &RawBlock<'_>) -> Result<(), Error>;

    /// Drops the last `n` samples of one laser in the open layer and ends its samples for the layer: the idle run at the end, which is only known to be trailing when the layer ends.
    fn discard_trailing(&mut self, laser: &LaserKey, n: usize) -> Result<(), Error>;

    /// Ends the open layer. Errors, raised before anything is written: a window for a laser the build does not have, two for one laser, one that ends before it starts, or none for a laser that stored samples.
    fn end_layer(&mut self, end: &LayerEnd) -> Result<(), Error>;

    /// One record of a sensor.
    fn record(&mut self, record: &SensorRecord<'_>) -> Result<(), Error>;

    /// Adds files (a camera frame, a log). A name that is taken, or a name the build log keeps for its own, is a `ValidationError`, and then nothing is added.
    fn attach(&mut self, members: &[WriteMember]) -> Result<(), Error>;

    /// Ends the build: `complete` says whether it ran to its end.
    fn finish(self: Box<Self>, complete: bool, finish: &FinishSpec) -> Result<WriteReport, Error>;
}

/// Makes the writer of a version: creates the file at `path` (which must not exist) and writes the start.
pub type WriterFn = fn(&Path, &BuildSpec, &WriteOptions) -> Result<Box<dyn BuildWrite>, Error>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::Shared;
    use crate::raw::RawStream;

    #[test]
    fn what_a_reader_returns_is_what_a_writer_is_handed() {
        let mut laser = RawLaser::new(LayerId(1), LaserKey::new("1", 1));
        let mut x = RawAxis::new(Axis::X);
        x.actual = Some(RawStream::new(Shared::new(vec![1, 2, 3]), None));
        laser.axes.push(x);
        let blocks = laser.blocks();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].axis, Axis::X);
        assert_eq!(blocks[0].actual, Some(&[1, 2, 3][..]));
        assert_eq!(blocks[0].commanded, None);
    }

    #[test]
    fn a_record_value_is_stored_in_the_fixed_forms() {
        assert_eq!(RecordValue::Null.text(), "");
        assert_eq!(RecordValue::Bool(true).text(), "True");
        assert_eq!(RecordValue::I64(-7).text(), "-7");
        assert_eq!(RecordValue::F64(18.405).text(), "18.405");
        assert_eq!(RecordValue::Bytes(&[0x0a, 0xff]).text(), "0aff");
    }
}
