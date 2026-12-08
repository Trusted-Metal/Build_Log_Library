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

//! The power conversion against the pure cases of Vision's vectors (IP-30 phase 30C; decisions D30-1, D30-4 and D30-6; requirement BL-PR-03).
//!
//! `testdata/vectors/power_conversion.json` was generated in Vision from its own code (`convert_power_volts_to_watts`) at the commit it names, and is held to its hash by the test kit. Each
//! case gives **a conversion in one of the three forms** (an equation, a line, or "unchanged") and the volts, each float with its exact bits; Vision recorded the watts. Each case is run
//! **through the library's [`volts_to_watts`]** and compared **bit for bit**.
//!
//! * **The conversion is built by name** from the case, as a consumer's adapter builds it: an equation from the algorithm and the constants in the file's order (`LINEAR` is the intercept
//!   `b` and then the slope `a`; `POLYNOMIAL` is `c0`, `c1`, ...), a line from its two named numbers.
//! * **What is not a vector:** an infinite voltage under an equation (Horner's method makes a NaN of it, and the sign of that NaN depends on the processor; the module's unit test pins the
//!   difference from a line, D30-6). **The cases on the miniatures** (the `file` ones) need a file to open and the IO layer, so they are run by `rust/build-log/tests/power_conversion_vectors.rs`.

use build_log_conformance::vectors::{
    bits, differences, exact_f64, exact_f64s, expected_columns, load_vectors, whole, Col, Columns,
};
use build_log_model::{Equation, EquationKind};
use build_log_processing::{volts_to_watts, PowerConversion};
use serde_json::Value;

const CHUNK: &str = "power_conversion";

/// The conversion of a case, built by name as an adapter builds it.
fn conversion_of(value: &Value) -> PowerConversion {
    match value["form"].as_str().expect("the form of the conversion") {
        "equation" => {
            let constants = exact_f64s(value, "constants");
            let kind = match value["algorithm"].as_str().expect("the algorithm") {
                "LINEAR" => EquationKind::Linear,
                "POLYNOMIAL" => EquationKind::Polynomial,
                other => {
                    panic!("an algorithm of the vectors that this test does not know: {other}")
                }
            };
            let mut equation = Equation::new(kind.clone());
            match kind {
                EquationKind::Linear => {
                    // the file's order: the intercept first
                    assert_eq!(constants.len(), 2, "a LINEAR equation has two constants");
                    equation = equation
                        .with_constant("b", constants[0])
                        .with_constant("a", constants[1]);
                }
                _ => {
                    for (index, constant) in constants.iter().enumerate() {
                        equation = equation.with_constant(format!("c{index}"), *constant);
                    }
                }
            }
            PowerConversion::Equation(equation)
        }
        "line" => PowerConversion::Line {
            slope: exact_f64(value, "slope"),
            intercept: exact_f64(value, "intercept"),
        },
        "unchanged" => PowerConversion::Unchanged,
        other => panic!("a form of the vectors that this test does not know: {other}"),
    }
}

/// The library's answer for a case, as columns: the count and the watts widened to `f64` (an `f32` is exact in `f64`, and a NaN keeps its payload).
fn run(inputs: &Value) -> Columns {
    let volts: Vec<f32> = exact_f64s(inputs, "volts")
        .into_iter()
        .map(|v| v as f32)
        .collect();
    let watts = volts_to_watts(&volts, &conversion_of(&inputs["conversion"]))
        .expect("a conversion that Vision converts, and the library accepts");
    let widened: Vec<f64> = watts.iter().map(|w| f64::from(*w)).collect();
    let mut out = Columns::new();
    out.insert("n".into(), whole(&[watts.len() as i64]));
    out.insert("watts".into(), bits(&widened));
    out
}

#[test]
fn the_pure_cases_of_the_vectors_pass_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let mut lines = Vec::new();
    let (mut equations, mut lines_of_numbers, mut unchanged) = (0, 0, 0);
    for case in doc["cases"].as_array().expect("cases") {
        // the cases on the miniatures need a file to open, and are run by `rust/build-log/tests/power_conversion_vectors.rs`
        match case["kind"].as_str().expect("kind") {
            "pure" => {}
            "file" => continue,
            other => panic!("a kind of case that this package does not have: {other}"),
        }
        let label = case["case"].as_str().expect("case");
        match case["inputs"]["conversion"]["form"].as_str().expect("form") {
            "equation" => equations += 1,
            "line" => lines_of_numbers += 1,
            "unchanged" => unchanged += 1,
            other => panic!("{label}: the form {other}"),
        }
        lines.extend(differences(
            label,
            &expected_columns(case),
            &run(&case["inputs"]),
            &|_| false,
        ));
    }
    assert!(
        lines.is_empty(),
        "the library's power conversion differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(
        (equations, lines_of_numbers, unchanged),
        (11, 8, 3),
        "the file holds 22 pure cases: 11 for an equation, 8 for a line, 3 for pass-through"
    );
}

#[test]
fn a_recorded_bit_that_is_wrong_is_seen() {
    // the comparison can fail: one bit of one recorded value changed, and the case no longer matches
    let doc = load_vectors(CHUNK).expect("the vectors");
    let case = doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .find(|c| c["case"] == "pure_line_105_263_and_minus_5_263")
        .expect("the case");
    let mut expected = expected_columns(case);
    let actual = run(&case["inputs"]);
    assert!(differences("a", &expected, &actual, &|_| false).is_empty());
    match expected.get_mut("watts") {
        Some(Col::F64(values)) => values[3] ^= 1,
        other => panic!("the watts column is {other:?}"),
    }
    let lines = differences("a", &expected, &actual, &|_| false);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("watts"), "{lines:?}");
}

#[test]
fn the_vectors_hold_the_cases_that_make_each_form_exact() {
    // the cases that pin what separates the three forms, by their labels
    let doc = load_vectors(CHUNK).expect("the vectors");
    let labels: Vec<&str> = doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .map(|c| c["case"].as_str().expect("case"))
        .collect();
    for wanted in [
        "pure_equation_linear_50_5_and_107_5_is_the_intercept_first",
        "pure_equation_polynomial_10_5_and_0_5_is_ascending",
        "pure_equation_an_identity_turns_a_negative_zero_into_a_positive_one",
        "pure_line_awkward_values_an_infinite_voltage_gives_an_infinity",
        "pure_line_the_identity_is_not_unchanged",
        "pure_unchanged_awkward_values_keep_their_bits",
    ] {
        assert!(labels.contains(&wanted), "the vectors lack {wanted}");
    }
}
