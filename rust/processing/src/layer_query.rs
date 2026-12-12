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

//! **A layer as a query asks for it, normalized** (`docs/query-and-payload-plan.md`, phase 2; decisions Q1, Q7 and Q8): each laser's commanded and actual X and Y on the plate in mm (`f32`),
//! corrected and lined up in time with its state; its power in W (`f32`); its state; and the time of each row (`f64` seconds from the layer's start). Every version reads the same.
//!
//! * **The profile decides what the file leaves open** (Q8, amending D27-18): [`Profile::vision`] is Vision's reader, written once. A laser's calibration is made from the file and the profile
//!   once per laser and kept; every value the profile supplied, and every fallback it took, is in the artifact's [`Provenance`].
//! * **The query cuts the work:** the streams it asks for, whether it wants power and state, and the rows (a stride, a state filter). What it does not ask for is not read.
//! * **The stages are the library's own, composed:** [`correct_xy`](crate::xy_access::correct_xy), [`shift_series`](crate::time_shift::shift_series) over
//!   [`resolve_timing`](crate::timing_offsets::resolve_timing), and [`convert_power`](crate::power_access::convert_power). The artifact equals what they give, narrowed to `f32` at the end.
//! * **Parallel inside the call:** the lasers of a layer, and each laser's commanded stream, actual stream and power, are tasks on rayon's pool (the caller's, if it installs one; otherwise the
//!   global pool). Nobody sizes anything: a layer has work for about six threads, and the rest of a pool serves other layers.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use build_log_model::{
    AvailabilityReport, Axis, BuildMeta, BuildOverview, BuildSource, CacheStats, ChannelDescriptor,
    ChannelKind, ColumnData, ColumnRequest, ColumnSource, CorrectionOverride, Error, EventColumns,
    EventRequest, GridData, GridDecision, GridInterpretation, GridNodes, GridRequest, GridRole,
    GridValues, ImageData, ImageRequest, LaserKey, LaserParameters, LaserRows, LayerDetail,
    LayerId, NativeIndex, Quantity, RawLaser, ReadContext, ReadSelection, Revision, SelectedColumn,
    Shared, TimingOverride, ValidationReport,
};
use rayon::prelude::*;

use crate::bits_grid::{
    BitsGridLookup, GridAssumptions, GridAxes, GridDomain, GridUnusable, GridValueDomain,
};
use crate::correction_inputs::{
    resolve_xy_calibration, CalibrationProblem, CorrectionAssumptions, CorrectionKind,
    CorrectionRequest, CorrectionUnavailable, PositionStream, PositionStreams,
};
use crate::power_access::{convert_power, PowerRequest};
use crate::power_conversion::PowerConversion;
use crate::time_shift::{shift_series, timestamps, ShiftRefusal};
use crate::timing_offsets::{
    resolve_timing, CardConvention, RecordedTiming, TimingFallbacks, TimingResolution,
    UnknownUnitAs,
};
use crate::xy_access::{correct_xy, CorrectedLaser};

/// The version of the artifact's layout: a field is added in a minor change, and nothing is removed or changes meaning without a new number.
pub const ARTIFACT_VERSION: u32 = 1;

// ---------------------------------------------------------------- the profile

/// Which reading of the file decides what the file leaves open: a named, versioned set of answers (decision Q8). It is a value, so it keys a cache.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Profile {
    name: &'static str,
    version: u32,
}

/// Vision's defaults for the X and Y calibration that neither the file nor the user gives (Vision's `CalibrationParams::default()`).
const VISION_FIELD_SIZE_MM: f64 = 400.0;
const VISION_OFFSET_MM: f64 = 0.0;
const VISION_ROTATION_DEG: f64 = 0.0;
const VISION_BIT_RESOLUTION: i64 = 20;
/// Vision's sample period where the file states none.
const VISION_PERIOD_S: f64 = 1e-5;

impl Profile {
    /// **Clearbox Vision's reader**: what `rust/build-log/tests/vision_adapter` checks against Vision's own vectors, made a value.
    ///
    /// * X and Y: the BitsGrid correction when the laser has an inverse grid, else the identity conversion; Vision's defaults (400 mm, 0 mm, 0°, 20 bits) where the file gives no value. The grid's
    ///   domain is Vision's guess from the forward grid (the file's field sizes, 400 where absent); **a file with no forward grid (V18) is taken as bits-domain**, which is what V18's writer
    ///   stores. A grid that cannot be used falls back to the identity conversion, as Vision does.
    /// * Time: the scanner card's period (a bare number above 0.001 is microseconds), 10 µs where absent; the offsets by Vision's fallbacks (an absent or unreadable offset is 0, an unknown unit
    ///   is steps, an unrecognised protocol is the SL2-100 convention).
    /// * Power: the file's volts-to-watts equation, else the volts as they are.
    pub fn vision() -> Profile {
        Profile {
            name: "vision",
            version: 1,
        }
    }

    pub fn name(&self) -> &str {
        self.name
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    /// Vision's answers where the file is silent about the timing.
    fn timing_fallbacks(&self) -> TimingFallbacks {
        TimingFallbacks {
            sample_period_s: VISION_PERIOD_S,
            absent_offset_s: 0.0,
            unparsed_offset_s: 0.0,
            unknown_unit: UnknownUnitAs::Steps,
            unrecognised_protocol: CardConvention::OppositeToShifter,
        }
    }

    /// Vision's reading of a sample period, in seconds: a stated unit converts it; a bare number above 0.001 is microseconds, a smaller one is seconds.
    fn period_s(&self, period: &Quantity) -> f64 {
        match period.unit.id.as_deref() {
            Some("s") => period.value,
            Some("ms") => period.value * 1e-3,
            Some("us") => period.value * 1e-6,
            Some("ns") => period.value * 1e-9,
            _ if period.value > 0.001 => period.value * 1e-6,
            _ => period.value,
        }
    }

    /// The override that fills what neither the file nor the user gives with Vision's defaults, and a note for each.
    fn xy_override(
        &self,
        parameters: Option<&LaserParameters>,
        notes: &mut Vec<String>,
    ) -> CorrectionOverride {
        let cal = resolve_xy_calibration(parameters, &CorrectionOverride::new());
        let mut o = CorrectionOverride::new();
        let mut note = |what: &str, value: String| {
            notes.push(format!(
                "{what}: {value} (the profile's default; the file gives none)"
            ))
        };
        if cal.field_size_mm(Axis::X).is_none() {
            o = o.with_field_size_x_mm(VISION_FIELD_SIZE_MM);
            note("field size X", format!("{VISION_FIELD_SIZE_MM} mm"));
        }
        if cal.field_size_mm(Axis::Y).is_none() {
            o = o.with_field_size_y_mm(VISION_FIELD_SIZE_MM);
            note("field size Y", format!("{VISION_FIELD_SIZE_MM} mm"));
        }
        if cal.offset_mm(Axis::X).is_none() {
            o = o.with_offset_x_mm(VISION_OFFSET_MM);
            note("offset X", format!("{VISION_OFFSET_MM} mm"));
        }
        if cal.offset_mm(Axis::Y).is_none() {
            o = o.with_offset_y_mm(VISION_OFFSET_MM);
            note("offset Y", format!("{VISION_OFFSET_MM} mm"));
        }
        if cal.rotation_deg().is_none() {
            o = o.with_rotation_deg(VISION_ROTATION_DEG);
            note("rotation", format!("{VISION_ROTATION_DEG} deg"));
        }
        for (stream, axis, set) in [
            (
                PositionStream::Commanded,
                Axis::X,
                CorrectionOverride::with_commanded_bit_resolution_x
                    as fn(CorrectionOverride, i64) -> CorrectionOverride,
            ),
            (
                PositionStream::Commanded,
                Axis::Y,
                CorrectionOverride::with_commanded_bit_resolution_y,
            ),
            (
                PositionStream::Actual,
                Axis::X,
                CorrectionOverride::with_actual_bit_resolution_x,
            ),
            (
                PositionStream::Actual,
                Axis::Y,
                CorrectionOverride::with_actual_bit_resolution_y,
            ),
        ] {
            if cal.resolution(stream, axis).is_none() {
                o = set(o, VISION_BIT_RESOLUTION);
                note(
                    &format!("{stream:?} bit resolution {axis:?}"),
                    format!("{VISION_BIT_RESOLUTION} bits"),
                );
            }
        }
        o
    }

    /// The grid's assumptions: **what the file records** of the inverse grid's meaning (decision Q9), else as Vision's reader makes them (its guess from the forward grid), else, with no forward
    /// grid to guess from, the bits convention, with a note. `None` when the file records the millimetre convention, which a bits grid does not serve.
    fn grid(
        &self,
        parameters: &LaserParameters,
        notes: &mut Vec<String>,
    ) -> Option<GridAssumptions> {
        let recorded = parameters
            .grids
            .iter()
            .find(|g| g.role == Some(GridRole::Inverse))
            .and_then(|g| match g.interpretation {
                GridInterpretation::Recorded(meaning) => Some(meaning),
                _ => None,
            });
        if let Some(meaning) = recorded {
            let how = match meaning.decided_by {
                GridDecision::VisionGuess {
                    forward_max_abs,
                    threshold,
                } => format!(
                    "decided by its writer with Vision's rule: the forward grid's largest value {forward_max_abs} against {threshold}"
                ),
                _ => "given by its writer".to_string(),
            };
            return match (meaning.nodes, meaning.values) {
                (GridNodes::GalvoCodes { bits }, GridValues::AbsoluteMm) => {
                    notes.push(format!(
                        "grid: galvo codes of {bits} bits to absolute mm, as the file records it ({how})"
                    ));
                    Some(GridAssumptions::new(
                        GridValueDomain::Bits,
                        GridRole::Inverse,
                        GridAxes::FileAxis0IsX,
                        GridDomain::SymmetricBits { bits },
                    ))
                }
                _ => {
                    notes.push(format!(
                        "correction: the identity conversion (the file records the grid in the millimetre convention, which is not served; {how})"
                    ));
                    None
                }
            };
        }
        let field = |q: &Option<Quantity>| q.as_ref().map_or(VISION_FIELD_SIZE_MM, |q| q.value);
        let bits = parameters
            .galvo_x
            .actual_bit_resolution
            .and_then(|r| u32::try_from(r).ok())
            .filter(|r| (1..=32).contains(r))
            .unwrap_or_else(|| {
                notes.push(format!(
                    "grid domain: {VISION_BIT_RESOLUTION} bits (the profile's default; the file gives no usable actual bit resolution for X)"
                ));
                VISION_BIT_RESOLUTION as u32
            });
        let has_forward = parameters
            .grids
            .iter()
            .any(|g| g.role == Some(GridRole::Forward));
        let values = if has_forward {
            GridValueDomain::GuessLikeVision {
                field_size_x_mm: field(&parameters.scanner.field_size_x),
                field_size_y_mm: field(&parameters.scanner.field_size_y),
            }
        } else {
            notes.push(
                "grid values: taken as bits-domain (the file records no meaning and has no forward grid to guess it from)".to_string(),
            );
            GridValueDomain::Bits
        };
        Some(GridAssumptions::new(
            values,
            GridRole::Inverse,
            GridAxes::FileAxis0IsX,
            GridDomain::SymmetricBits { bits },
        ))
    }

    /// The conversion of the laser's power: the file's equation, else the volts as they are.
    fn power(
        &self,
        parameters: Option<&LaserParameters>,
        notes: &mut Vec<String>,
    ) -> PowerConversion {
        match parameters.and_then(|p| p.light_source.volts_to_watts.clone()) {
            Some(equation) => PowerConversion::Equation(equation),
            None => {
                notes.push(
                    "power: in volts (the file gives no volts-to-watts equation)".to_string(),
                );
                PowerConversion::Unchanged
            }
        }
    }
}

// ---------------------------------------------------------------- the query

/// What a caller asks of a layer: which position streams, whether power and state, and which rows. A value: it compares and hashes, so it keys a cache.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LayerQuery {
    streams: PositionStreams,
    power: bool,
    state: bool,
    selection: ReadSelection,
}

impl Default for LayerQuery {
    fn default() -> Self {
        LayerQuery::new()
    }
}

impl LayerQuery {
    /// Both position streams, power and state, every row.
    pub fn new() -> Self {
        LayerQuery {
            streams: PositionStreams::both(),
            power: true,
            state: true,
            selection: ReadSelection::new(),
        }
    }

    /// Which position streams: commanded, actual, both or neither.
    pub fn with_streams(mut self, streams: PositionStreams) -> Self {
        self.streams = streams;
        self
    }

    /// Whether to give the power in W.
    pub fn with_power(mut self, power: bool) -> Self {
        self.power = power;
        self
    }

    /// Whether to give the state.
    pub fn with_state(mut self, state: bool) -> Self {
        self.state = state;
        self
    }

    /// The rows: a stride and a filter on the state.
    pub fn with_selection(mut self, selection: ReadSelection) -> Self {
        self.selection = selection;
        self
    }

    pub fn streams(&self) -> PositionStreams {
        self.streams
    }

    pub fn selection(&self) -> &ReadSelection {
        &self.selection
    }
}

// ---------------------------------------------------------------- the artifact

/// A stream's X and Y on the plate, in mm, lined up in time with the state.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PlateXy {
    pub x_mm: Shared<f32>,
    pub y_mm: Shared<f32>,
    /// How far the stream was shifted in time, in seconds (the shifter's convention).
    pub shift_s: f64,
}

/// What made a laser's columns: the profile, the correction that was applied, and every value the profile supplied or fallback it took, in words.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Provenance {
    pub artifact_version: u32,
    pub profile: Profile,
    /// The correction of X and Y that was applied; `None` when the laser has no positions.
    pub correction: Option<CorrectionKind>,
    pub notes: Vec<String>,
}

/// One laser of a layer, normalized: columns of `n` rows each, the rows the query kept.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LaserArtifact {
    pub laser: LaserKey,
    /// The rows of every column.
    pub n: usize,
    /// The sample period, in seconds, as the profile read it.
    pub period_s: f64,
    /// The native index of each row.
    pub rows: NativeIndex,
    /// The time of each row, in seconds from the layer's start (`f64`, decision Q7).
    pub time_s: Shared<f64>,
    pub commanded: Option<PlateXy>,
    pub actual: Option<PlateXy>,
    pub power_w: Option<Shared<f32>>,
    pub state: Option<Shared<u8>>,
    pub provenance: Provenance,
}

/// A layer, normalized: its lasers in the layer's order.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayerArtifact {
    pub layer: LayerId,
    pub lasers: Vec<LaserArtifact>,
}

// ---------------------------------------------------------------- the gate

/// The source as the reader's tasks use it. A source whose reads do not overlap ([`ColumnSource::reads_in_parallel`] is `false`: HDF5) is read **one call at a time** through a lock of the
/// reader's own, so its tasks queue once per call instead of handing HDF5's lock back and forth inside every call; their arithmetic stays parallel. A source whose reads overlap is called directly.
/// Every method of both traits is passed on, the defaulted ones too, so the source's own answers are the ones given.
struct Gate<'s> {
    inner: Held<'s>,
    lock: Option<Mutex<()>>,
}

/// The source, borrowed from its owner or owned by the reader.
enum Held<'s> {
    Borrowed(&'s dyn BuildSource),
    Owned(Arc<dyn BuildSource>),
}

impl<'s> Gate<'s> {
    fn new(inner: Held<'s>) -> Self {
        let parallel = match &inner {
            Held::Borrowed(s) => s.reads_in_parallel(),
            Held::Owned(s) => s.reads_in_parallel(),
        };
        Gate {
            inner,
            lock: (!parallel).then(|| Mutex::new(())),
        }
    }

    fn source(&self) -> &dyn BuildSource {
        match &self.inner {
            Held::Borrowed(s) => *s,
            Held::Owned(s) => s.as_ref(),
        }
    }

    fn pass<T>(&self, call: impl FnOnce(&dyn BuildSource) -> T) -> T {
        let _turn = self
            .lock
            .as_ref()
            .map(|l| l.lock().unwrap_or_else(|e| e.into_inner()));
        call(self.source())
    }
}

impl ColumnSource for Gate<'_> {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        self.pass(|s| s.read(request, context))
    }

    fn read_events(
        &self,
        request: &EventRequest,
        context: &ReadContext,
    ) -> Result<EventColumns, Error> {
        self.pass(|s| s.read_events(request, context))
    }

    fn read_image(
        &self,
        request: &ImageRequest,
        context: &ReadContext,
    ) -> Result<ImageData, Error> {
        self.pass(|s| s.read_image(request, context))
    }

    fn read_grid(&self, request: &GridRequest, context: &ReadContext) -> Result<GridData, Error> {
        self.pass(|s| s.read_grid(request, context))
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        self.source().cache_stats()
    }

    fn reads_in_parallel(&self) -> bool {
        self.source().reads_in_parallel()
    }
}

impl BuildSource for Gate<'_> {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.pass(|s| s.build())
    }

    fn revision(&self) -> Result<Revision, Error> {
        self.pass(|s| s.revision())
    }

    fn layers(&self) -> Result<Vec<LayerId>, Error> {
        self.pass(|s| s.layers())
    }

    fn lasers_in_layer(&self, layer: LayerId) -> Result<Vec<LaserKey>, Error> {
        self.pass(|s| s.lasers_in_layer(layer))
    }

    fn validate(&self) -> Result<Arc<ValidationReport>, Error> {
        self.pass(|s| s.validate())
    }

    fn availability(&self) -> Result<Arc<AvailabilityReport>, Error> {
        self.pass(|s| s.availability())
    }

    fn channels(&self, laser: &LaserKey) -> Result<Vec<ChannelDescriptor>, Error> {
        self.pass(|s| s.channels(laser))
    }

    fn read_raw_laser(
        &self,
        layer: LayerId,
        laser: &LaserKey,
        context: &ReadContext,
    ) -> Result<RawLaser, Error> {
        self.pass(|s| s.read_raw_laser(layer, laser, context))
    }

    fn laser_parameters(&self, laser: &LaserKey) -> Result<Option<LaserParameters>, Error> {
        self.pass(|s| s.laser_parameters(laser))
    }

    fn read_selected(
        &self,
        request: &ColumnRequest,
        selection: &ReadSelection,
        context: &ReadContext,
    ) -> Result<SelectedColumn, Error> {
        self.pass(|s| s.read_selected(request, selection, context))
    }

    fn laser_rows(
        &self,
        layer: LayerId,
        laser: &LaserKey,
        selection: &ReadSelection,
        context: &ReadContext,
    ) -> Result<LaserRows, Error> {
        self.pass(|s| s.laser_rows(layer, laser, selection, context))
    }

    fn read_rows(
        &self,
        request: &ColumnRequest,
        rows: &LaserRows,
        context: &ReadContext,
    ) -> Result<SelectedColumn, Error> {
        self.pass(|s| s.read_rows(request, rows, context))
    }

    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        self.pass(|s| s.overview())
    }

    fn layer_meta(&self, layer: LayerId) -> Result<Arc<LayerDetail>, Error> {
        self.pass(|s| s.layer_meta(layer))
    }
}

// ---------------------------------------------------------------- the reader

/// One position stream corrected, and the correction that was applied; `None` when it cannot be made.
type Stream = Option<(CorrectionKind, CorrectedLaser)>;

/// What the profile made of one laser's calibration: kept for every layer.
struct Calibration {
    parameters: Option<LaserParameters>,
    xy_override: CorrectionOverride,
    kind: CorrectionKind,
    lookup: Option<BitsGridLookup>,
    grid: Option<GridAssumptions>,
    period_s: f64,
    power: PowerConversion,
    notes: Vec<String>,
}

/// Reads normalized layers from a source under one profile. It keeps each laser's calibration (its parameters, its grid's lookup) after the first layer that needs it, so a layer costs only its own
/// data, and, within its budget, the layers it made: a layer asked for again with the same query is the same `Arc`. It is `Sync`: many threads can ask it for layers at once.
pub struct NormalizedReader<'s> {
    source: Gate<'s>,
    profile: Profile,
    calibrations: Mutex<BTreeMap<u32, Arc<Calibration>>>,
    kept: Mutex<Kept>,
    budget: u64,
}

/// The layers made, least recently used first out, within the reader's budget.
#[derive(Default)]
struct Kept {
    layers: HashMap<(LayerId, LayerQuery), (Arc<LayerArtifact>, u64, u64)>,
    bytes: u64,
    tick: u64,
}

impl LayerArtifact {
    /// The bytes its columns hold.
    pub fn bytes(&self) -> u64 {
        self.lasers
            .iter()
            .map(|l| {
                let xy = [&l.commanded, &l.actual].into_iter().flatten().count() * 8;
                let rows = match &l.rows {
                    NativeIndex::Strided { .. } => 0,
                    listed => listed.len() * 8,
                };
                (l.n * (8 + xy)
                    + l.power_w.as_ref().map_or(0, |p| p.len() * 4)
                    + l.state.as_ref().map_or(0, |s| s.len())
                    + rows) as u64
            })
            .sum()
    }
}

impl NormalizedReader<'static> {
    /// A reader that owns its source, for a caller that keeps the reader and not the file it was opened from (a binding to another language): `open(path)?.into_source()`.
    pub fn owning(source: Arc<dyn BuildSource>, profile: Profile) -> Self {
        NormalizedReader::over(Held::Owned(source), profile)
    }
}

impl<'s> NormalizedReader<'s> {
    /// A reader of a source its caller holds, which keeps no layer (each is made when asked for). See [`Self::with_budget`].
    pub fn new(source: &'s dyn BuildSource, profile: Profile) -> Self {
        NormalizedReader::over(Held::Borrowed(source), profile)
    }

    fn over(source: Held<'s>, profile: Profile) -> Self {
        NormalizedReader {
            source: Gate::new(source),
            profile,
            calibrations: Mutex::new(BTreeMap::new()),
            kept: Mutex::new(Kept::default()),
            budget: 0,
        }
    }

    /// Keeps the layers it makes, up to `bytes` of their columns, dropping the least recently used first. A layer larger than the budget is made and not kept.
    pub fn with_budget(mut self, bytes: u64) -> Self {
        self.budget = bytes;
        self
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// The source it reads, for what the normalized layer does not cover (the build's description, images, sensors). Reads through it are not gated.
    pub fn source(&self) -> &dyn BuildSource {
        self.source.source()
    }

    /// The layer as the query asks for it: the kept one if this reader made it before for the same query, else made now (and kept, if it fits the budget). A laser that has no rows in the layer
    /// is left out; one whose positions cannot be made keeps its power, state and time, with the reason in its notes. `Err` is a real failure: a layer the build does not hold, a corrupt file,
    /// a read that failed or was cancelled.
    pub fn layer(
        &self,
        layer: LayerId,
        query: &LayerQuery,
        context: &ReadContext,
    ) -> Result<Arc<LayerArtifact>, Error> {
        let key = (layer, query.clone());
        {
            let mut kept = self.kept();
            kept.tick += 1;
            let tick = kept.tick;
            if let Some((found, _, used)) = kept.layers.get_mut(&key) {
                *used = tick;
                return Ok(Arc::clone(found));
            }
        }
        let keys = self.source.lasers_in_layer(layer)?;
        let lasers: Vec<Option<LaserArtifact>> = keys
            .par_iter()
            .map(|key| self.laser(layer, key, query, context))
            .collect::<Result<_, Error>>()?;
        let made = Arc::new(LayerArtifact {
            layer,
            lasers: lasers.into_iter().flatten().collect(),
        });
        let bytes = made.bytes();
        if bytes <= self.budget {
            let mut kept = self.kept();
            while kept.bytes + bytes > self.budget {
                let Some(oldest) = kept
                    .layers
                    .iter()
                    .min_by_key(|(_, (_, _, used))| *used)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                if let Some((_, size, _)) = kept.layers.remove(&oldest) {
                    kept.bytes -= size;
                }
            }
            kept.tick += 1;
            let tick = kept.tick;
            if kept
                .layers
                .insert(key, (Arc::clone(&made), bytes, tick))
                .is_none()
            {
                kept.bytes += bytes;
            }
        }
        Ok(made)
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The laser's calibration under the profile, made the first time it is asked for.
    fn calibration(
        &self,
        key: &LaserKey,
        context: &ReadContext,
    ) -> Result<Arc<Calibration>, Error> {
        if let Some(found) = self.lock().get(&key.number) {
            return Ok(Arc::clone(found));
        }
        let parameters = self.source.laser_parameters(key)?;
        let mut notes = Vec::new();
        let xy_override = self.profile.xy_override(parameters.as_ref(), &mut notes);
        let (kind, lookup, grid) = match parameters
            .as_ref()
            .filter(|p| p.grids.iter().any(|g| g.role == Some(GridRole::Inverse)))
            .and_then(|p| Some((p, self.profile.grid(p, &mut notes)?)))
        {
            Some((p, grid)) => match BitsGridLookup::read(&self.source, key, p, &grid, context) {
                Ok(lookup) => (CorrectionKind::BitsGrid, Some(lookup), Some(grid)),
                Err(reason) => {
                    context.check_cancelled()?;
                    notes.push(format!(
                        "correction: the identity conversion (the grid cannot be used: {})",
                        unusable_words(&reason)
                    ));
                    (CorrectionKind::Identity, None, None)
                }
            },
            None => {
                if !notes.iter().any(|n| n.starts_with("correction:")) {
                    notes.push(
                        "correction: the identity conversion (the laser has no inverse grid)"
                            .to_string(),
                    );
                }
                (CorrectionKind::Identity, None, None)
            }
        };
        let period_s = match parameters
            .as_ref()
            .and_then(|p| p.scanner_card.sample_period.as_ref())
        {
            Some(period) => self.profile.period_s(period),
            None => {
                notes.push(format!(
                    "sample period: {VISION_PERIOD_S} s (the profile's default; the file gives none)"
                ));
                VISION_PERIOD_S
            }
        };
        let power = self.profile.power(parameters.as_ref(), &mut notes);
        let made = Arc::new(Calibration {
            parameters,
            xy_override,
            kind,
            lookup,
            grid,
            period_s,
            power,
            notes,
        });
        Ok(Arc::clone(self.lock().entry(key.number).or_insert(made)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<u32, Arc<Calibration>>> {
        self.calibrations.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One stream corrected, as the profile corrects it: the calibration's kind, falling back to the identity conversion for a number that is not finite (as Vision does).
    fn corrected(
        &self,
        (layer, key): (LayerId, &LaserKey),
        cal: &Calibration,
        stream: PositionStreams,
        selection: &ReadSelection,
        context: &ReadContext,
        notes: &mut Vec<String>,
    ) -> Result<Stream, Error> {
        let request = |kind: CorrectionKind| {
            let mut assumptions = CorrectionAssumptions::new(kind).with_streams(stream);
            if let (CorrectionKind::BitsGrid, Some(grid)) = (kind, &cal.grid) {
                assumptions = assumptions.with_grid(*grid);
            }
            CorrectionRequest::new(layer, key.clone(), assumptions)
                .with_selection(*selection)
                .with_override(cal.xy_override.clone())
        };
        match correct_xy(
            &self.source,
            &request(cal.kind),
            cal.lookup.as_ref(),
            context,
        )? {
            Ok(corrected) => Ok(Some((cal.kind, corrected))),
            Err(CorrectionUnavailable::BadCalibration(CalibrationProblem::NotFinite {
                name,
                value,
            })) if cal.kind == CorrectionKind::BitsGrid => {
                notes.push(format!(
                    "correction: the identity conversion ({name} is not finite: {value})"
                ));
                Ok(correct_xy(
                    &self.source,
                    &request(CorrectionKind::Identity),
                    None,
                    context,
                )?
                .ok()
                .map(|c| (CorrectionKind::Identity, c)))
            }
            Err(reason) => {
                notes.push(format!("positions: none ({reason:?})"));
                Ok(None)
            }
        }
    }

    fn laser(
        &self,
        layer: LayerId,
        key: &LaserKey,
        query: &LayerQuery,
        context: &ReadContext,
    ) -> Result<Option<LaserArtifact>, Error> {
        let cal = self.calibration(key, context)?;
        let selection = query.selection;
        let ask = |commanded: bool, actual: bool| -> Result<(Stream, Vec<String>), Error> {
            let mut notes = Vec::new();
            if !(commanded && query.streams.has(PositionStream::Commanded)
                || actual && query.streams.has(PositionStream::Actual))
            {
                return Ok((None, notes));
            }
            let found = self.corrected(
                (layer, key),
                &cal,
                PositionStreams::new(commanded, actual),
                &selection,
                context,
                &mut notes,
            )?;
            Ok((found, notes))
        };
        // the commanded stream, the actual stream and the power and state are independent tasks; the state is read for its rows even when it is not asked for
        let ((commanded, actual), (power, state)) = rayon::join(
            || rayon::join(|| ask(true, false), || ask(false, true)),
            || {
                rayon::join(
                    || -> Result<Option<(Vec<f32>, NativeIndex)>, Error> {
                        if !query.power {
                            return Ok(None);
                        }
                        let request = PowerRequest::new(layer, key.clone(), cal.power.clone())
                            .with_selection(selection);
                        Ok(convert_power(&self.source, &request, context)?
                            .ok()
                            .map(|p| p.into_parts()))
                    },
                    || self.state(layer, key, &selection, context),
                )
            },
        );
        let (commanded, mut notes_c) = commanded?;
        let (actual, notes_a) = actual?;
        let (power, state) = (power?, state?);

        // the rows: the shortest of the streams that were given (Vision's rule), else the state's, else the power's
        let streams_n = [&commanded, &actual]
            .into_iter()
            .flatten()
            .map(|(_, c)| c.n())
            .min();
        let rows = match (&state, &power) {
            (Some((_, rows)), _) | (None, Some((_, rows))) => rows.clone(),
            // a laser with neither state nor power: a stride's rows (a state filter needs the state)
            (None, None) => NativeIndex::Strided {
                step: selection.stride().max(1),
                len: streams_n.unwrap_or(0) as u64,
            },
        };
        let n = streams_n.unwrap_or(rows.len()).min(rows.len());
        if n == 0 {
            return Ok(None);
        }
        let rows = first(&rows, n);
        let time_s = timestamps(&rows, 0.0, cal.period_s);
        let timing = self.timing(&cal, selection.stride());

        let mut notes = cal.notes.clone();
        notes.append(&mut notes_c);
        notes.extend(notes_a);
        let correction = [&commanded, &actual]
            .into_iter()
            .flatten()
            .map(|(kind, _)| *kind)
            .next();
        let plate = |found: Stream, stream: PositionStream| -> Option<(Vec<f64>, Vec<f64>)> {
            let (_, corrected) = found?;
            let xy = match stream {
                PositionStream::Commanded => corrected.commanded()?,
                PositionStream::Actual => corrected.actual()?,
            };
            Some((xy.x_mm()[..n].to_vec(), xy.y_mm()[..n].to_vec()))
        };
        let (commanded, actual) = (
            plate(commanded, PositionStream::Commanded),
            plate(actual, PositionStream::Actual),
        );
        // the four series are shifted in parallel, each by its stream's offset
        let shift = |stream: PositionStream,
                     xy: Option<(Vec<f64>, Vec<f64>)>|
         -> (Option<PlateXy>, Vec<String>) {
            let Some((x, y)) = xy else {
                return (None, Vec::new());
            };
            let kind = |axis| match stream {
                PositionStream::Commanded => ChannelKind::CommandedPosition { axis },
                PositionStream::Actual => ChannelKind::ActualPosition { axis },
            };
            let ((x, note_x), (y, note_y)) = rayon::join(
                || shifted(&timing, &kind(Axis::X), &time_s, x),
                || shifted(&timing, &kind(Axis::Y), &time_s, y),
            );
            let offset = match stream {
                PositionStream::Commanded => timing.commanded(),
                PositionStream::Actual => timing.actual(),
            };
            let xy = PlateXy {
                x_mm: narrow(&x),
                y_mm: narrow(&y),
                shift_s: offset.seconds().value(),
            };
            (Some(xy), note_x.into_iter().chain(note_y).collect())
        };
        let ((commanded, notes_c), (actual, notes_a)) = rayon::join(
            || shift(PositionStream::Commanded, commanded),
            || shift(PositionStream::Actual, actual),
        );
        notes.extend(notes_c);
        notes.extend(notes_a);
        let power_w = power.and_then(|(watts, _)| {
            if watts.len() >= n {
                Some(Shared::new(watts[..n].to_vec()))
            } else {
                notes.push(format!(
                    "power: none (it has {} rows and the positions {n})",
                    watts.len()
                ));
                None
            }
        });
        let state = state
            .filter(|_| query.state)
            .map(|(s, _)| Shared::new(s[..n.min(s.len())].to_vec()));
        Ok(Some(LaserArtifact {
            laser: key.clone(),
            n,
            period_s: cal.period_s,
            rows,
            time_s: Shared::new(time_s),
            commanded,
            actual,
            power_w,
            state,
            provenance: Provenance {
                artifact_version: ARTIFACT_VERSION,
                profile: self.profile.clone(),
                correction,
                notes,
            },
        }))
    }

    /// The laser's state through the query's rows, and their native index; `None` for a laser with no state channel.
    fn state(
        &self,
        layer: LayerId,
        key: &LaserKey,
        selection: &ReadSelection,
        context: &ReadContext,
    ) -> Result<Option<(Vec<u8>, NativeIndex)>, Error> {
        let detail = self.source.layer_meta(layer)?;
        let Some(channel) = detail.laser(key).and_then(|l| {
            l.channels
                .iter()
                .find(|c| c.kind == ChannelKind::LaserState)
        }) else {
            return Ok(None);
        };
        let rows = self.source.laser_rows(layer, key, selection, context)?;
        let cut = self.source.read_rows(
            &ColumnRequest::new(layer, Some(key.clone()), channel.key.clone()),
            &rows,
            context,
        )?;
        Ok(match cut.values {
            ColumnData::U8(v) => Some((v.as_slice().to_vec(), cut.native_index)),
            _ => None,
        })
    }

    /// The laser's timing as the profile resolves it, for the query's stride (Vision's native period under a stride).
    fn timing(&self, cal: &Calibration, stride: u64) -> TimingResolution {
        let stride = stride.max(1) as f64;
        let recorded = RecordedTiming::from_parameters(cal.parameters.as_ref())
            .with_native_period_s((cal.period_s * stride) / stride);
        resolve_timing(
            &recorded,
            &TimingOverride::new(),
            &self.profile.timing_fallbacks(),
        )
    }
}

/// A series shifted by its stream's offset. A series too short to shift is left as it is (Vision skips it); any other refusal leaves it as it is too, and says why.
fn shifted(
    timing: &TimingResolution,
    kind: &ChannelKind,
    times: &[f64],
    values: Vec<f64>,
) -> (Vec<f64>, Option<String>) {
    match shift_series(timing, kind, times, &values) {
        Ok(series) => (series.into_values(), None),
        Err(ShiftRefusal::TooFewSamples { .. }) => (values, None),
        Err(other) => (values, Some(format!("{kind:?}: not shifted ({other})"))),
    }
}

/// The first `n` rows of a native index.
fn first(rows: &NativeIndex, n: usize) -> NativeIndex {
    match rows {
        NativeIndex::Strided { step, .. } => NativeIndex::Strided {
            step: *step,
            len: n as u64,
        },
        other => NativeIndex::Listed(Shared::new(other.iter().take(n).collect())),
    }
}

fn narrow(values: &[f64]) -> Shared<f32> {
    Shared::new(values.iter().map(|v| *v as f32).collect())
}

fn unusable_words(reason: &GridUnusable) -> String {
    format!("{reason:?}")
}
