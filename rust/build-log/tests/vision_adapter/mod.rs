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
    open, Axis, BuildSource, ChannelKind, ColumnRequest, CorrectionOverride, ErrorKind, LaserKey,
    LaserParameters, LayerId, NativeIndex, Precision, Quantity, ReadContext, ReadSelection,
    StateRows, ZCalibrationOverride,
};
use build_log_conformance::vectors::{bits, digest_f64, head_and_tail, whole, Columns};
use build_log_processing::{
    resolve_correction_inputs, resolve_xy_calibration, resolve_z_calibration,
    CorrectionAssumptions, CorrectionKind, PositionStream, PositionStreams, Resolved, SpotSeries,
    StoredWidths, StoredXyWidths, XyCorrection, ZConverter, ZSeries,
};

use build_log::{Shared, TimingOverride};
use build_log_processing::{
    resolve_timing, shift_series, timestamps, CardConvention, RecordedTiming, ShiftRefusal,
    TimingFallbacks, TimingResolution, UnknownUnitAs,
};

/// Vision's defaults for a Z calibration that the file and the user do not give (Vision's `CalibrationParams::default()`).
pub const VISION_FIELD_SIZE_Z_MM: f64 = 400.0;
pub const VISION_OFFSET_Z_MM: f64 = 0.0;
pub const VISION_BIT_RESOLUTION: i64 = 20;

/// Vision's narrower-dataset rule: a series is converted at the width of its stored type when that is smaller than the calibrated resolution (itself Vision's 20 when none is given).
pub fn vision_resolution(calibrated: Option<i64>, stored_width: Option<u32>) -> i64 {
    let calibrated = calibrated.unwrap_or(VISION_BIT_RESOLUTION);
    match stored_width {
        Some(width) if i64::from(width) < calibrated => i64::from(width),
        _ => calibrated,
    }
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

        // what the library reports: the user's override over the file's value, or nothing; and the stored width of each Z dataset
        let parameters = build.laser(&found.key).and_then(|l| l.parameters.as_ref());
        let calibration = resolve_z_calibration(parameters, z_override);
        let widths = StoredWidths::of_channels(&found.channels);
        // what Vision does with it: its defaults, its narrower-dataset rule, and the converter of each series
        let field_size = calibration
            .field_size_mm()
            .map_or(VISION_FIELD_SIZE_Z_MM, Resolved::value);
        let offset = calibration
            .offset_mm()
            .map_or(VISION_OFFSET_Z_MM, Resolved::value);
        let commanded = ZConverter::new(
            ZSeries::Commanded,
            field_size,
            offset,
            vision_resolution(
                calibration.commanded_resolution().map(Resolved::value),
                widths.commanded,
            ),
        );
        let actual = ZConverter::new(
            ZSeries::Actual,
            field_size,
            offset,
            vision_resolution(
                calibration.actual_resolution().map(Resolved::value),
                widths.actual,
            ),
        );
        // Vision's decision: a series that cannot be converted drops the whole laser, the commanded one being checked first
        let (Ok(commanded), Ok(actual)) = (commanded, actual) else {
            continue;
        };
        let convert = |kind: ChannelKind, converter: ZConverter| match laser.read(kind) {
            // a series with at least n codes is converted, cut to n; a shorter or missing one is zeros
            Some((codes, _)) if codes.len() >= n => {
                codes[..n].iter().map(|c| converter.to_mm(*c)).collect()
            }
            _ => vec![0.0; n],
        };
        lasers.push(KeptLaser {
            index,
            name: found.key.key.clone(),
            n,
            commanded_mm: convert(ChannelKind::CommandedPosition { axis: Axis::Z }, commanded),
            actual_mm: convert(ChannelKind::ActualPosition { axis: Axis::Z }, actual),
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
}

/// A miniature's layer corrected as Vision's reader does it with `CorrectionMode::None` (Identity): **a laser is kept when a stream that was asked for has its X and Y rows**, and `n` is the
/// shortest of the streams that have rows; a stream that was not read is **NaN** in the answer and takes the other stream's resolution before the common resolution is chosen (the mirror rule,
/// which the library applies from the streams it is told are given); **a laser whose correction is refused is dropped whole**. Vision's defaults fill what neither the file nor the user gives.
pub fn kept_xy_layer(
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
    for (index, found) in detail.lasers.iter().enumerate() {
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
        // the streams that were asked for and have their X and Y rows are the ones that are read
        let commanded_rows = asked
            .has(PositionStream::Commanded)
            .then(|| laser.stream(|axis| ChannelKind::CommandedPosition { axis }))
            .flatten();
        let actual_rows = asked
            .has(PositionStream::Actual)
            .then(|| laser.stream(|axis| ChannelKind::ActualPosition { axis }))
            .flatten();
        let Some(n) = [&commanded_rows, &actual_rows]
            .into_iter()
            .flatten()
            .map(|(len, _)| *len)
            .min()
        else {
            continue;
        };
        let present = PositionStreams::new(commanded_rows.is_some(), actual_rows.is_some());

        let parameters = build.laser(&found.key).and_then(|l| l.parameters.as_ref());
        let filled = vision_xy_override(user, parameters);
        let assumptions =
            CorrectionAssumptions::new(CorrectionKind::Identity).with_streams(present);
        let widths = StoredXyWidths::of_channels(&found.channels);
        // Vision's decision: a laser whose correction is refused is dropped
        let Ok(inputs) = resolve_correction_inputs(parameters, &widths, &filled, &assumptions)
        else {
            continue;
        };
        let Ok(correction) = XyCorrection::new(inputs) else {
            continue;
        };

        let codes = |kind: fn(Axis) -> ChannelKind, axis: Axis| -> Vec<f64> {
            let (mut values, _) = laser.read(kind(axis)).expect("a stream that has rows");
            values.truncate(n);
            values
        };
        let corrected =
            |is_present: bool, kind: fn(Axis) -> ChannelKind, stream: PositionStream| {
                if !is_present {
                    // the stream that was not read is NaN, as Vision overwrites its placeholder
                    return (vec![f64::NAN; n], vec![f64::NAN; n]);
                }
                correction
                    .correct(stream, &codes(kind, Axis::X), &codes(kind, Axis::Y))
                    .expect("equal lengths")
                    .into_parts()
            };
        let (commanded_x, commanded_y) = corrected(
            present.has(PositionStream::Commanded),
            |axis| ChannelKind::CommandedPosition { axis },
            PositionStream::Commanded,
        );
        let (actual_x, actual_y) = corrected(
            present.has(PositionStream::Actual),
            |axis| ChannelKind::ActualPosition { axis },
            PositionStream::Actual,
        );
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
    }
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
