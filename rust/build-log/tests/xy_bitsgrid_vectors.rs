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

//! The correction of X and Y, **BitsGrid**, against the cases of Vision's vectors that are on the library's miniatures (IP-28 phase L3c; decisions D27-14, D27-18, D27-31, D28-3 and D28-7; BL-PR-03).
//!
//! `testdata/vectors/xy_bitsgrid.json` was generated in Vision from its own code at the commit it names (`CorrectionMode::Grid` on both lasers, through Vision's reader). Each **file** case names one of
//! the miniatures, a layer by its position, a selection, which streams are read and optional overrides, with an optional override of the forward domain; Vision recorded, for each laser it keeps, the count
//! and **a digest of each of its four corrected series** with their first and last values, and the warnings its loader raised. Four cases also record **every sample**. Here each is run **through the
//! library**: the file is opened, the rows are chosen, **the library reads the correction grid from the file, makes it usable and looks the codes up in it** (L3c), and everything is compared **bit for bit**.
//! The 23 pure cases are run by `rust/processing/tests/xy_bitsgrid_vectors.rs`.
//!
//! **The decisions are Vision's and are made in `vision_adapter`, as the adapter of the correction will make them** (D27-18): its numbers (the file's field sizes for its guess, 400 where the file has
//! none; X's actual resolution for the grid's domain, 20 where the file has none), which lasers it keeps, the `NaN` that stands for a stream that was not read, and **the fall-back to the identity
//! conversion, with its warning, when a laser has no usable grid**. The library reports each fact and decides none of them.
//!
//! **Only the warnings about the correction are compared.** Vision's loader also raises notes about the rows that were selected and about a laser that was dropped; those are its words about other things
//! than this chunk, and the test says so by taking only the warnings that say "scanfield correction not applied" from the vectors.

mod vision_adapter;

use build_log::ReadSelection;
use build_log_conformance::vectors::{
    differences, expected_columns, load_vectors, words, Col, Columns,
};
use serde_json::Value;

use vision_adapter::{
    kept_xy_layer_with, rows_of, xy_columns, xy_grid_bounds_of, xy_override_of, xy_streams_of,
    XyMode,
};

const CHUNK: &str = "xy_bitsgrid";

/// What Vision's loader says when a laser's correction is not applied.
const NOT_APPLIED: &str = "scanfield correction not applied";

fn run_file(inputs: &Value) -> Columns {
    let selection = ReadSelection::new()
        .with_stride(inputs["stride"].as_u64().expect("stride"))
        .with_rows(rows_of(inputs["rows"].as_str().expect("rows")));
    let samples = match inputs["record"].as_str().expect("record") {
        "digest" => false,
        "samples" => true,
        other => panic!("record is digest or samples, not {other:?}"),
    };
    let layer = kept_xy_layer_with(
        &XyMode::BitsGrid {
            bounds: xy_grid_bounds_of(&inputs["grid_override"]),
        },
        inputs["miniature"].as_str().expect("miniature"),
        usize::try_from(inputs["layer_position"].as_u64().expect("layer_position"))
            .expect("layer_position"),
        &selection,
        xy_streams_of(inputs["channels"].as_str().expect("channels")),
        &xy_override_of(&inputs["override"]),
    );
    let mut columns = xy_columns(&layer, samples);
    columns.insert(
        "warnings".into(),
        words(
            &layer
                .warnings
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        ),
    );
    columns
}

/// What Vision recorded for a case, with the warnings reduced to the ones about the correction (see the header).
fn recorded(case: &Value) -> Columns {
    let mut expected = expected_columns(case);
    if let Some(Col::Text(all)) = expected.get_mut("warnings") {
        all.retain(|w| w.contains(NOT_APPLIED));
    }
    expected
}

fn file_cases(doc: &Value) -> Vec<&Value> {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter(|c| c["kind"] == "file")
        .collect()
}

fn inputs_of(doc: &Value, label: &str) -> Value {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["case"] == label)
        .unwrap_or_else(|| panic!("no case {label}"))["inputs"]
        .clone()
}

#[test]
fn the_cases_on_the_miniatures_pass_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let mut ran = 0;
    let mut lines = Vec::new();
    for case in file_cases(&doc) {
        let label = case["case"].as_str().expect("case");
        lines.extend(differences(
            label,
            &recorded(case),
            &run_file(&case["inputs"]),
            &|_| false,
        ));
        ran += 1;
    }
    assert!(
        lines.is_empty(),
        "the library's BitsGrid differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(ran, 25, "the file holds 25 cases on miniatures");
}

fn text(column: &Col) -> Vec<String> {
    match column {
        Col::Text(t) => t.clone(),
        other => panic!("{other:?}"),
    }
}

/// The grid is **applied** on the V17 miniatures (no warning, and numbers that are not the identity conversion's), and where the file has no grid the laser is converted as the identity conversion
/// is and the warning says so. Without this a case could pass while the library was quietly not correcting at all.
#[test]
fn the_grid_corrects_the_v17_files_and_the_v16_file_falls_back_to_the_identity_conversion() {
    let grid_doc = load_vectors(CHUNK).expect("the vectors");
    let identity_doc = load_vectors("xy_correction").expect("the identity vectors");
    let identity = |label: &str| {
        let case = identity_doc["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .find(|c| c["case"] == label)
            .unwrap_or_else(|| panic!("no case {label}"));
        expected_columns(case)
    };
    for label in [
        "file_v17_march_default",
        "file_v17_mock_default",
        "file_v17_oct15_default",
    ] {
        let corrected = run_file(&inputs_of(&grid_doc, label));
        let plain = identity(label);
        assert!(
            text(&corrected["warnings"]).is_empty(),
            "{label}: a grid that is applied raises no warning"
        );
        let Col::I64(present) = &corrected["lasers_present"] else {
            panic!("lasers_present")
        };
        assert!(!present.is_empty(), "{label}");
        for laser in present {
            for column in ["cmd_x", "cmd_y", "act_x", "act_y"] {
                let name = format!("laser{laser}_{column}_digest");
                assert_ne!(
                    corrected[&name], plain[&name],
                    "{label}/{name}: the grid did not change the numbers"
                );
            }
        }
    }
    let fell_back = run_file(&inputs_of(
        &grid_doc,
        "file_v16_has_no_correction_data_so_the_lasers_are_converted_without_it_and_say_so",
    ));
    let plain = identity("file_v16_default");
    let Col::I64(present) = &fell_back["lasers_present"] else {
        panic!("lasers_present")
    };
    assert!(!present.is_empty(), "the V16 layer has a laser");
    let said = text(&fell_back["warnings"]);
    assert_eq!(
        said.len(),
        present.len(),
        "one warning for each laser: {said:?}"
    );
    assert!(
        said.iter()
            .all(|w| w.contains(NOT_APPLIED) && w.contains("no correction data available")),
        "{said:?}"
    );
    for laser in present {
        for column in ["cmd_x", "cmd_y", "act_x", "act_y"] {
            let name = format!("laser{laser}_{column}_digest");
            assert_eq!(fell_back[&name], plain[&name], "{name}");
        }
    }
}

fn floats(column: &Col) -> Vec<f64> {
    match column {
        Col::F64(bits) => bits.iter().map(|b| f64::from_bits(*b)).collect(),
        other => panic!("{other:?}"),
    }
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let covariance: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
    let (va, vb): (f64, f64) = (
        a.iter().map(|x| (x - ma).powi(2)).sum(),
        b.iter().map(|y| (y - mb).powi(2)).sum(),
    );
    covariance / (va * vb).sqrt()
}

/// **What Vision's BitsGrid does on its files, written down so that nobody has to rediscover it** (the V3 draft, questions Q1 and Q2; decisions D27-31 and D28-4). The library reproduces it, and whether it
/// is intended is for the Vision team to say. On `v17_march`, laser 1, with every sample recorded: (Q1) **the X millimetres follow the Y code and the Y millimetres follow the X code**, which the
/// correlation with the identity conversion shows; (Q2) **the offset has the opposite sign** in the two pipelines.
#[test]
fn vision_s_bits_grid_on_its_files_x_millimetres_follow_the_y_code_and_the_offset_has_the_opposite_sign(
) {
    let grid_doc = load_vectors(CHUNK).expect("the vectors");
    let identity_doc = load_vectors("xy_correction").expect("the identity vectors");
    let label = "file_v17_march_samples_default";
    let corrected = run_file(&inputs_of(&grid_doc, label));
    let plain = expected_columns(
        identity_doc["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .find(|c| c["case"] == label)
            .expect("the identity case"),
    );
    let (grid_x, grid_y) = (
        floats(&corrected["laser0_cmd_x"]),
        floats(&corrected["laser0_cmd_y"]),
    );
    let (plain_x, plain_y) = (
        floats(&plain["laser0_cmd_x"]),
        floats(&plain["laser0_cmd_y"]),
    );
    // Q1: the X millimetres of the grid move with the Y of the identity conversion, and the Y with the X
    assert!(
        correlation(&grid_x, &plain_y).abs() > 0.999,
        "{}",
        correlation(&grid_x, &plain_y)
    );
    assert!(
        correlation(&grid_y, &plain_x).abs() > 0.999,
        "{}",
        correlation(&grid_y, &plain_x)
    );
    // and not with the axis of the same name
    assert!(
        correlation(&grid_x, &plain_x).abs() < 0.5,
        "{}",
        correlation(&grid_x, &plain_x)
    );
    // Q2: laser 1 of v17_mock sits at the centre code in its first samples; Identity puts the scanner at (+87.5, -23.5) and the grid at (-87.5, +23.5), to a few hundredths of a millimetre
    let mock = "file_v17_mock_samples_default_laser_2_rotated_180";
    let corrected = run_file(&inputs_of(&grid_doc, mock));
    let plain = expected_columns(
        identity_doc["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .find(|c| c["case"] == mock)
            .expect("the identity case"),
    );
    let (gx, gy) = (
        floats(&corrected["laser0_cmd_x"])[0],
        floats(&corrected["laser0_cmd_y"])[0],
    );
    let (ix, iy) = (
        floats(&plain["laser0_cmd_x"])[0],
        floats(&plain["laser0_cmd_y"])[0],
    );
    assert!(
        (ix - 87.5).abs() < 0.01 && (iy + 23.5).abs() < 0.01,
        "identity: ({ix}, {iy})"
    );
    assert!(
        (gx + 87.5).abs() < 0.2 && (gy - 23.5).abs() < 0.2,
        "grid: ({gx}, {gy})"
    );
}
