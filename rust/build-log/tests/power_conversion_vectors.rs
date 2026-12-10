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

//! The power conversion against the cases of Vision's vectors that are on the library's miniatures (IP-30 phase 30D; decisions D30-1 to D30-6; requirement BL-PR-03).
//!
//! `testdata/vectors/power_conversion.json` was generated in Vision from its own code at the commit it names. Each **file** case names one of the miniatures, a layer by its position, a selection
//! and optionally the user's power calibration; Vision recorded, for each laser its loader keeps, the count, whether the power is available, **a digest of its power in watts** (the bits of the
//! `f32` values) and the first and last values. Here each is run **through the library**: the file is opened, the rows of each laser are chosen, the conversion that Vision's chain gives for the
//! laser is built (the user's calibration, else **the file's own equation as the library's reader gives it**, else the volts as they are), the power is read for those rows and converted by the
//! accessor, and everything is compared **bit for bit**. The 22 pure cases are run by `rust/processing/tests/power_conversion_vectors.rs`; this file is here because it needs the IO layer (a file to
//! open) and the processing layer together.
//!
//! **The decisions are Vision's and are made in `vision_adapter`, as the adapter of phase 30E will make them:** which conversion applies to a laser; which lasers the loader reports; and that a power
//! of another length than the position's is unusable and is `NaN`. The library reports each fact and decides none of them. **No machine's number is in this test**: a miniature's serial matches no
//! machine rule, and the volts of the V16 miniature (which records no equation) are passed through, as the loader passes them.

mod vision_adapter;

use build_log::testing::miniature_path;
use build_log::{open, ReadContext, ReadSelection, ZCalibrationOverride};
use build_log_conformance::vectors::{
    bits, differences, digest_f32, expected_columns, head_and_tail, load_vectors, whole, words,
    Columns,
};
use build_log_processing::{convert_power, PowerConversion, PowerRequest, PowerUnavailable};
use serde_json::Value;

use vision_adapter::{
    kept_layer, kept_power_layer, power_override_of, rows_of, vision_power_conversion,
    KeptPowerLayer,
};

const CHUNK: &str = "power_conversion";

/// What a file case records of a layer: its id, the lasers present and, for each laser, the count, whether the power is available, a digest of the watts, and their first and last values widened to
/// `f64` (an `f32` is exact in `f64`, and a NaN keeps its payload).
fn power_columns(layer: &KeptPowerLayer) -> Columns {
    let mut out = Columns::new();
    out.insert("layer_id".into(), words(&[&layer.layer_id]));
    let mut present: Vec<i64> = Vec::new();
    for laser in &layer.lasers {
        present.push(laser.index as i64);
        let p = format!("laser{}", laser.index);
        let widened: Vec<f64> = laser.watts.iter().map(|w| f64::from(*w)).collect();
        let (head, tail) = head_and_tail(&widened);
        out.insert(format!("{p}_power_n"), whole(&[laser.watts.len() as i64]));
        out.insert(
            format!("{p}_power_available"),
            whole(&[i64::from(laser.available)]),
        );
        out.insert(
            format!("{p}_power_digest"),
            whole(&[digest_f32(&laser.watts)]),
        );
        out.insert(format!("{p}_power_head"), bits(&head));
        out.insert(format!("{p}_power_tail"), bits(&tail));
    }
    out.insert("lasers_present".into(), whole(&present));
    out
}

fn selection_of(inputs: &Value) -> ReadSelection {
    ReadSelection::new()
        .with_stride(inputs["stride"].as_u64().expect("stride"))
        .with_rows(rows_of(inputs["rows"].as_str().expect("rows")))
}

fn layer_of(inputs: &Value, user: Option<&PowerConversion>) -> KeptPowerLayer {
    kept_power_layer(
        inputs["miniature"].as_str().expect("miniature"),
        usize::try_from(inputs["layer_position"].as_u64().expect("layer_position"))
            .expect("layer_position"),
        &selection_of(inputs),
        user,
    )
}

fn run_file(inputs: &Value) -> Columns {
    let user = power_override_of(&inputs["override"]);
    power_columns(&layer_of(inputs, user.as_ref()))
}

fn file_cases(doc: &Value) -> Vec<&Value> {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter(|case| case["kind"] == "file")
        .collect()
}

fn case_named<'a>(doc: &'a Value, label: &str) -> &'a Value {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["case"] == label)
        .unwrap_or_else(|| panic!("no case {label}"))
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
        "the library's power conversion differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(ran, 15, "the file holds 15 cases on miniatures");
}

#[test]
fn the_cases_are_not_all_alike_the_conversion_changes_the_power_and_the_volts_pass_through_on_v16()
{
    // a user's calibration gives other watts than the file's equation, on the same rows
    let doc = load_vectors(CHUNK).expect("the vectors");
    let plain = run_file(&case_named(&doc, "file_v17_oct15_default")["inputs"]);
    let polynomial = run_file(
        &case_named(
            &doc,
            "file_v17_oct15_user_polynomial_override_replaces_the_files_equation",
        )["inputs"],
    );
    assert_ne!(
        plain["laser0_power_digest"],
        polynomial["laser0_power_digest"]
    );
    assert_eq!(plain["laser0_power_n"], polynomial["laser0_power_n"]);

    // the file's equation is what converts a V17 miniature: the volts as they are give other numbers
    let mock = &case_named(
        &doc,
        "file_v17_mock_stride_3_laser_on_rows_converts_only_the_kept_rows",
    )["inputs"];
    let converted = run_file(mock);
    let volts = power_columns(&layer_of(mock, Some(&PowerConversion::Unchanged)));
    assert_ne!(
        converted["laser0_power_digest"],
        volts["laser0_power_digest"]
    );

    // the V16 miniature records no equation and its serial matches no rule: the loader passes the volts through, so the library's "unchanged" is what Vision recorded
    let v16 = case_named(
        &doc,
        "file_v16_has_no_equation_and_its_serial_matches_no_rule_so_the_volts_pass_through",
    );
    let unchanged = power_columns(&layer_of(&v16["inputs"], Some(&PowerConversion::Unchanged)));
    assert!(
        differences("v16 unchanged", &expected_columns(v16), &unchanged, &|_| {
            false
        })
        .is_empty(),
        "the V16 miniature's power is not the volts as recorded"
    );
}

#[test]
fn the_conversion_that_the_files_give_is_what_the_cases_ran_with() {
    // which miniature lasers have an equation in the library's overview, and which do not: the V16 miniature has none, and the V17 ones that Vision converts have one
    let doc = load_vectors(CHUNK).expect("the vectors");
    let (mut with_equation, mut without) = (0, 0);
    for case in file_cases(&doc) {
        let inputs = &case["inputs"];
        let kept = kept_layer(
            inputs["miniature"].as_str().expect("miniature"),
            usize::try_from(inputs["layer_position"].as_u64().expect("position"))
                .expect("position"),
            &selection_of(inputs),
            &ZCalibrationOverride::new(),
        );
        for laser in &kept.lasers {
            let conversion = vision_power_conversion(None, laser.parameters.as_ref());
            match conversion {
                PowerConversion::Equation(_) => with_equation += 1,
                PowerConversion::Unchanged => without += 1,
                other => panic!("the file's own conversion is an equation or none: {other:?}"),
            }
        }
    }
    assert!(with_equation > 0, "no case ran the file's own equation");
    assert!(without > 0, "no case ran without an equation");
}

#[test]
fn a_laser_whose_power_cannot_be_converted_is_a_reason_and_not_a_panic() {
    // the accessor on a miniature, with a conversion it refuses: the reason is the laser's, and nothing is read
    let opened = open(miniature_path(build_log::testing::miniature::V17_MOCK)).expect("opens");
    let source = opened.source();
    let layer = source.layers().expect("the layers")[0];
    let detail = source.layer_meta(layer).expect("the layer");
    let key = detail.lasers[0].key.clone();
    let refused = PowerConversion::Line {
        slope: f64::NAN,
        intercept: 0.0,
    };
    let outcome = convert_power(
        source,
        &PowerRequest::new(layer, key, refused),
        &ReadContext::new(),
    )
    .expect("a miniature reads");
    assert!(matches!(
        outcome,
        Err(PowerUnavailable::ConversionRefused(_))
    ));
}
