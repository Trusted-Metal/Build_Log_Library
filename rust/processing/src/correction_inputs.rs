//! The inputs of the correction of X and Y for one laser (IP-28 phase L3a): the request, the numbers that the file and the user give with where each came from, and the typed reasons a laser cannot
//! be corrected.
//!
//! * **Layer:** Processing. It works on Model values only (the parameter snapshot, the channel descriptors and the user's overrides), so it runs without HDF5.
//! * **Requirement:** BL-PR-03 (provenance: every value says where it came from, and what cannot be served says why).
//!
//! # What is here, and what is not
//!
//! This is the **resolution of the inputs**, and **no call to the corrector**: the composition that turns codes into millimetres comes with L3b (Identity) and L3c (BitsGrid). Here the library
//! gathers, for one laser, the scanner's field sizes, offsets and rotation, the bit resolution of each position series, the flips and the width at which each dataset is stored, each with its
//! origin, and checks what the chosen kind needs.
//!
//! | Value | The order of the sources | Identity | BitsGrid |
//! |---|---|---|---|
//! | the **field size** of X and of Y (mm) | the user's override, then the file | needed | ignored |
//! | the **offset** of X and of Y (mm) | the user's override, then the file | needed | needed |
//! | the **rotation** (degrees) | the user's override, then the file | needed | ignored |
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
//! # What the checks are
//!
//! Vision's: a number that is not finite is refused, in the order field sizes, offsets, rotation; a field size of zero is not refused (a degenerate, harmless result). A bit resolution outside
//! `1..=32` is refused.

use std::fmt;

use build_log_model::{
    Axis, ChannelDescriptor, ChannelKind, CorrectionOverride, LaserKey, LaserParameters, LayerId,
    Origin, ReadSelection,
};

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

/// What the caller decides for a correction: **the kind it wants**. There is no request without it. (The grid's own meaning, its domain and axis order, joins it with the BitsGrid phase, L3c.)
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CorrectionAssumptions {
    kind: CorrectionKind,
}

impl CorrectionAssumptions {
    pub fn new(kind: CorrectionKind) -> Self {
        CorrectionAssumptions { kind }
    }

    /// The kind of correction asked for.
    pub fn kind(&self) -> CorrectionKind {
        self.kind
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
}

impl fmt::Display for CorrectionUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
}

/// The resolution of one position series: what the calibration says, what is stored, and the resolution it is converted at.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesDepth {
    calibrated: Resolved<i64>,
    stored: Option<u32>,
    effective: u32,
}

impl SeriesDepth {
    /// The calibrated bit resolution, with its origin.
    pub fn calibrated(&self) -> &Resolved<i64> {
        &self.calibrated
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

/// A number that the kind needs: present and finite. **A number the kind ignores is passed through as it is.**
fn needed_number(
    name: &'static str,
    resolved: Option<&Resolved<f64>>,
    required: bool,
) -> Result<Option<Resolved<f64>>, CorrectionUnavailable> {
    match resolved {
        None if required => Err(missing(name)),
        None => Ok(None),
        Some(r) if required && !r.value().is_finite() => Err(
            CorrectionUnavailable::BadCalibration(CalibrationProblem::NotFinite {
                name,
                value: r.value(),
            }),
        ),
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
    })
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
    let identity = kind == CorrectionKind::Identity;
    let cal = resolve_xy_calibration(parameters, overrides);

    // Vision's order: the field sizes (Identity), the offsets, the rotation (Identity)
    let field_x = needed_number("scanner.field_size_x", cal.field_size_mm(Axis::X), identity)?;
    let field_y = needed_number("scanner.field_size_y", cal.field_size_mm(Axis::Y), identity)?;
    let offset_x = needed_number("scanner.offset_x", cal.offset_mm(Axis::X), true)?;
    let offset_y = needed_number("scanner.offset_y", cal.offset_mm(Axis::Y), true)?;
    let rotation = needed_number("scanner.rotation", cal.rotation_deg(), identity)?;

    // the bit resolutions, then the narrower-dataset rule and the common resolution
    let mut findings = Vec::new();
    let mut depth = |name: &'static str, stream: PositionStream, axis: Axis| {
        series_depth(
            name,
            cal.resolution(stream, axis),
            stream,
            axis,
            widths,
            &mut findings,
        )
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
        // a bits grid ignores a field size that is not finite
        let ovr = none().with_field_size_x_mm(f64::NAN);
        assert!(resolve_correction_inputs(Some(&march()), &widths(), &ovr, &bits_grid()).is_ok());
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
