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

//! The accessor of the power conversion, [`convert_power`], on a build made in memory (IP-30 phase 30D; decisions D30-1 to D30-6; requirement BL-PR-03).
//!
//! A build made here needs no HDF5, which is the point of reading through `BuildSource`, and it reaches branches that the miniatures cannot (a laser with no power channel, a power dataset that
//! cannot be read, a power shorter than the state). **Each test names a claim:** the accessor converts as the converter does by hand, through the rows the selection keeps, with the conversion
//! the request carries and says it used; **the conversion is checked before anything is read**; a power that cannot be had is the laser's reason, with its own words; there is no cut to a common
//! length; and a failure of what the laser shares is an error and not an absence.
//!
//! The numbers that Vision's behaviour is checked against (its vectors) are run through the function by `power_conversion_vectors.rs`, and through the accessor on the miniatures by
//! `rust/build-log/tests/power_conversion_vectors.rs`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use build_log_model::{
    BuildIdentity, BuildMeta, BuildOverview, BuildSource, CancelToken, ChannelDType,
    ChannelDescriptor, ChannelKey, ChannelKind, ClockClass, ColumnData, ColumnRequest,
    ColumnSource, EnumLabels, Equation, EquationKind, Error, ErrorKind, InMemorySource, LaserKey,
    LaserLayerMeta, LaserMeta, LayerDetail, LayerId, NativeIndex, NumericType, Presence,
    ReadContext, ReadSelection, Revision, Shared, StateRows,
};
use build_log_processing::{
    convert_power, ConvertedPower, PowerConversion, PowerConverter, PowerRefusal, PowerRequest,
    PowerUnavailable, Stage,
};

const LAYER: LayerId = LayerId(1);
const OTHER_LAYER: LayerId = LayerId(2);

fn first() -> LaserKey {
    LaserKey::new("Laser_1", 1)
}

fn second() -> LaserKey {
    LaserKey::new("Laser_2", 2)
}

/// What a laser has in layer 1: the number of rows of its power and of its state (`None` for a channel it does not have), and the type its power is stored as.
#[derive(Clone)]
struct Spec {
    state: Option<usize>,
    power: Option<usize>,
    stored: NumericType,
}

impl Spec {
    /// A power and a state of `n` rows, the power stored as 32-bit floats (as the files hold it).
    fn of(n: usize) -> Spec {
        Spec {
            state: Some(n),
            power: Some(n),
            stored: NumericType::F32,
        }
    }
}

/// The volts of a channel of `n` rows: a ramp, with the values that a conversion can mishandle at fixed places (a negative zero, a NaN with a payload, an infinity, a subnormal).
fn volts_of(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| match i {
            3 => -0.0,
            5 => f32::from_bits(0x7fc0_0123),
            7 => f32::INFINITY,
            8 => f32::from_bits(1),
            _ => 0.25 * i as f32 - 1.0,
        })
        .collect()
}

fn bits_of(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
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

/// A source of two layers: `Laser_1` in layer 1 as `spec` says, and `Laser_2` in layer 2 only (so it is in the build and not in layer 1). **No laser has a position channel**: the power is its own
/// accessor and needs none.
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
    let rows = [spec.state, spec.power]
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
    if let Some(n) = spec.power {
        laser.channels.push(descriptor(
            "power",
            ChannelKind::LaserPower,
            ChannelDType::Numeric(spec.stored),
            n,
        ));
        let volts = volts_of(n);
        let column = match spec.stored {
            NumericType::F64 => {
                ColumnData::F64(Shared::new(volts.iter().map(|v| f64::from(*v)).collect()))
            }
            _ => ColumnData::F32(Shared::new(volts)),
        };
        source.insert(LAYER, Some(first()), ChannelKey::new(["power"]), column);
    }
    build.add_laser(laser);
    // the second laser records something in layer 2 only
    let mut other = LaserMeta::new(second());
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

/// A file's polynomial equation: `1.5 + 2 v + 0.1 v^2`.
fn polynomial() -> PowerConversion {
    PowerConversion::Equation(
        Equation::new(EquationKind::Polynomial)
            .with_constant("c0", 1.5)
            .with_constant("c1", 2.0)
            .with_constant("c2", 0.1),
    )
}

/// A line, as a machine's rule is given: `slope x v + intercept`.
fn line() -> PowerConversion {
    PowerConversion::Line {
        slope: 105.263,
        intercept: -5.263,
    }
}

fn request(conversion: PowerConversion) -> PowerRequest {
    PowerRequest::new(LAYER, first(), conversion)
}

fn ask(
    source: &dyn BuildSource,
    request: &PowerRequest,
) -> Result<ConvertedPower, PowerUnavailable> {
    convert_power(source, request, &ReadContext::new()).expect("a laser and a layer of the build")
}

/// What the converter gives by hand for the volts of the rows `rows` of a channel of `total` rows.
fn by_hand(conversion: &PowerConversion, total: usize, rows: &[usize]) -> Vec<f32> {
    let converter = PowerConverter::new(conversion).expect("a usable conversion");
    let volts = volts_of(total);
    rows.iter().map(|r| converter.watts(volts[*r])).collect()
}

/// The native index of the rows that `selection` keeps of a column of `len` rows of the first laser.
fn native_index_of(source: &InMemorySource, selection: &ReadSelection, len: usize) -> NativeIndex {
    source
        .laser_rows(LAYER, &first(), selection, &ReadContext::new())
        .expect("the rows")
        .native_index(len)
}

// ---------------------------------------------------------------- the accessor does what the pieces do by hand

#[test]
fn each_form_is_converted_as_the_converter_does_by_hand_and_the_result_says_what_it_used() {
    let source = build(&Spec::of(10));
    let all: Vec<usize> = (0..10).collect();
    for (what, conversion) in [
        ("an equation", polynomial()),
        ("a line", line()),
        ("unchanged", PowerConversion::Unchanged),
    ] {
        let converted = ask(&source, &request(conversion.clone())).expect("a conversion");
        assert_eq!(
            bits_of(converted.values()),
            bits_of(&by_hand(&conversion, 10, &all)),
            "{what}"
        );
        assert_eq!(
            converted.rows(),
            &native_index_of(&source, &ReadSelection::new(), 10),
            "{what}"
        );
        assert_eq!(converted.len(), 10, "{what}");
        assert!(!converted.is_empty(), "{what}");
        assert_eq!(
            (converted.layer(), converted.laser()),
            (LAYER, &first()),
            "{what}"
        );
        // what it was made with is what was asked: where it came from is the caller's knowledge
        assert_eq!(converted.conversion(), &conversion, "{what}");
    }
}

#[test]
fn unchanged_returns_the_volts_with_their_bits_and_says_it_converted_nothing() {
    let source = build(&Spec::of(10));
    let converted = ask(&source, &request(PowerConversion::Unchanged)).expect("a conversion");
    // the negative zero, the NaN's payload, the infinity and the subnormal all survive
    assert_eq!(bits_of(converted.values()), bits_of(&volts_of(10)));
    assert_eq!(converted.values()[3].to_bits(), 0x8000_0000);
    assert_eq!(converted.values()[5].to_bits(), 0x7fc0_0123);
    assert_eq!(converted.stage(), Stage::Raw);
    // an equation and a line did convert, whatever the numbers
    assert_eq!(
        ask(&source, &request(polynomial()))
            .expect("a conversion")
            .stage(),
        Stage::Physical
    );
    assert_eq!(
        ask(&source, &request(line()))
            .expect("a conversion")
            .stage(),
        Stage::Physical
    );
    // a line of slope 1 is not "unchanged": it turns the negative zero into a positive one
    let identity = PowerConversion::Line {
        slope: 1.0,
        intercept: 0.0,
    };
    let converted = ask(&source, &request(identity)).expect("a conversion");
    assert_eq!(converted.values()[3].to_bits(), 0);
    assert_eq!(converted.stage(), Stage::Physical);
}

#[test]
fn the_values_can_be_taken_out_and_are_the_same_values() {
    let source = build(&Spec::of(10));
    let converted = ask(&source, &request(line())).expect("a conversion");
    let before = bits_of(converted.values());
    let rows = converted.rows().clone();
    let (values, native_index) = converted.into_parts();
    assert_eq!(bits_of(&values), before);
    assert_eq!(native_index, rows);
}

#[test]
fn the_selection_chooses_the_rows_and_the_power_is_cut_with_them() {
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
    for (what, selection, rows) in cases {
        let asked = request(line()).with_selection(selection);
        let converted = ask(&source, &asked).expect("a conversion");
        assert_eq!(
            bits_of(converted.values()),
            bits_of(&by_hand(&line(), 10, &rows)),
            "{what}"
        );
        // each sample says where in the stored column it was
        assert_eq!(
            converted.rows(),
            &native_index_of(&source, &selection, 10),
            "{what}"
        );
        assert_eq!(converted.len(), rows.len(), "{what}");
    }
}

#[test]
fn the_power_is_read_at_f32_as_vision_reads_it() {
    // a dataset stored as 64-bit floats is narrowed to 32 bits BEFORE it is converted. The volts are ones that a 32-bit float cannot hold, so that narrowing first and converting in 64 bits
    // give different watts: the first value, 1 + 2^-24, is halfway between two 32-bit floats and narrows to 1.0
    let volts: Vec<f64> = vec![
        1.0 + 2f64.powi(-24),
        0.1,
        1.0 / 3.0,
        12345.678,
        -0.0,
        std::f64::consts::PI,
        2.5,
        -7.123_456_789_012_345,
        100.1,
        0.25,
    ];
    let mut wide = Spec::of(10);
    wide.stored = NumericType::F64;
    let mut source = build(&wide);
    source.insert(
        LAYER,
        Some(first()),
        ChannelKey::new(["power"]),
        ColumnData::F64(Shared::new(volts.clone())),
    );
    let converted = ask(&source, &request(line())).expect("a conversion");
    // what the converter gives for the volts narrowed to 32 bits, as Vision reads them
    let converter = PowerConverter::new(&line()).expect("a usable conversion");
    let narrowed_first: Vec<f32> = volts.iter().map(|v| converter.watts(*v as f32)).collect();
    assert_eq!(bits_of(converted.values()), bits_of(&narrowed_first));
    // the case tells the two orders apart: converting in 64 bits and narrowing the result gives other watts (100.00000762939453 against 100.0 for the first value)
    let converted_in_f64_first = (105.263 * volts[0] + -5.263) as f32;
    assert_ne!(
        converted_in_f64_first.to_bits(),
        narrowed_first[0].to_bits(),
        "the fixture must distinguish narrowing before the conversion"
    );
    assert_eq!(narrowed_first[0], 100.0);
}

#[test]
fn the_power_does_not_need_any_position_channel() {
    // the build has no X, Y or Z for any laser, and the power is converted
    let source = build(&Spec::of(10));
    let laser = source
        .build()
        .expect("the build")
        .laser(&first())
        .expect("the laser")
        .channels
        .iter()
        .map(|channel| channel.kind.clone())
        .collect::<Vec<_>>();
    assert!(laser.contains(&ChannelKind::LaserPower));
    assert!(!laser
        .iter()
        .any(|kind| matches!(kind, ChannelKind::CommandedPosition { .. })));
    assert_eq!(
        ask(&source, &request(line())).expect("a conversion").len(),
        10
    );
}

// ---------------------------------------------------------------- the conversion is checked before anything is read

#[test]
fn a_conversion_that_is_refused_is_the_reason_and_nothing_is_read() {
    // reading the power would fail with a cancellation, which is an error: so a refusal that is returned as a reason proves that the read never began
    let source = FailingRead {
        inner: build(&Spec::of(10)),
        channel: ChannelKey::new(["power"]),
        kind: ErrorKind::Cancelled,
    };
    let unknown =
        PowerConversion::Equation(Equation::new(EquationKind::Other("EXPONENTIAL".into())));
    assert!(matches!(
        ask(&source, &request(unknown)).expect_err("an algorithm the library does not name"),
        PowerUnavailable::ConversionRefused(PowerRefusal::UnknownAlgorithm { .. })
    ));
    let missing =
        PowerConversion::Equation(Equation::new(EquationKind::Linear).with_constant("a", 2.0));
    assert!(matches!(
        ask(&source, &request(missing)).expect_err("no intercept"),
        PowerUnavailable::ConversionRefused(PowerRefusal::MissingConstant { .. })
    ));
    let not_a_number = PowerConversion::Line {
        slope: f64::NAN,
        intercept: 0.0,
    };
    let reason = ask(&source, &request(not_a_number)).expect_err("a slope that is not a number");
    assert!(matches!(
        reason,
        PowerUnavailable::ConversionRefused(PowerRefusal::NotFinite { .. })
    ));
    // the reason carries the conversion's own words
    assert!(reason.to_string().contains("slope"), "{reason}");
    // the same conversion on a source that reads fine is a power, so it was the refusal that stopped it
    assert!(ask(&build(&Spec::of(10)), &request(line())).is_ok());
}

#[test]
fn the_library_never_repairs_a_conversion_into_another() {
    // a refused equation is not turned into pass-through or into a line: which conversion to try next is the consumer's policy
    let refused = PowerConversion::Equation(Equation::new(EquationKind::Polynomial));
    let reason = ask(&build(&Spec::of(10)), &request(refused)).expect_err("no constants");
    assert!(matches!(
        reason,
        PowerUnavailable::ConversionRefused(PowerRefusal::MissingConstant { .. })
    ));
}

// ---------------------------------------------------------------- a power that cannot be had

#[test]
fn a_laser_with_no_power_channel_in_the_layer_has_no_power_and_the_reason_says_so() {
    let mut spec = Spec::of(10);
    spec.power = None;
    assert_eq!(
        ask(&build(&spec), &request(line())).expect_err("no power channel"),
        PowerUnavailable::NoChannel
    );
}

#[test]
fn a_dataset_that_cannot_be_read_is_an_absence_with_the_reason() {
    let failing = |kind: ErrorKind| FailingRead {
        inner: build(&Spec::of(10)),
        channel: ChannelKey::new(["power"]),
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
        match ask(&failing(kind.clone()), &request(line())).expect_err("no power") {
            PowerUnavailable::Unreadable { reason } => assert!(!reason.is_empty(), "{kind:?}"),
            other => panic!("{kind:?}: {other:?}"),
        }
    }
    // the reason is the source's own account
    let source = failing(ErrorKind::Corrupt {
        detail: "the chunk is damaged".into(),
    });
    let PowerUnavailable::Unreadable { reason } =
        ask(&source, &request(line())).expect_err("no power")
    else {
        panic!("not unreadable");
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
        let error = convert_power(
            &failing(kind.clone()),
            &request(line()),
            &ReadContext::new(),
        )
        .expect_err("a failure and not an absence");
        assert_eq!(error.kind(), &kind);
    }
}

#[test]
fn a_power_shorter_than_the_state_comes_back_shorter_and_is_no_error() {
    // the power has 6 rows, the state 10
    let mut spec = Spec::of(10);
    spec.power = Some(6);
    let source = build(&spec);
    let converted = ask(&source, &request(line())).expect("a conversion");
    assert_eq!(converted.len(), 6);
    assert_eq!(
        converted.rows(),
        &native_index_of(&source, &ReadSelection::new(), 6)
    );
    // with a filter the rows are those it kept below the power's own length
    let on_only = ReadSelection::new().with_rows(StateRows::OnOnly);
    let converted = ask(&source, &request(line()).with_selection(on_only)).expect("a conversion");
    let below_six: Vec<usize> = (0..6).filter(|i| is_on(*i)).collect();
    assert_eq!(
        bits_of(converted.values()),
        bits_of(&by_hand(&line(), 6, &below_six))
    );
    // and a power longer than the state is no error either
    let mut longer = Spec::of(10);
    longer.power = Some(14);
    assert_eq!(
        ask(&build(&longer), &request(line()))
            .expect("a conversion")
            .len(),
        14
    );
}

// ---------------------------------------------------------------- the laser, and what its rows need

#[test]
fn a_laser_the_layer_does_not_record_is_an_absence_and_one_the_build_does_not_hold_a_failure() {
    let source = build(&Spec::of(10));
    // a laser the build holds, in a layer that does not record it
    assert_eq!(
        ask(&source, &PowerRequest::new(LAYER, second(), line())).expect_err("not in the layer"),
        PowerUnavailable::LaserNotInLayer
    );
    // a laser the build does not hold at all
    let nobody = PowerRequest::new(LAYER, LaserKey::new("Laser_9", 9), line());
    let error = convert_power(&source, &nobody, &ReadContext::new())
        .expect_err("the build holds no such laser");
    assert!(
        matches!(error.kind(), ErrorKind::NotPresent { .. }),
        "{error}"
    );
    // a read that is cancelled is an error, whichever read the cancellation reaches
    let token = CancelToken::new();
    token.cancel();
    let error = convert_power(
        &source,
        &request(line()),
        &ReadContext::new().with_cancel(token),
    )
    .expect_err("cancelled");
    assert!(matches!(error.kind(), ErrorKind::Cancelled), "{error}");
}

#[test]
fn a_selection_that_needs_a_state_the_laser_lacks_says_so_and_a_stride_alone_does_not_need_one() {
    let mut no_state = Spec::of(10);
    no_state.state = None;
    let source = build(&no_state);
    let on_only = request(line()).with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    assert_eq!(
        ask(&source, &on_only).expect_err("no state"),
        PowerUnavailable::FilterNeedsState
    );
    let strided = request(line()).with_selection(ReadSelection::new().with_stride(3));
    let converted = ask(&source, &strided).expect("a stride needs no state");
    assert_eq!(converted.len(), 4);
}

/// A lazy file's source, as far as these tests need it: **the build cannot be had** (a layer elsewhere is damaged, and a lazy source reads every layer to make the build), and the overview
/// names the first laser by another name of the same number (`Laser_01` where the layer records `Laser_1`), which is what sends an accessor that wants a calibration to the build.
struct LazyWithADamagedLayer {
    inner: InMemorySource,
    builds_asked: AtomicUsize,
}

impl ColumnSource for LazyWithADamagedLayer {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        self.inner.read(request, context)
    }
}

impl BuildSource for LazyWithADamagedLayer {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.builds_asked.fetch_add(1, Ordering::SeqCst);
        Err(Error::new(ErrorKind::Corrupt {
            detail: "a layer that the build holds is damaged".to_string(),
        }))
    }

    fn revision(&self) -> Result<Revision, Error> {
        self.inner.revision()
    }

    fn layer_meta(&self, layer: LayerId) -> Result<Arc<LayerDetail>, Error> {
        self.inner.layer_meta(layer)
    }

    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        let mut overview = (*self.inner.overview()?).clone();
        for named in &mut overview.lasers {
            if named.key == first() {
                named.key = LaserKey::new("Laser_01", 1);
            }
        }
        Ok(Arc::new(overview))
    }
}

#[test]
fn a_laser_that_the_layer_records_never_asks_for_the_build_or_the_calibration() {
    let lazy = LazyWithADamagedLayer {
        inner: build(&Spec::of(10)),
        builds_asked: AtomicUsize::new(0),
    };
    // the test is about the case that sends a request for a calibration to the build: the overview names the laser by another name of the same number
    let overview = lazy.overview().expect("an overview");
    assert!(
        overview
            .lasers
            .iter()
            .any(|named| named.key.key == "Laser_01"),
        "the overview names the laser Laser_01"
    );
    let converted = convert_power(&lazy, &request(line()), &ReadContext::new())
        .expect("a laser that the layer records needs no build")
        .expect("a power");
    assert_eq!(converted.len(), 10);
    assert_eq!(
        lazy.builds_asked.load(Ordering::SeqCst),
        0,
        "the power needs no calibration, so the build is not asked"
    );
    // a laser that the layer does not record has to ask the build, to say whether it is an absence or a failure, and a build that cannot be had is that failure's own error
    let other = convert_power(
        &lazy,
        &PowerRequest::new(LAYER, second(), line()),
        &ReadContext::new(),
    );
    assert!(other.is_err(), "{other:?}");
    assert!(lazy.builds_asked.load(Ordering::SeqCst) > 0);
}

#[test]
fn a_state_channel_that_the_layer_records_and_cannot_be_read_is_a_failure_of_the_rows_and_not_a_missing_state(
) {
    let on_only = request(line()).with_selection(ReadSelection::new().with_rows(StateRows::OnOnly));
    // the layer records the state and its dataset is not there: the rows cannot be chosen, and the source's own reason is the answer
    let unreadable = FailingRead {
        inner: build(&Spec::of(10)),
        channel: ChannelKey::new(["state"]),
        kind: ErrorKind::NotPresent {
            what: "the dataset of the state".to_string(),
        },
    };
    let outcome = convert_power(&unreadable, &on_only, &ReadContext::new());
    match outcome {
        Err(error) => assert!(
            matches!(error.kind(), ErrorKind::NotPresent { what } if what.contains("state")),
            "{error:?}"
        ),
        other => panic!("expected the failure of the rows, got {other:?}"),
    }
    // and a layer that records no state channel for the laser is still "needs a state"
    let mut no_state = Spec::of(10);
    no_state.state = None;
    assert_eq!(
        ask(&build(&no_state), &on_only).expect_err("no state"),
        PowerUnavailable::FilterNeedsState
    );
}

// ---------------------------------------------------------------- the request

#[test]
fn a_request_compares_and_hashes_by_what_it_asks() {
    let base = request(line());
    assert_eq!(base, request(line()));
    let mut seen = HashSet::new();
    seen.insert(base.clone());
    assert!(seen.contains(&request(line())));
    let slope = |slope: f64| PowerConversion::Line {
        slope,
        intercept: -5.263,
    };
    let others = [
        base.clone()
            .with_selection(ReadSelection::new().with_stride(2)),
        PowerRequest::new(LAYER, second(), line()),
        PowerRequest::new(OTHER_LAYER, first(), line()),
        request(PowerConversion::Unchanged),
        request(polynomial()),
        // one bit of one number is another request
        request(slope(105.263 + f64::EPSILON * 128.0)),
        request(PowerConversion::Line {
            slope: 105.263,
            intercept: -5.264,
        }),
        // the same constants under another algorithm are another request
        request(PowerConversion::Equation(
            Equation::new(EquationKind::Linear)
                .with_constant("c0", 1.5)
                .with_constant("c1", 2.0),
        )),
    ];
    for other in others {
        assert_ne!(other, base);
        assert!(!seen.contains(&other));
    }
    // numbers are compared by their bits: a negative zero is not a zero, and a NaN is the same NaN
    assert_ne!(request(slope(0.0)), request(slope(-0.0)));
    assert_eq!(request(slope(f64::NAN)), request(slope(f64::NAN)));
    // two equations are the same request when they have the same algorithm and the same constants
    assert_eq!(request(polynomial()), request(polynomial()));
    let other_constant = PowerConversion::Equation(
        Equation::new(EquationKind::Polynomial)
            .with_constant("c0", 1.5)
            .with_constant("c1", 2.0)
            .with_constant("c2", 0.2),
    );
    assert_ne!(request(polynomial()), request(other_constant));
    let linear = |name: &str| {
        PowerConversion::Equation(
            Equation::new(EquationKind::Linear)
                .with_constant(name, 1.0)
                .with_constant("a", 2.0),
        )
    };
    assert_ne!(request(linear("b")), request(linear("c")));
    // the same constants under another algorithm, and the constants of an equation by their bits
    let of_kind = |kind: EquationKind| {
        PowerConversion::Equation(
            Equation::new(kind)
                .with_constant("c0", 1.5)
                .with_constant("c1", 2.0),
        )
    };
    assert_ne!(
        request(of_kind(EquationKind::Linear)),
        request(of_kind(EquationKind::Polynomial))
    );
    let with_c1 = |value: f64| {
        PowerConversion::Equation(
            Equation::new(EquationKind::Polynomial)
                .with_constant("c0", 1.5)
                .with_constant("c1", value),
        )
    };
    // one unit of the last place of an `f64`, which a `f32` cannot hold, is another request
    assert_ne!(
        request(with_c1(2.0)),
        request(with_c1(2.0 + f64::EPSILON * 2.0))
    );
    assert_ne!(request(with_c1(0.0)), request(with_c1(-0.0)));
    assert_ne!(request(with_c1(-2.0)), request(with_c1(2.0)));
    assert_eq!(request(with_c1(f64::NAN)), request(with_c1(f64::NAN)));
}
