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

//! The correction of X and Y, Identity, against the pure cases of Vision's vectors (IP-28 phase L3b; decisions D27-14, D27-18, D28-1 and D28-5; requirement BL-PR-03).
//!
//! `testdata/vectors/xy_correction.json` was generated in Vision from its own code at the commit it names, and is held to its hash by the test kit. Each **pure** case gives the file's calibration
//! values, the user's overrides, the file's rotation, the resolutions of one stream (Vision's `StreamDepth`) and the codes; Vision recorded the resolved values, the millimetres, or why the laser
//! is unavailable. Each is run **through the library's resolver and correction** and compared **bit for bit**.
//!
//! * **Vision's decisions are made here, as the adapter will make them** (D27-18): its defaults for a calibration value that neither the file nor the user gives, and that a refusal makes the laser
//!   unavailable.
//! * **Vision's words for a refusal are composed from the library's typed reason**, and compared exactly: the library says *what* is wrong, the adapter says it in Vision's words.
//! * **One case is not run, and the test says which:** a stream whose own resolution is *wider* than the working resolution. Vision's function accepts that depth, but its reader never makes it (the
//!   working resolution is the larger of the two streams'), and the library cannot be put in that state, so there is nothing to compare.
//! * **The depth of a case is given to the library as the resolutions of the two streams**: the stream that is corrected has the case's own resolution and the other stream has the working one, so
//!   the common resolution is the case's.
//! * **A rotation that is not a multiple of a right angle is compared within the platform's sine and cosine, not bit for bit.** Vision generated the vectors on Windows. Its C runtime gives
//!   `sin(-45 degrees) = -0.7071067811865476`; glibc, on the Linux runners, gives the correctly rounded `-0.7071067811865475`, one unit in the last place less. The first Linux run of the CI
//!   (2026-11-30) showed it: replaying the library's arithmetic with each sine reproduces Vision's bits and the runner's bits exactly, so the difference is the platform's and not the library's.
//!   Vision on Linux would give the runner's values. The two cases at 33.3 and -45 degrees are compared per sample within [`allowance`]; **every other case, including the ones at 0, 90 and 180
//!   degrees, stays bit for bit**, and the test names the cases it compares by the allowance so that no other one can join them unseen.
//!
//! The 25 cases on the miniatures are run by `rust/build-log/tests/xy_correction_vectors.rs`, because they need a file to be opened.

use build_log_conformance::vectors::{
    bits, differences, exact_f64, exact_opt_f64, expected_columns, load_vectors, whole, words, Col,
    Columns,
};
use build_log_model::Axis;
use build_log_processing::{
    resolve_correction_inputs, resolve_xy_calibration, CalibrationProblem, CorrectionAssumptions,
    CorrectionKind, CorrectionUnavailable, PositionStream, StoredXyWidths, XyCorrection, XyRefusal,
};
use serde_json::Value;

mod xy_support;

use xy_support::{case_of, codes, depth, vision_parameter_reason, Case};

const CHUNK: &str = "xy_correction";

// ---------------------------------------------------------------- what Vision does, and the library does not (decision D27-18), in `xy_support`

/// Vision's words for the library's reason that the pipeline refuses the numbers: its pipeline puts "invalid scanner calibration:" in front of the words that name the field (`xy_support`).
fn vision_calibration_reason(problem: &CalibrationProblem) -> Option<String> {
    vision_parameter_reason(problem).map(|reason| format!("invalid scanner calibration: {reason}"))
}

/// What the library gives for a case, as columns; and whether the words of the refusal are to be compared exactly.
struct Run {
    columns: Columns,
    exact_words: bool,
}

/// `None` when the case is a depth that the library cannot be in (see the header).
fn run(case: &Value) -> Option<Run> {
    // the file's calibration, the user's overrides with Vision's defaults and the case's depth (`xy_support`); `None` for a depth the library cannot be in
    let Case { parameters, filled } = case_of(case)?;

    // what the library resolves, which Vision records whether or not the laser is then refused
    let cal = resolve_xy_calibration(Some(&parameters), &filled);
    let value = |r: Option<&build_log_processing::Resolved<f64>>| {
        r.expect("the adapter gave a value").value()
    };
    let mut columns = Columns::new();
    columns.insert(
        "field_size_x".into(),
        bits(&[value(cal.field_size_mm(Axis::X))]),
    );
    columns.insert(
        "field_size_y".into(),
        bits(&[value(cal.field_size_mm(Axis::Y))]),
    );
    columns.insert("offset_x".into(), bits(&[value(cal.offset_mm(Axis::X))]));
    columns.insert("offset_y".into(), bits(&[value(cal.offset_mm(Axis::Y))]));
    columns.insert("rotation_deg".into(), bits(&[value(cal.rotation_deg())]));
    for (name, axis) in [("flip_x", Axis::X), ("flip_y", Axis::Y)] {
        let flip = cal.flip(axis).expect("a flip is always resolved").value();
        columns.insert(name.into(), whole(&[i64::from(flip)]));
    }

    let refused = |mut columns: Columns, words_of_refusal: String, exact_words: bool| {
        columns.insert("unavailable".into(), words(&[&words_of_refusal]));
        columns.insert("x_mm".into(), bits(&[]));
        columns.insert("y_mm".into(), bits(&[]));
        Some(Run {
            columns,
            exact_words,
        })
    };

    let widths = StoredXyWidths::new(Some(32), Some(32), Some(32), Some(32));
    let assumptions = CorrectionAssumptions::new(CorrectionKind::Identity);
    let inputs = match resolve_correction_inputs(Some(&parameters), &widths, &filled, &assumptions)
    {
        Ok(inputs) => inputs,
        Err(CorrectionUnavailable::BadCalibration(problem)) => {
            return match vision_calibration_reason(&problem) {
                Some(reason) => refused(columns, reason, true),
                // the only other refusal a case can reach is a resolution that is out of range (a depth of zero): Vision words it in its own way, and the cause is what is compared
                None => {
                    assert!(
                        matches!(
                            problem,
                            CalibrationProblem::ResolutionOutOfRange { resolution: 0, .. }
                        ),
                        "{problem:?}"
                    );
                    refused(columns, problem.to_string(), false)
                }
            };
        }
        Err(other) => panic!("a refusal that a case cannot reach: {other:?}"),
    };
    let correction = XyCorrection::new(inputs).expect("Identity is served");
    match correction.correct(
        PositionStream::Commanded,
        &codes(&case["codes_x"]),
        &codes(&case["codes_y"]),
    ) {
        Ok(done) => {
            columns.insert("unavailable".into(), words(&[]));
            columns.insert("x_mm".into(), bits(done.x_mm()));
            columns.insert("y_mm".into(), bits(done.y_mm()));
            Some(Run {
                columns,
                exact_words: true,
            })
        }
        Err(XyRefusal::LengthMismatch { x, y }) => refused(
            columns,
            format!("coordinate conversion failed: input length mismatch: expected {x}, found {y}"),
            true,
        ),
        Err(other) => panic!("a refusal that a case cannot reach: {other:?}"),
    }
}

fn pure_cases(doc: &Value) -> Vec<&Value> {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter(|c| c["kind"] == "pure")
        .collect()
}

fn recorded_words(expected: &Columns) -> Vec<String> {
    match &expected["unavailable"] {
        Col::Text(t) => t.clone(),
        other => panic!("unavailable is {other:?}"),
    }
}

// ---------------------------------------------------------------- what the platform's sine and cosine can change

/// Whether a case rotates by an angle at which the platforms' sine and cosine may differ in the last bit: any rotation that is not a multiple of a right angle. No rotation, and the right angles,
/// agree on both platforms tried (the cases at 90 and 180 degrees pass bit for bit on Windows and on Linux).
fn rotation_depends_on_the_platform(inputs: &Value) -> bool {
    let degrees = match exact_opt_f64(&inputs["override"], "scanner_rotation_deg") {
        Some(user) => user,
        None => exact_f64(inputs, "file_rotation_deg"),
    };
    degrees.is_finite()
        && degrees.to_radians().abs() > f64::EPSILON
        && (degrees / 90.0).fract() != 0.0
}

/// `2^res - 1`, the largest code of a `res`-bit axis.
fn code_range(resolution: i64) -> f64 {
    ((1_u64 << resolution) - 1) as f64
}

/// How far one converted value may move when the platform's sine and cosine each differ by one unit in the last place (a relative `f64::EPSILON` at most). The rotated code
/// `x cos - y sin` then moves by at most `EPSILON * (|x| + |y|)`; the two products and the subtraction add rounding of the same order; four times that is allowed. `mm_per_code` takes it to
/// millimetres, and four units in the last place of the result cover the conversion's own rounding. A rotation that is wrong by a real amount moves a value by orders of magnitude more.
fn allowance(x_code: f64, y_code: f64, mm_per_code: f64, result: f64) -> f64 {
    4.0 * f64::EPSILON * ((x_code.abs() + y_code.abs()) * mm_per_code + result.abs())
}

/// The places where the millimetres of a rotated case differ from Vision's by more than [`allowance`]. A value that is not finite on either side must be bit for bit the same.
fn differences_beyond_the_platform(
    label: &str,
    inputs: &Value,
    expected: &Columns,
    actual: &Columns,
) -> Vec<String> {
    let (xs, ys) = (codes(&inputs["codes_x"]), codes(&inputs["codes_y"]));
    let mut lines = Vec::new();
    for (name, field_key, src_key) in [
        ("x_mm", "field_size_x", "src_x"),
        ("y_mm", "field_size_y", "src_y"),
    ] {
        let (Some(Col::F64(want)), Some(Col::F64(got)), Some(Col::F64(field))) =
            (expected.get(name), actual.get(name), actual.get(field_key))
        else {
            lines.push(format!("{label}: {name}: not numbers on both sides"));
            continue;
        };
        if want.len() != got.len() || want.len() != xs.len() || field.len() != 1 {
            lines.push(format!(
                "{label}: {name}: Vision recorded {} values and the library gave {}, for {} codes",
                want.len(),
                got.len(),
                xs.len()
            ));
            continue;
        }
        // a stream that is scaled up to the working resolution is converted back by the same factor: millimetres per code of the stored resolution
        let mm_per_code = f64::from_bits(field[0]).abs() / code_range(depth(inputs, src_key));
        for (k, (&w, &g)) in want.iter().zip(got).enumerate() {
            if w == g {
                continue;
            }
            let (w, g) = (f64::from_bits(w), f64::from_bits(g));
            let limit = allowance(xs[k], ys[k], mm_per_code, w.abs().max(g.abs()));
            if !(w.is_finite() && g.is_finite() && (w - g).abs() <= limit) {
                lines.push(format!(
                    "{label}: {name}[{k}]: Vision recorded {w:e}, the library gave {g:e}; the platforms' sine and cosine allow {limit:e}"
                ));
            }
        }
    }
    lines
}

#[test]
fn the_pure_cases_of_the_vectors_pass_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let (mut compared, mut not_run) = (0, Vec::new());
    let (mut by_allowance, mut lines) = (Vec::new(), Vec::new());
    for case in pure_cases(&doc) {
        let label = case["case"].as_str().expect("case");
        let expected = expected_columns(case);
        let Some(run) = run(&case["inputs"]) else {
            not_run.push(label.to_string());
            continue;
        };
        let exact_words = run.exact_words;
        // a rotation that is not a right angle: its millimetres are compared within the platform's sine and cosine (see the header); every other column, and every other case, bit for bit
        let by_the_platform = rotation_depends_on_the_platform(&case["inputs"]);
        lines.extend(differences(label, &expected, &run.columns, &|name| {
            (name == "unavailable" && !exact_words)
                || (by_the_platform && (name == "x_mm" || name == "y_mm"))
        }));
        if by_the_platform {
            lines.extend(differences_beyond_the_platform(
                label,
                &case["inputs"],
                &expected,
                &run.columns,
            ));
            by_allowance.push(label.to_string());
        }
        // a refusal whose words are not compared is still compared in its cause: Vision recorded a refusal, and a resolution of zero
        if !exact_words {
            let recorded = recorded_words(&expected);
            assert!(
                recorded.len() == 1
                    && recorded[0].contains("bit resolution must be in 1..=32, got 0"),
                "{label}: {recorded:?}"
            );
        }
        compared += 1;
    }
    assert!(
        lines.is_empty(),
        "the library's correction of X and Y differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(
        not_run,
        ["pure_a_source_wider_than_the_target_is_not_scaled_down"],
        "the one case that the library cannot be put in"
    );
    assert_eq!(compared, 22, "the file holds 23 pure cases, 22 of them run");
    assert_eq!(
        by_allowance,
        [
            "pure_the_files_rotation_33_3",
            "pure_the_files_rotation_minus_45"
        ],
        "the cases compared within the platform's sine and cosine: these two, and no other"
    );
}

/// The allowance, tried on the numbers of the first Linux run of the CI (2026-11-30): it accepts every value that glibc's sine gave for the -45 degree case, which is not Vision's last bit in 6 of
/// 10 places of X and 5 of 10 of Y, and it refuses a value that is wrong by a real amount.
#[test]
fn the_allowance_accepts_what_linux_gave_and_refuses_a_value_that_is_wrong() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let case = pure_cases(&doc)
        .into_iter()
        .find(|c| c["case"] == "pure_the_files_rotation_minus_45")
        .expect("the case");
    let expected = expected_columns(case);
    let on_linux_x: Vec<u64> = vec![
        4635857824411949689,
        4635857568164788127,
        4635860500771192668,
        4643978795125879494,
        13861842639297628954,
        4647710650663284998,
        4647710679135191839,
        4651271728527820365,
        4635857653580516335,
        4635857653580497135,
    ];
    let on_linux_y: Vec<u64> = vec![
        13850679347051468316,
        13850680599815369285,
        13850668413839241678,
        13850679802601977754,
        13850680030377232486,
        13850680030377232472,
        13850679802601977749,
        13854642230890150998,
        13923586689051544158,
        4700214450333305438,
    ];
    let mut actual = Columns::new();
    actual.insert("field_size_x".into(), bits(&[600.0]));
    actual.insert("field_size_y".into(), bits(&[600.0]));
    actual.insert("x_mm".into(), Col::F64(on_linux_x.clone()));
    actual.insert("y_mm".into(), Col::F64(on_linux_y));
    // the runner's values really are not Vision's, or the test shows nothing
    assert_ne!(expected["x_mm"], actual["x_mm"]);
    assert_ne!(expected["y_mm"], actual["y_mm"]);
    assert_eq!(
        differences_beyond_the_platform("linux", &case["inputs"], &expected, &actual),
        Vec::<String>::new()
    );

    // one value moved by a nanometre, a size that no rotation of the platform's sine and cosine can explain, is refused
    let mut wrong = on_linux_x;
    wrong[3] = (f64::from_bits(wrong[3]) + 1e-9).to_bits();
    actual.insert("x_mm".into(), Col::F64(wrong));
    let refused = differences_beyond_the_platform("wrong", &case["inputs"], &expected, &actual);
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].contains("x_mm[3]"), "{refused:?}");
}

#[test]
fn the_refused_cases_are_the_five_causes_and_the_odd_ones_that_are_accepted_are_not_among_them() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let mut refused = Vec::new();
    let mut accepted = Vec::new();
    for case in pure_cases(&doc) {
        let label = case["case"].as_str().expect("case").to_string();
        let Some(run) = run(&case["inputs"]) else {
            continue;
        };
        match &run.columns["unavailable"] {
            Col::Text(t) if !t.is_empty() => refused.push(label),
            _ => accepted.push(label),
        }
    }
    refused.sort();
    assert_eq!(
        refused,
        [
            "pure_a_depth_of_zero_is_refused_by_the_conversion",
            "pure_a_non_finite_field_size_is_refused_by_the_pipeline",
            "pure_a_non_finite_offset_is_refused_by_the_pipeline",
            "pure_a_non_finite_rotation_is_refused_by_the_pipeline",
            "pure_x_and_y_of_different_lengths_are_refused",
        ]
    );
    // a field size of zero or less is not refused (a degenerate, harmless result: the offset alone, or the mirror image)
    for odd in [
        "pure_a_field_size_of_zero_is_not_refused_and_leaves_only_the_offset",
        "pure_a_negative_field_size_is_not_refused_and_mirrors_the_millimetres",
        "pure_no_codes",
    ] {
        assert!(accepted.iter().any(|l| l == odd), "{odd}");
    }
}
