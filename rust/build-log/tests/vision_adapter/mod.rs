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

//! What Vision does with the library's reports, written once for the tests that run Vision's vectors on the miniatures (IP-27 phases 27D and 27F; decision D27-18).
//!
//! **Everything in this module is Vision's and not the library's**, and it is made here as the adapter of phase 27K will make it: Vision's defaults for a Z calibration, its
//! narrower-dataset rule, which lasers it keeps, how it reads a sample period whose unit the file does not state, and what it does with a laser whose Z cannot be converted. The library
//! reports each fact (an absent value, a stored width, a refusal) and decides none of them.
//!
//! A test names a miniature, a layer by its position, a selection and a Z override; [`kept_layer`] opens the file, chooses the rows of each laser once (27C), resolves the calibration (27D),
//! converts the Z codes to millimetres, and gives each laser Vision keeps with what a later stage needs.

#![allow(dead_code)] // each test that uses this module uses a part of it

use build_log::testing::miniature_path;
use build_log::{
    open, Axis, BuildSource, ChannelKind, ColumnRequest, CorrectionOverride, Equation,
    EquationKind, ErrorKind, GridRole, LaserKey, LaserParameters, LayerId, NativeIndex, Precision,
    Quantity, ReadContext, ReadSelection, StateRows, ZCalibrationOverride,
};
use build_log_conformance::vectors::{
    bits, digest_f64, exact_f64, exact_f64s, exact_opt_f64, head_and_tail, opt_i64, whole, words,
    Columns,
};
use build_log_processing::{
    convert_power, convert_z, correct_xy, resolve_xy_calibration, CalibrationProblem,
    CorrectedLaser, CorrectedXy, CorrectionAssumptions, CorrectionKind, CorrectionRequest,
    CorrectionUnavailable, GridAssumptions, GridAxes, GridBoundsOverride, GridDomain, GridUnusable,
    GridValueDomain, PositionRequest, PositionStream, PositionStreams, PowerConversion,
    PowerRequest, PowerUnavailable, SpotSeries, ZAssumptions, ZRequest, ZSeriesOutcome,
};
use serde_json::Value;

use build_log::{Shared, TimingOverride};
use build_log_processing::{
    resolve_timing, shift_series, timestamps, CardConvention, RecordedTiming, ShiftRefusal,
    TimingFallbacks, TimingResolution, UnknownUnitAs,
};

/// Vision's defaults for a Z calibration that the file and the user do not give (Vision's `CalibrationParams::default()`).
pub const VISION_FIELD_SIZE_Z_MM: f64 = 400.0;
pub const VISION_OFFSET_Z_MM: f64 = 0.0;
pub const VISION_BIT_RESOLUTION: i64 = 20;

/// What Vision answers where the file is silent about the Z: its defaults (400 mm, 0 mm, 20 bits) and **its narrower-dataset rule** (a series is converted at the width of its stored type when that is
/// smaller than the calibrated resolution). **These are Vision's numbers, which are the adapter's:** the library has none, and the accessor applies the rule where the caller says so.
pub fn vision_z_assumptions() -> ZAssumptions {
    ZAssumptions {
        field_size_mm: VISION_FIELD_SIZE_Z_MM,
        offset_mm: VISION_OFFSET_Z_MM,
        bit_resolution: VISION_BIT_RESOLUTION,
        narrow_to_stored_width: true,
    }
}

/// The request for a laser's whole position as Vision's reader makes it with `CorrectionMode::None` (the Identity correction): Vision's numbers for the Z and, added where neither the file nor the
/// user gives a value, for the X and Y; the case's selection and Z override.
pub fn vision_position_request(
    layer: LayerId,
    key: &LaserKey,
    parameters: Option<&LaserParameters>,
    selection: &ReadSelection,
    z_override: &ZCalibrationOverride,
) -> PositionRequest {
    PositionRequest::new(
        layer,
        key.clone(),
        CorrectionAssumptions::new(CorrectionKind::Identity),
        vision_z_assumptions(),
    )
    .with_selection(*selection)
    .with_override(vision_xy_override(&CorrectionOverride::new(), parameters))
    .with_z_override(z_override.clone())
}

/// Vision's reading of a sample period, in seconds. A period whose unit the file states is converted by it (V16 writes `10us`); **a number with no unit is read as Vision reads it: a value above
/// 0.001 is microseconds, a smaller one is already seconds** (V17 writes `10.0`).
pub fn vision_period_seconds(period: &Quantity) -> f64 {
    match period.unit.id.as_deref() {
        Some("s") => period.value,
        Some("ms") => period.value * 1e-3,
        Some("us") => period.value * 1e-6,
        Some("ns") => period.value * 1e-9,
        _ if period.value > 0.001 => period.value * 1e-6,
        _ => period.value,
    }
}

pub fn rows_of(text: &str) -> StateRows {
    match text {
        "all" => StateRows::All,
        "on" => StateRows::OnOnly,
        "off" => StateRows::OffOnly,
        other => panic!("rows is all, on or off, not {other:?}"),
    }
}

/// What the test reads of one laser: the channels of the laser in the layer, and the rows chosen for them.
struct Laser<'a> {
    source: &'a dyn BuildSource,
    layer: LayerId,
    key: LaserKey,
    channels: Vec<build_log::ChannelDescriptor>,
    rows: build_log::LaserRows,
}

impl Laser<'_> {
    /// The values of the channel of this kind at `f64` for the rows chosen, and the native index of each; `None` if the laser has no such channel.
    fn read(&self, kind: ChannelKind) -> Option<(Vec<f64>, NativeIndex)> {
        let channel = self.channels.iter().find(|c| c.kind == kind)?;
        let request = ColumnRequest::new(self.layer, Some(self.key.clone()), channel.key.clone())
            .with_precision(Precision::F64);
        let cut = self
            .source
            .read_rows(&request, &self.rows, &ReadContext::new())
            .unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        Some((
            cut.values.as_f64().expect("a read at f64").to_vec(),
            cut.native_index,
        ))
    }

    /// The length of a stream of positions: the shorter of its X and Y, when both have rows after the selection, and the native index of its rows.
    fn stream(&self, kind: fn(Axis) -> ChannelKind) -> Option<(usize, NativeIndex)> {
        let (x, index) = self.read(kind(Axis::X))?;
        let (y, _) = self.read(kind(Axis::Y))?;
        (!x.is_empty() && !y.is_empty()).then(|| (x.len().min(y.len()), index))
    }
}

/// A laser that Vision keeps, with its Z in millimetres.
pub struct KeptLaser {
    /// The position of the laser in the layer's list.
    pub index: usize,
    /// The file's own name of the laser (`Laser_1`), which Vision's messages use.
    pub name: String,
    /// How many rows Vision keeps: the shortest of the streams that were asked for.
    pub n: usize,
    /// The commanded Z in millimetres, `n` values (zeros where the laser has fewer codes).
    pub commanded_mm: Vec<f64>,
    /// The actual Z in millimetres, `n` values.
    pub actual_mm: Vec<f64>,
    /// The native index of each of the `n` kept rows.
    pub native_index: NativeIndex,
    /// What the file records for the laser's calibration, if it has a snapshot.
    pub parameters: Option<LaserParameters>,
    /// The sample period as the laser records it (the snapshot's, else its time axis's), whatever its unit.
    pub recorded_period: Option<Quantity>,
}

pub struct KeptLayer {
    pub layer_id: String,
    pub lasers: Vec<KeptLaser>,
}

/// A miniature's layer read with a selection, as Vision keeps it: **a laser is kept when a stream that was asked for has its X and Y rows**; a filter on a laser that has no state drops
/// that laser; **a laser whose Z cannot be converted is dropped whole, X and Y included, the commanded series being checked first**; and a Z series with fewer than `n` codes is zeros.
pub fn kept_layer(
    miniature: &str,
    position: usize,
    selection: &ReadSelection,
    z_override: &ZCalibrationOverride,
) -> KeptLayer {
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let source = opened.source();
    let layer = source.layers().expect("the layers")[position];
    let detail = source.layer_meta(layer).expect("the layer");
    let build = source.build().expect("the build");

    let mut lasers = Vec::new();
    for (index, found) in detail.lasers.iter().enumerate() {
        // the rows of the laser; a filter on a laser that has no state is refused, and Vision drops that laser
        let rows = match source.laser_rows(layer, &found.key, selection, &ReadContext::new()) {
            Ok(rows) => rows,
            Err(e) if matches!(e.kind(), ErrorKind::NotPresent { .. }) => continue,
            Err(e) => panic!("laser {}: {e}", found.key.number),
        };
        let laser = Laser {
            source,
            layer,
            key: found.key.clone(),
            channels: found.channels.clone(),
            rows,
        };
        // a laser is in the answer when a stream that was asked for has its X and Y rows, and n is the shortest of them
        let streams: Vec<(usize, NativeIndex)> = [
            laser.stream(|axis| ChannelKind::CommandedPosition { axis }),
            laser.stream(|axis| ChannelKind::ActualPosition { axis }),
        ]
        .into_iter()
        .flatten()
        .collect();
        let Some(n) = streams.iter().map(|(len, _)| *len).min() else {
            continue;
        };
        let native_index = streams[0].1.clone();

        // the library converts the Z (IP-28 phase L3e) from Vision's answers: its defaults and its narrower-dataset rule are `vision_z_assumptions`; the user's override is the case's
        let parameters = build.laser(&found.key).and_then(|l| l.parameters.as_ref());
        let request = ZRequest::new(layer, found.key.clone(), vision_z_assumptions())
            .with_selection(*selection)
            .with_z_override(z_override.clone());
        // Vision's decision: a laser whose Z cannot be converted is dropped whole, X and Y included (the accessor checks the commanded series first, and both whichever are read)
        let Ok(converted) =
            convert_z(source, &request, &ReadContext::new()).expect("a miniature reads")
        else {
            continue;
        };
        // Vision's length rule for a Z series: one with at least n samples is cut to n, a shorter or missing one is zeros
        let kept = |outcome: &ZSeriesOutcome| match outcome.samples() {
            Some(samples) if samples.len() >= n => samples.values()[..n].to_vec(),
            _ => vec![0.0; n],
        };
        lasers.push(KeptLaser {
            index,
            name: found.key.key.clone(),
            n,
            commanded_mm: kept(converted.commanded()),
            actual_mm: kept(converted.actual()),
            native_index,
            parameters: parameters.cloned(),
            recorded_period: parameters
                .and_then(|p| p.scanner_card.sample_period.clone())
                .or_else(|| found.entry.time_axis.period.clone()),
        });
    }
    KeptLayer {
        layer_id: format!("Layer_{layer}"),
        lasers,
    }
}

// ---------------------------------------------------------------- the correction of X and Y, as Vision's reader applies it (IP-28 phase L3b)

/// Vision's defaults for the X and Y calibration that neither the file nor the user gives (Vision's `CalibrationParams::default()`, and a rotation of 0 for a laser with no optical train).
pub const VISION_FIELD_SIZE_XY_MM: f64 = 400.0;
pub const VISION_OFFSET_XY_MM: f64 = 0.0;
pub const VISION_ROTATION_DEG: f64 = 0.0;

/// The user's override with Vision's defaults added where neither the user nor the file gives a value: **Vision's decision, made as the adapter of the correction will make it.** The library
/// reports an absent value as absent, and a correction needs every value it uses, so the adapter gives them.
pub fn vision_xy_override(
    user: &CorrectionOverride,
    parameters: Option<&LaserParameters>,
) -> CorrectionOverride {
    let cal = resolve_xy_calibration(parameters, user);
    let mut o = user.clone();
    if cal.field_size_mm(Axis::X).is_none() {
        o = o.with_field_size_x_mm(VISION_FIELD_SIZE_XY_MM);
    }
    if cal.field_size_mm(Axis::Y).is_none() {
        o = o.with_field_size_y_mm(VISION_FIELD_SIZE_XY_MM);
    }
    if cal.offset_mm(Axis::X).is_none() {
        o = o.with_offset_x_mm(VISION_OFFSET_XY_MM);
    }
    if cal.offset_mm(Axis::Y).is_none() {
        o = o.with_offset_y_mm(VISION_OFFSET_XY_MM);
    }
    if cal.rotation_deg().is_none() {
        o = o.with_rotation_deg(VISION_ROTATION_DEG);
    }
    if cal.resolution(PositionStream::Commanded, Axis::X).is_none() {
        o = o.with_commanded_bit_resolution_x(VISION_BIT_RESOLUTION);
    }
    if cal.resolution(PositionStream::Commanded, Axis::Y).is_none() {
        o = o.with_commanded_bit_resolution_y(VISION_BIT_RESOLUTION);
    }
    if cal.resolution(PositionStream::Actual, Axis::X).is_none() {
        o = o.with_actual_bit_resolution_x(VISION_BIT_RESOLUTION);
    }
    if cal.resolution(PositionStream::Actual, Axis::Y).is_none() {
        o = o.with_actual_bit_resolution_y(VISION_BIT_RESOLUTION);
    }
    o
}

/// A laser that Vision keeps, with its X and Y in millimetres: all four series, `n` values each.
pub struct KeptXyLaser {
    /// The position of the laser in the layer's list.
    pub index: usize,
    /// How many rows Vision keeps: the shortest of the streams that were read.
    pub n: usize,
    pub commanded_x: Vec<f64>,
    pub commanded_y: Vec<f64>,
    pub actual_x: Vec<f64>,
    pub actual_y: Vec<f64>,
}

pub struct KeptXyLayer {
    pub layer_id: String,
    pub lasers: Vec<KeptXyLaser>,
    /// What Vision's loader says when a laser's correction is not applied (**only those**; its notes on the selection and on a dropped laser are Vision's words about other things).
    pub warnings: Vec<String>,
}

/// Which correction Vision's reader is asked for: `CorrectionMode::None` (Identity) or `CorrectionMode::Grid` with a grid in the bits domain.
pub enum XyMode {
    Identity,
    /// `bounds` are the user's override of the forward domain (`GridDomainOverride`).
    BitsGrid {
        bounds: GridBoundsOverride,
    },
}

/// A miniature's layer corrected as Vision's reader does it with `CorrectionMode::None` (Identity); see [`kept_xy_layer_with`].
pub fn kept_xy_layer(
    miniature: &str,
    position: usize,
    selection: &ReadSelection,
    asked: PositionStreams,
    user: &CorrectionOverride,
) -> KeptXyLayer {
    kept_xy_layer_with(
        &XyMode::Identity,
        miniature,
        position,
        selection,
        asked,
        user,
    )
}

/// A request for the correction of a laser's X and Y: the kind, the streams asked for, the selection and the user's overrides with Vision's defaults added.
fn xy_request(
    layer: LayerId,
    key: &LaserKey,
    assumptions: CorrectionAssumptions,
    selection: &ReadSelection,
    filled: &CorrectionOverride,
) -> CorrectionRequest {
    CorrectionRequest::new(layer, key.clone(), assumptions)
        .with_selection(*selection)
        .with_override(filled.clone())
}

/// What the library says for a request. `Err` is an expected absence (the laser has no correction, and says why); a failure of a read is a panic, because a miniature reads.
fn ask_xy(
    source: &dyn BuildSource,
    request: &CorrectionRequest,
) -> Result<CorrectedLaser, CorrectionUnavailable> {
    correct_xy(source, request, None, &ReadContext::new()).expect("a miniature reads")
}

/// The identity correction of a laser, or `None` when it is refused (Vision drops the laser).
fn identity_xy(
    source: &dyn BuildSource,
    layer: LayerId,
    key: &LaserKey,
    selection: &ReadSelection,
    asked: PositionStreams,
    filled: &CorrectionOverride,
) -> Option<CorrectedLaser> {
    let assumptions = CorrectionAssumptions::new(CorrectionKind::Identity).with_streams(asked);
    ask_xy(
        source,
        &xy_request(layer, key, assumptions, selection, filled),
    )
    .ok()
}

/// Vision's words for a grid that cannot be used: **its reader returns no grid** (a missing dataset, a shape that differs, a grid the sanitiser cannot repair), and its pipeline then says there is no data; or
/// the corrector refuses the grid's shape and the pipeline says so in the corrector's words.
fn grid_not_applied_words(reason: &GridUnusable) -> String {
    match reason {
        GridUnusable::Refused { reason } => reason.clone(),
        GridUnusable::NotInBitsDomain { .. } => {
            panic!("a grid in the millimetre domain is not in the first version, and no miniature has one")
        }
        _ => "Grid correction mode selected but no correction data available".to_string(),
    }
}

/// **The BitsGrid correction of one laser as Vision's reader and layer reader build it**, with the library's accessor and **Vision's numbers, which are the adapter's**: the file's field sizes for the guess
/// (400 where the file records none) and X's actual resolution for the domain (20 where the file records none or one outside 1 to 32). A grid that cannot be used, or numbers that are not finite, **fall
/// back to the identity conversion with Vision's warning**; a resolution that is out of range drops the laser, with no warning of the correction, as Vision's conversion does.
#[allow(clippy::too_many_arguments)]
fn bits_grid_xy(
    source: &dyn BuildSource,
    layer: LayerId,
    key: &LaserKey,
    index: usize,
    parameters: Option<&LaserParameters>,
    selection: &ReadSelection,
    asked: PositionStreams,
    filled: &CorrectionOverride,
    bounds: GridBoundsOverride,
) -> (Option<CorrectedLaser>, Option<String>) {
    let empty = LaserParameters::new();
    let file = parameters.unwrap_or(&empty);
    let field_size = |recorded: &Option<Quantity>| {
        recorded
            .as_ref()
            .map_or(VISION_FIELD_SIZE_XY_MM, |q| q.value)
    };
    let domain_bits = file
        .galvo_x
        .actual_bit_resolution
        .and_then(|r| u32::try_from(r).ok())
        .filter(|r| (1..=32).contains(r))
        .unwrap_or(u32::try_from(VISION_BIT_RESOLUTION).expect("20"));
    let grid = GridAssumptions::new(
        GridValueDomain::GuessLikeVision {
            field_size_x_mm: field_size(&file.scanner.field_size_x),
            field_size_y_mm: field_size(&file.scanner.field_size_y),
        },
        GridRole::Inverse,
        GridAxes::FileAxis0IsX,
        GridDomain::SymmetricBits { bits: domain_bits },
    )
    .with_bounds(bounds);
    let fall_back = |why: String| {
        let warning = format!(
            "Laser {}: scanfield correction not applied — {why}. Falling back to uncorrected coordinates.",
            index + 1
        );
        (
            identity_xy(source, layer, key, selection, asked, filled),
            Some(warning),
        )
    };
    let assumptions = CorrectionAssumptions::new(CorrectionKind::BitsGrid)
        .with_streams(asked)
        .with_grid(grid);
    match ask_xy(
        source,
        &xy_request(layer, key, assumptions, selection, filled),
    ) {
        Ok(corrected) => (Some(corrected), None),
        // the library says why the grid cannot be made, and Vision falls back to the identity conversion
        Err(CorrectionUnavailable::Grid(reason)) => fall_back(grid_not_applied_words(&reason)),
        // the pipeline is refused for a number that is not finite, and the fall-back is refused too: the laser is dropped
        Err(CorrectionUnavailable::BadCalibration(CalibrationProblem::NotFinite {
            name,
            value,
        })) => {
            // Vision names the value as its own parameter
            let vision_name = match name {
                "scanner.rotation" => "rotation_deg",
                other => other.trim_start_matches("scanner."),
            };
            fall_back(format!(
                "invalid parameter: {vision_name} must be finite, got {value}"
            ))
        }
        // anything else (a resolution out of range, a laser with no rows): the laser is dropped, with no warning of the correction
        Err(_) => (None, None),
    }
}

/// A miniature's layer corrected as Vision's reader does it: **a laser is kept when a stream that was asked for has its X and Y rows**, and `n` is the shortest of the streams that have rows; a stream that
/// was not read is **NaN** in the answer, which is Vision's placeholder and not the library's (it leaves the stream absent); **a laser whose correction is refused is dropped whole**. Vision's defaults fill
/// what neither the file nor the user gives. The library's accessor does the reading and the correcting.
pub fn kept_xy_layer_with(
    mode: &XyMode,
    miniature: &str,
    position: usize,
    selection: &ReadSelection,
    asked: PositionStreams,
    user: &CorrectionOverride,
) -> KeptXyLayer {
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let source = opened.source();
    let layer = source.layers().expect("the layers")[position];
    let detail = source.layer_meta(layer).expect("the layer");
    let build = source.build().expect("the build");

    let mut lasers = Vec::new();
    let mut warnings = Vec::new();
    for (index, found) in detail.lasers.iter().enumerate() {
        let parameters = build.laser(&found.key).and_then(|l| l.parameters.as_ref());
        let filled = vision_xy_override(user, parameters);
        // Vision's decision: a laser whose correction is refused is dropped
        let (corrected, warning) = match mode {
            XyMode::Identity => (
                identity_xy(source, layer, &found.key, selection, asked, &filled),
                None,
            ),
            XyMode::BitsGrid { bounds } => bits_grid_xy(
                source, layer, &found.key, index, parameters, selection, asked, &filled, *bounds,
            ),
        };
        warnings.extend(warning);
        let Some(corrected) = corrected else {
            continue;
        };
        let n = corrected.n();
        // the stream that was not read is NaN, as Vision overwrites its placeholder
        let series = |stream: Option<&CorrectedXy>| match stream {
            Some(s) => (s.x_mm().to_vec(), s.y_mm().to_vec()),
            None => (vec![f64::NAN; n], vec![f64::NAN; n]),
        };
        let (commanded_x, commanded_y) = series(corrected.commanded());
        let (actual_x, actual_y) = series(corrected.actual());
        lasers.push(KeptXyLaser {
            index,
            n,
            commanded_x,
            commanded_y,
            actual_x,
            actual_y,
        });
    }
    KeptXyLayer {
        layer_id: format!("Layer_{layer}"),
        lasers,
        warnings,
    }
}

// ---------------------------------------------------------------- how the vectors of X and Y name their inputs and record their outputs (shared by the Identity and the BitsGrid tests)

/// The user's overrides of a file case.
pub fn xy_override_of(value: &Value) -> CorrectionOverride {
    let mut o = CorrectionOverride::new();
    if let Some(v) = exact_opt_f64(value, "field_size_x") {
        o = o.with_field_size_x_mm(v);
    }
    if let Some(v) = exact_opt_f64(value, "field_size_y") {
        o = o.with_field_size_y_mm(v);
    }
    if let Some(v) = exact_opt_f64(value, "offset_x") {
        o = o.with_offset_x_mm(v);
    }
    if let Some(v) = exact_opt_f64(value, "offset_y") {
        o = o.with_offset_y_mm(v);
    }
    if let Some(v) = exact_opt_f64(value, "scanner_rotation_deg") {
        o = o.with_rotation_deg(v);
    }
    if let Some(v) = opt_i64(&value["commanded_bit_res_x"]) {
        o = o.with_commanded_bit_resolution_x(v);
    }
    if let Some(v) = opt_i64(&value["commanded_bit_res_y"]) {
        o = o.with_commanded_bit_resolution_y(v);
    }
    if let Some(v) = opt_i64(&value["actual_bit_res_x"]) {
        o = o.with_actual_bit_resolution_x(v);
    }
    if let Some(v) = opt_i64(&value["actual_bit_res_y"]) {
        o = o.with_actual_bit_resolution_y(v);
    }
    if let Some(v) = value["flip_x"].as_bool() {
        o = o.with_flip_x(v);
    }
    if let Some(v) = value["flip_y"].as_bool() {
        o = o.with_flip_y(v);
    }
    o
}

/// The streams a file case reads.
pub fn xy_streams_of(text: &str) -> PositionStreams {
    match text {
        "both" => PositionStreams::both(),
        "commanded" => PositionStreams::new(true, false),
        "actual" => PositionStreams::new(false, true),
        other => panic!("channels is both, commanded or actual, not {other:?}"),
    }
}

/// The user's override of the forward domain in a file case (`grid_override`), where it has one.
pub fn xy_grid_bounds_of(value: &Value) -> GridBoundsOverride {
    GridBoundsOverride {
        x_min: exact_opt_f64(value, "forward_x_min"),
        x_max: exact_opt_f64(value, "forward_x_max"),
        y_min: exact_opt_f64(value, "forward_y_min"),
        y_max: exact_opt_f64(value, "forward_y_max"),
    }
}

/// What a file case records of a layer: its id, the lasers present and, for each laser and each of its four series, the count, a digest, the first and last values and, for a `samples` case, every
/// sample.
pub fn xy_columns(layer: &KeptXyLayer, samples: bool) -> Columns {
    let mut out = Columns::new();
    out.insert("layer_id".into(), words(&[&layer.layer_id]));
    let mut present: Vec<i64> = Vec::new();
    for laser in &layer.lasers {
        present.push(laser.index as i64);
        let p = format!("laser{}", laser.index);
        out.insert(format!("{p}_n"), whole(&[laser.n as i64]));
        for (column, values) in [
            ("cmd_x", &laser.commanded_x),
            ("cmd_y", &laser.commanded_y),
            ("act_x", &laser.actual_x),
            ("act_y", &laser.actual_y),
        ] {
            out.insert(format!("{p}_{column}_digest"), whole(&[digest_f64(values)]));
            let (head, tail) = head_and_tail(values);
            out.insert(format!("{p}_{column}_head"), bits(&head));
            out.insert(format!("{p}_{column}_tail"), bits(&tail));
            if samples {
                out.insert(format!("{p}_{column}"), bits(values));
            }
        }
    }
    out.insert("lasers_present".into(), whole(&present));
    out
}

// ---------------------------------------------------------------- the columns the kernel vectors record for a laser's spot (IP-27 phases 27I and 27J)

/// The six series of a laser's spot, by the names the vectors give them.
fn named_series<'a>(
    commanded: &'a SpotSeries,
    actual: &'a SpotSeries,
) -> [(&'static str, &'a Vec<f64>); 6] {
    [
        ("cmd_major", &commanded.major_radii_um),
        ("cmd_minor", &commanded.minor_radii_um),
        ("cmd_area", &commanded.areas_um2),
        ("act_major", &actual.major_radii_um),
        ("act_minor", &actual.minor_radii_um),
        ("act_area", &actual.areas_um2),
    ]
}

/// What the kernel vectors record for a laser that has a spot size: that it has one, the count, the angle, a digest of each series and the head and tail of three of them. Both the test that
/// takes a layer through the library piece by piece and the one that asks the accessor build the columns here, so the two are compared with the same vectors by the same words.
pub fn put_spot(
    out: &mut Columns,
    laser_index: usize,
    commanded: &SpotSeries,
    actual: &SpotSeries,
    axis_angle_deg: f64,
) {
    let p = format!("laser{laser_index}");
    out.insert(format!("{p}_has_spot_size"), whole(&[1]));
    out.insert(
        format!("{p}_n"),
        whole(&[commanded.major_radii_um.len() as i64]),
    );
    out.insert(format!("{p}_major_axis_angle_deg"), bits(&[axis_angle_deg]));
    let series = named_series(commanded, actual);
    for (name, values) in series {
        out.insert(format!("{p}_{name}_digest"), whole(&[digest_f64(values)]));
    }
    for (name, values) in series {
        if matches!(name, "cmd_major" | "act_major" | "act_area") {
            let (head, tail) = head_and_tail(values);
            out.insert(format!("{p}_{name}_head"), bits(&head));
            out.insert(format!("{p}_{name}_tail"), bits(&tail));
        }
    }
}

// ---------------------------------------------------------------- the time shift, as Vision applies it (IP-27 phase 27F)

/// Vision's answers where the file is silent about the timing (the same decisions as `rust/processing/tests/time_shift_vectors.rs` carries for the pure cases).
pub fn vision_fallbacks() -> TimingFallbacks {
    TimingFallbacks {
        sample_period_s: 1e-5,
        absent_offset_s: 0.0,
        unparsed_offset_s: 0.0,
        unknown_unit: UnknownUnitAs::Steps,
        unrecognised_protocol: CardConvention::OppositeToShifter,
    }
}

/// Vision's mirroring: a commanded override alone is also the actual offset.
pub fn vision_mirrored(user: &TimingOverride) -> TimingOverride {
    let mut mirrored = user.clone();
    if user.commanded_offset_steps.is_some() && user.actual_offset_steps.is_none() {
        mirrored.actual_offset_steps = user.commanded_offset_steps;
    }
    mirrored
}

/// The native sample period under a stride as Vision takes it: `(native x stride) / stride`, which is one unit in the last place off the plain period for some strides.
pub fn vision_native_period(native_s: f64, stride: u64) -> f64 {
    let stride = stride.max(1) as f64;
    (native_s * stride) / stride
}

/// What the library resolves for one laser's timing: what the file records, the native period as Vision reads it, and the user's overrides as Vision mirrors them.
pub fn timing_of(
    laser: &KeptLaser,
    period_s: Option<f64>,
    stride: u64,
    user: &TimingOverride,
) -> TimingResolution {
    let mut recorded = RecordedTiming::from_parameters(laser.parameters.as_ref());
    if let Some(period) = period_s {
        recorded = recorded.with_native_period_s(vision_native_period(period, stride));
    }
    resolve_timing(&recorded, &vision_mirrored(user), &vision_fallbacks())
}

/// The shifted Z of a laser in millimetres. A laser of fewer than two samples is not shifted (Vision's use case skips it).
fn shifted(
    timing: &TimingResolution,
    kind: ChannelKind,
    times: &[f64],
    values: &[f64],
) -> Vec<f64> {
    match shift_series(timing, &kind, times, values) {
        Ok(series) => series.into_values(),
        Err(ShiftRefusal::TooFewSamples { .. }) => values.to_vec(),
        Err(other) => panic!("{kind:?}: {other}"),
    }
}

/// A laser's timestamps and its Z after the time shift.
pub struct ShiftedLaser {
    /// The time of each kept row: origin 0 (Vision reads `Start_Time`, which no miniature has), the native index and the period of the file.
    pub times: Vec<f64>,
    /// The commanded Z in millimetres, shifted by the commanded offset.
    pub commanded: Vec<f64>,
    /// The actual Z in millimetres, shifted by the actual offset.
    pub actual: Vec<f64>,
}

/// A kept laser's Z, shifted as Vision's Tier 1 shifts it: its timestamps, its timing resolved from the file and the user's overrides, and each Z series by its own offset.
pub fn shift_laser(laser: &KeptLaser, stride: u64, user: &TimingOverride) -> ShiftedLaser {
    let period = laser.recorded_period.as_ref().map(vision_period_seconds);
    let first_n: Vec<u64> = laser.native_index.iter().take(laser.n).collect();
    let times = timestamps(
        &NativeIndex::Listed(Shared::new(first_n)),
        0.0,
        period.unwrap_or(1e-5),
    );
    let timing = timing_of(laser, period, stride, user);
    let commanded = shifted(
        &timing,
        ChannelKind::CommandedPosition { axis: Axis::Z },
        &times,
        &laser.commanded_mm,
    );
    let actual = shifted(
        &timing,
        ChannelKind::ActualPosition { axis: Axis::Z },
        &times,
        &laser.actual_mm,
    );
    ShiftedLaser {
        times,
        commanded,
        actual,
    }
}

// ---------------------------------------------------------------- the power, as Vision's loader reads it (IP-30 phase 30D)

/// The user's power calibration of a file case, as the conversion that Vision's loader applies for it. `{}` is none. **`linear` is a line**: Vision evaluates a user's linear override
/// directly, `slope x v + intercept`. **`polynomial` is an equation**: Vision evaluates a user's polynomial by Horner's method over ascending coefficients, named `c0`, `c1`, and so on.
pub fn power_override_of(value: &Value) -> Option<PowerConversion> {
    match value["algorithm"].as_str()? {
        "linear" => Some(PowerConversion::Line {
            slope: exact_f64(value, "slope"),
            intercept: exact_f64(value, "intercept"),
        }),
        "polynomial" => {
            let mut equation = Equation::new(EquationKind::Polynomial);
            for (index, coefficient) in exact_f64s(value, "coeffs").into_iter().enumerate() {
                equation = equation.with_constant(format!("c{index}"), coefficient);
            }
            Some(PowerConversion::Equation(equation))
        }
        other => panic!("the algorithm is linear or polynomial, not {other:?}"),
    }
}

/// The conversion that Vision's loader applies to a laser: **the user's calibration when there is one, else the file's own equation, else the volts as they are.** Vision's rules for a machine
/// serial (and their numbers) sit between the last two in Vision's chain and are **Vision's adapter's, not the library's and not a test's**: the serial of a miniature matches none of them, so
/// this chain is complete for the miniatures, and a miniature that did match one would show as a difference in the vectors.
pub fn vision_power_conversion(
    user: Option<&PowerConversion>,
    parameters: Option<&LaserParameters>,
) -> PowerConversion {
    if let Some(user) = user {
        return user.clone();
    }
    match parameters.and_then(|p| p.light_source.volts_to_watts.clone()) {
        Some(equation) => PowerConversion::Equation(equation),
        None => PowerConversion::Unchanged,
    }
}

/// A laser that Vision keeps, with its power.
pub struct KeptPowerLaser {
    /// The position of the laser in the layer's list.
    pub index: usize,
    /// How many rows Vision keeps (the position's `n`, which the power's length must equal).
    pub n: usize,
    /// Whether the power is usable: it is as long as the laser's position.
    pub available: bool,
    /// The power: the converted values when it is available, `NaN` in each of the `n` places when it is not (Vision's placeholder, not the library's).
    pub watts: Vec<f32>,
}

pub struct KeptPowerLayer {
    pub layer_id: String,
    pub lasers: Vec<KeptPowerLaser>,
}

/// A miniature's layer read for its power as Vision's loader reads it: **the lasers that Vision keeps are the position's** (so a laser whose Z cannot be converted is dropped whole), **a power of
/// any other length than the position's is unusable** (`NaN`, and not available), and so is a laser with no power channel or one that cannot be read. The library converts the power by the
/// conversion that [`vision_power_conversion`] gives.
pub fn kept_power_layer(
    miniature: &str,
    position: usize,
    selection: &ReadSelection,
    user: Option<&PowerConversion>,
) -> KeptPowerLayer {
    let kept = kept_layer(miniature, position, selection, &ZCalibrationOverride::new());
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let source = opened.source();
    let layer = source.layers().expect("the layers")[position];
    let detail = source.layer_meta(layer).expect("the layer");

    let mut lasers = Vec::new();
    for laser in &kept.lasers {
        let found = &detail.lasers[laser.index];
        let conversion = vision_power_conversion(user, laser.parameters.as_ref());
        let request =
            PowerRequest::new(layer, found.key.clone(), conversion).with_selection(*selection);
        let (available, watts) = match convert_power(source, &request, &ReadContext::new())
            .expect("a miniature reads")
        {
            Ok(power) if power.len() == laser.n => (true, power.into_parts().0),
            Ok(_) | Err(PowerUnavailable::NoChannel | PowerUnavailable::Unreadable { .. }) => {
                (false, vec![f32::NAN; laser.n])
            }
            // the conversions of a miniature are the file's or the user's, which the library accepts; anything else is a fault of the test
            Err(other) => panic!("laser {}: {other}", found.key.number),
        };
        lasers.push(KeptPowerLaser {
            index: laser.index,
            n: laser.n,
            available,
            watts,
        });
    }
    KeptPowerLayer {
        layer_id: format!("Layer_{layer}"),
        lasers,
    }
}
