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

//! The inputs of the correction of X and Y for one laser (IP-28 phase L3a): the request, the numbers that the file and the user give with where each came from, and the typed reasons a laser cannot
//! be corrected.
//!
//! * **Layer:** Processing. It works on Model values only (the parameter snapshot, the channel descriptors and the user's overrides), so it runs without HDF5.
//! * **Requirement:** BL-PR-03 (provenance: every value says where it came from, and what cannot be served says why).
//!
//! # What is here, and what is not
//!
//! This is the **resolution of the inputs**, and **no call to the corrector**: the composition that turns codes into millimetres is [`crate::xy_correction`] (L3b, Identity; L3c adds BitsGrid). Here the library
//! gathers, for one laser, the scanner's field sizes, offsets and rotation, the bit resolution of each position series, the flips and the width at which each dataset is stored, each with its
//! origin, and checks what the chosen kind needs.
//!
//! | Value | The order of the sources | Identity | BitsGrid |
//! |---|---|---|---|
//! | the **field size** of X and of Y (mm) | the user's override, then the file | needed | not used, but refused if it is there and not finite |
//! | the **offset** of X and of Y (mm) | the user's override, then the file | needed | needed |
//! | the **rotation** (degrees) | the user's override, then the file | needed | not used, but refused if it is there and not finite |
//! | the **bit resolution** of the commanded and of the actual X and Y | the user's override, then the file | needed | needed |
//! | the **flips** | the user's override; the file has none | off unless set | off unless set |
//!
//! **Flips default to off** (decision D28-5): the files carry no flip attribute, so the origin of a flip that is not set is [`Origin::Defaulted`]. Everything else that neither the user nor the file
//! gives is **absent**, and a kind that needs it is [`CorrectionUnavailable::BadCalibration`]: there is no silent default.
//!
//! # The narrower-dataset rule and the common resolution
//!
//! A series is converted at the width of its stored type when that is narrower than the calibrated resolution (the rule that Vision's reader applies to legacy files, decision D27-21): the
//! result says so with [`CorrectionFinding::NarrowerDataset`]. **The common resolution of an axis** is the larger of the two streams' working resolutions, as the corrector's `StreamDepth::common_target`
//! chooses it; it is worked out here, so that the library does not need the corrector to know it.
//!
//! # The stream that is not given (the mirror rule, IP-28 phase L3b)
//!
//! A caller may give codes for only one of the two streams ([`PositionStreams`], both by default). **The common resolution is then the resolution of the stream that is given**: the stream that
//! is not given takes that stream's resolution on each axis, as Vision's reader does ("the placeholder stream must not drive the common-resolution upscale of the real one"), and the result says
//! so with [`CorrectionFinding::AbsentStreamMirrored`]. Without the rule a 16-bit commanded stream read alone would be scaled up to the 20 bits that the calibration gives the actual stream. The
//! difference is in the last bit of some millimetres only (scaling up and then converting is the same arithmetic as converting at the stream's own resolution, to rounding), which is why it is
//! written to match: the vectors compare every bit. **A stream that is not given is not checked**: its calibrated resolution may be missing or out of range and nothing is refused for it.
//!
//! # What the checks are
//!
//! Vision's: a number that is not finite is refused, in the order field sizes, offsets, rotation; a field size of zero is not refused (a degenerate, harmless result). A bit resolution outside
//! `1..=32` is refused.

use std::fmt;

use build_log_model::{
    Axis, ChannelDescriptor, ChannelKind, CorrectionOverride, LaserKey, LaserParameters, LayerId,
    Origin, ReadSelection,
};

use crate::bits_grid::{GridAssumptions, GridUnusable};
use crate::calibration::{file_origin, number, resolve, width_of, Resolved};
use crate::z_conversion::{MAX_BIT_RESOLUTION, MIN_BIT_RESOLUTION};

/// The kind of correction a caller asks for: the four of Vision's pipeline. **The first version serves Identity and BitsGrid** (decision D28-2): a request for another kind is answered with
/// [`CorrectionUnavailable::NotSupported`], and never with a silent fallback.
// open-domain: the kinds are Vision's today, and a consumer matches on the ones it knows
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CorrectionKind {
    /// No distortion correction: rotation, codes to millimetres, offset and flips.
    Identity,
    /// A grid in the bits domain: the codes are looked up in the grid, the offset is added after and the result is flipped.
    BitsGrid,
    /// A grid in the millimetre domain, applied after the conversion of the codes.
    Grid,
    /// The analytic model of the scanner.
    Geometric,
}

impl CorrectionKind {
    /// The name of the kind, as it is written in documents and messages.
    pub fn name(self) -> &'static str {
        match self {
            CorrectionKind::Identity => "identity",
            CorrectionKind::BitsGrid => "bits grid",
            CorrectionKind::Grid => "grid",
            CorrectionKind::Geometric => "geometric",
        }
    }

    /// Whether this version of the library serves the kind (decision D28-2).
    pub fn is_supported(self) -> bool {
        matches!(self, CorrectionKind::Identity | CorrectionKind::BitsGrid)
    }
}

/// One of a laser's two position streams.
// closed: a laser's positions are commanded or actual, and a consumer matches on which
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionStream {
    /// Where the scanner was told to be.
    Commanded,
    /// Where the scanner was, as measured.
    Actual,
}

/// Which of a laser's two position streams the caller has codes for. **At least one is needed to correct anything.** The stream that is not given does not drive the common resolution of the
/// ones that are (see the module documentation).
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionStreams {
    commanded: bool,
    actual: bool,
}

impl PositionStreams {
    pub fn new(commanded: bool, actual: bool) -> Self {
        PositionStreams { commanded, actual }
    }

    /// Both streams: the default.
    pub fn both() -> Self {
        PositionStreams::new(true, true)
    }

    /// Whether the caller has codes for the stream.
    pub fn has(&self, stream: PositionStream) -> bool {
        match stream {
            PositionStream::Commanded => self.commanded,
            PositionStream::Actual => self.actual,
        }
    }
}

/// What the caller decides for a correction: **the kind it wants**, which of the two position streams it gives codes for (both unless it says otherwise) and, for a grid, **what no file states about
/// the grid** ([`GridAssumptions`]: which grid is the lookup, which way its axes run, what domain its codes cover). There is no request without the kind.
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CorrectionAssumptions {
    kind: CorrectionKind,
    streams: PositionStreams,
    grid: Option<GridAssumptions>,
}

impl CorrectionAssumptions {
    pub fn new(kind: CorrectionKind) -> Self {
        CorrectionAssumptions {
            kind,
            streams: PositionStreams::both(),
            grid: None,
        }
    }

    /// What the caller assumes about the grid. **A BitsGrid correction needs it** and is [`CorrectionUnavailable::Grid`] without it; the other kinds do not use it.
    pub fn with_grid(mut self, grid: GridAssumptions) -> Self {
        self.grid = Some(grid);
        self
    }

    /// What the caller assumes about the grid, if it said.
    pub fn grid(&self) -> Option<&GridAssumptions> {
        self.grid.as_ref()
    }

    /// The streams that the caller gives codes for.
    pub fn with_streams(mut self, streams: PositionStreams) -> Self {
        self.streams = streams;
        self
    }

    /// The kind of correction asked for.
    pub fn kind(&self) -> CorrectionKind {
        self.kind
    }

    /// The streams that the caller gives codes for.
    pub fn streams(&self) -> PositionStreams {
        self.streams
    }
}

/// The correction of X and Y of one laser in one layer, asked for: an immutable value that compares and hashes (so it can key a cache).
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CorrectionRequest {
    layer: LayerId,
    laser: LaserKey,
    selection: ReadSelection,
    overrides: CorrectionOverride,
    assumptions: CorrectionAssumptions,
}

impl CorrectionRequest {
    /// A request for every row of the laser, with no overrides. **The caller's answers are required:** there is no request without them.
    pub fn new(layer: LayerId, laser: LaserKey, assumptions: CorrectionAssumptions) -> Self {
        CorrectionRequest {
            layer,
            laser,
            selection: ReadSelection::new(),
            overrides: CorrectionOverride::new(),
            assumptions,
        }
    }

    /// The rows to correct: a stride and which rows of the laser's state to keep.
    pub fn with_selection(mut self, selection: ReadSelection) -> Self {
        self.selection = selection;
        self
    }

    /// The user's overrides of the correction, **as the user set them** (the precedence over the file's values is resolved by the caller into this one set).
    pub fn with_override(mut self, overrides: CorrectionOverride) -> Self {
        self.overrides = overrides;
        self
    }

    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn laser(&self) -> &LaserKey {
        &self.laser
    }

    pub fn selection(&self) -> &ReadSelection {
        &self.selection
    }

    pub fn overrides(&self) -> &CorrectionOverride {
        &self.overrides
    }

    pub fn assumptions(&self) -> &CorrectionAssumptions {
        &self.assumptions
    }
}

/// The stored width, in bits, of each X and Y position dataset of a laser in a layer: what the type of the channel says. **This is data that only the library has.**
// constructed-by: library
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StoredXyWidths {
    commanded_x: Option<u32>,
    commanded_y: Option<u32>,
    actual_x: Option<u32>,
    actual_y: Option<u32>,
}

impl StoredXyWidths {
    pub fn new(
        commanded_x: Option<u32>,
        commanded_y: Option<u32>,
        actual_x: Option<u32>,
        actual_y: Option<u32>,
    ) -> Self {
        StoredXyWidths {
            commanded_x,
            commanded_y,
            actual_x,
            actual_y,
        }
    }

    /// The widths of the X and Y position channels among a laser's channels (`BuildSource::layer_meta` gives them for a layer).
    pub fn of_channels(channels: &[ChannelDescriptor]) -> Self {
        let width = |kind: ChannelKind| {
            channels
                .iter()
                .find(|c| c.kind == kind)
                .and_then(|c| width_of(&c.dtype))
        };
        StoredXyWidths {
            commanded_x: width(ChannelKind::CommandedPosition { axis: Axis::X }),
            commanded_y: width(ChannelKind::CommandedPosition { axis: Axis::Y }),
            actual_x: width(ChannelKind::ActualPosition { axis: Axis::X }),
            actual_y: width(ChannelKind::ActualPosition { axis: Axis::Y }),
        }
    }

    /// The stored width of one series, or `None` if the laser has no such channel (Z has none here).
    pub fn width(&self, stream: PositionStream, axis: Axis) -> Option<u32> {
        match (stream, axis) {
            (PositionStream::Commanded, Axis::X) => self.commanded_x,
            (PositionStream::Commanded, Axis::Y) => self.commanded_y,
            (PositionStream::Actual, Axis::X) => self.actual_x,
            (PositionStream::Actual, Axis::Y) => self.actual_y,
            _ => None,
        }
    }
}

/// The scanner of a laser as the file and the user give it for X and Y: every value with its origin, or absent. **Nothing is defaulted and nothing is refused here**, except that a flip that
/// nobody set is off.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct XyCalibration {
    field_size_x_mm: Option<Resolved<f64>>,
    field_size_y_mm: Option<Resolved<f64>>,
    offset_x_mm: Option<Resolved<f64>>,
    offset_y_mm: Option<Resolved<f64>>,
    rotation_deg: Option<Resolved<f64>>,
    commanded_resolution_x: Option<Resolved<i64>>,
    commanded_resolution_y: Option<Resolved<i64>>,
    actual_resolution_x: Option<Resolved<i64>>,
    actual_resolution_y: Option<Resolved<i64>>,
    flip_x: Resolved<bool>,
    flip_y: Resolved<bool>,
}

impl XyCalibration {
    /// The field size of an axis, in millimetres, or `None` (and for Z, which this is not about).
    pub fn field_size_mm(&self, axis: Axis) -> Option<&Resolved<f64>> {
        match axis {
            Axis::X => self.field_size_x_mm.as_ref(),
            Axis::Y => self.field_size_y_mm.as_ref(),
            _ => None,
        }
    }

    /// The scanner offset of an axis, in millimetres, or `None`.
    pub fn offset_mm(&self, axis: Axis) -> Option<&Resolved<f64>> {
        match axis {
            Axis::X => self.offset_x_mm.as_ref(),
            Axis::Y => self.offset_y_mm.as_ref(),
            _ => None,
        }
    }

    /// The rotation of the scanner, in degrees, or `None`.
    pub fn rotation_deg(&self) -> Option<&Resolved<f64>> {
        self.rotation_deg.as_ref()
    }

    /// The calibrated bit resolution of a series, or `None`. **Not checked here.**
    pub fn resolution(&self, stream: PositionStream, axis: Axis) -> Option<&Resolved<i64>> {
        match (stream, axis) {
            (PositionStream::Commanded, Axis::X) => self.commanded_resolution_x.as_ref(),
            (PositionStream::Commanded, Axis::Y) => self.commanded_resolution_y.as_ref(),
            (PositionStream::Actual, Axis::X) => self.actual_resolution_x.as_ref(),
            (PositionStream::Actual, Axis::Y) => self.actual_resolution_y.as_ref(),
            _ => None,
        }
    }

    /// Whether the axis is mirrored: the user's value, else **off** with the origin [`Origin::Defaulted`] (the files carry no flip attribute, decision D28-5).
    pub fn flip(&self, axis: Axis) -> Option<&Resolved<bool>> {
        match axis {
            Axis::X => Some(&self.flip_x),
            Axis::Y => Some(&self.flip_y),
            _ => None,
        }
    }
}

/// The scanner's X and Y: the user's overrides over the file's values (`parameters`, `None` for a laser with no snapshot). **A value that neither gives is absent**, and nothing is refused here.
pub fn resolve_xy_calibration(
    parameters: Option<&LaserParameters>,
    overrides: &CorrectionOverride,
) -> XyCalibration {
    let flip = |set: Option<bool>| match set {
        Some(value) => Resolved::new(value, Some(Origin::Overridden)),
        None => Resolved::new(false, Some(Origin::Defaulted)),
    };
    XyCalibration {
        field_size_x_mm: resolve(
            overrides.field_size_x_mm,
            parameters.and_then(|p| number(&p.scanner.field_size_x)),
            || file_origin(parameters, "scanner.field_size_x"),
        ),
        field_size_y_mm: resolve(
            overrides.field_size_y_mm,
            parameters.and_then(|p| number(&p.scanner.field_size_y)),
            || file_origin(parameters, "scanner.field_size_y"),
        ),
        offset_x_mm: resolve(
            overrides.offset_x_mm,
            parameters.and_then(|p| number(&p.scanner.offset_x)),
            || file_origin(parameters, "scanner.offset_x"),
        ),
        offset_y_mm: resolve(
            overrides.offset_y_mm,
            parameters.and_then(|p| number(&p.scanner.offset_y)),
            || file_origin(parameters, "scanner.offset_y"),
        ),
        rotation_deg: resolve(
            overrides.rotation_deg,
            parameters.and_then(|p| number(&p.scanner.rotation)),
            || file_origin(parameters, "scanner.rotation"),
        ),
        commanded_resolution_x: resolve(
            overrides.commanded_bit_resolution_x,
            parameters.and_then(|p| p.galvo_x.commanded_bit_resolution),
            || file_origin(parameters, "galvo_x.commanded_bit_resolution"),
        ),
        commanded_resolution_y: resolve(
            overrides.commanded_bit_resolution_y,
            parameters.and_then(|p| p.galvo_y.commanded_bit_resolution),
            || file_origin(parameters, "galvo_y.commanded_bit_resolution"),
        ),
        actual_resolution_x: resolve(
            overrides.actual_bit_resolution_x,
            parameters.and_then(|p| p.galvo_x.actual_bit_resolution),
            || file_origin(parameters, "galvo_x.actual_bit_resolution"),
        ),
        actual_resolution_y: resolve(
            overrides.actual_bit_resolution_y,
            parameters.and_then(|p| p.galvo_y.actual_bit_resolution),
            || file_origin(parameters, "galvo_y.actual_bit_resolution"),
        ),
        flip_x: flip(overrides.flip_x),
        flip_y: flip(overrides.flip_y),
    }
}

/// What is wrong with the numbers a correction needs.
// open-domain: the checks grow with the kinds that are served, and a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CalibrationProblem {
    /// A value that the kind needs is given by neither the user nor the file. `name` is the name in the parameter snapshot.
    Missing { name: &'static str },
    /// A value is not a finite number.
    NotFinite { name: &'static str, value: f64 },
    /// A bit resolution is outside `1..=32`.
    ResolutionOutOfRange { name: &'static str, resolution: i64 },
}

impl fmt::Display for CalibrationProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CalibrationProblem::Missing { name } => {
                write!(
                    f,
                    "{name} is needed and neither the user nor the file gives it"
                )
            }
            CalibrationProblem::NotFinite { name, value } => {
                write!(f, "{name} must be finite, got {value}")
            }
            CalibrationProblem::ResolutionOutOfRange { name, resolution } => write!(
                f,
                "{name} {resolution} is outside {MIN_BIT_RESOLUTION}..={MAX_BIT_RESOLUTION}"
            ),
        }
    }
}

/// Why a laser cannot be corrected. **A failure is typed and is never a panic and never a silent fallback to an uncorrected result.**
// open-domain: the reasons grow with the kinds and with the grid (L3c), and a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CorrectionUnavailable {
    /// This version of the library does not serve the kind (decision D28-2): the caller runs its own path.
    NotSupported(CorrectionKind),
    /// The numbers that the kind needs are missing or unusable.
    BadCalibration(CalibrationProblem),
    /// The caller gives codes for neither stream, so there is nothing to correct (Vision refuses a laser with no position stream in the same way).
    NoPositionStream,
    /// A BitsGrid correction cannot be made because its grid cannot be used: the reason says why (a grid that is missing, unreadable, of the wrong shape, not repairable, or refused by the corrector's
    /// lookup). **The caller decides what this means for the laser**: Vision runs the Identity conversion instead and says so.
    Grid(GridUnusable),
    /// The laser is not recorded in the layer.
    LaserNotInLayer,
    /// The selection keeps only laser-on or only laser-off rows, and the laser has no state channel in the layer to say which they are.
    FilterNeedsState,
    /// None of the streams asked for has both its X and its Y rows after the selection (a laser without position channels, or a selection that keeps nothing): Vision drops such a laser.
    NoPositionRows,
}

impl fmt::Display for CorrectionUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CorrectionUnavailable::NoPositionStream => {
                write!(
                    f,
                    "no position stream is given, so there is nothing to correct"
                )
            }
            CorrectionUnavailable::NotSupported(kind) => {
                write!(
                    f,
                    "the {} correction is not supported by the library",
                    kind.name()
                )
            }
            CorrectionUnavailable::BadCalibration(problem) => {
                write!(f, "the calibration cannot be used: {problem}")
            }
            CorrectionUnavailable::Grid(reason) => {
                write!(f, "the bits grid cannot be made: {reason}")
            }
            CorrectionUnavailable::LaserNotInLayer => f.write_str("the laser is not recorded in the layer"),
            CorrectionUnavailable::FilterNeedsState => f.write_str(
                "the selection keeps laser-on or laser-off rows and the laser has no state channel in the layer",
            ),
            CorrectionUnavailable::NoPositionRows => f.write_str(
                "none of the streams asked for has its X and Y rows after the selection",
            ),
        }
    }
}

impl std::error::Error for CorrectionUnavailable {}

/// Something the caller should know about how the inputs were worked out. Not a refusal.
// open-domain: the findings grow with the phases, and a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CorrectionFinding {
    /// A series is converted at the width of its stored type, which is narrower than the calibrated resolution (the rule Vision's reader applies to legacy files).
    NarrowerDataset {
        stream: PositionStream,
        axis: Axis,
        stored: u32,
        calibrated: i64,
    },
    /// The caller gives no codes for a stream, so it took the resolution of the other one on each axis, and the common resolution is that stream's own (the mirror rule, which Vision's reader
    /// applies; see the module documentation).
    AbsentStreamMirrored { absent: PositionStream },
}

/// The resolution of one position series: what the calibration says, what is stored, and the resolution it is converted at.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesDepth {
    calibrated: Resolved<i64>,
    stored: Option<u32>,
    effective: u32,
    mirrored: bool,
}

impl SeriesDepth {
    /// The calibrated bit resolution, with its origin. **For a stream that is not given** ([`SeriesDepth::mirrored`]) it is the other stream's.
    pub fn calibrated(&self) -> &Resolved<i64> {
        &self.calibrated
    }

    /// Whether the caller gives no codes for this stream, so that its resolution is the other stream's (the mirror rule).
    pub fn mirrored(&self) -> bool {
        self.mirrored
    }

    /// The width of the stored type, if the laser has the channel.
    pub fn stored(&self) -> Option<u32> {
        self.stored
    }

    /// The resolution the series is converted at: the calibrated one, or the stored width when that is narrower.
    pub fn effective(&self) -> u32 {
        self.effective
    }
}

/// What one axis needs: its field size and offset, the resolution of its two streams and the common resolution they are brought to.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct AxisInputs {
    field_size_mm: Option<Resolved<f64>>,
    offset_mm: Resolved<f64>,
    commanded: SeriesDepth,
    actual: SeriesDepth,
    common_target: u32,
}

impl AxisInputs {
    /// The field size, in millimetres. Present for Identity; for BitsGrid it is given only if the user or the file has one (BitsGrid ignores it).
    pub fn field_size_mm(&self) -> Option<&Resolved<f64>> {
        self.field_size_mm.as_ref()
    }

    /// The scanner offset, in millimetres.
    pub fn offset_mm(&self) -> &Resolved<f64> {
        &self.offset_mm
    }

    /// The resolution of a stream.
    pub fn depth(&self, stream: PositionStream) -> &SeriesDepth {
        match stream {
            PositionStream::Commanded => &self.commanded,
            PositionStream::Actual => &self.actual,
        }
    }

    /// The common resolution of the axis: the larger of the two streams' working resolutions.
    pub fn common_target(&self) -> u32 {
        self.common_target
    }
}

/// The inputs of the correction of one laser, resolved and checked for the kind that was asked for.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectionInputs {
    kind: CorrectionKind,
    x: AxisInputs,
    y: AxisInputs,
    rotation_deg: Option<Resolved<f64>>,
    flip_x: Resolved<bool>,
    flip_y: Resolved<bool>,
    findings: Vec<CorrectionFinding>,
}

impl CorrectionInputs {
    /// The kind these inputs were checked for.
    pub fn kind(&self) -> CorrectionKind {
        self.kind
    }

    /// The inputs of an axis; `None` for Z, which this is not about.
    pub fn axis(&self, axis: Axis) -> Option<&AxisInputs> {
        match axis {
            Axis::X => Some(&self.x),
            Axis::Y => Some(&self.y),
            _ => None,
        }
    }

    /// The rotation, in degrees. Present for Identity; for BitsGrid only if the user or the file has one (BitsGrid ignores it).
    pub fn rotation_deg(&self) -> Option<&Resolved<f64>> {
        self.rotation_deg.as_ref()
    }

    /// Whether an axis is mirrored.
    pub fn flip(&self, axis: Axis) -> Option<&Resolved<bool>> {
        match axis {
            Axis::X => Some(&self.flip_x),
            Axis::Y => Some(&self.flip_y),
            _ => None,
        }
    }

    /// What the caller should know about how the inputs were worked out.
    pub fn findings(&self) -> &[CorrectionFinding] {
        &self.findings
    }
}

fn missing(name: &'static str) -> CorrectionUnavailable {
    CorrectionUnavailable::BadCalibration(CalibrationProblem::Missing { name })
}

/// A number of the calibration: **a number that is there must be finite, whatever the kind** (Vision validates the scanner's parameters when it builds any pipeline, so a BitsGrid refuses a field size
/// that is not finite although its lookup does not use it); a number that is not there is refused only if the kind needs it, and otherwise stays absent.
fn needed_number(
    name: &'static str,
    resolved: Option<&Resolved<f64>>,
    required: bool,
) -> Result<Option<Resolved<f64>>, CorrectionUnavailable> {
    match resolved {
        None if required => Err(missing(name)),
        None => Ok(None),
        Some(r) if !r.value().is_finite() => Err(CorrectionUnavailable::BadCalibration(
            CalibrationProblem::NotFinite {
                name,
                value: r.value(),
            },
        )),
        Some(r) => Ok(Some(r.clone())),
    }
}

fn series_depth(
    name: &'static str,
    calibrated: Option<&Resolved<i64>>,
    stream: PositionStream,
    axis: Axis,
    widths: &StoredXyWidths,
    findings: &mut Vec<CorrectionFinding>,
) -> Result<SeriesDepth, CorrectionUnavailable> {
    let calibrated = calibrated.ok_or_else(|| missing(name))?;
    let value = calibrated.value();
    if !(MIN_BIT_RESOLUTION..=MAX_BIT_RESOLUTION).contains(&value) {
        return Err(CorrectionUnavailable::BadCalibration(
            CalibrationProblem::ResolutionOutOfRange {
                name,
                resolution: value,
            },
        ));
    }
    let stored = widths.width(stream, axis);
    let effective = match stored {
        Some(width) if i64::from(width) < value => {
            findings.push(CorrectionFinding::NarrowerDataset {
                stream,
                axis,
                stored: width,
                calibrated: value,
            });
            width
        }
        // the range check above makes the cast exact
        _ => value as u32,
    };
    Ok(SeriesDepth {
        calibrated: calibrated.clone(),
        stored,
        effective,
        mirrored: false,
    })
}

/// The two streams of one axis, and the mirror rule: a stream that is not given takes the resolution of the one that is.
fn stream_pair(
    commanded: Option<SeriesDepth>,
    actual: Option<SeriesDepth>,
    axis: Axis,
    widths: &StoredXyWidths,
) -> Result<(SeriesDepth, SeriesDepth), CorrectionUnavailable> {
    let mirror = |stream: PositionStream, real: &SeriesDepth| SeriesDepth {
        calibrated: real.calibrated.clone(),
        stored: widths.width(stream, axis),
        effective: real.effective,
        mirrored: true,
    };
    match (commanded, actual) {
        (Some(c), Some(a)) => Ok((c, a)),
        (Some(c), None) => {
            let a = mirror(PositionStream::Actual, &c);
            Ok((c, a))
        }
        (None, Some(a)) => {
            let c = mirror(PositionStream::Commanded, &a);
            Ok((c, a))
        }
        (None, None) => Err(CorrectionUnavailable::NoPositionStream),
    }
}

/// The inputs of the correction of one laser for the kind the caller asked for: the numbers resolved, **checked in Vision's order** (the field sizes, the offsets, the rotation, then the bit
/// resolutions), and the narrower-dataset rule and the common resolution applied. **No call to the corrector.** `parameters` is the laser's snapshot (`None` for a laser with none) and `widths` the
/// stored width of its position datasets in the layer.
pub fn resolve_correction_inputs(
    parameters: Option<&LaserParameters>,
    widths: &StoredXyWidths,
    overrides: &CorrectionOverride,
    assumptions: &CorrectionAssumptions,
) -> Result<CorrectionInputs, CorrectionUnavailable> {
    let kind = assumptions.kind();
    if !kind.is_supported() {
        return Err(CorrectionUnavailable::NotSupported(kind));
    }
    let streams = assumptions.streams();
    // Vision refuses a laser with no position stream before it looks at the calibration
    if !streams.has(PositionStream::Commanded) && !streams.has(PositionStream::Actual) {
        return Err(CorrectionUnavailable::NoPositionStream);
    }
    let identity = kind == CorrectionKind::Identity;
    let cal = resolve_xy_calibration(parameters, overrides);

    // Vision's order: the field sizes (Identity), the offsets, the rotation (Identity)
    let field_x = needed_number("scanner.field_size_x", cal.field_size_mm(Axis::X), identity)?;
    let field_y = needed_number("scanner.field_size_y", cal.field_size_mm(Axis::Y), identity)?;
    let offset_x = needed_number("scanner.offset_x", cal.offset_mm(Axis::X), true)?;
    let offset_y = needed_number("scanner.offset_y", cal.offset_mm(Axis::Y), true)?;
    let rotation = needed_number("scanner.rotation", cal.rotation_deg(), identity)?;

    // the bit resolutions of the streams that are given, then the narrower-dataset rule; a stream that is not given is not looked at here
    let mut findings = Vec::new();
    let mut depth = |name: &'static str, stream: PositionStream, axis: Axis| {
        if !streams.has(stream) {
            return Ok(None);
        }
        series_depth(
            name,
            cal.resolution(stream, axis),
            stream,
            axis,
            widths,
            &mut findings,
        )
        .map(Some)
    };
    let commanded_x = depth(
        "galvo_x.commanded_bit_resolution",
        PositionStream::Commanded,
        Axis::X,
    )?;
    let commanded_y = depth(
        "galvo_y.commanded_bit_resolution",
        PositionStream::Commanded,
        Axis::Y,
    )?;
    let actual_x = depth(
        "galvo_x.actual_bit_resolution",
        PositionStream::Actual,
        Axis::X,
    )?;
    let actual_y = depth(
        "galvo_y.actual_bit_resolution",
        PositionStream::Actual,
        Axis::Y,
    )?;
    // the mirror rule: the stream that is not given takes the other one's resolution, so the common resolution is the given stream's own
    let (commanded_x, actual_x) = stream_pair(commanded_x, actual_x, Axis::X, widths)?;
    let (commanded_y, actual_y) = stream_pair(commanded_y, actual_y, Axis::Y, widths)?;
    for stream in [PositionStream::Commanded, PositionStream::Actual] {
        if !streams.has(stream) {
            findings.push(CorrectionFinding::AbsentStreamMirrored { absent: stream });
        }
    }

    let axis_inputs = |field: Option<Resolved<f64>>,
                       offset: Option<Resolved<f64>>,
                       commanded: SeriesDepth,
                       actual: SeriesDepth| {
        let common_target = commanded.effective.max(actual.effective);
        AxisInputs {
            field_size_mm: field,
            // the offset is always needed, so it is always present here
            offset_mm: offset.expect("the offset was required above"),
            commanded,
            actual,
            common_target,
        }
    };
    Ok(CorrectionInputs {
        kind,
        x: axis_inputs(field_x, offset_x, commanded_x, actual_x),
        y: axis_inputs(field_y, offset_y, commanded_y, actual_y),
        rotation_deg: rotation,
        flip_x: cal.flip(Axis::X).expect("X has a flip").clone(),
        flip_y: cal.flip(Axis::Y).expect("Y has a flip").clone(),
        findings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_log_model::{ChannelDType, ChannelKey, ClockClass, NumericType, Quantity};

    /// A laser as the March miniature records it: a 600 mm field, offsets (-87.5, 23.5), no rotation, 20 bits everywhere.
    fn march() -> LaserParameters {
        let mut p = LaserParameters::new();
        let mm = |v: f64| Some(Quantity::from_file(v, Some("mm")));
        p.scanner.field_size_x = mm(600.0);
        p.scanner.field_size_y = mm(600.0);
        p.scanner.offset_x = mm(-87.5);
        p.scanner.offset_y = mm(23.5);
        p.scanner.rotation = Some(Quantity::from_file(0.0, Some("deg")));
        for galvo in [&mut p.galvo_x, &mut p.galvo_y] {
            galvo.commanded_bit_resolution = Some(20);
            galvo.actual_bit_resolution = Some(20);
        }
        p
    }

    fn identity() -> CorrectionAssumptions {
        CorrectionAssumptions::new(CorrectionKind::Identity)
    }

    fn bits_grid() -> CorrectionAssumptions {
        CorrectionAssumptions::new(CorrectionKind::BitsGrid)
    }

    fn none() -> CorrectionOverride {
        CorrectionOverride::new()
    }

    fn widths() -> StoredXyWidths {
        StoredXyWidths::new(Some(32), Some(32), Some(32), Some(32))
    }

    fn problem(result: Result<CorrectionInputs, CorrectionUnavailable>) -> CalibrationProblem {
        match result {
            Err(CorrectionUnavailable::BadCalibration(p)) => p,
            other => panic!("expected a calibration problem, got {other:?}"),
        }
    }

    #[test]
    fn the_users_override_replaces_the_files_value_and_says_so() {
        let ovr = none()
            .with_field_size_x_mm(500.0)
            .with_commanded_bit_resolution_y(16);
        let c = resolve_xy_calibration(Some(&march()), &ovr);
        let field = c.field_size_mm(Axis::X).expect("overridden");
        assert_eq!(
            (field.value(), field.origin()),
            (500.0, Some(&Origin::Overridden))
        );
        // the other axis is the file's own value, as recorded
        let other = c.field_size_mm(Axis::Y).expect("the file has it");
        assert_eq!((other.value(), other.origin()), (600.0, None));
        let commanded = c
            .resolution(PositionStream::Commanded, Axis::Y)
            .expect("overridden");
        assert_eq!(
            (commanded.value(), commanded.origin()),
            (16, Some(&Origin::Overridden))
        );
        assert_eq!(
            c.resolution(PositionStream::Actual, Axis::Y)
                .map(Resolved::value),
            Some(20)
        );
        // Z is not this module's
        assert_eq!(c.field_size_mm(Axis::Z), None);
        assert_eq!(c.flip(Axis::Z), None);
    }

    #[test]
    fn a_value_that_neither_gives_is_absent_and_a_flip_that_nobody_set_is_off_by_default() {
        let c = resolve_xy_calibration(None, &none());
        assert_eq!(c.field_size_mm(Axis::X), None);
        assert_eq!(c.offset_mm(Axis::Y), None);
        assert_eq!(c.rotation_deg(), None);
        assert_eq!(c.resolution(PositionStream::Actual, Axis::X), None);
        let flip = c.flip(Axis::X).expect("a flip is always resolved");
        assert_eq!(
            (flip.value(), flip.origin()),
            (false, Some(&Origin::Defaulted))
        );
        // a flip the user set is theirs, whether on or off
        let c = resolve_xy_calibration(None, &none().with_flip_x(true).with_flip_y(false));
        assert_eq!(
            c.flip(Axis::X).map(|f| (f.value(), f.origin())),
            Some((true, Some(&Origin::Overridden)))
        );
        assert_eq!(
            c.flip(Axis::Y).map(|f| (f.value(), f.origin())),
            Some((false, Some(&Origin::Overridden)))
        );
    }

    #[test]
    fn a_kind_the_first_version_does_not_serve_is_not_supported_and_never_falls_back() {
        for kind in [CorrectionKind::Grid, CorrectionKind::Geometric] {
            assert!(!kind.is_supported());
            let result = resolve_correction_inputs(
                Some(&march()),
                &widths(),
                &none(),
                &CorrectionAssumptions::new(kind),
            );
            assert_eq!(result, Err(CorrectionUnavailable::NotSupported(kind)));
        }
        assert!(CorrectionKind::Identity.is_supported() && CorrectionKind::BitsGrid.is_supported());
        assert_eq!(
            CorrectionUnavailable::NotSupported(CorrectionKind::Grid).to_string(),
            "the grid correction is not supported by the library"
        );
    }

    #[test]
    fn identity_needs_every_number_and_resolves_them_with_their_origins() {
        let inputs = resolve_correction_inputs(Some(&march()), &widths(), &none(), &identity())
            .expect("complete");
        assert_eq!(inputs.kind(), CorrectionKind::Identity);
        let x = inputs.axis(Axis::X).expect("X");
        assert_eq!(x.field_size_mm().map(Resolved::value), Some(600.0));
        assert_eq!(x.offset_mm().value(), -87.5);
        assert_eq!(
            inputs.axis(Axis::Y).map(|a| a.offset_mm().value()),
            Some(23.5)
        );
        assert_eq!(inputs.rotation_deg().map(Resolved::value), Some(0.0));
        assert_eq!(x.depth(PositionStream::Commanded).effective(), 20);
        assert_eq!(x.common_target(), 20);
        assert_eq!(inputs.flip(Axis::X).map(Resolved::value), Some(false));
        assert!(inputs.findings().is_empty());
        assert_eq!(inputs.axis(Axis::Z), None);
    }

    #[test]
    fn bits_grid_ignores_the_field_size_and_the_rotation_but_needs_the_offsets_and_the_resolutions()
    {
        let mut p = march();
        p.scanner.field_size_x = None;
        p.scanner.field_size_y = None;
        p.scanner.rotation = None;
        let inputs = resolve_correction_inputs(Some(&p), &widths(), &none(), &bits_grid())
            .expect("a bits grid needs neither");
        assert_eq!(inputs.axis(Axis::X).and_then(|a| a.field_size_mm()), None);
        assert_eq!(inputs.rotation_deg(), None);
        assert_eq!(
            inputs.axis(Axis::Y).map(|a| a.offset_mm().value()),
            Some(23.5)
        );
        // without an offset it cannot be corrected, and the name is the snapshot's
        p.scanner.offset_x = None;
        assert_eq!(
            problem(resolve_correction_inputs(
                Some(&p),
                &widths(),
                &none(),
                &bits_grid()
            )),
            CalibrationProblem::Missing {
                name: "scanner.offset_x"
            }
        );
    }

    #[test]
    fn identity_without_a_number_it_needs_says_which() {
        let mut p = march();
        p.scanner.field_size_y = None;
        assert_eq!(
            problem(resolve_correction_inputs(
                Some(&p),
                &widths(),
                &none(),
                &identity()
            )),
            CalibrationProblem::Missing {
                name: "scanner.field_size_y"
            }
        );
        let mut p = march();
        p.scanner.rotation = None;
        assert_eq!(
            problem(resolve_correction_inputs(
                Some(&p),
                &widths(),
                &none(),
                &identity()
            )),
            CalibrationProblem::Missing {
                name: "scanner.rotation"
            }
        );
        // an override fills a gap in the file
        let ovr = none().with_rotation_deg(0.0);
        assert!(resolve_correction_inputs(Some(&p), &widths(), &ovr, &identity()).is_ok());
    }

    #[test]
    fn a_number_that_is_not_finite_is_refused_in_visions_order_and_a_field_size_of_zero_is_not() {
        // the field size comes before the offset: both are bad, and the field size is the one named
        let ovr = none()
            .with_offset_x_mm(f64::INFINITY)
            .with_field_size_y_mm(f64::NAN);
        let p = problem(resolve_correction_inputs(
            Some(&march()),
            &widths(),
            &ovr,
            &identity(),
        ));
        match p {
            CalibrationProblem::NotFinite { name, value } => {
                assert_eq!(name, "scanner.field_size_y");
                assert!(value.is_nan());
            }
            other => panic!("{other:?}"),
        }
        let ovr = none().with_offset_x_mm(f64::INFINITY);
        assert!(matches!(
            problem(resolve_correction_inputs(
                Some(&march()),
                &widths(),
                &ovr,
                &identity()
            )),
            CalibrationProblem::NotFinite {
                name: "scanner.offset_x",
                ..
            }
        ));
        // a bits grid does not need a field size or a rotation, but one that is there must be finite: Vision validates the scanner's parameters for every pipeline (the oracle's vectors, xy_bitsgrid.json,
        // record the refusal), so the lookup that ignores them still refuses them
        let ovr = none().with_field_size_x_mm(f64::NAN);
        assert!(matches!(
            problem(resolve_correction_inputs(
                Some(&march()),
                &widths(),
                &ovr,
                &bits_grid()
            )),
            CalibrationProblem::NotFinite {
                name: "scanner.field_size_x",
                ..
            }
        ));
        let ovr = none().with_rotation_deg(f64::INFINITY);
        assert!(matches!(
            problem(resolve_correction_inputs(
                Some(&march()),
                &widths(),
                &ovr,
                &bits_grid()
            )),
            CalibrationProblem::NotFinite {
                name: "scanner.rotation",
                ..
            }
        ));
        // zero is a degenerate, harmless field size, as in Vision
        let ovr = none().with_field_size_x_mm(0.0);
        assert!(resolve_correction_inputs(Some(&march()), &widths(), &ovr, &identity()).is_ok());
    }

    #[test]
    fn a_bit_resolution_outside_one_to_thirty_two_is_refused_and_a_missing_one_is_named() {
        for bad in [0_i64, 33, -4] {
            let ovr = none().with_actual_bit_resolution_x(bad);
            assert_eq!(
                problem(resolve_correction_inputs(
                    Some(&march()),
                    &widths(),
                    &ovr,
                    &identity()
                )),
                CalibrationProblem::ResolutionOutOfRange {
                    name: "galvo_x.actual_bit_resolution",
                    resolution: bad
                }
            );
        }
        let mut p = march();
        p.galvo_y.commanded_bit_resolution = None;
        assert_eq!(
            problem(resolve_correction_inputs(
                Some(&p),
                &widths(),
                &none(),
                &identity()
            )),
            CalibrationProblem::Missing {
                name: "galvo_y.commanded_bit_resolution"
            }
        );
        assert_eq!(
            CalibrationProblem::ResolutionOutOfRange {
                name: "galvo_x.actual_bit_resolution",
                resolution: 33
            }
            .to_string(),
            "galvo_x.actual_bit_resolution 33 is outside 1..=32"
        );
    }

    #[test]
    fn a_dataset_stored_narrower_than_the_calibration_is_converted_at_its_width_and_the_result_says_so(
    ) {
        // the commanded X is stored as 16 bits while the calibration says 20: converted at 16
        let w = StoredXyWidths::new(Some(16), Some(32), Some(32), Some(32));
        let inputs =
            resolve_correction_inputs(Some(&march()), &w, &none(), &identity()).expect("ok");
        let x = inputs.axis(Axis::X).expect("X");
        let depth = x.depth(PositionStream::Commanded);
        assert_eq!(
            (
                depth.calibrated().value(),
                depth.stored(),
                depth.effective()
            ),
            (20, Some(16), 16)
        );
        assert_eq!(
            inputs.findings(),
            [CorrectionFinding::NarrowerDataset {
                stream: PositionStream::Commanded,
                axis: Axis::X,
                stored: 16,
                calibrated: 20
            }]
        );
        // a stored width that is wider, equal or unknown changes nothing
        let w = StoredXyWidths::new(Some(32), None, Some(20), None);
        let inputs =
            resolve_correction_inputs(Some(&march()), &w, &none(), &identity()).expect("ok");
        assert!(inputs.findings().is_empty());
        assert_eq!(
            inputs
                .axis(Axis::Y)
                .map(|a| a.depth(PositionStream::Actual).effective()),
            Some(20)
        );
    }

    #[test]
    fn the_common_resolution_of_an_axis_is_the_larger_of_its_two_streams_and_the_axes_are_independent(
    ) {
        let mut p = march();
        p.galvo_x.commanded_bit_resolution = Some(16);
        p.galvo_x.actual_bit_resolution = Some(20);
        p.galvo_y.commanded_bit_resolution = Some(18);
        p.galvo_y.actual_bit_resolution = Some(17);
        let inputs =
            resolve_correction_inputs(Some(&p), &widths(), &none(), &identity()).expect("ok");
        assert_eq!(
            inputs.axis(Axis::X).map(AxisInputs::common_target),
            Some(20)
        );
        assert_eq!(
            inputs.axis(Axis::Y).map(AxisInputs::common_target),
            Some(18)
        );
        // a narrower dataset lowers the working resolution that the maximum is taken over
        let w = StoredXyWidths::new(Some(32), Some(32), Some(12), Some(32));
        let inputs = resolve_correction_inputs(Some(&p), &w, &none(), &identity()).expect("ok");
        assert_eq!(
            inputs.axis(Axis::X).map(AxisInputs::common_target),
            Some(16)
        );
    }

    #[test]
    fn a_stream_that_is_not_given_takes_the_resolution_of_the_one_that_is_and_the_result_says_so() {
        // the commanded stream is calibrated at 16 and the actual one at 20: both given, the common resolution is 20 and the commanded stream is scaled up
        let mut p = march();
        for galvo in [&mut p.galvo_x, &mut p.galvo_y] {
            galvo.commanded_bit_resolution = Some(16);
            galvo.actual_bit_resolution = Some(20);
        }
        let both =
            resolve_correction_inputs(Some(&p), &widths(), &none(), &identity()).expect("ok");
        assert_eq!(both.axis(Axis::X).map(AxisInputs::common_target), Some(20));
        assert!(both.findings().is_empty());
        // only the commanded stream is given: the actual one takes its 16 and the common resolution is 16, on both axes
        let commanded_only = identity().with_streams(PositionStreams::new(true, false));
        let inputs =
            resolve_correction_inputs(Some(&p), &widths(), &none(), &commanded_only).expect("ok");
        for axis in [Axis::X, Axis::Y] {
            let a = inputs.axis(axis).expect("an axis");
            assert_eq!(a.common_target(), 16);
            assert!(!a.depth(PositionStream::Commanded).mirrored());
            let actual = a.depth(PositionStream::Actual);
            assert!(actual.mirrored());
            // it holds the commanded stream's resolution, not the calibrated 20 that the file gives it
            assert_eq!((actual.effective(), actual.calibrated().value()), (16, 16));
        }
        assert_eq!(
            inputs.findings(),
            [CorrectionFinding::AbsentStreamMirrored {
                absent: PositionStream::Actual
            }]
        );
        // and the other way round
        let actual_only = identity().with_streams(PositionStreams::new(false, true));
        let inputs =
            resolve_correction_inputs(Some(&p), &widths(), &none(), &actual_only).expect("ok");
        let x = inputs.axis(Axis::X).expect("X");
        assert_eq!(x.common_target(), 20);
        assert_eq!(x.depth(PositionStream::Commanded).effective(), 20);
        assert!(x.depth(PositionStream::Commanded).mirrored());
        assert_eq!(
            inputs.findings(),
            [CorrectionFinding::AbsentStreamMirrored {
                absent: PositionStream::Commanded
            }]
        );
    }

    #[test]
    fn a_stream_that_is_not_given_is_not_checked_and_the_narrower_rule_of_the_given_one_is_mirrored(
    ) {
        // the actual stream's calibration is missing on X and out of range on Y: nothing is refused when only the commanded stream is given
        let mut p = march();
        p.galvo_x.actual_bit_resolution = None;
        p.galvo_y.actual_bit_resolution = Some(99);
        let commanded_only = identity().with_streams(PositionStreams::new(true, false));
        assert!(resolve_correction_inputs(Some(&p), &widths(), &none(), &commanded_only).is_ok());
        // and the same values are refused when that stream is given, the missing one first (X is checked before Y)
        assert_eq!(
            problem(resolve_correction_inputs(
                Some(&p),
                &widths(),
                &none(),
                &identity()
            )),
            CalibrationProblem::Missing {
                name: "galvo_x.actual_bit_resolution"
            }
        );
        // a commanded stream stored narrower than its calibration is converted at its width, and the mirrored actual stream takes that width
        let w = StoredXyWidths::new(Some(16), Some(16), Some(32), Some(32));
        let inputs =
            resolve_correction_inputs(Some(&march()), &w, &none(), &commanded_only).expect("ok");
        let y = inputs.axis(Axis::Y).expect("Y");
        assert_eq!(y.common_target(), 16);
        assert_eq!(y.depth(PositionStream::Actual).effective(), 16);
        // the mirrored stream keeps its own stored width, which says nothing about the codes it does not have
        assert_eq!(y.depth(PositionStream::Actual).stored(), Some(32));
        assert_eq!(inputs.findings().len(), 3, "{:?}", inputs.findings());
        // the checks of the numbers do not depend on the streams
        let ovr = none().with_field_size_x_mm(f64::NAN);
        for streams in [
            PositionStreams::new(true, false),
            PositionStreams::new(false, true),
        ] {
            match resolve_correction_inputs(
                Some(&march()),
                &widths(),
                &ovr,
                &identity().with_streams(streams),
            ) {
                Err(CorrectionUnavailable::BadCalibration(CalibrationProblem::NotFinite {
                    name,
                    ..
                })) => assert_eq!(name, "scanner.field_size_x"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn with_no_stream_there_is_nothing_to_correct_and_it_is_said_before_the_numbers_are_looked_at()
    {
        let nothing = identity().with_streams(PositionStreams::new(false, false));
        // even a calibration that would be refused first is not looked at
        let ovr = none().with_field_size_x_mm(f64::NAN);
        for kind in [CorrectionKind::Identity, CorrectionKind::BitsGrid] {
            let assumptions =
                CorrectionAssumptions::new(kind).with_streams(PositionStreams::new(false, false));
            assert_eq!(
                resolve_correction_inputs(Some(&march()), &widths(), &ovr, &assumptions)
                    .expect_err("nothing to correct"),
                CorrectionUnavailable::NoPositionStream
            );
        }
        assert_eq!(
            CorrectionUnavailable::NoPositionStream.to_string(),
            "no position stream is given, so there is nothing to correct"
        );
        // a kind that is not served is refused as before, whatever the streams are
        let geometric =
            CorrectionAssumptions::new(CorrectionKind::Geometric).with_streams(nothing.streams());
        assert_eq!(
            resolve_correction_inputs(Some(&march()), &widths(), &none(), &geometric)
                .expect_err("not served"),
            CorrectionUnavailable::NotSupported(CorrectionKind::Geometric)
        );
        assert!(PositionStreams::both().has(PositionStream::Commanded));
        assert!(!PositionStreams::new(false, true).has(PositionStream::Commanded));
    }

    #[test]
    fn the_stored_width_of_an_x_or_y_channel_comes_from_its_type() {
        let channel = |kind: ChannelKind, number: NumericType| {
            ChannelDescriptor::new(
                ChannelKey::new(["p"]),
                kind,
                ClockClass::LaserSynchronous,
                ChannelDType::Numeric(number),
            )
        };
        let channels = vec![
            channel(
                ChannelKind::CommandedPosition { axis: Axis::X },
                NumericType::I32,
            ),
            channel(
                ChannelKind::CommandedPosition { axis: Axis::Y },
                NumericType::I16,
            ),
            channel(
                ChannelKind::ActualPosition { axis: Axis::X },
                NumericType::F32,
            ),
            // a Z channel is not X or Y
            channel(
                ChannelKind::ActualPosition { axis: Axis::Z },
                NumericType::I8,
            ),
        ];
        let w = StoredXyWidths::of_channels(&channels);
        assert_eq!(w, StoredXyWidths::new(Some(32), Some(16), Some(32), None));
        assert_eq!(w.width(PositionStream::Commanded, Axis::Y), Some(16));
        assert_eq!(w.width(PositionStream::Actual, Axis::Z), None);
        assert_eq!(StoredXyWidths::of_channels(&[]), StoredXyWidths::default());
    }

    #[test]
    fn a_request_compares_and_hashes_and_carries_what_it_was_given() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let laser = LaserKey::new("Laser_1", 1);
        let base = CorrectionRequest::new(LayerId(1), laser.clone(), identity());
        assert_eq!(base.layer(), LayerId(1));
        assert_eq!(base.laser(), &laser);
        assert!(base.overrides().is_empty());
        assert_eq!(base.assumptions().kind(), CorrectionKind::Identity);
        let with = base.clone().with_override(none().with_flip_x(true));
        assert_ne!(base, with);
        assert_eq!(with.overrides().flip_x, Some(true));
        let hash = |r: &CorrectionRequest| {
            let mut h = DefaultHasher::new();
            r.hash(&mut h);
            h.finish()
        };
        assert_eq!(hash(&base), hash(&base.clone()));
        assert_ne!(base, CorrectionRequest::new(LayerId(1), laser, bits_grid()));
    }

    #[test]
    fn the_unavailable_reasons_say_what_is_wrong_in_words() {
        let e = CorrectionUnavailable::BadCalibration(CalibrationProblem::Missing {
            name: "scanner.offset_x",
        });
        assert_eq!(e.to_string(), "the calibration cannot be used: scanner.offset_x is needed and neither the user nor the file gives it");
        let e = CorrectionUnavailable::BadCalibration(CalibrationProblem::NotFinite {
            name: "scanner.rotation",
            value: f64::NAN,
        });
        assert_eq!(
            e.to_string(),
            "the calibration cannot be used: scanner.rotation must be finite, got NaN"
        );
    }
}
