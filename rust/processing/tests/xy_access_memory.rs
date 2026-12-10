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

//! The accessor of the correction of X and Y, [`correct_xy`], on a build made in memory (IP-28 phase L3d; decisions D28-3, D28-8 and D27-18; requirement BL-PR-03).
//!
//! The miniatures cannot reach every branch of the accessor (every laser of theirs has its four position channels, and none records a laser outside the layer), and a build made here needs no HDF5,
//! which is the point of reading through `BuildSource`. **Each test names a claim:** the accessor does what the pieces do by hand (rows, codes, inputs, correction), reads the grid itself, reads
//! nothing twice and keeps nothing it does not need, says what was applied, and **says why a laser has no correction without ever applying another kind**.
//!
//! The numbers that Vision's behaviour is checked against (its vectors) are run through the accessor by `rust/build-log/tests/xy_correction_vectors.rs` and `xy_bitsgrid_vectors.rs`.

use std::sync::{Arc, Mutex};

use build_log_model::{
    Axis, BuildIdentity, BuildMeta, BuildSource, CancelToken, ChannelDType, ChannelDescriptor,
    ChannelKey, ChannelKind, ClockClass, ColumnData, ColumnRequest, ColumnSource, CorrectionGrid,
    CorrectionOverride, Dims, EnumLabels, Error, ErrorKind, GridData, GridRole, InMemorySource,
    LaserKey, LaserLayerMeta, LaserMeta, LaserParameters, LayerId, NumericType, Presence, Quantity,
    ReadContext, ReadSelection, Revision, Shared, StateRows,
};
use build_log_processing::{
    correct_xy, resolve_correction_inputs, BitsGridLookup, CorrectionAssumptions,
    CorrectionFinding, CorrectionKind, CorrectionRequest, CorrectionUnavailable, GridAssumptions,
    GridAxes, GridDomain, GridUnusable, GridValueDomain, PositionStream, PositionStreams, Stage,
    StoredXyWidths, XyCorrection,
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

/// A laser as the March miniature records it: a 600 mm field, offsets (-87.5, 23.5), no rotation, 20 bits everywhere, and the two correction grids.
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

/// The nodes of a grid in the file's layout `(4, 4, 2)` over the 20-bit domain: `x_mm = x_code / 1000` along file axis 0 and `y_mm = y_code / 500` along file axis 1.
fn grid_data(scale: f64) -> GridData {
    let half = 524_287.5;
    let code = |i: usize| -half + i as f64 * (2.0 * half / 3.0);
    let mut values = Vec::new();
    for i in 0..4 {
        for j in 0..4 {
            values.push(scale * code(i) / 1000.0);
            values.push(scale * code(j) / 500.0);
        }
    }
    GridData::new(
        Dims::new(&[4, 4, 2]).expect("a shape"),
        ColumnData::F64(Shared::new(values)),
    )
    .expect("a grid")
}

/// What a laser has in layer 1: the number of rows of each position channel (`None` for a channel it does not have), a state, its snapshot and whether the source holds its grids.
#[derive(Clone)]
struct Spec {
    state: Option<usize>,
    commanded_x: Option<usize>,
    commanded_y: Option<usize>,
    actual_x: Option<usize>,
    actual_y: Option<usize>,
    parameters: Option<LaserParameters>,
    grids: bool,
    /// How large the values of the forward grid are: bits when large, millimetres when small.
    forward_scale: f64,
}

impl Spec {
    /// All four position channels of `n` rows, a state, the March snapshot and the grids.
    fn of(n: usize) -> Spec {
        Spec {
            state: Some(n),
            commanded_x: Some(n),
            commanded_y: Some(n),
            actual_x: Some(n),
            actual_y: Some(n),
            parameters: Some(parameters()),
            grids: true,
            forward_scale: 1000.0,
        }
    }
}

/// The codes of a channel: a ramp of 32-bit values, different for each channel so that a mix-up of two shows.
fn codes_of(name: &str, n: usize) -> Vec<i32> {
    let (start, slope) = match name {
        "x_cmd" => (100_000, 1_300),
        "y_cmd" => (-50_000, 900),
        "x_act" => (100_500, 1_250),
        "y_act" => (-49_500, 850),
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
    let channels = [
        (
            "x_cmd",
            ChannelKind::CommandedPosition { axis: Axis::X },
            spec.commanded_x,
        ),
        (
            "y_cmd",
            ChannelKind::CommandedPosition { axis: Axis::Y },
            spec.commanded_y,
        ),
        (
            "x_act",
            ChannelKind::ActualPosition { axis: Axis::X },
            spec.actual_x,
        ),
        (
            "y_act",
            ChannelKind::ActualPosition { axis: Axis::Y },
            spec.actual_y,
        ),
    ];
    let rows = [
        spec.state,
        spec.commanded_x,
        spec.commanded_y,
        spec.actual_x,
        spec.actual_y,
    ]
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
        // on, on, off, on, off, off, on, ...
        let state: Vec<u8> = (0..n).map(|i| u8::from(i % 3 != 2 && i % 5 != 4)).collect();
        source.insert(
            LAYER,
            Some(first()),
            ChannelKey::new(["state"]),
            ColumnData::U8(Shared::new(state)),
        );
    }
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
        source.insert_grid(first(), "Correction_Data", grid_data(spec.forward_scale));
        source.insert_grid(first(), "Inverse_Correction_Data", grid_data(1.0));
    }
    build.add_laser(laser);
    // the second laser records something in layer 2 only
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

/// The caller's assumptions about the grid: it says the values are bits, the lookup is the inverse, file axis 0 is X, and the codes cover 20 bits.
fn grid_assumptions() -> GridAssumptions {
    GridAssumptions::new(
        GridValueDomain::Bits,
        GridRole::Inverse,
        GridAxes::FileAxis0IsX,
        GridDomain::SymmetricBits { bits: 20 },
    )
}

fn identity_request() -> CorrectionRequest {
    CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::Identity),
    )
}

fn bits_grid_request() -> CorrectionRequest {
    CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::BitsGrid).with_grid(grid_assumptions()),
    )
}

fn ask(
    source: &InMemorySource,
    request: &CorrectionRequest,
) -> Result<build_log_processing::CorrectedLaser, CorrectionUnavailable> {
    correct_xy(source, request, None, &ReadContext::new())
        .expect("a laser and a layer of the build")
}

fn bits_of(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| v.to_bits()).collect()
}

fn as_f64(codes: &[i32]) -> Vec<f64> {
    codes.iter().map(|c| f64::from(*c)).collect()
}

/// What the pieces give by hand for one stream of the first `n` rows (every `step`-th row of the laser): the inputs resolved, the correction built, the codes corrected.
fn by_hand(
    kind: CorrectionKind,
    overrides: &CorrectionOverride,
    streams: PositionStreams,
    stream: PositionStream,
    rows: &[usize],
    total: usize,
) -> (Vec<f64>, Vec<f64>) {
    let (x_name, y_name) = match stream {
        PositionStream::Commanded => ("x_cmd", "y_cmd"),
        PositionStream::Actual => ("x_act", "y_act"),
    };
    let pick = |name: &str| -> Vec<f64> {
        let all = as_f64(&codes_of(name, total));
        rows.iter().map(|r| all[*r]).collect()
    };
    let assumptions = CorrectionAssumptions::new(kind).with_streams(streams);
    let widths = StoredXyWidths::new(Some(32), Some(32), Some(32), Some(32));
    let inputs = resolve_correction_inputs(Some(&parameters()), &widths, overrides, &assumptions)
        .expect("usable inputs");
    let correction = match kind {
        CorrectionKind::Identity => XyCorrection::new(inputs).expect("Identity is served"),
        CorrectionKind::BitsGrid => {
            let lookup = BitsGridLookup::from_file_layout(&grid_data(1.0), &grid_assumptions())
                .expect("a grid");
            XyCorrection::with_grid(inputs, lookup).expect("a bits grid is served")
        }
        other => panic!("{other:?}"),
    };
    let done = correction
        .correct(stream, &pick(x_name), &pick(y_name))
        .expect("equal lengths");
    done.into_parts()
}

// ---------------------------------------------------------------- the accessor does what the pieces do by hand

#[test]
fn identity_reads_the_rows_and_corrects_them_as_the_pieces_do_by_hand_and_says_what_was_applied() {
    let source = build(&Spec::of(10));
    let overrides = CorrectionOverride::new()
        .with_flip_x(true)
        .with_offset_y_mm(5.0);
    let corrected = ask(
        &source,
        &identity_request().with_override(overrides.clone()),
    )
    .expect("a correction");
    let rows: Vec<usize> = (0..10).collect();
    for (stream, got) in [
        (
            PositionStream::Commanded,
            corrected.commanded().expect("commanded"),
        ),
        (PositionStream::Actual, corrected.actual().expect("actual")),
    ] {
        let (x, y) = by_hand(
            CorrectionKind::Identity,
            &overrides,
            PositionStreams::both(),
            stream,
            &rows,
            10,
        );
        assert_eq!(bits_of(got.x_mm()), bits_of(&x), "{stream:?} X");
        assert_eq!(bits_of(got.y_mm()), bits_of(&y), "{stream:?} Y");
        assert_eq!(got.stream(), stream);
    }
    assert_eq!(corrected.n(), 10);
    assert_eq!((corrected.layer(), corrected.laser()), (LAYER, &first()));
    assert_eq!(corrected.stage(), Stage::Corrected);
    assert_eq!(corrected.applied().kind(), CorrectionKind::Identity);
    assert!(
        corrected.applied().ignored_overrides().is_empty(),
        "an Identity uses every override"
    );
    assert!(
        corrected.grid().is_none(),
        "no grid is read for an Identity"
    );
    // what it was made from is there, with its origins
    assert_eq!(
        corrected.inputs().flip(Axis::X).map(|f| f.value()),
        Some(true)
    );
}

#[test]
fn a_bits_grid_reads_its_grid_from_the_source_and_says_which_overrides_it_did_not_use() {
    let source = build(&Spec::of(10));
    let overrides = CorrectionOverride::new()
        .with_rotation_deg(33.3)
        .with_field_size_x_mm(250.0)
        .with_offset_x_mm(1.5);
    let corrected = ask(
        &source,
        &bits_grid_request().with_override(overrides.clone()),
    )
    .expect("a correction");
    let rows: Vec<usize> = (0..10).collect();
    let (x, y) = by_hand(
        CorrectionKind::BitsGrid,
        &overrides,
        PositionStreams::both(),
        PositionStream::Commanded,
        &rows,
        10,
    );
    let got = corrected.commanded().expect("commanded");
    assert_eq!(bits_of(got.x_mm()), bits_of(&x));
    assert_eq!(bits_of(got.y_mm()), bits_of(&y));
    // the grid was read, and is the one the assumptions name
    let direct =
        BitsGridLookup::from_file_layout(&grid_data(1.0), &grid_assumptions()).expect("a grid");
    assert_eq!(corrected.grid(), Some(&direct));
    // the rotation and the field size are not used, and the report says so; the offset is used
    assert_eq!(corrected.applied().kind(), CorrectionKind::BitsGrid);
    assert_eq!(
        corrected.applied().ignored_overrides(),
        ["field_size_x_mm", "rotation_deg"]
    );
}

#[test]
fn the_streams_are_moved_out_and_not_copied() {
    let source = build(&Spec::of(10));
    let corrected = ask(&source, &identity_request()).expect("a correction");
    let before = corrected.clone();
    // where each vector lives before the streams are handed over: a move keeps it there, a copy would put it somewhere else
    let at = |xy: &build_log_processing::CorrectedXy| {
        (xy.x_mm().as_ptr() as usize, xy.y_mm().as_ptr() as usize)
    };
    let commanded_at = at(corrected.commanded().expect("commanded"));
    let actual_at = at(corrected.actual().expect("actual"));
    let (commanded, actual) = corrected.into_streams();
    let (commanded, actual) = (commanded.expect("commanded"), actual.expect("actual"));
    assert_eq!(
        at(&commanded),
        commanded_at,
        "the commanded vectors were not copied"
    );
    assert_eq!(at(&actual), actual_at, "the actual vectors were not copied");
    // they are the streams that were there, commanded first, and their vectors can be taken in turn
    assert_eq!(Some(&commanded), before.commanded());
    assert_eq!(Some(&actual), before.actual());
    let (x, y) = commanded.into_parts();
    assert_eq!((x.as_ptr() as usize, y.as_ptr() as usize), commanded_at);
    // a stream that was not asked for is None, in its place
    let only_actual = CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::Identity)
            .with_streams(PositionStreams::new(false, true)),
    );
    let (commanded, actual) = ask(&source, &only_actual)
        .expect("a correction")
        .into_streams();
    assert!(commanded.is_none() && actual.is_some());
}

/// A source that is the in-memory one, except that it records where each `f64` column it hands over lives, so that a test can see whether the accessor converts that very buffer or a copy of it.
struct Recording {
    inner: InMemorySource,
    handed: Mutex<Vec<(ChannelKey, usize)>>,
}

impl Recording {
    fn of(inner: InMemorySource) -> Recording {
        Recording {
            inner,
            handed: Mutex::new(Vec::new()),
        }
    }

    /// Where the `f64` column of a channel was handed over.
    fn handed_at(&self, name: &str) -> usize {
        let handed = self.handed.lock().unwrap();
        let key = ChannelKey::new([name]);
        handed
            .iter()
            .find(|(channel, _)| *channel == key)
            .map(|(_, at)| *at)
            .unwrap_or_else(|| panic!("{name} was not read at f64"))
    }
}

impl ColumnSource for Recording {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        let column = self.inner.read(request, context)?;
        if let Some(values) = column.as_f64() {
            self.handed
                .lock()
                .unwrap()
                .push((request.channel.clone(), values.as_ptr() as usize));
        }
        Ok(column)
    }
}

impl BuildSource for Recording {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.inner.build()
    }

    fn revision(&self) -> Result<Revision, Error> {
        self.inner.revision()
    }
}

/// The buffer fix (IP-28 phase L4; decision D28-18): each stream's X and Y are the very buffers that their reads made, corrected in place, and not copies of them. A read that nothing else holds is
/// taken back.
#[test]
fn the_codes_are_corrected_in_the_buffers_the_reads_made_and_not_in_copies() {
    let source = Recording::of(build(&Spec::of(10)));
    let corrected = correct_xy(&source, &identity_request(), None, &ReadContext::new())
        .expect("a laser and a layer of the build")
        .expect("a correction");
    let at = |xy: &build_log_processing::CorrectedXy| {
        (xy.x_mm().as_ptr() as usize, xy.y_mm().as_ptr() as usize)
    };
    assert_eq!(
        at(corrected.commanded().expect("commanded")),
        (source.handed_at("x_cmd"), source.handed_at("y_cmd")),
        "the commanded codes were copied"
    );
    assert_eq!(
        at(corrected.actual().expect("actual")),
        (source.handed_at("x_act"), source.handed_at("y_act")),
        "the actual codes were copied"
    );
}

#[test]
fn a_lookup_that_the_caller_kept_is_used_and_the_grid_is_not_read_again() {
    let first_layer = build(&Spec::of(10));
    let corrected = ask(&first_layer, &bits_grid_request()).expect("a correction");
    let kept = corrected.grid().expect("the grid").clone();
    // the same laser in a source that holds no grid at all: the kept lookup is all it needs, and the answer is the same to the bit
    let mut spec = Spec::of(10);
    spec.grids = false;
    let without = build(&spec);
    assert!(
        matches!(
            ask(&without, &bits_grid_request()),
            Err(CorrectionUnavailable::Grid(GridUnusable::Unreadable { .. }))
        ),
        "without the kept lookup the grid would have to be read, and the source has none"
    );
    let again = correct_xy(
        &without,
        &bits_grid_request(),
        Some(&kept),
        &ReadContext::new(),
    )
    .expect("no failure")
    .expect("a correction");
    assert_eq!(
        bits_of(again.commanded().expect("commanded").x_mm()),
        bits_of(corrected.commanded().expect("commanded").x_mm())
    );
    assert_eq!(again.grid(), Some(&kept));
    // a lookup is ignored for a kind that has no use for it
    let identity = correct_xy(
        &without,
        &identity_request(),
        Some(&kept),
        &ReadContext::new(),
    )
    .expect("no failure")
    .expect("a correction");
    assert!(identity.grid().is_none());
}

// ---------------------------------------------------------------- the rows, and the streams that are given

#[test]
fn the_selection_chooses_the_rows_once_and_the_codes_are_those_of_the_rows_kept() {
    let source = build(&Spec::of(10));
    let request = identity_request().with_selection(ReadSelection::new().with_stride(3));
    let corrected = ask(&source, &request).expect("a correction");
    assert_eq!(corrected.n(), 4, "rows 0, 3, 6 and 9 of 10");
    let (x, y) = by_hand(
        CorrectionKind::Identity,
        &CorrectionOverride::new(),
        PositionStreams::both(),
        PositionStream::Actual,
        &[0, 3, 6, 9],
        10,
    );
    let got = corrected.actual().expect("actual");
    assert_eq!(bits_of(got.x_mm()), bits_of(&x));
    assert_eq!(bits_of(got.y_mm()), bits_of(&y));
}

#[test]
fn n_is_the_shortest_of_the_streams_that_are_given_and_every_stream_is_cut_to_it() {
    // the commanded stream has 10 rows; the actual X has 8 and the actual Y 6: that stream has 6 rows, and so n is 6
    let mut spec = Spec::of(10);
    spec.actual_x = Some(8);
    spec.actual_y = Some(6);
    let corrected = ask(&build(&spec), &identity_request()).expect("a correction");
    assert_eq!(corrected.n(), 6);
    assert_eq!(corrected.commanded().expect("commanded").x_mm().len(), 6);
    assert_eq!(corrected.actual().expect("actual").y_mm().len(), 6);
}

#[test]
fn a_stream_without_its_x_and_y_is_absent_and_takes_the_others_resolution_and_the_result_says_so() {
    let mut spec = Spec::of(10);
    spec.actual_y = None; // the actual stream has an X and no Y: it is not given
    let corrected = ask(&build(&spec), &identity_request()).expect("a correction");
    assert!(
        corrected.actual().is_none(),
        "the accessor does not fill a stream that was not read"
    );
    assert!(corrected.commanded().is_some());
    assert!(
        corrected.inputs().findings().iter().any(|f| matches!(
            f,
            CorrectionFinding::AbsentStreamMirrored {
                absent: PositionStream::Actual
            }
        )),
        "{:?}",
        corrected.inputs().findings()
    );
    // a stream that is not asked for is absent too, and is not read
    let request = CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::Identity)
            .with_streams(PositionStreams::new(false, true)),
    );
    let only_actual = ask(&build(&Spec::of(10)), &request).expect("a correction");
    assert!(only_actual.commanded().is_none() && only_actual.actual().is_some());
}

// ---------------------------------------------------------------- why a laser has no correction, and never another kind in its place

#[test]
fn a_laser_that_cannot_be_corrected_says_why_and_is_never_given_another_kind() {
    let source = build(&Spec::of(10));
    // a kind that is not served
    let grid_kind = CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::Grid),
    );
    assert_eq!(
        ask(&source, &grid_kind).expect_err("not served"),
        CorrectionUnavailable::NotSupported(CorrectionKind::Grid)
    );
    // no stream asked for
    let none = CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::Identity)
            .with_streams(PositionStreams::new(false, false)),
    );
    assert_eq!(
        ask(&source, &none).expect_err("nothing asked"),
        CorrectionUnavailable::NoPositionStream
    );
    // a laser the build holds, in a layer that does not record it
    let elsewhere = CorrectionRequest::new(
        LAYER,
        second(),
        CorrectionAssumptions::new(CorrectionKind::Identity),
    );
    assert_eq!(
        ask(&source, &elsewhere).expect_err("not in the layer"),
        CorrectionUnavailable::LaserNotInLayer
    );
    // a value that neither the file nor the user gives is missing, and nothing fills it
    let mut bare = Spec::of(10);
    let mut p = parameters();
    p.scanner.offset_x = None;
    bare.parameters = Some(p);
    assert!(matches!(
        ask(&build(&bare), &identity_request()).expect_err("no offset"),
        CorrectionUnavailable::BadCalibration(_)
    ));
}

#[test]
fn a_selection_that_needs_a_state_the_laser_lacks_and_a_laser_without_position_rows_say_so() {
    let mut no_state = Spec::of(10);
    no_state.state = None;
    let on_only =
        identity_request().with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    assert_eq!(
        ask(&build(&no_state), &on_only).expect_err("no state"),
        CorrectionUnavailable::FilterNeedsState
    );
    // the same selection on a laser that has a state is applied, and keeps fewer rows
    let kept = ask(&build(&Spec::of(10)), &on_only).expect("a correction");
    assert!(kept.n() < 10 && kept.n() > 0, "{}", kept.n());
    // no position channel at all
    let mut empty = Spec::of(10);
    empty.commanded_x = None;
    empty.commanded_y = None;
    empty.actual_x = None;
    empty.actual_y = None;
    assert_eq!(
        ask(&build(&empty), &identity_request()).expect_err("no positions"),
        CorrectionUnavailable::NoPositionRows
    );
}

#[test]
fn a_stream_whose_channels_are_there_and_hold_no_row_is_not_given() {
    // the actual stream's Y channel exists and has no row: the stream is not given, and the commanded one is
    let mut spec = Spec::of(10);
    spec.actual_y = Some(0);
    let corrected = ask(&build(&spec), &identity_request()).expect("a correction");
    assert!(corrected.actual().is_none());
    assert_eq!(corrected.commanded().expect("commanded").x_mm().len(), 10);
    // every position channel is there and none has a row: nothing to correct
    let mut empty = Spec::of(10);
    empty.commanded_x = Some(0);
    empty.commanded_y = Some(0);
    empty.actual_x = Some(0);
    empty.actual_y = Some(0);
    assert_eq!(
        ask(&build(&empty), &identity_request()).expect_err("no rows"),
        CorrectionUnavailable::NoPositionRows
    );
}

#[test]
fn a_bits_grid_whose_grid_cannot_be_made_says_why_and_is_not_replaced_by_an_identity() {
    // no assumptions about the grid
    let bare = CorrectionRequest::new(
        LAYER,
        first(),
        CorrectionAssumptions::new(CorrectionKind::BitsGrid),
    );
    assert_eq!(
        ask(&build(&Spec::of(10)), &bare).expect_err("no assumptions"),
        CorrectionUnavailable::Grid(GridUnusable::NotGiven)
    );
    // a laser whose snapshot lists no inverse grid
    let mut forward_only = Spec::of(10);
    let mut p = parameters();
    p.grids.retain(|g| g.role != Some(GridRole::Inverse));
    forward_only.parameters = Some(p);
    assert_eq!(
        ask(&build(&forward_only), &bits_grid_request()).expect_err("no inverse"),
        CorrectionUnavailable::Grid(GridUnusable::NoSuchGrid {
            role: GridRole::Inverse
        })
    );
    // a guess that says millimetres: the grid is not served, and the reason carries the numbers
    let guess =
        CorrectionAssumptions::new(CorrectionKind::BitsGrid).with_grid(GridAssumptions::new(
            GridValueDomain::GuessLikeVision {
                field_size_x_mm: 600.0,
                field_size_y_mm: 600.0,
            },
            GridRole::Inverse,
            GridAxes::FileAxis0IsX,
            GridDomain::SymmetricBits { bits: 20 },
        ));
    let request = CorrectionRequest::new(LAYER, first(), guess);
    // the forward grid of this build holds values up to about 524,000, far above four times 600, so it is in the bits domain
    assert!(ask(&build(&Spec::of(10)), &request).is_ok());
    // and one that holds values of a few thousandths is in millimetres
    let mut millimetres = Spec::of(10);
    millimetres.forward_scale = 0.000_001;
    assert!(matches!(
        ask(&build(&millimetres), &request).expect_err("a millimetre grid"),
        CorrectionUnavailable::Grid(GridUnusable::NotInBitsDomain { .. })
    ));
}

#[test]
fn a_kind_that_is_not_served_is_refused_before_anything_is_read() {
    // the layer is one that the build does not hold, which any read would fail on: the refusal comes first, and it is an absence
    let request = CorrectionRequest::new(
        LayerId(9),
        first(),
        CorrectionAssumptions::new(CorrectionKind::Geometric),
    );
    assert_eq!(
        ask(&build(&Spec::of(10)), &request).expect_err("not served"),
        CorrectionUnavailable::NotSupported(CorrectionKind::Geometric)
    );
}

#[test]
fn a_laser_that_the_build_does_not_hold_and_a_cancelled_read_are_failures_and_not_absences() {
    let source = build(&Spec::of(10));
    let nobody = CorrectionRequest::new(
        LAYER,
        LaserKey::new("Laser_9", 9),
        CorrectionAssumptions::new(CorrectionKind::Identity),
    );
    let error = correct_xy(&source, &nobody, None, &ReadContext::new())
        .expect_err("the build holds no such laser");
    assert!(
        matches!(error.kind(), ErrorKind::NotPresent { .. }),
        "{error}"
    );
    // a read that is cancelled is an error, whichever read the cancellation reaches
    let token = CancelToken::new();
    token.cancel();
    let error = correct_xy(
        &source,
        &bits_grid_request(),
        None,
        &ReadContext::new().with_cancel(token),
    )
    .expect_err("cancelled");
    assert!(matches!(error.kind(), ErrorKind::Cancelled), "{error}");
}

/// A source that is the in-memory one, except that reading one channel fails with the error kind given.
struct FailingRead {
    inner: InMemorySource,
    channel: ChannelKey,
    kind: ErrorKind,
}

impl ColumnSource for FailingRead {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        if request.channel == self.channel {
            return Err(Error::new(self.kind.clone()));
        }
        self.inner.read(request, context)
    }
}

impl BuildSource for FailingRead {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.inner.build()
    }

    fn revision(&self) -> Result<Revision, Error> {
        self.inner.revision()
    }
}

/// A state channel that the layer records and whose dataset is not there is a failure of the rows, with the source's own reason: it is not "the laser has no state channel", which is
/// what a layer that records none gives.
#[test]
fn a_state_channel_that_the_layer_records_and_cannot_be_read_is_a_failure_of_the_rows_and_not_a_missing_state(
) {
    let unreadable = FailingRead {
        inner: build(&Spec::of(10)),
        channel: ChannelKey::new(["state"]),
        kind: ErrorKind::NotPresent {
            what: "the dataset of the state".to_string(),
        },
    };
    let on_only =
        identity_request().with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    match correct_xy(&unreadable, &on_only, None, &ReadContext::new()) {
        Err(error) => assert!(
            matches!(error.kind(), ErrorKind::NotPresent { what } if what.contains("state")),
            "{error:?}"
        ),
        Ok(_) => panic!("expected the failure of the rows"),
    }
}
