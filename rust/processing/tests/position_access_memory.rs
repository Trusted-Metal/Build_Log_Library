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

//! The composite, [`laser_position`], on a build made in memory (IP-28 phase L3e; decisions D28-9, D28-10 and D28-15; requirement BL-PR-03).
//!
//! **Each test names a claim:** the composite gives what the two accessors give when they are called separately, and **on the same rows**; it **chooses the rows once**, so a selection that
//! filters on the laser's state reads the state once where two separate calls read it twice; each part has its own result, and a part that cannot be made does not take the other with it; and
//! what the two parts share (the layer, the laser, the state) fails or is absent for both.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use build_log_model::{
    Axis, BuildIdentity, BuildMeta, BuildSource, CancelToken, ChannelDType, ChannelDescriptor,
    ChannelKey, ChannelKind, ClockClass, ColumnData, ColumnRequest, ColumnSource, CorrectionGrid,
    CorrectionOverride, Dims, EnumLabels, Error, ErrorKind, GridData, GridRole, InMemorySource,
    LaserKey, LaserLayerMeta, LaserMeta, LaserParameters, LayerId, NumericType, Presence, Quantity,
    ReadContext, ReadSelection, Revision, Shared, StateRows, ZCalibrationOverride,
};
use build_log_processing::{
    convert_z, correct_xy, laser_position, BitsGridLookup, CorrectionAssumptions, CorrectionKind,
    CorrectionUnavailable, GridAssumptions, GridAxes, GridDomain, GridUnusable, GridValueDomain,
    LaserPosition, PositionRequest, PositionStreams, ZAssumptions, ZRefusal, ZSeriesAbsent,
    ZSeriesOutcome, ZUnavailable,
};

const LAYER: LayerId = LayerId(1);
const OTHER_LAYER: LayerId = LayerId(2);

fn first() -> LaserKey {
    LaserKey::new("Laser_1", 1)
}

fn second() -> LaserKey {
    LaserKey::new("Laser_2", 2)
}

fn q(value: f64, unit: &str) -> Option<Quantity> {
    Some(Quantity::from_file(value, Some(unit)))
}

/// A laser as the March miniature records it for X and Y (a 600 mm field, offsets (-87.5, 23.5), 20 bits, the two grids), with a Z of 80 mm, offset 2.5 mm, 20 and 18 bits.
fn parameters() -> LaserParameters {
    let mut p = LaserParameters::new();
    p.scanner.field_size_x = q(600.0, "mm");
    p.scanner.field_size_y = q(600.0, "mm");
    p.scanner.offset_x = q(-87.5, "mm");
    p.scanner.offset_y = q(23.5, "mm");
    p.scanner.rotation = q(0.0, "deg");
    for galvo in [&mut p.galvo_x, &mut p.galvo_y] {
        galvo.commanded_bit_resolution = Some(20);
        galvo.actual_bit_resolution = Some(20);
    }
    p.scanner.field_size_z = q(80.0, "mm");
    p.scanner.offset_z = q(2.5, "mm");
    p.galvo_z.commanded_bit_resolution = Some(20);
    p.galvo_z.actual_bit_resolution = Some(18);
    let extents = Dims::new(&[4, 4, 2]).expect("a shape");
    p.grids = vec![
        CorrectionGrid::new(
            "Correction_Data",
            Some(GridRole::Forward),
            NumericType::F64,
            extents.clone(),
        ),
        CorrectionGrid::new(
            "Inverse_Correction_Data",
            Some(GridRole::Inverse),
            NumericType::F64,
            extents,
        ),
    ];
    p
}

/// The nodes of a grid in the file's layout `(4, 4, 2)` over the 20-bit domain.
fn grid_data() -> GridData {
    let half = 524_287.5;
    let code = |i: usize| -half + i as f64 * (2.0 * half / 3.0);
    let mut values = Vec::new();
    for i in 0..4 {
        for j in 0..4 {
            values.push(code(i) / 1000.0);
            values.push(code(j) / 500.0);
        }
    }
    GridData::new(
        Dims::new(&[4, 4, 2]).expect("a shape"),
        ColumnData::F64(Shared::new(values)),
    )
    .expect("a grid")
}

/// What a laser has in layer 1: the rows of its four X/Y channels (one number for them all), of each Z channel and of the state (`None` for a channel it does not have), its snapshot and
/// whether the source holds its grids.
#[derive(Clone)]
struct Spec {
    state: Option<usize>,
    xy: Option<usize>,
    z_commanded: Option<usize>,
    z_actual: Option<usize>,
    parameters: Option<LaserParameters>,
    grids: bool,
}

impl Spec {
    fn of(n: usize) -> Spec {
        Spec {
            state: Some(n),
            xy: Some(n),
            z_commanded: Some(n),
            z_actual: Some(n),
            parameters: Some(parameters()),
            grids: true,
        }
    }
}

fn codes_of(name: &str, n: usize) -> Vec<i32> {
    let (start, slope) = match name {
        "x_cmd" => (100_000, 1_300),
        "y_cmd" => (-50_000, 900),
        "x_act" => (100_500, 1_250),
        "y_act" => (-49_500, 850),
        "z_cmd" => (1_000, 37),
        "z_act" => (1_300, 31),
        other => panic!("{other}"),
    };
    (0..n).map(|i| start + slope * i as i32).collect()
}

fn descriptor(name: &str, kind: ChannelKind, dtype: ChannelDType, n: usize) -> ChannelDescriptor {
    let mut d = ChannelDescriptor::new(
        ChannelKey::new([name]),
        kind,
        ClockClass::LaserSynchronous,
        dtype,
    );
    d.presence.insert(LAYER, Presence::from_count(n as u64));
    d
}

/// Whether the state of this build keeps row `i` when only laser-on rows are asked for: on, on, off, on, off, off, on, on, off, off, ...
fn is_on(i: usize) -> bool {
    i % 3 != 2 && i % 5 != 4
}

/// A source of two layers: `Laser_1` in layer 1 as `spec` says, and `Laser_2` in layer 2 only (so it is in the build and not in layer 1).
fn build(spec: &Spec) -> InMemorySource {
    let mut build = BuildMeta::new(BuildIdentity {
        build_id: Some("memory".into()),
        date: None,
        username: None,
        alloy: None,
        part_count: None,
        project_id: None,
        source_mcf_name: None,
        source_mcf_hash: None,
    });
    let mut source = InMemorySource::new();
    let mut laser = LaserMeta::new(first());
    laser.parameters = spec.parameters.clone();
    let rows = [spec.state, spec.xy, spec.z_commanded, spec.z_actual]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0);
    laser.layers.insert(
        LAYER,
        LaserLayerMeta::new(Presence::from_count(rows as u64)),
    );
    if let Some(n) = spec.state {
        laser.channels.push(descriptor(
            "state",
            ChannelKind::LaserState,
            ChannelDType::Enum {
                labels: EnumLabels::Unknown,
            },
            n,
        ));
        let state: Vec<u8> = (0..n).map(|i| u8::from(is_on(i))).collect();
        source.insert(
            LAYER,
            Some(first()),
            ChannelKey::new(["state"]),
            ColumnData::U8(Shared::new(state)),
        );
    }
    let channels = [
        (
            "x_cmd",
            ChannelKind::CommandedPosition { axis: Axis::X },
            spec.xy,
        ),
        (
            "y_cmd",
            ChannelKind::CommandedPosition { axis: Axis::Y },
            spec.xy,
        ),
        (
            "x_act",
            ChannelKind::ActualPosition { axis: Axis::X },
            spec.xy,
        ),
        (
            "y_act",
            ChannelKind::ActualPosition { axis: Axis::Y },
            spec.xy,
        ),
        (
            "z_cmd",
            ChannelKind::CommandedPosition { axis: Axis::Z },
            spec.z_commanded,
        ),
        (
            "z_act",
            ChannelKind::ActualPosition { axis: Axis::Z },
            spec.z_actual,
        ),
    ];
    for (name, kind, n) in channels {
        if let Some(n) = n {
            laser.channels.push(descriptor(
                name,
                kind,
                ChannelDType::Numeric(NumericType::I32),
                n,
            ));
            source.insert(
                LAYER,
                Some(first()),
                ChannelKey::new([name]),
                ColumnData::I32(Shared::new(codes_of(name, n))),
            );
        }
    }
    if spec.grids {
        source.insert_grid(first(), "Correction_Data", grid_data());
        source.insert_grid(first(), "Inverse_Correction_Data", grid_data());
    }
    build.add_laser(laser);
    let mut other = LaserMeta::new(second());
    other.parameters = Some(parameters());
    other
        .layers
        .insert(OTHER_LAYER, LaserLayerMeta::new(Presence::from_count(4)));
    build.add_laser(other);
    build.synthesise_missing_layers();
    source.set_build(build);
    source
}

/// A source that is the in-memory one, and counts the reads of the state channel.
struct CountingState {
    inner: InMemorySource,
    state: ChannelKey,
    reads: AtomicUsize,
}

impl CountingState {
    fn of(spec: &Spec) -> CountingState {
        CountingState {
            inner: build(spec),
            state: ChannelKey::new(["state"]),
            reads: AtomicUsize::new(0),
        }
    }

    fn state_reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl ColumnSource for CountingState {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        if request.channel == self.state {
            self.reads.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.read(request, context)
    }

    fn read_grid(
        &self,
        request: &build_log_model::GridRequest,
        context: &ReadContext,
    ) -> Result<GridData, Error> {
        self.inner.read_grid(request, context)
    }
}

impl BuildSource for CountingState {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.inner.build()
    }

    fn revision(&self) -> Result<Revision, Error> {
        self.inner.revision()
    }
}

fn vision() -> ZAssumptions {
    ZAssumptions {
        field_size_mm: 400.0,
        offset_mm: 0.0,
        bit_resolution: 20,
        narrow_to_stored_width: true,
    }
}

fn grid_assumptions() -> GridAssumptions {
    GridAssumptions::new(
        GridValueDomain::Bits,
        GridRole::Inverse,
        GridAxes::FileAxis0IsX,
        GridDomain::SymmetricBits { bits: 20 },
    )
}

fn identity() -> CorrectionAssumptions {
    CorrectionAssumptions::new(CorrectionKind::Identity)
}

fn bits_grid() -> CorrectionAssumptions {
    CorrectionAssumptions::new(CorrectionKind::BitsGrid).with_grid(grid_assumptions())
}

fn request(correction: CorrectionAssumptions) -> PositionRequest {
    PositionRequest::new(LAYER, first(), correction, vision())
}

fn ask(source: &dyn BuildSource, request: &PositionRequest) -> LaserPosition {
    laser_position(source, request, None, &ReadContext::new())
        .expect("a laser and a layer of the build")
}

fn z_samples(outcome: &ZSeriesOutcome) -> &build_log_processing::ZSamples {
    outcome.samples().unwrap_or_else(|| panic!("{outcome:?}"))
}

// ---------------------------------------------------------------- the composite is the two accessors, on the same rows

#[test]
fn the_position_is_what_the_two_accessors_give_when_they_are_called_separately() {
    let source = build(&Spec::of(10));
    let selection = ReadSelection::new()
        .with_stride(2)
        .with_rows(StateRows::OnOnly);
    let overrides = CorrectionOverride::new()
        .with_flip_x(true)
        .with_offset_y_mm(5.0);
    let z_override = ZCalibrationOverride::new().with_field_size_z_mm(100.0);
    for correction in [identity(), bits_grid()] {
        let wanted = request(correction)
            .with_selection(selection)
            .with_override(overrides.clone())
            .with_z_override(z_override.clone());
        let position = ask(&source, &wanted);
        let xy = correct_xy(
            &source,
            &wanted.correction_request(),
            None,
            &ReadContext::new(),
        )
        .expect("no failure");
        let z = convert_z(&source, &wanted.z_request(), &ReadContext::new()).expect("no failure");
        assert_eq!(position.xy(), &xy, "{correction:?}");
        assert_eq!(position.z(), &z, "{correction:?}");
        assert!(position.xy().is_ok() && position.z().is_ok());
        assert_eq!((position.layer(), position.laser()), (LAYER, &first()));
        // the user's overrides reached the part they are for (the comparison above cannot show it: it uses the same request for both)
        let corrected = position.xy().as_ref().expect("an X and Y");
        assert_eq!(
            corrected.inputs().flip(Axis::X).map(|f| f.value()),
            Some(true),
            "{correction:?}"
        );
        let z = position.z().as_ref().expect("a Z");
        assert_eq!(z.used().field_size_mm().value(), 100.0, "{correction:?}");
    }
}

#[test]
fn the_x_y_and_z_are_the_same_rows() {
    let source = build(&Spec::of(10));
    let selections = [
        ReadSelection::new(),
        ReadSelection::new().with_stride(3),
        ReadSelection::new().with_rows(StateRows::OnOnly),
        ReadSelection::new()
            .with_stride(2)
            .with_rows(StateRows::OffOnly),
    ];
    for selection in selections {
        let position = ask(&source, &request(identity()).with_selection(selection));
        let xy = position.xy().as_ref().expect("an X and Y");
        let z = position.z().as_ref().expect("a Z");
        // the same number of samples for the three axes and both streams, and the same rows for the two Z series
        let n = xy.n();
        assert_eq!(z_samples(z.commanded()).len(), n, "{selection:?}");
        assert_eq!(z_samples(z.actual()).len(), n, "{selection:?}");
        assert_eq!(
            z_samples(z.commanded()).rows(),
            z_samples(z.actual()).rows(),
            "{selection:?}"
        );
        assert_eq!(xy.commanded().expect("commanded").x_mm().len(), n);
    }
    // and with a filter the rows are exactly the ones that the state keeps
    let on_only = ReadSelection::new().with_rows(StateRows::OnOnly);
    let position = ask(&source, &request(identity()).with_selection(on_only));
    let expected = (0..10).filter(|i| is_on(*i)).count();
    assert_eq!(position.xy().as_ref().expect("an X and Y").n(), expected);
}

// ---------------------------------------------------------------- the rows are chosen once

#[test]
fn the_state_is_read_once_where_two_separate_calls_read_it_twice() {
    let filter = ReadSelection::new().with_rows(StateRows::OnOnly);
    let wanted = request(identity()).with_selection(filter);
    // the composite: the rows are chosen by the first part and kept for the second
    let counted = CountingState::of(&Spec::of(10));
    let position = ask(&counted, &wanted);
    assert!(position.xy().is_ok() && position.z().is_ok());
    assert_eq!(counted.state_reads(), 1, "the composite");
    // the two accessors, one after the other, each choose the rows
    let counted = CountingState::of(&Spec::of(10));
    correct_xy(
        &counted,
        &wanted.correction_request(),
        None,
        &ReadContext::new(),
    )
    .expect("no failure")
    .expect("an X and Y");
    convert_z(&counted, &wanted.z_request(), &ReadContext::new())
        .expect("no failure")
        .expect("a Z");
    assert_eq!(counted.state_reads(), 2, "the accessors, called separately");
    // a stride alone needs no state at all
    let counted = CountingState::of(&Spec::of(10));
    ask(
        &counted,
        &request(identity()).with_selection(ReadSelection::new().with_stride(3)),
    );
    assert_eq!(counted.state_reads(), 0, "a stride");
}

// ---------------------------------------------------------------- each part has its own result

#[test]
fn a_part_that_cannot_be_made_does_not_take_the_other_with_it() {
    // the laser has no Z channel at all: the Z is made of two absent series, and the X and Y are there
    let mut no_z = Spec::of(10);
    no_z.z_commanded = None;
    no_z.z_actual = None;
    let position = ask(&build(&no_z), &request(identity()));
    assert!(position.xy().is_ok());
    let z = position.z().as_ref().expect("the Z part is still a result");
    assert_eq!(
        *z.commanded(),
        ZSeriesOutcome::Absent(ZSeriesAbsent::NoChannel)
    );
    assert_eq!(
        *z.actual(),
        ZSeriesOutcome::Absent(ZSeriesAbsent::NoChannel)
    );
    // the laser has no X and Y rows: the X and Y are unavailable, and the Z is there
    let mut no_xy = Spec::of(10);
    no_xy.xy = None;
    let position = ask(&build(&no_xy), &request(identity()));
    assert_eq!(
        position.xy().as_ref().expect_err("no X and Y"),
        &CorrectionUnavailable::NoPositionRows
    );
    assert_eq!(
        z_samples(position.z().as_ref().expect("a Z").commanded()).len(),
        10
    );
    // a BitsGrid whose grid the source does not hold: the X and Y are unavailable, and the reason is the grid's
    let mut no_grids = Spec::of(10);
    no_grids.grids = false;
    let position = ask(&build(&no_grids), &request(bits_grid()));
    assert!(matches!(
        position.xy().as_ref().expect_err("no grid"),
        CorrectionUnavailable::Grid(GridUnusable::Unreadable { .. })
    ));
    assert!(position.z().is_ok());
    // a kind that is not served: the X and Y are not supported, and the Z is there
    let position = ask(
        &build(&Spec::of(10)),
        &request(CorrectionAssumptions::new(CorrectionKind::Geometric)),
    );
    assert_eq!(
        position.xy().as_ref().expect_err("not served"),
        &CorrectionUnavailable::NotSupported(CorrectionKind::Geometric)
    );
    assert!(position.z().is_ok());
    // a Z resolution out of range: the Z is refused, and the X and Y are there
    let bad = request(identity())
        .with_z_override(ZCalibrationOverride::new().with_actual_bit_resolution_z(0));
    let position = ask(&build(&Spec::of(10)), &bad);
    assert!(matches!(
        position.z().as_ref().expect_err("refused"),
        ZUnavailable::ZRefused {
            refusal: ZRefusal::ResolutionOutOfRange { resolution: 0, .. },
            ..
        }
    ));
    assert!(position.xy().is_ok());
}

#[test]
fn what_the_two_parts_share_is_absent_for_both_and_a_failure_of_it_is_an_error() {
    let source = build(&Spec::of(10));
    // a laser the build holds, in a layer that does not record it
    let elsewhere = PositionRequest::new(LAYER, second(), identity(), vision());
    let position = ask(&source, &elsewhere);
    assert_eq!(
        position.xy().as_ref().expect_err("not in the layer"),
        &CorrectionUnavailable::LaserNotInLayer
    );
    assert_eq!(
        position.z().as_ref().expect_err("not in the layer"),
        &ZUnavailable::LaserNotInLayer
    );
    // a selection that needs a state the laser lacks
    let mut no_state = Spec::of(10);
    no_state.state = None;
    let on_only =
        request(identity()).with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    let position = ask(&build(&no_state), &on_only);
    assert_eq!(
        position.xy().as_ref().expect_err("no state"),
        &CorrectionUnavailable::FilterNeedsState
    );
    // a kind that is not served is refused before the rows are needed: the same laser asked for a kind that is not served is NotSupported, and its Z still says what the state lacks
    let geometric = PositionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::Geometric),
        vision(),
    )
    .with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    let position = ask(&build(&no_state), &geometric);
    assert_eq!(
        position.xy().as_ref().expect_err("not served"),
        &CorrectionUnavailable::NotSupported(CorrectionKind::Geometric)
    );
    assert_eq!(
        position.z().as_ref().expect_err("no state"),
        &ZUnavailable::FilterNeedsState
    );
    assert_eq!(
        position.z().as_ref().expect_err("no state"),
        &ZUnavailable::FilterNeedsState
    );
    // a laser the build does not hold at all, a layer it does not hold, and a read that is cancelled are errors of the whole call
    let nobody = PositionRequest::new(LAYER, LaserKey::new("Laser_9", 9), identity(), vision());
    let error = laser_position(&source, &nobody, None, &ReadContext::new())
        .expect_err("the build holds no such laser");
    assert!(
        matches!(error.kind(), ErrorKind::NotPresent { .. }),
        "{error}"
    );
    let no_layer = PositionRequest::new(LayerId(9), first(), identity(), vision());
    assert!(laser_position(&source, &no_layer, None, &ReadContext::new()).is_err());
    let token = CancelToken::new();
    token.cancel();
    let error = laser_position(
        &source,
        &request(identity()),
        None,
        &ReadContext::new().with_cancel(token),
    )
    .expect_err("cancelled");
    assert!(matches!(error.kind(), ErrorKind::Cancelled), "{error}");
}

// ---------------------------------------------------------------- the streams, the kept lookup, the request

#[test]
fn the_streams_asked_for_are_the_same_for_both_parts_and_the_requests_replace_the_assumptions() {
    let source = build(&Spec::of(10));
    // the assumptions say the actual stream only; the request says the commanded stream only, and it wins
    let assumed = identity().with_streams(PositionStreams::new(false, true));
    let position = ask(
        &source,
        &request(assumed).with_streams(PositionStreams::new(true, false)),
    );
    let xy = position.xy().as_ref().expect("an X and Y");
    assert!(xy.commanded().is_some() && xy.actual().is_none());
    let z = position.z().as_ref().expect("a Z");
    assert!(z.commanded().samples().is_some());
    assert_eq!(*z.actual(), ZSeriesOutcome::NotAsked);
}

#[test]
fn a_lookup_that_the_caller_kept_is_used_by_the_composite_too() {
    let corrected = ask(&build(&Spec::of(10)), &request(bits_grid()));
    let kept: BitsGridLookup = corrected
        .xy()
        .as_ref()
        .expect("an X and Y")
        .grid()
        .expect("the grid")
        .clone();
    // a source that holds no grid at all: only the kept lookup makes the X and Y possible
    let mut spec = Spec::of(10);
    spec.grids = false;
    let without = build(&spec);
    assert!(ask(&without, &request(bits_grid())).xy().is_err());
    let again = laser_position(
        &without,
        &request(bits_grid()),
        Some(&kept),
        &ReadContext::new(),
    )
    .expect("no failure");
    assert_eq!(again.xy(), corrected.xy());
}

#[test]
fn the_parts_can_be_moved_out_and_a_request_compares_and_hashes_by_what_it_asks() {
    let position = ask(&build(&Spec::of(10)), &request(identity()));
    let (xy, z) = position.clone().into_parts();
    assert_eq!(&xy, position.xy());
    assert_eq!(&z, position.z());
    // the request
    let base = request(identity());
    assert_eq!(base, request(identity()));
    let mut seen = HashSet::new();
    seen.insert(base.clone());
    assert!(seen.contains(&request(identity())));
    let others = [
        base.clone()
            .with_selection(ReadSelection::new().with_stride(2)),
        base.clone().with_streams(PositionStreams::new(true, false)),
        base.clone()
            .with_override(CorrectionOverride::new().with_flip_x(true)),
        base.clone()
            .with_z_override(ZCalibrationOverride::new().with_field_size_z_mm(1.0)),
        request(bits_grid()),
        PositionRequest::new(LAYER, second(), identity(), vision()),
        PositionRequest::new(
            LAYER,
            first(),
            identity(),
            ZAssumptions {
                bit_resolution: 18,
                ..vision()
            },
        ),
    ];
    for other in others {
        assert_ne!(other, base);
        assert!(!seen.contains(&other));
    }
    // the two parts' requests carry what the request holds
    let wanted = request(identity())
        .with_selection(ReadSelection::new().with_stride(3))
        .with_streams(PositionStreams::new(false, true));
    assert_eq!(
        wanted.correction_request().selection(),
        wanted.z_request().selection()
    );
    assert_eq!(
        wanted.correction_request().assumptions().streams(),
        wanted.z_request().streams()
    );
}
