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

//! The inputs of the correction of X and Y, resolved on the library's miniatures (IP-28 phase L3a, decisions D27-21, D28-2, D28-4 and D28-5).
//!
//! Each miniature is opened, a laser of its first layer is taken with what the file records for it (the parameter snapshot) and the stored width of its position datasets, and the inputs are
//! resolved for Identity and for BitsGrid. What the miniatures record is pinned here as facts: the scanner of laser 1 is the same in every V17 file, laser 2 differs, and a V16 file records no
//! rotation and the offsets with the opposite sign (decision D28-4: reported as recorded, not corrected). **No call to the corrector, and no grid read:** that is the next phase.

use build_log::testing::miniature_path;
use build_log::{open, Axis, CorrectionOverride, Origin};
use build_log_processing::{
    resolve_correction_inputs, CalibrationProblem, CorrectionAssumptions, CorrectionInputs,
    CorrectionKind, CorrectionUnavailable, PositionStream, StoredXyWidths,
};

/// The six V17 miniatures.
const V17: [&str; 6] = [
    "v17_march.h5",
    "v17_mock.h5",
    "v17_oct15.h5",
    "v17_triggered_2026_10_19.h5",
    "v17_2026_08_18_images.h5",
    "special_layers_v17.h5",
];

/// The inputs of one laser of a miniature's first layer, as the file alone gives them (and the overrides over it).
fn resolve(
    miniature: &str,
    laser: u32,
    kind: CorrectionKind,
    overrides: &CorrectionOverride,
) -> Result<CorrectionInputs, CorrectionUnavailable> {
    let opened = open(miniature_path(miniature)).expect("the miniature opens");
    let source = opened.source();
    let layer = source.layers().expect("the layers")[0];
    let detail = source.layer_meta(layer).expect("the layer");
    let build = source.build().expect("the build");
    let found = detail
        .lasers
        .iter()
        .find(|l| l.key.number == laser)
        .expect("the laser is in the layer");
    let parameters = build.laser(&found.key).and_then(|l| l.parameters.as_ref());
    let widths = StoredXyWidths::of_channels(&found.channels);
    resolve_correction_inputs(
        parameters,
        &widths,
        overrides,
        &CorrectionAssumptions::new(kind),
    )
}

fn none() -> CorrectionOverride {
    CorrectionOverride::new()
}

fn offsets(inputs: &CorrectionInputs) -> (f64, f64) {
    let at = |axis| inputs.axis(axis).expect("X and Y").offset_mm().value();
    (at(Axis::X), at(Axis::Y))
}

#[test]
fn the_march_miniature_gives_the_scanner_that_it_records_for_both_kinds() {
    for kind in [CorrectionKind::Identity, CorrectionKind::BitsGrid] {
        let one = resolve("v17_march.h5", 1, kind, &none()).expect("laser 1");
        assert_eq!(one.kind(), kind);
        for axis in [Axis::X, Axis::Y] {
            let a = one.axis(axis).expect("axis");
            assert_eq!(a.field_size_mm().map(|v| v.value()), Some(600.0));
            assert_eq!(a.common_target(), 20, "20-bit codes on both streams");
            assert_eq!(a.depth(PositionStream::Commanded).stored(), Some(32));
        }
        assert_eq!(offsets(&one), (-87.5, 23.5));
        assert_eq!(one.rotation_deg().map(|v| v.value()), Some(0.0));
        assert!(one.findings().is_empty());
        // the files carry no flip: both are off, and the origin says that the library defaulted them (decision D28-5)
        for axis in [Axis::X, Axis::Y] {
            let flip = one.flip(axis).expect("a flip");
            assert_eq!(
                (flip.value(), flip.origin()),
                (false, Some(&Origin::Defaulted))
            );
        }
        // laser 2 is another scanner head
        let two = resolve("v17_march.h5", 2, kind, &none()).expect("laser 2");
        let (x, y) = offsets(&two);
        assert!(
            (x - 86.074).abs() < 1e-3 && (y + 21.695).abs() < 1e-3,
            "{x}, {y}"
        );
    }
}

#[test]
fn every_v17_miniature_resolves_for_both_kinds_with_the_same_laser_one_and_its_own_laser_two() {
    for miniature in V17 {
        for kind in [CorrectionKind::Identity, CorrectionKind::BitsGrid] {
            let one =
                resolve(miniature, 1, kind, &none()).unwrap_or_else(|e| panic!("{miniature}: {e}"));
            assert_eq!(offsets(&one), (-87.5, 23.5), "{miniature}: laser 1");
            assert_eq!(
                one.rotation_deg().map(|v| v.value()),
                Some(0.0),
                "{miniature}: laser 1"
            );
            let two =
                resolve(miniature, 2, kind, &none()).unwrap_or_else(|e| panic!("{miniature}: {e}"));
            let (x, y) = offsets(&two);
            // laser 2 is recorded in single precision in some files, so the digits differ after the sixth
            assert!(
                (x - 86.074).abs() < 1e-3 && (y + 21.695).abs() < 1e-3,
                "{miniature}: laser 2 {x}, {y}"
            );
            // the rotation of laser 2 is what each file records: none in two files, a half turn in the other four
            let rotation = two.rotation_deg().map(|v| v.value()).expect("recorded");
            let half_turn = !matches!(miniature, "v17_march.h5" | "special_layers_v17.h5");
            assert_eq!(
                rotation,
                if half_turn { 180.0 } else { 0.0 },
                "{miniature}: laser 2"
            );
            for laser in [&one, &two] {
                assert_eq!(laser.axis(Axis::X).map(|a| a.common_target()), Some(20));
                assert_eq!(laser.axis(Axis::Y).map(|a| a.common_target()), Some(20));
                assert_eq!(laser.flip(Axis::X).map(|f| f.value()), Some(false));
            }
        }
    }
}

#[test]
fn no_miniature_stores_a_position_dataset_narrower_than_its_calibration() {
    // every X and Y dataset is stored as a 32-bit integer and calibrated at 20 bits: the narrower-dataset rule has nothing to do on the miniatures (the unit tests cover it)
    for miniature in V17 {
        for laser in [1, 2] {
            let inputs =
                resolve(miniature, laser, CorrectionKind::Identity, &none()).expect("resolves");
            assert!(inputs.findings().is_empty(), "{miniature} laser {laser}");
        }
    }
}

#[test]
fn a_v16_file_records_no_rotation_and_its_offsets_have_the_opposite_sign_and_both_are_reported_as_recorded(
) {
    // Identity needs the rotation, and the file does not say it: the library names it and does not default it
    let identity = resolve("v16.h5", 1, CorrectionKind::Identity, &none());
    assert_eq!(
        identity,
        Err(CorrectionUnavailable::BadCalibration(
            CalibrationProblem::Missing {
                name: "scanner.rotation"
            }
        ))
    );
    // a bits grid ignores the rotation and the field size, so it resolves
    let grid =
        resolve("v16.h5", 1, CorrectionKind::BitsGrid, &none()).expect("a bits grid resolves");
    assert_eq!(grid.rotation_deg(), None);
    // decision D28-4: the offset is passed as the file records it, which is the opposite sign to V17's (the finding of D12-6, not a correction)
    assert_eq!(offsets(&grid), (87.5, -23.5));
    // the caller fills the gap in the file with an override, and the origin says so
    let filled = resolve(
        "v16.h5",
        1,
        CorrectionKind::Identity,
        &none().with_rotation_deg(0.0),
    )
    .expect("filled");
    assert_eq!(
        filled.rotation_deg().and_then(|v| v.origin()),
        Some(&Origin::Overridden)
    );
}

#[test]
fn an_override_replaces_the_files_value_for_that_request_and_says_so() {
    let ovr = none()
        .with_field_size_x_mm(500.0)
        .with_flip_x(true)
        .with_actual_bit_resolution_y(16);
    let inputs = resolve("v17_march.h5", 1, CorrectionKind::Identity, &ovr).expect("resolves");
    let x = inputs.axis(Axis::X).expect("X");
    let field = x.field_size_mm().expect("overridden");
    assert_eq!(
        (field.value(), field.origin()),
        (500.0, Some(&Origin::Overridden))
    );
    let y = inputs.axis(Axis::Y).expect("Y");
    assert_eq!(
        y.field_size_mm().map(|v| v.value()),
        Some(600.0),
        "the other axis is the file's"
    );
    let actual = y.depth(PositionStream::Actual);
    assert_eq!((actual.calibrated().value(), actual.effective()), (16, 16));
    assert_eq!(
        y.common_target(),
        20,
        "the commanded stream is still 20 bits"
    );
    let flip = inputs.flip(Axis::X).expect("a flip");
    assert_eq!(
        (flip.value(), flip.origin()),
        (true, Some(&Origin::Overridden))
    );
}

#[test]
fn a_kind_the_first_version_does_not_serve_is_refused_on_a_real_laser_and_never_falls_back() {
    for kind in [CorrectionKind::Grid, CorrectionKind::Geometric] {
        assert_eq!(
            resolve("v17_march.h5", 1, kind, &none()),
            Err(CorrectionUnavailable::NotSupported(kind))
        );
    }
}
