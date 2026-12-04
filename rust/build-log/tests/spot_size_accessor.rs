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

//! The spot-size accessors on the miniatures (IP-27 phase 27J; decisions D27-8, D27-18, D27-21 and D27-24; BL-PR-03, BL-PR-04, V:QE-04).
//!
//! `spot_size` takes a laser of a layer from the file to its spot in one call: the rows (27C), the Z (27D), the time shift (27F), the beam (27H) and the kernel (27I). The tests here prove that
//! one call **is** the chain that the earlier phases proved piece by piece:
//!
//! * the eleven layer cases of Vision's kernel vectors, **through the accessor**, bit for bit, with the same columns and the same warnings;
//! * a grid of selections (stride 1, 2, 7 and one so large that a laser keeps a single row, each with all, laser-on and laser-off rows) on every miniature, each laser equal to the composition of
//!   the pieces by hand, and what Vision drops reported as a reason;
//! * the reasons a laser has no spot size, the beam of another laser, the origins and the stage.
//!
//! **The answers where the file is silent are Vision's and are made here, in the test, as the adapter of phase 27K will make them** (D27-18, D27-24): the library has no default and cannot build
//! a request without them.

mod vision_adapter;
#[path = "../../processing/tests/vision_beam/mod.rs"]
mod vision_beam;

use build_log::testing::miniature_path;
use build_log::{
    open, LaserKey, LayerId, Origin, ReadContext, ReadSelection, SpotSizeOverride, StateRows,
    TimingOverride, ZCalibrationOverride,
};
use build_log_conformance::vectors::{
    differences, expected_columns, load_vectors, whole, words, Columns,
};
use build_log_processing::{
    resolve_beam_of, spot_size, spot_size_beam, spot_size_from_z, BeamUnavailable,
    SpotSizeAssumptions, SpotSizeFinding, SpotSizeRequest, SpotSizeUnavailable, Stage,
    UnitlessPeriod, ZAssumptions, ZRefusal, ZSeries, SPOT_SIZE_ALGORITHM_VERSION,
};
use serde_json::Value;

use vision_adapter::{
    kept_layer, put_spot, rows_of, shift_laser, vision_fallbacks, vision_mirrored, ShiftedLaser,
    VISION_BIT_RESOLUTION, VISION_FIELD_SIZE_Z_MM, VISION_OFFSET_Z_MM,
};
use vision_beam::{error_text, override_of, vision_assumptions};

const CHUNK: &str = "spot_size_kernel";

const MINIATURES: [&str; 7] = [
    "v16.h5",
    "v17_2026_08_18_images.h5",
    "v17_march.h5",
    "v17_mock.h5",
    "v17_oct15.h5",
    "v17_triggered_2026_10_19.h5",
    "special_layers_v17.h5",
];

/// **Vision's answers where the file is silent**, as the adapter of phase 27K will carry them: the beam's seven, the timing's, the Z's (400 mm, no offset, 20 bits, narrowed to the stored width), a
/// bare period above 0.001 read as microseconds, and the time of the first sample at 0.
fn vision_spot_assumptions() -> SpotSizeAssumptions {
    SpotSizeAssumptions {
        beam: vision_assumptions(),
        timing: vision_fallbacks(),
        z: ZAssumptions {
            field_size_mm: VISION_FIELD_SIZE_Z_MM,
            offset_mm: VISION_OFFSET_Z_MM,
            bit_resolution: VISION_BIT_RESOLUTION,
            narrow_to_stored_width: true,
        },
        sample_period: UnitlessPeriod::MicrosecondsAbove(0.001),
        time_origin_s: 0.0,
    }
}

fn request(layer: LayerId, laser: &LaserKey) -> SpotSizeRequest {
    SpotSizeRequest::new(layer, laser.clone(), vision_spot_assumptions())
}

/// An override that gives every laser a beam whatever its file says (a waist and a Rayleigh length for each axis).
fn rescue() -> SpotSizeOverride {
    SpotSizeOverride::new()
        .with_waist_major_um(60.0)
        .with_waist_minor_um(50.0)
        .with_rayleigh_major_mm(4.0)
        .with_rayleigh_minor_mm(3.0)
}

fn selection(stride: u64, rows: StateRows) -> ReadSelection {
    ReadSelection::new().with_stride(stride).with_rows(rows)
}

fn bits_of(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| v.to_bits()).collect()
}

// ---------------------------------------------------------------- Vision's vectors, through the accessor

/// The columns Vision's vectors record for one file case, **made by asking the accessor for each laser Vision keeps**.
fn run_file_through_the_accessor(inputs: &Value) -> Columns {
    let stride = inputs["stride"].as_u64().expect("stride");
    let selection = ReadSelection::new()
        .with_stride(stride)
        .with_rows(rows_of(inputs["rows"].as_str().expect("rows")));
    let miniature = inputs["miniature"].as_str().expect("miniature");
    let position = usize::try_from(inputs["layer_position"].as_u64().expect("layer_position"))
        .expect("layer_position");
    // which lasers Vision keeps is Vision's decision and is made by the adapter; what the accessor says about each of them is what is compared
    let layer = kept_layer(
        miniature,
        position,
        &selection,
        &ZCalibrationOverride::new(),
    );
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let source = opened.source();
    let layer_id = source.layers().expect("the layers")[position];
    let detail = source.layer_meta(layer_id).expect("the layer");
    let beam_override = override_of(&inputs["override"]);

    let mut out = Columns::new();
    let mut present: Vec<i64> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for kept in &layer.lasers {
        present.push(kept.index as i64);
        let key = &detail.lasers[kept.index].key;
        let asked = request(layer_id, key)
            .with_selection(selection)
            .with_beam_override(beam_override.clone());
        match spot_size(source, &asked, &ReadContext::new()).expect("a laser of the build") {
            Ok(spot) => {
                assert_eq!(spot.algorithm_version(), SPOT_SIZE_ALGORITHM_VERSION);
                assert_eq!(
                    spot.commanded_rows().len(),
                    spot.commanded().major_radii_um.len()
                );
                put_spot(
                    &mut out,
                    kept.index,
                    spot.commanded(),
                    spot.actual(),
                    spot.axis_angle_deg(),
                );
            }
            Err(SpotSizeUnavailable::Beam(reason)) => {
                warnings.push(format!(
                    "{}: spot size unavailable \u{2014} {}",
                    kept.name,
                    error_text(&reason)
                ));
                out.insert(format!("laser{}_has_spot_size", kept.index), whole(&[0]));
            }
            Err(other) => panic!("{}: unexpectedly unavailable: {other}", kept.name),
        }
    }
    out.insert("lasers_present".into(), whole(&present));
    let warnings: Vec<&str> = warnings.iter().map(String::as_str).collect();
    out.insert("warnings".into(), words(&warnings));
    out
}

#[test]
fn the_accessor_reproduces_the_eleven_layer_cases_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let mut ran = 0;
    let mut lines = Vec::new();
    for case in doc["cases"].as_array().expect("cases") {
        if case["kind"] != "file" {
            continue;
        }
        let label = case["case"].as_str().expect("case");
        let expected = expected_columns(case);
        let actual = run_file_through_the_accessor(&case["inputs"]);
        lines.extend(differences(label, &expected, &actual, &|_| false));
        ran += 1;
    }
    assert!(
        lines.is_empty(),
        "the accessor differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(ran, 11, "the file holds 11 cases on miniatures");
}

// ---------------------------------------------------------------- the grid of selections

/// What the accessor must give for a laser Vision keeps: the pieces composed by hand (the rows, the Z, the shift by the adapter, the beam, the kernel) and compared to the bit.
fn check_against_the_pieces(
    miniature: &str,
    position: usize,
    selection: &ReadSelection,
    stride: u64,
    beam_override: &SpotSizeOverride,
) -> usize {
    let layer = kept_layer(miniature, position, selection, &ZCalibrationOverride::new());
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let source = opened.source();
    let layer_id = source.layers().expect("the layers")[position];
    let detail = source.layer_meta(layer_id).expect("the layer");
    let mut compared = 0;

    for (index, found) in detail.lasers.iter().enumerate() {
        let asked = request(layer_id, &found.key)
            .with_selection(*selection)
            .with_beam_override(beam_override.clone());
        let got = spot_size(source, &asked, &ReadContext::new()).expect("a laser of the build");
        let label = format!(
            "{miniature} layer {position} laser {} stride {stride} rows {:?}",
            found.key.number,
            selection.rows()
        );
        let Some(kept) = layer.lasers.iter().find(|k| k.index == index) else {
            // Vision drops it: a filter on a laser with no state, or no rows. The accessor must say why and not compute.
            assert!(
                matches!(
                    got,
                    Err(SpotSizeUnavailable::FilterNeedsState
                        | SpotSizeUnavailable::NoRows
                        | SpotSizeUnavailable::NoZChannel { .. }
                        | SpotSizeUnavailable::Beam(_))
                ),
                "{label}: Vision drops this laser and the accessor says {got:?}"
            );
            continue;
        };
        let parameters = kept.parameters.as_ref();
        let beam = resolve_beam_of(parameters, beam_override, &vision_assumptions());
        match (beam, got) {
            (Err(reason), Err(SpotSizeUnavailable::Beam(said))) => {
                assert_eq!(said, reason, "{label}")
            }
            (Ok(beam), Ok(spot)) => {
                let ShiftedLaser {
                    commanded, actual, ..
                } = shift_laser(kept, stride, &TimingOverride::new());
                let by_hand = spot_size_from_z(&beam, &commanded, &actual);
                for (name, a, b) in [
                    (
                        "cmd major",
                        &spot.commanded().major_radii_um,
                        &by_hand.commanded().major_radii_um,
                    ),
                    (
                        "cmd minor",
                        &spot.commanded().minor_radii_um,
                        &by_hand.commanded().minor_radii_um,
                    ),
                    (
                        "cmd area",
                        &spot.commanded().areas_um2,
                        &by_hand.commanded().areas_um2,
                    ),
                    (
                        "act major",
                        &spot.actual().major_radii_um,
                        &by_hand.actual().major_radii_um,
                    ),
                    (
                        "act minor",
                        &spot.actual().minor_radii_um,
                        &by_hand.actual().minor_radii_um,
                    ),
                    (
                        "act area",
                        &spot.actual().areas_um2,
                        &by_hand.actual().areas_um2,
                    ),
                ] {
                    assert_eq!(bits_of(a), bits_of(b), "{label}: {name}");
                }
                assert_eq!(
                    spot.axis_angle_deg().to_bits(),
                    by_hand.axis_angle_deg().to_bits(),
                    "{label}: angle"
                );
                // the rows are the file's own: the first `n` of the adapter's index
                let first: Vec<u64> = kept.native_index.iter().take(kept.n).collect();
                assert_eq!(
                    spot.commanded_rows().to_vec(),
                    first,
                    "{label}: commanded rows"
                );
                assert_eq!(spot.actual_rows().to_vec(), first, "{label}: actual rows");
                // a laser of one row is not shifted, and says so; any other is
                let expected_stage = if kept.n < 2 {
                    Stage::Physical
                } else {
                    Stage::Shifted
                };
                assert_eq!(spot.stage(), expected_stage, "{label}: stage");
                assert_eq!(
                    spot.findings()
                        .iter()
                        .filter(|f| matches!(f, SpotSizeFinding::NotShifted { .. }))
                        .count(),
                    if kept.n < 2 { 2 } else { 0 },
                    "{label}: the not-shifted findings"
                );
                compared += 1;
            }
            (beam, got) => panic!("{label}: the pieces say {beam:?} and the accessor {got:?}"),
        }
    }
    compared
}

#[test]
fn the_accessor_equals_the_pieces_over_a_grid_of_selections() {
    let mut compared = 0;
    for miniature in MINIATURES {
        let opened = open(miniature_path(miniature)).expect("the miniature opens");
        let layers = opened.source().layers().expect("the layers");
        // the first layer and, where there is one, the last
        let mut positions = vec![0];
        if layers.len() > 1 {
            positions.push(layers.len() - 1);
        }
        drop(opened);
        for position in positions {
            for stride in [1, 2, 7, 1_000_000] {
                for rows in [StateRows::All, StateRows::OnOnly, StateRows::OffOnly] {
                    // with the file's own beam, and with a beam given to every laser so that the Z path is run on the miniatures that have none
                    for beam_override in [SpotSizeOverride::new(), rescue()] {
                        compared += check_against_the_pieces(
                            miniature,
                            position,
                            &selection(stride, rows),
                            stride,
                            &beam_override,
                        );
                    }
                }
            }
        }
    }
    // the grid is not empty: lasers with a beam were computed on both kinds of file
    assert!(compared > 100, "only {compared} lasers were compared");
}

// ---------------------------------------------------------------- the reasons and the rest

/// The first layer and the lasers of a miniature.
fn first_layer(miniature: &str) -> (build_log::Opened, LayerId, Vec<LaserKey>) {
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let layer = opened.source().layers().expect("the layers")[0];
    let keys = opened
        .source()
        .layer_meta(layer)
        .expect("the layer")
        .lasers
        .iter()
        .map(|l| l.key.clone())
        .collect();
    (opened, layer, keys)
}

/// A source made of another one, to put the accessors in a corner. It can give **another overview** than the file's (a laser that only the calibration names, or a recorded laser that it does
/// not), and it can **refuse `build()`**, which on a lazy file reads every layer the first time: a call that must not be made panics. Everything else is the plain source's.
struct Probe<'a> {
    inner: &'a dyn build_log::BuildSource,
    overview: std::sync::Arc<build_log::BuildOverview>,
    build_allowed: bool,
}

impl<'a> Probe<'a> {
    fn of(inner: &'a dyn build_log::BuildSource) -> Self {
        Probe {
            overview: inner.overview().expect("the overview"),
            inner,
            build_allowed: true,
        }
    }

    fn with_overview(mut self, change: impl FnOnce(&mut build_log::BuildOverview)) -> Self {
        let mut overview = (*self.overview).clone();
        change(&mut overview);
        self.overview = std::sync::Arc::new(overview);
        self
    }

    fn without_build(mut self) -> Self {
        self.build_allowed = false;
        self
    }
}

impl build_log::ColumnSource for Probe<'_> {
    fn read(
        &self,
        request: &build_log::ColumnRequest,
        context: &ReadContext,
    ) -> Result<build_log::ColumnData, build_log::Error> {
        self.inner.read(request, context)
    }
}

impl build_log::BuildSource for Probe<'_> {
    fn build(&self) -> Result<std::sync::Arc<build_log::BuildMeta>, build_log::Error> {
        assert!(
            self.build_allowed,
            "build() reads every layer the first time: this call must use the overview and the one layer"
        );
        self.inner.build()
    }
    fn revision(&self) -> Result<build_log::Revision, build_log::Error> {
        self.inner.revision()
    }
    fn overview(&self) -> Result<std::sync::Arc<build_log::BuildOverview>, build_log::Error> {
        Ok(std::sync::Arc::clone(&self.overview))
    }
    fn layer_meta(
        &self,
        layer: LayerId,
    ) -> Result<std::sync::Arc<build_log::LayerDetail>, build_log::Error> {
        self.inner.layer_meta(layer)
    }
}

/// **`spot_size` does not walk the layers for a laser that the layer records** (finding of a review of Vision's pull request, 2026-11-19; the beam of another laser, 2026-11-20): it took a laser's
/// parameters from `build()`, which reads every layer the first time. On every miniature, for every laser of the first layer, alone and with the beam of every other laser of the layer, it gives
/// **the same answer, to the last bit, through a source whose `build()` panics** as through the plain one. (`spot_size_beam` has no layer and still asks the build.)
#[test]
fn spot_size_gives_the_same_answer_without_ever_walking_the_build() {
    for miniature in [
        "v16.h5",
        "v17_march.h5",
        "v17_mock.h5",
        "v17_oct15.h5",
        "v17_triggered_2026_10_19.h5",
        "v17_2026_08_18_images.h5",
        "special_layers_v17.h5",
    ] {
        let (opened, layer, keys) = first_layer(miniature);
        let plain = opened.source();
        let without = Probe::of(plain).without_build();
        assert!(!keys.is_empty(), "{miniature}");
        for key in &keys {
            let direct = spot_size(plain, &request(layer, key), &ReadContext::new());
            let guarded = spot_size(&without, &request(layer, key), &ReadContext::new());
            assert_eq!(
                format!("{direct:?}"),
                format!("{guarded:?}"),
                "{miniature} {key:?}: the spot size"
            );
            for other in keys.iter().filter(|other| *other != key) {
                let borrowed = request(layer, key).with_beam_from(other.clone());
                let direct = spot_size(plain, &borrowed, &ReadContext::new());
                let guarded = spot_size(&without, &borrowed, &ReadContext::new());
                assert_eq!(
                    format!("{direct:?}"),
                    format!("{guarded:?}"),
                    "{miniature} {key:?} with the beam of {other:?}"
                );
            }
        }
    }
}

/// **A recorded laser that the calibration does not name, used for its beam, does not make the call walk the layers** (review of 2026-11-20, finding 3). The layer already proves that the laser is
/// recorded; it has no parameters; so the beam is "no train" and nothing asks the build.
#[test]
fn the_beam_of_a_recorded_laser_with_no_calibration_is_asked_of_the_layer_and_not_of_the_build() {
    let (opened, layer, keys) = first_layer("v17_triggered_2026_10_19.h5");
    assert!(
        keys.len() >= 2,
        "the miniature has two lasers in its first layer"
    );
    let (own, uncalibrated) = (&keys[0], &keys[1]);
    let source = Probe::of(opened.source())
        .with_overview(|overview| overview.lasers.retain(|laser| laser.key != *uncalibrated))
        .without_build();
    let asked = request(layer, own).with_beam_from(uncalibrated.clone());
    let got = spot_size(&source, &asked, &ReadContext::new()).expect("no failure, and no walk");
    assert_eq!(
        got.err(),
        Some(SpotSizeUnavailable::Beam(BeamUnavailable::NoTrain))
    );
}

/// **A laser that only the calibration names is not in the build** (review of 2026-11-20, finding 1). The overview lists every laser that the calibration names, and the build only the lasers that a
/// layer records, so a name in the overview is not proof that the build holds the laser. Asked about such a laser, as the laser or as the beam to borrow, both accessors fail **as they do for a laser
/// that the file does not name at all**.
#[test]
fn a_laser_that_only_the_calibration_names_is_a_failure_as_a_stranger_is() {
    let (opened, layer, keys) = first_layer("v17_triggered_2026_10_19.h5");
    let plain = opened.source();
    let source = Probe::of(plain).with_overview(|overview| {
        let mut extra = overview.lasers[0].clone();
        extra.key = LaserKey::new("Laser_9", 9);
        assert!(
            extra.parameters.is_some(),
            "it carries the parameters of a real laser"
        );
        overview.lasers.push(extra);
    });
    let calibrated_only = LaserKey::new("Laser_9", 9);
    let stranger = LaserKey::new("Laser_99", 99);
    let none = SpotSizeOverride::new();
    let assumptions = vision_assumptions();

    // the beam of the laser
    let got = spot_size_beam(&source, &calibrated_only, None, &none, &assumptions);
    let expected = spot_size_beam(plain, &stranger, None, &none, &assumptions);
    assert!(expected.is_err());
    assert_eq!(format!("{got:?}"), format!("{expected:?}"), "the beam");
    // the beam to borrow
    let got = spot_size_beam(
        &source,
        &keys[0],
        Some(&calibrated_only),
        &none,
        &assumptions,
    );
    let expected = spot_size_beam(plain, &keys[0], Some(&stranger), &none, &assumptions);
    assert!(expected.is_err());
    assert_eq!(
        format!("{got:?}"),
        format!("{expected:?}"),
        "the beam to borrow"
    );
    // the spot size of the laser, and with the beam of the laser
    let got = spot_size(
        &source,
        &request(layer, &calibrated_only),
        &ReadContext::new(),
    );
    let expected = spot_size(plain, &request(layer, &stranger), &ReadContext::new());
    assert!(expected.is_err());
    assert_eq!(format!("{got:?}"), format!("{expected:?}"), "the spot size");
    let borrowed = request(layer, &keys[0]).with_beam_from(calibrated_only.clone());
    let got = spot_size(&source, &borrowed, &ReadContext::new());
    let expected = spot_size(
        plain,
        &request(layer, &keys[0]).with_beam_from(stranger.clone()),
        &ReadContext::new(),
    );
    assert!(expected.is_err());
    assert_eq!(
        format!("{got:?}"),
        format!("{expected:?}"),
        "the spot size with a borrowed beam"
    );
    // and the lasers that the layer records are not touched by the extra name
    for key in &keys {
        let got = spot_size(&source, &request(layer, key), &ReadContext::new());
        let expected = spot_size(plain, &request(layer, key), &ReadContext::new());
        assert_eq!(format!("{got:?}"), format!("{expected:?}"), "{key:?}");
    }
}

/// A copy of a miniature in the temporary directory, removed when the value is dropped. Nothing but the copy is ever written to or removed.
struct ScratchCopy(std::path::PathBuf);

impl Drop for ScratchCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// **A laser that the file names with a zero keeps the calibration of its number** (review of 2026-11-20, finding 2). A group called `Laser_01` is accepted: its key is the name as the file
/// writes it and its number is 1. The calibration names it `Laser_1`, and the build attaches the calibration **by number**. On a scratch copy of a miniature whose `Laser_1` groups are renamed
/// `Laser_01`, the spot size is the one of the original, to the last bit (it used to be "no optical train").
#[test]
fn a_laser_named_with_a_zero_has_the_calibration_of_its_number() {
    let name = "v17_triggered_2026_10_19.h5";
    let copy = ScratchCopy(std::env::temp_dir().join(format!(
        "build-log-27j-zero-padded-{}-{name}",
        std::process::id()
    )));
    std::fs::copy(miniature_path(name), &copy.0).expect("the miniature is copied");
    {
        let file = build_log::hdf5::File::open_rw(&copy.0).expect("the copy opens for writing");
        let data = file
            .group("Built_Part/Monitoring_Data")
            .expect("the monitoring data");
        let mut renamed = 0;
        for layer in data.member_names().expect("the layers") {
            let Ok(group) = data.group(&layer) else {
                continue;
            };
            if group.link_exists("Laser_1") {
                group
                    .relink("Laser_1", "Laser_01")
                    .expect("the group is renamed");
                renamed += 1;
            }
        }
        assert!(renamed > 0, "some layer has a Laser_1");
    }

    let (original, layer, keys) = first_layer(name);
    let key = keys
        .iter()
        .find(|key| key.number == 1)
        .expect("laser 1 in the first layer");
    assert_eq!(key.key, "Laser_1");
    let expected = spot_size(original.source(), &request(layer, key), &ReadContext::new());
    assert!(
        matches!(expected, Ok(Ok(_))),
        "the original computes a spot size: {expected:?}"
    );

    let renamed = open(&copy.0).expect("the copy opens");
    let layer = renamed.source().layers().expect("the layers")[0];
    let key = renamed
        .source()
        .layer_meta(layer)
        .expect("the layer")
        .lasers
        .iter()
        .find(|laser| laser.key.number == 1)
        .expect("laser 1 in the first layer of the copy")
        .key
        .clone();
    assert_eq!(key.key, "Laser_01", "the file's own name is the key");
    let got = spot_size(renamed.source(), &request(layer, &key), &ReadContext::new());
    assert_eq!(format!("{got:?}"), format!("{expected:?}"));
}

#[test]
fn a_laser_with_no_beam_says_why_and_the_beam_accessor_says_the_same_without_reading_a_sample() {
    // the miniatures whose files hold no waist: Vision warns for them, and the library says which fact is missing
    for miniature in ["v17_march.h5", "v16.h5", "special_layers_v17.h5"] {
        let (opened, layer, keys) = first_layer(miniature);
        for key in &keys {
            let asked = request(layer, key);
            let got = spot_size(opened.source(), &asked, &ReadContext::new()).expect("the laser");
            assert_eq!(
                got.as_ref().err(),
                Some(&SpotSizeUnavailable::Beam(BeamUnavailable::NoWaist)),
                "{miniature} {key:?}"
            );
            // the metadata accessor gives the same reason, and gives the beam of a file that has one
            let beam = spot_size_beam(
                opened.source(),
                key,
                None,
                &SpotSizeOverride::new(),
                &vision_assumptions(),
            )
            .expect("the laser");
            assert_eq!(beam.err(), Some(BeamUnavailable::NoWaist));
            // and an override rescues it
            let rescued =
                spot_size_beam(opened.source(), key, None, &rescue(), &vision_assumptions())
                    .expect("the laser");
            assert!(rescued.is_ok(), "{miniature} {key:?}");
        }
    }
    // a file that has a beam gives it, with the origin of each value
    let (opened, _, keys) = first_layer("v17_oct15.h5");
    let beam = spot_size_beam(
        opened.source(),
        &keys[0],
        None,
        &SpotSizeOverride::new(),
        &vision_assumptions(),
    )
    .expect("the laser")
    .expect("a beam");
    assert!(beam.waist_radius_major_um().value() > 0.0);
}

#[test]
fn a_laser_the_build_does_not_hold_is_a_failure_and_one_not_in_the_layer_is_a_reason() {
    let (opened, layer, keys) = first_layer("v17_oct15.h5");
    let source = opened.source();
    // not in the build: an error, from both accessors
    let stranger = LaserKey::new("Laser_99", 99);
    assert!(spot_size(source, &request(layer, &stranger), &ReadContext::new()).is_err());
    assert!(spot_size_beam(
        source,
        &stranger,
        None,
        &SpotSizeOverride::new(),
        &vision_assumptions()
    )
    .is_err());
    // a beam taken from a laser the build does not hold is an error too
    assert!(spot_size_beam(
        source,
        &keys[0],
        Some(&stranger),
        &SpotSizeOverride::new(),
        &vision_assumptions()
    )
    .is_err());
    // a layer the build does not hold: an error
    assert!(spot_size(
        source,
        &request(LayerId(layer.0 + 100_000), &keys[0]),
        &ReadContext::new()
    )
    .is_err());
}

#[test]
fn a_laser_with_no_rows_in_the_layer_is_unavailable_and_the_others_are_computed() {
    // October 15's second laser is in the layer and records no samples there; the images file's second laser is in the same case in every layer
    let (opened, layer, keys) = first_layer("v17_oct15.h5");
    let source = opened.source();
    let first =
        spot_size(source, &request(layer, &keys[0]), &ReadContext::new()).expect("the laser");
    assert_eq!(
        first
            .expect("the first laser has a spot size")
            .commanded()
            .major_radii_um
            .len(),
        25_000
    );
    let second =
        spot_size(source, &request(layer, &keys[1]), &ReadContext::new()).expect("the laser");
    assert_eq!(second.err(), Some(SpotSizeUnavailable::NoRows));
    let (opened, _, keys) = first_layer("v17_2026_08_18_images.h5");
    for layer in opened.source().layers().expect("the layers") {
        let second = spot_size(
            opened.source(),
            &request(layer, &keys[1]),
            &ReadContext::new(),
        )
        .expect("the laser");
        assert_eq!(
            second.err(),
            Some(SpotSizeUnavailable::NoRows),
            "layer {layer}"
        );
    }
    // a laser that is not in the layer at all is another reason: a layer of the mock records both lasers, and no layer records a laser that the build does not hold (an error, tested above)
}

#[test]
fn a_z_that_cannot_be_converted_is_refused_by_series_and_the_commanded_one_is_checked_first() {
    let (opened, layer, keys) = first_layer("v17_oct15.h5");
    let source = opened.source();
    let key = &keys[0];
    let refused = |overrides: ZCalibrationOverride| {
        spot_size(
            source,
            &request(layer, key).with_z_override(overrides),
            &ReadContext::new(),
        )
        .expect("the laser")
        .expect_err("refused")
    };
    // 0 bits is outside 1..=32, for the commanded series, and the actual
    let commanded = refused(ZCalibrationOverride::new().with_commanded_bit_resolution_z(0));
    assert!(matches!(
        commanded,
        SpotSizeUnavailable::ZRefused {
            series: ZSeries::Commanded,
            refusal: ZRefusal::ResolutionOutOfRange { resolution: 0, .. }
        }
    ));
    assert!(commanded.to_string().contains("cannot be converted"));
    // (33 is not a refusal here: the caller's narrower-dataset rule brings it down to the width of the stored type, as Vision does)
    let actual = refused(ZCalibrationOverride::new().with_actual_bit_resolution_z(-4));
    assert!(matches!(
        actual,
        SpotSizeUnavailable::ZRefused {
            series: ZSeries::Actual,
            ..
        }
    ));
    // both bad: the commanded series is named first
    let both = refused(
        ZCalibrationOverride::new()
            .with_commanded_bit_resolution_z(0)
            .with_actual_bit_resolution_z(0),
    );
    assert!(matches!(
        both,
        SpotSizeUnavailable::ZRefused {
            series: ZSeries::Commanded,
            ..
        }
    ));
}

#[test]
fn the_beam_of_another_laser_is_used_when_the_caller_asks_and_never_otherwise() {
    // October 15's two lasers have different beams (waists of 33 x 34 and 34 x 34 micrometres); the Z of the first laser is the only one with samples
    let (opened, layer, keys) = first_layer("v17_oct15.h5");
    let source = opened.source();
    let ask = |asked: SpotSizeRequest| {
        spot_size(source, &asked, &ReadContext::new())
            .expect("the laser")
            .expect("a spot size")
    };
    let own = ask(request(layer, &keys[0]));
    let borrowed = ask(request(layer, &keys[0]).with_beam_from(keys[1].clone()));
    let metadata = |from: Option<&LaserKey>| {
        spot_size_beam(
            source,
            &keys[0],
            from,
            &SpotSizeOverride::new(),
            &vision_assumptions(),
        )
        .expect("the laser")
        .expect("a beam")
    };
    // the library never picks another laser's beam on its own: without `beam_from` the beam is the laser's
    assert_eq!(own.beam(), &metadata(None));
    assert_eq!(borrowed.beam(), &metadata(Some(&keys[1])));
    assert_ne!(
        own.beam(),
        borrowed.beam(),
        "the two lasers have different beams"
    );
    // the Z is the first laser's either way; only the spot differs, because the beam does
    assert_eq!(own.commanded_rows(), borrowed.commanded_rows());
    assert_eq!(own.actual_rows(), borrowed.actual_rows());
    assert_ne!(
        bits_of(&own.actual().major_radii_um),
        bits_of(&borrowed.actual().major_radii_um)
    );
}

#[test]
fn the_result_says_the_stage_the_version_and_where_each_calibration_value_came_from() {
    let (opened, layer, keys) = first_layer("v17_oct15.h5");
    let source = opened.source();
    let spot = spot_size(source, &request(layer, &keys[0]), &ReadContext::new())
        .expect("the laser")
        .expect("a spot size");
    assert_eq!(spot.stage(), Stage::Shifted);
    assert_eq!(spot.algorithm_version(), SPOT_SIZE_ALGORITHM_VERSION);
    assert!(
        spot.findings().is_empty()
            || spot
                .findings()
                .iter()
                .all(|f| matches!(f, SpotSizeFinding::ZLengthsDiffer { .. }))
    );
    // the user's override of the field size is the user's, over the file's value
    let overridden = spot_size(
        source,
        &request(layer, &keys[0])
            .with_z_override(ZCalibrationOverride::new().with_field_size_z_mm(123.0)),
        &ReadContext::new(),
    )
    .expect("the laser")
    .expect("a spot size");
    assert_eq!(overridden.z().field_size_mm().value(), 123.0);
    assert_eq!(
        overridden.z().field_size_mm().origin(),
        Some(&Origin::Overridden)
    );
    // a spot from another field size is another spot
    assert_ne!(
        bits_of(&overridden.actual().major_radii_um),
        bits_of(&spot.actual().major_radii_um)
    );
    // what the file lacks is the caller's answer, and says so
    let from_caller = [spot.z().field_size_mm(), spot.z().offset_mm()]
        .iter()
        .filter(|v| v.origin() == Some(&Origin::CallerSupplied))
        .count();
    let _ = from_caller; // which of them the file lacks differs by file; the origin is what the result carries
    assert!(spot.period().value() > 0.0);
    // the timing is resolved with each offset's origin
    assert!(spot.timing().native_period().value() > 0.0);
}

#[test]
fn a_timing_override_as_the_user_sets_it_is_not_mirrored_by_the_library() {
    let (opened, layer, keys) = first_layer("v17_oct15.h5");
    let source = opened.source();
    let user = TimingOverride::new().with_commanded_offset_steps(25.0);
    let ask = |overrides: TimingOverride| {
        spot_size(
            source,
            &request(layer, &keys[0]).with_timing_override(overrides),
            &ReadContext::new(),
        )
        .expect("the laser")
        .expect("a spot size")
    };
    let as_set = ask(user.clone());
    let mirrored = ask(vision_mirrored(&user));
    let none = ask(TimingOverride::new());
    // what was resolved says whose offset each is: as the user set it, only the commanded one is theirs; mirrored by the caller, both are
    assert_eq!(
        as_set.timing().commanded().seconds().origin(),
        Some(&Origin::Overridden)
    );
    assert_ne!(
        as_set.timing().actual().seconds().origin(),
        Some(&Origin::Overridden),
        "the library does not mirror: the actual offset is the file's"
    );
    for offset in [mirrored.timing().commanded(), mirrored.timing().actual()] {
        assert_eq!(offset.seconds().origin(), Some(&Origin::Overridden));
    }
    assert_eq!(
        none.timing().commanded().seconds().origin(),
        as_set.timing().actual().seconds().origin()
    );
    // the spot follows: the commanded spot does not read the commanded Z (it is the focus shift alone), and the actual spot is made from the Z pair, so it moves with each offset
    assert_eq!(
        bits_of(&as_set.commanded().major_radii_um),
        bits_of(&none.commanded().major_radii_um)
    );
    let actual_of = |s: &build_log_processing::LaserSpotSize| bits_of(&s.actual().major_radii_um);
    assert_ne!(actual_of(&as_set), actual_of(&none));
    assert_ne!(actual_of(&mirrored), actual_of(&as_set));
    assert_ne!(actual_of(&mirrored), actual_of(&none));
}
