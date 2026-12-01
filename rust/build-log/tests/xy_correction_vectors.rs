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

//! The correction of X and Y, Identity, against the cases of Vision's vectors that are on the library's miniatures (IP-28 phase L3b; decisions D27-14, D27-18, D28-1 and D28-5; BL-PR-03).
//!
//! `testdata/vectors/xy_correction.json` was generated in Vision from its own code at the commit it names (the Identity pipeline of its layer reader, `CorrectionMode::None`). Each **file** case
//! names one of the miniatures, a layer by its position, a selection, which streams are read and optional overrides; Vision recorded, for each laser it keeps, the count and **a digest of each of
//! its four corrected series** (commanded and actual, X and Y) with their first and last values. Four cases also record **every sample**, so that a mismatch can be located. Here each is run
//! **through the library**: the file is opened, the rows of each laser are chosen, the inputs are resolved (L3a), the correction is built and the codes of each stream are corrected (L3b), and
//! everything is compared **bit for bit**. The 23 pure cases are run by `rust/processing/tests/xy_correction_vectors.rs`; this file is here because it needs the IO layer (a file to open) and the
//! processing layer together.
//!
//! **The decisions are Vision's and are made in `vision_adapter`, as the adapter of the correction will make them** (D27-18): its defaults for what a file does not give, which lasers it keeps, the
//! `NaN` that stands for a stream that was not read, and that a laser whose correction is refused is dropped whole. The library reports each fact and decides none of them; it applies the one rule
//! that is part of the arithmetic, **the mirror rule** (a stream that is not given takes the other's resolution), from the streams it is told are given.

mod vision_adapter;

use build_log::{CorrectionOverride, ReadSelection};
use build_log_conformance::vectors::{
    bits, differences, digest_f64, exact_opt_f64, expected_columns, head_and_tail, load_vectors,
    opt_i64, whole, words, Columns,
};
use build_log_processing::PositionStreams;
use serde_json::Value;

use vision_adapter::{kept_xy_layer, rows_of};

const CHUNK: &str = "xy_correction";

fn override_of(value: &Value) -> CorrectionOverride {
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

fn streams_of(text: &str) -> PositionStreams {
    match text {
        "both" => PositionStreams::both(),
        "commanded" => PositionStreams::new(true, false),
        "actual" => PositionStreams::new(false, true),
        other => panic!("channels is both, commanded or actual, not {other:?}"),
    }
}

fn run_file(inputs: &Value) -> Columns {
    let selection = ReadSelection::new()
        .with_stride(inputs["stride"].as_u64().expect("stride"))
        .with_rows(rows_of(inputs["rows"].as_str().expect("rows")));
    let samples = match inputs["record"].as_str().expect("record") {
        "digest" => false,
        "samples" => true,
        other => panic!("record is digest or samples, not {other:?}"),
    };
    let layer = kept_xy_layer(
        inputs["miniature"].as_str().expect("miniature"),
        usize::try_from(inputs["layer_position"].as_u64().expect("layer_position"))
            .expect("layer_position"),
        &selection,
        streams_of(inputs["channels"].as_str().expect("channels")),
        &override_of(&inputs["override"]),
    );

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

fn file_cases(doc: &Value) -> Vec<&Value> {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter(|c| c["kind"] == "file")
        .collect()
}

#[test]
fn the_cases_on_the_miniatures_pass_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let mut ran = 0;
    let mut lines = Vec::new();
    for case in file_cases(&doc) {
        let label = case["case"].as_str().expect("case");
        let expected = expected_columns(case);
        let actual = run_file(&case["inputs"]);
        lines.extend(differences(label, &expected, &actual, &|_| false));
        ran += 1;
    }
    assert!(
        lines.is_empty(),
        "the library's correction of X and Y differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(ran, 25, "the file holds 25 cases on miniatures");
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
fn the_settings_change_the_corrected_series_and_the_cases_are_not_all_the_same_number() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let plain = run_file(&inputs_of(&doc, "file_v17_march_default"));
    let flipped = run_file(&inputs_of(&doc, "file_v17_march_flip_x"));
    let moved = run_file(&inputs_of(&doc, "file_v17_march_override_offsets"));
    let narrow = run_file(&inputs_of(
        &doc,
        "file_v17_march_override_field_size_x_only_500",
    ));
    // the same rows, different millimetres
    for other in [&flipped, &moved, &narrow] {
        assert_eq!(plain["laser0_n"], other["laser0_n"]);
        assert_ne!(plain["laser0_cmd_x_digest"], other["laser0_cmd_x_digest"]);
    }
    // a flip of X leaves Y alone
    assert_eq!(plain["laser0_cmd_y_digest"], flipped["laser0_cmd_y_digest"]);
    // an invalid resolution drops the laser, whole
    let dropped = run_file(&inputs_of(
        &doc,
        "file_v17_mock_invalid_override_resolution_makes_the_laser_drop_out",
    ));
    assert_eq!(dropped["lasers_present"], whole(&[]));
}

#[test]
fn a_stream_that_is_not_read_is_nan_and_the_one_that_is_read_is_not() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let commanded = run_file(&inputs_of(
        &doc,
        "file_v17_march_commanded_only_at_16_takes_the_actual_streams_resolution_from_it",
    ));
    let actual = run_file(&inputs_of(
        &doc,
        "file_v17_march_actual_only_at_16_takes_the_commanded_streams_resolution_from_it",
    ));
    let nan = f64::NAN.to_bits();
    let is_all_nan = |column: &build_log_conformance::vectors::Col| match column {
        build_log_conformance::vectors::Col::F64(values) => {
            !values.is_empty() && values.iter().all(|v| *v == nan)
        }
        other => panic!("{other:?}"),
    };
    // the head of a column holds up to eight values: it is enough to see which stream was read
    assert!(is_all_nan(&commanded["laser0_act_x_head"]));
    assert!(!is_all_nan(&commanded["laser0_cmd_x_head"]));
    assert!(is_all_nan(&actual["laser0_cmd_y_head"]));
    assert!(!is_all_nan(&actual["laser0_act_y_head"]));
}
