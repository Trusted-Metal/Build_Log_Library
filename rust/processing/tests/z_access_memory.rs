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

//! The accessor of the Z conversion, [`convert_z`], on a build made in memory (IP-28 phase L3e; decisions D28-9, D28-10 and D27-18; requirement BL-PR-03).
//!
//! The miniatures cannot reach every branch of the accessor (every laser of theirs has both Z channels, and none has a Z dataset that cannot be read), and a build made here needs no HDF5, which is
//! the point of reading through `BuildSource`. **Each test names a claim:** the accessor converts as the converter does by hand, through the rows the selection keeps, with the calibration it says
//! it used; **a series is its own outcome** (a channel the layer does not record, or a dataset that cannot be read, does not lose the other series); the numbers of **both** series are checked
//! whichever is asked for; and a failure of what the laser shares is an error and not an absence.
//!
//! The numbers that Vision's behaviour is checked against (its vectors) are run through the accessor by `rust/build-log/tests/z_conversion_vectors.rs`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use build_log_model::{
    Axis, BuildIdentity, BuildMeta, BuildSource, CancelToken, ChannelDType, ChannelDescriptor,
    ChannelKey, ChannelKind, ClockClass, ColumnData, ColumnRequest, ColumnSource, EnumLabels,
    Error, ErrorKind, InMemorySource, LaserKey, LaserLayerMeta, LaserMeta, LaserParameters,
    LayerId, NumericType, Origin, Presence, Quantity, ReadContext, ReadSelection, Revision, Shared,
    StateRows, ZCalibrationOverride,
};
use build_log_processing::{
    convert_z, ConvertedZ, PositionStreams, Stage, ZAssumptions, ZConverter, ZRefusal, ZRequest,
    ZSeries, ZSeriesAbsent, ZSeriesOutcome, ZUnavailable,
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

/// A laser whose Z is calibrated at 80 mm, offset 2.5 mm, 20 bits for the commanded series and 18 for the actual (different, so that a mix-up of the series shows).
fn parameters() -> LaserParameters {
    let mut p = LaserParameters::new();
    p.scanner.field_size_z = q(80.0, "mm");
    p.scanner.offset_z = q(2.5, "mm");
    p.galvo_z.commanded_bit_resolution = Some(20);
    p.galvo_z.actual_bit_resolution = Some(18);
    p
}

/// What Vision answers where the file is silent about the Z: 400 mm, 0 mm, 20 bits, narrowed to a narrower stored type.
fn vision() -> ZAssumptions {
    ZAssumptions {
        field_size_mm: 400.0,
        offset_mm: 0.0,
        bit_resolution: 20,
        narrow_to_stored_width: true,
    }
}

/// What a laser has in layer 1: the number of rows of each Z channel (`None` for a channel it does not have), a state, its snapshot and the type its Z is stored as.
#[derive(Clone)]
struct Spec {
    state: Option<usize>,
    commanded: Option<usize>,
    actual: Option<usize>,
    parameters: Option<LaserParameters>,
    stored: NumericType,
}

impl Spec {
    /// Both Z channels of `n` rows, a state, the snapshot above, stored as 32-bit integers.
    fn of(n: usize) -> Spec {
        Spec {
            state: Some(n),
            commanded: Some(n),
            actual: Some(n),
            parameters: Some(parameters()),
            stored: NumericType::I32,
        }
    }
}

/// The codes of a channel: a ramp that is small enough to be stored in 16 bits, different for each series.
fn codes_of(name: &str, n: usize) -> Vec<i32> {
    let (start, slope) = match name {
        "z_cmd" => (1_000, 37),
        "z_act" => (1_300, 31),
        other => panic!("{other}"),
    };
    (0..n).map(|i| start + slope * i as i32).collect()
}

fn column(name: &str, n: usize, stored: NumericType) -> ColumnData {
    let codes = codes_of(name, n);
    match stored {
        NumericType::I16 => ColumnData::I16(Shared::new(codes.iter().map(|c| *c as i16).collect())),
        _ => ColumnData::I32(Shared::new(codes)),
    }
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
    let rows = [spec.state, spec.commanded, spec.actual]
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
    for (name, kind, n) in [
        (
            "z_cmd",
            ChannelKind::CommandedPosition { axis: Axis::Z },
            spec.commanded,
        ),
        (
            "z_act",
            ChannelKind::ActualPosition { axis: Axis::Z },
            spec.actual,
        ),
    ] {
        if let Some(n) = n {
            laser.channels.push(descriptor(
                name,
                kind,
                ChannelDType::Numeric(spec.stored),
                n,
            ));
            source.insert(
                LAYER,
                Some(first()),
                ChannelKey::new([name]),
                column(name, n, spec.stored),
            );
        }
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

fn request() -> ZRequest {
    ZRequest::new(LAYER, first(), vision())
}

fn ask(source: &dyn BuildSource, request: &ZRequest) -> Result<ConvertedZ, ZUnavailable> {
    convert_z(source, request, &ReadContext::new()).expect("a laser and a layer of the build")
}

fn bits_of(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| v.to_bits()).collect()
}

fn converter(series: ZSeries, field: f64, offset: f64, resolution: i64) -> ZConverter {
    ZConverter::new(series, field, offset, resolution).expect("usable numbers")
}

/// What the converter gives by hand for the codes of the rows `rows` of a channel of `total` rows.
fn by_hand(converter: &ZConverter, name: &str, total: usize, rows: &[usize]) -> Vec<f64> {
    let codes = codes_of(name, total);
    rows.iter()
        .map(|r| converter.to_mm(f64::from(codes[*r])))
        .collect()
}

/// The native index of the rows that `selection` keeps of a column of `len` rows of the first laser.
fn native_index_of(
    source: &InMemorySource,
    selection: &ReadSelection,
    len: usize,
) -> build_log_model::NativeIndex {
    source
        .laser_rows(LAYER, &first(), selection, &ReadContext::new())
        .expect("the rows")
        .native_index(len)
}

fn samples(outcome: &ZSeriesOutcome) -> &build_log_processing::ZSamples {
    outcome.samples().unwrap_or_else(|| panic!("{outcome:?}"))
}

// ---------------------------------------------------------------- the accessor does what the pieces do by hand

#[test]
fn each_series_is_converted_as_the_converter_does_by_hand_and_the_result_says_what_it_used() {
    let source = build(&Spec::of(10));
    let converted = ask(&source, &request()).expect("a conversion");
    let all: Vec<usize> = (0..10).collect();
    let commanded = converter(ZSeries::Commanded, 80.0, 2.5, 20);
    let actual = converter(ZSeries::Actual, 80.0, 2.5, 18);
    assert_eq!(
        bits_of(samples(converted.commanded()).values()),
        bits_of(&by_hand(&commanded, "z_cmd", 10, &all)),
        "commanded"
    );
    assert_eq!(
        bits_of(samples(converted.actual()).values()),
        bits_of(&by_hand(&actual, "z_act", 10, &all)),
        "actual"
    );
    assert_eq!(
        samples(converted.commanded()).rows(),
        &native_index_of(&source, &ReadSelection::new(), 10)
    );
    assert_eq!((converted.layer(), converted.laser()), (LAYER, &first()));
    assert_eq!(converted.stage(), Stage::Physical);
    // what it used, and where each number came from: the file's, which has no origin
    let used = converted.used();
    assert_eq!(
        (used.field_size_mm().value(), used.field_size_mm().origin()),
        (80.0, None)
    );
    assert_eq!(
        (used.offset_mm().value(), used.offset_mm().origin()),
        (2.5, None)
    );
    assert_eq!(
        (
            used.commanded_resolution().value(),
            used.commanded_resolution().origin()
        ),
        (20, None)
    );
    assert_eq!(
        (
            used.actual_resolution().value(),
            used.actual_resolution().origin()
        ),
        (18, None)
    );
    // the values can be taken out, and are the same values (no copy is made, and none is changed)
    let before = bits_of(samples(converted.commanded()).values());
    let (commanded_out, _) = converted.into_outcomes();
    let (values, _) = match commanded_out {
        ZSeriesOutcome::Converted(samples) => samples.into_parts(),
        other => panic!("{other:?}"),
    };
    assert_eq!(bits_of(&values), before);
}

/// The buffer fix (IP-28 phase L4; decision D28-18): each series is the very buffer that its read made, converted in place, and not a copy of it. A read that is not held by anything else is taken back.
#[test]
fn the_z_is_converted_in_the_buffer_the_read_made_and_not_in_a_copy() {
    let source = Recording::of(build(&Spec::of(10)));
    let converted = ask(&source, &request()).expect("a conversion");
    assert_eq!(
        samples(converted.commanded()).values().as_ptr() as usize,
        source.handed_at("z_cmd"),
        "the commanded series was copied"
    );
    assert_eq!(
        samples(converted.actual()).values().as_ptr() as usize,
        source.handed_at("z_act"),
        "the actual series was copied"
    );
}

#[test]
fn the_selection_chooses_the_rows_once_and_both_series_are_cut_with_them() {
    let source = build(&Spec::of(10));
    let cases: [(&str, ReadSelection, Vec<usize>); 3] = [
        (
            "a stride",
            ReadSelection::new().with_stride(3),
            vec![0, 3, 6, 9],
        ),
        (
            "laser-on rows",
            ReadSelection::new().with_rows(StateRows::OnOnly),
            (0..10).filter(|i| is_on(*i)).collect(),
        ),
        (
            "a stride, then the laser-on rows of those",
            ReadSelection::new()
                .with_stride(2)
                .with_rows(StateRows::OnOnly),
            (0..10).step_by(2).filter(|i| is_on(*i)).collect(),
        ),
    ];
    let commanded = converter(ZSeries::Commanded, 80.0, 2.5, 20);
    let actual = converter(ZSeries::Actual, 80.0, 2.5, 18);
    for (what, selection, rows) in cases {
        let converted = ask(&source, &request().with_selection(selection)).expect("a conversion");
        assert_eq!(
            bits_of(samples(converted.commanded()).values()),
            bits_of(&by_hand(&commanded, "z_cmd", 10, &rows)),
            "{what}: commanded"
        );
        assert_eq!(
            bits_of(samples(converted.actual()).values()),
            bits_of(&by_hand(&actual, "z_act", 10, &rows)),
            "{what}: actual"
        );
        // each sample says where in the stored column it was, and it is the same rows for the two series
        assert_eq!(
            samples(converted.commanded()).rows(),
            samples(converted.actual()).rows(),
            "{what}"
        );
        assert_eq!(samples(converted.commanded()).len(), rows.len(), "{what}");
    }
}

// ---------------------------------------------------------------- what the numbers are made of

#[test]
fn a_series_is_converted_at_the_stored_width_only_when_that_is_narrower_and_the_caller_says_so() {
    // a 16-bit dataset under a 20-bit and an 18-bit calibration
    let mut narrow = Spec::of(10);
    narrow.stored = NumericType::I16;
    let source = build(&narrow);
    let all: Vec<usize> = (0..10).collect();
    let converted = ask(&source, &request()).expect("a conversion");
    for (resolution, series) in [
        (converted.used().commanded_resolution(), ZSeries::Commanded),
        (converted.used().actual_resolution(), ZSeries::Actual),
    ] {
        assert_eq!(resolution.value(), 16, "{series:?}");
        assert_eq!(
            resolution.origin(),
            Some(&Origin::CallerSupplied),
            "{series:?}"
        );
    }
    assert_eq!(
        bits_of(samples(converted.commanded()).values()),
        bits_of(&by_hand(
            &converter(ZSeries::Commanded, 80.0, 2.5, 16),
            "z_cmd",
            10,
            &all
        ))
    );
    assert_eq!(
        bits_of(samples(converted.actual()).values()),
        bits_of(&by_hand(
            &converter(ZSeries::Actual, 80.0, 2.5, 16),
            "z_act",
            10,
            &all
        ))
    );
    // the caller says no: the calibration's resolutions stand, with the file's origin
    let mut keep = vision();
    keep.narrow_to_stored_width = false;
    let converted = ask(&source, &ZRequest::new(LAYER, first(), keep)).expect("a conversion");
    assert_eq!(
        (
            converted.used().commanded_resolution().value(),
            converted.used().commanded_resolution().origin()
        ),
        (20, None)
    );
    assert_eq!(converted.used().actual_resolution().value(), 18);
    // a type that is as wide as the calibration, or wider, never narrows it
    let wide = ask(&build(&Spec::of(10)), &request()).expect("a conversion");
    assert_eq!(wide.used().commanded_resolution().value(), 20);
    assert_eq!(wide.used().actual_resolution().value(), 18);
}

#[test]
fn the_users_override_replaces_the_files_value_and_the_origin_says_so() {
    let source = build(&Spec::of(10));
    let overrides = ZCalibrationOverride::new()
        .with_field_size_z_mm(100.0)
        .with_actual_bit_resolution_z(16);
    let converted = ask(&source, &request().with_z_override(overrides)).expect("a conversion");
    let used = converted.used();
    assert_eq!(
        (used.field_size_mm().value(), used.field_size_mm().origin()),
        (100.0, Some(&Origin::Overridden))
    );
    assert_eq!(
        (
            used.actual_resolution().value(),
            used.actual_resolution().origin()
        ),
        (16, Some(&Origin::Overridden))
    );
    // what is not overridden is the file's
    assert_eq!(used.commanded_resolution().origin(), None);
    assert_eq!(used.offset_mm().value(), 2.5);
    let all: Vec<usize> = (0..10).collect();
    assert_eq!(
        bits_of(samples(converted.commanded()).values()),
        bits_of(&by_hand(
            &converter(ZSeries::Commanded, 100.0, 2.5, 20),
            "z_cmd",
            10,
            &all
        ))
    );
    assert_eq!(
        bits_of(samples(converted.actual()).values()),
        bits_of(&by_hand(
            &converter(ZSeries::Actual, 100.0, 2.5, 16),
            "z_act",
            10,
            &all
        ))
    );
}

#[test]
fn a_value_the_file_lacks_is_the_callers_answer_and_says_so() {
    let mut bare = Spec::of(10);
    bare.parameters = None;
    let converted = ask(&build(&bare), &request()).expect("a conversion");
    let used = converted.used();
    let callers = Some(&Origin::CallerSupplied);
    assert_eq!(
        (used.field_size_mm().value(), used.field_size_mm().origin()),
        (400.0, callers)
    );
    assert_eq!(
        (used.offset_mm().value(), used.offset_mm().origin()),
        (0.0, callers)
    );
    assert_eq!(
        (
            used.commanded_resolution().value(),
            used.commanded_resolution().origin()
        ),
        (20, callers)
    );
    assert_eq!(
        (
            used.actual_resolution().value(),
            used.actual_resolution().origin()
        ),
        (20, callers)
    );
    let all: Vec<usize> = (0..10).collect();
    assert_eq!(
        bits_of(samples(converted.actual()).values()),
        bits_of(&by_hand(
            &converter(ZSeries::Actual, 400.0, 0.0, 20),
            "z_act",
            10,
            &all
        ))
    );
}

// ---------------------------------------------------------------- the series that are asked for, and the numbers of both

#[test]
fn each_series_is_optional_and_a_request_for_neither_is_a_reason() {
    let source = build(&Spec::of(10));
    let commanded_only = ask(
        &source,
        &request().with_streams(PositionStreams::new(true, false)),
    )
    .expect("a conversion");
    assert_eq!(*commanded_only.actual(), ZSeriesOutcome::NotAsked);
    assert_eq!(samples(commanded_only.commanded()).len(), 10);
    let actual_only = ask(
        &source,
        &request().with_streams(PositionStreams::new(false, true)),
    )
    .expect("a conversion");
    assert_eq!(*actual_only.commanded(), ZSeriesOutcome::NotAsked);
    assert_eq!(samples(actual_only.actual()).len(), 10);
    assert_eq!(
        ask(
            &source,
            &request().with_streams(PositionStreams::new(false, false))
        )
        .expect_err("nothing asked"),
        ZUnavailable::NoSeriesAsked
    );
}

#[test]
fn the_numbers_of_both_series_are_checked_whichever_is_asked_for() {
    let source = build(&Spec::of(10));
    // only the commanded series is asked for, and the actual one's resolution is out of range: the laser is refused, as Vision refuses it
    let bad_actual = ZCalibrationOverride::new().with_actual_bit_resolution_z(0);
    let only_commanded = request()
        .with_z_override(bad_actual.clone())
        .with_streams(PositionStreams::new(true, false));
    assert!(matches!(
        ask(&source, &only_commanded).expect_err("a bad resolution on the series not read"),
        ZUnavailable::ZRefused {
            series: ZSeries::Actual,
            refusal: ZRefusal::ResolutionOutOfRange { resolution: 0, .. }
        }
    ));
    // both are bad: the commanded series is checked first
    let both_bad = bad_actual.with_commanded_bit_resolution_z(-1);
    assert!(matches!(
        ask(&source, &request().with_z_override(both_bad)).expect_err("both bad"),
        ZUnavailable::ZRefused {
            series: ZSeries::Commanded,
            refusal: ZRefusal::ResolutionOutOfRange { resolution: -1, .. }
        }
    ));
    // a resolution above 32 is narrowed to the width of a 32-bit dataset before it is checked, in Vision's order, so it converts at 32
    let too_wide = ZCalibrationOverride::new().with_commanded_bit_resolution_z(33);
    let converted = ask(&source, &request().with_z_override(too_wide)).expect("narrowed to 32");
    assert_eq!(converted.used().commanded_resolution().value(), 32);
    // a field size or an offset that is not a number is refused whichever series is asked for
    let not_a_number = ZCalibrationOverride::new().with_field_size_z_mm(f64::NAN);
    assert!(matches!(
        ask(&source, &request().with_z_override(not_a_number)).expect_err("a NaN field size"),
        ZUnavailable::ZRefused {
            refusal: ZRefusal::NotFinite {
                name: "field_size_z",
                ..
            },
            ..
        }
    ));
    let mut no_offset = Spec::of(10);
    let mut p = parameters();
    p.scanner.offset_z = q(f64::INFINITY, "mm");
    no_offset.parameters = Some(p);
    assert!(matches!(
        ask(&build(&no_offset), &request()).expect_err("an infinite offset"),
        ZUnavailable::ZRefused {
            refusal: ZRefusal::NotFinite {
                name: "offset_z",
                ..
            },
            ..
        }
    ));
    // a field size of zero is not refused: it converts every code to the offset's mirror, as Vision's does
    let zero = ZCalibrationOverride::new().with_field_size_z_mm(0.0);
    let converted = ask(&source, &request().with_z_override(zero)).expect("zero converts");
    assert!(samples(converted.commanded())
        .values()
        .iter()
        .all(|v| *v == -2.5));
}

// ---------------------------------------------------------------- a series is its own outcome

#[test]
fn a_series_the_layer_does_not_record_is_absent_and_the_other_one_is_still_converted() {
    let mut spec = Spec::of(10);
    spec.actual = None;
    let converted = ask(&build(&spec), &request()).expect("the laser is still converted");
    assert_eq!(
        *converted.actual(),
        ZSeriesOutcome::Absent(ZSeriesAbsent::NoChannel)
    );
    assert_eq!(samples(converted.commanded()).len(), 10);
    // and the other way round
    let mut spec = Spec::of(10);
    spec.commanded = None;
    let converted = ask(&build(&spec), &request()).expect("the laser is still converted");
    assert_eq!(
        converted.commanded().absence(),
        Some(&ZSeriesAbsent::NoChannel)
    );
    assert_eq!(samples(converted.actual()).len(), 10);
    // a series that is not asked for is not absent: it was not asked for
    let not_asked = ask(
        &build(&spec),
        &request().with_streams(PositionStreams::new(false, true)),
    )
    .expect("a conversion");
    assert_eq!(*not_asked.commanded(), ZSeriesOutcome::NotAsked);
}

#[test]
fn a_dataset_that_cannot_be_read_is_an_absent_series_with_the_reason_and_the_other_one_is_still_converted(
) {
    let failing = |kind: ErrorKind| FailingRead {
        inner: build(&Spec::of(10)),
        channel: ChannelKey::new(["z_act"]),
        kind,
    };
    let unreadable = [
        ErrorKind::IoError {
            os_code: None,
            detail: "the disk went away".into(),
            transient: false,
        },
        ErrorKind::Corrupt {
            detail: "the chunk is damaged".into(),
        },
        ErrorKind::NotPresent {
            what: "the dataset".into(),
        },
    ];
    for kind in unreadable {
        let source = failing(kind.clone());
        let converted = ask(&source, &request()).expect("the laser is still converted");
        match converted.actual() {
            ZSeriesOutcome::Absent(ZSeriesAbsent::Unreadable { reason }) => {
                assert!(!reason.is_empty(), "{kind:?}");
            }
            other => panic!("{kind:?}: {other:?}"),
        }
        assert_eq!(samples(converted.commanded()).len(), 10, "{kind:?}");
    }
    // the reason is the source's own account
    let source = failing(ErrorKind::Corrupt {
        detail: "the chunk is damaged".into(),
    });
    let converted = ask(&source, &request()).expect("the laser is still converted");
    let Some(ZSeriesAbsent::Unreadable { reason }) = converted.actual().absence() else {
        panic!("{:?}", converted.actual());
    };
    assert!(reason.contains("the chunk is damaged"), "{reason}");
    // a failure that is not a dataset that cannot be read is an error and not an absence: a cancelled read, a closed source, a budget
    for kind in [
        ErrorKind::Cancelled,
        ErrorKind::Closed,
        ErrorKind::BudgetExceeded {
            limit_bytes: 1,
            needed_bytes: 2,
        },
    ] {
        let error = convert_z(&failing(kind.clone()), &request(), &ReadContext::new())
            .expect_err("a failure and not an absence");
        assert_eq!(error.kind(), &kind);
    }
}

#[test]
fn a_series_shorter_than_the_other_comes_back_shorter_and_is_no_error() {
    // the actual Z has 6 rows, the commanded Z and the state 10
    let mut spec = Spec::of(10);
    spec.actual = Some(6);
    let source = build(&spec);
    let converted = ask(&source, &request()).expect("a conversion");
    assert_eq!(samples(converted.commanded()).len(), 10);
    assert_eq!(samples(converted.actual()).len(), 6);
    assert_eq!(
        samples(converted.actual()).rows(),
        &native_index_of(&source, &ReadSelection::new(), 6)
    );
    // with a filter the rows are those it kept below the series' own length
    let on_only = ReadSelection::new().with_rows(StateRows::OnOnly);
    let converted = ask(&source, &request().with_selection(on_only)).expect("a conversion");
    let below_six: Vec<usize> = (0..6).filter(|i| is_on(*i)).collect();
    let below_ten: Vec<usize> = (0..10).filter(|i| is_on(*i)).collect();
    assert_eq!(samples(converted.actual()).len(), below_six.len());
    assert_eq!(samples(converted.commanded()).len(), below_ten.len());
    assert_eq!(
        bits_of(samples(converted.actual()).values()),
        bits_of(&by_hand(
            &converter(ZSeries::Actual, 80.0, 2.5, 18),
            "z_act",
            6,
            &below_six
        ))
    );
}

// ---------------------------------------------------------------- the laser, and what its rows need

#[test]
fn a_laser_the_layer_does_not_record_is_an_absence_and_one_the_build_does_not_hold_a_failure() {
    let source = build(&Spec::of(10));
    // a laser the build holds, in a layer that does not record it
    assert_eq!(
        ask(&source, &ZRequest::new(LAYER, second(), vision())).expect_err("not in the layer"),
        ZUnavailable::LaserNotInLayer
    );
    // a laser the build does not hold at all
    let nobody = ZRequest::new(LAYER, LaserKey::new("Laser_9", 9), vision());
    let error = convert_z(&source, &nobody, &ReadContext::new())
        .expect_err("the build holds no such laser");
    assert!(
        matches!(error.kind(), ErrorKind::NotPresent { .. }),
        "{error}"
    );
    // a read that is cancelled is an error, whichever read the cancellation reaches
    let token = CancelToken::new();
    token.cancel();
    let error = convert_z(&source, &request(), &ReadContext::new().with_cancel(token))
        .expect_err("cancelled");
    assert!(matches!(error.kind(), ErrorKind::Cancelled), "{error}");
}

#[test]
fn a_selection_that_needs_a_state_the_laser_lacks_says_so_and_a_stride_alone_does_not_need_one() {
    let mut no_state = Spec::of(10);
    no_state.state = None;
    let source = build(&no_state);
    let on_only = request().with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    assert_eq!(
        ask(&source, &on_only).expect_err("no state"),
        ZUnavailable::FilterNeedsState
    );
    let strided = request().with_selection(ReadSelection::new().with_stride(3));
    let converted = ask(&source, &strided).expect("a stride needs no state");
    assert_eq!(samples(converted.commanded()).len(), 4);
}

// ---------------------------------------------------------------- the request

#[test]
fn a_request_compares_and_hashes_by_what_it_asks() {
    let base = request();
    assert_eq!(base, request());
    let mut seen = HashSet::new();
    seen.insert(base.clone());
    assert!(seen.contains(&request()));
    let others = [
        base.clone()
            .with_selection(ReadSelection::new().with_stride(2)),
        base.clone()
            .with_z_override(ZCalibrationOverride::new().with_field_size_z_mm(1.0)),
        base.clone().with_streams(PositionStreams::new(true, false)),
        ZRequest::new(LAYER, second(), vision()),
        ZRequest::new(OTHER_LAYER, first(), vision()),
        ZRequest::new(
            LAYER,
            first(),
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
    let on_only = request().with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    match convert_z(&unreadable, &on_only, &ReadContext::new()) {
        Err(error) => assert!(
            matches!(error.kind(), ErrorKind::NotPresent { what } if what.contains("state")),
            "{error:?}"
        ),
        Ok(_) => panic!("expected the failure of the rows"),
    }
}
