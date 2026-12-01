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

//! The correction of X and Y, **BitsGrid**, against the pure cases of Vision's vectors (IP-28 phase L3c; decisions D27-14, D27-18, D27-31, D28-3 and D28-7; requirement BL-PR-03).
//!
//! `testdata/vectors/xy_bitsgrid.json` was generated in Vision from its own code at the commit it names (the layer reader's order: `build_pipeline` in `Grid` mode, the reader's fall-back to the identity
//! pipeline with its warning, then `process_xy_i32`), and is held to its hash by the test kit. Each **pure** case gives a small grid as the reader hands it to the pipeline, the file's calibration, the
//! user's overrides, the optional override of the forward domain, the file's rotation, the resolutions of one stream (Vision's `StreamDepth`) and the codes; Vision recorded **which pipeline converted**, the
//! warning if there was one, the millimetres, or why the laser is unavailable. Each is run **through the library's lookup, resolver and correction** and compared **bit for bit**.
//!
//! * **The grid is the library's `BitsGridLookup::from_nodes`**: Vision's adapter, `build_grid_from_correction_data`, for a grid in the bits domain. What the reader does before it (the file's axes, the
//!   guess, the domain, the trimming) is not in a pure case: the 25 cases on the miniatures cover it (`rust/build-log/tests/xy_bitsgrid_vectors.rs`).
//! * **Vision's decisions are made here, as the adapter will make them** (D27-18): its defaults for a calibration value that neither the file nor the user gives, **the fall-back to the identity conversion
//!   when the grid or the numbers are refused**, and its words for the warning. The library says *what* is wrong and Vision says it in its words.
//! * **The order is Vision's:** the grid is built first, then the scanner's numbers are validated, then the codes are converted. A grid that cannot be built falls back to Identity with the corrector's
//!   own words; numbers that are not finite refuse the BitsGrid and then the fall-back, so the laser is unavailable.
//! * **One case is not run, and the test says which:** a stream whose own resolution is *wider* than the working resolution (see `xy_support`).
//! * **No case is compared within a tolerance.** A BitsGrid has no rotation, so the platform's sine and cosine do not enter (the Identity test needs an allowance for two of its cases).

mod xy_support;

use build_log_conformance::vectors::{
    bits, differences, exact_f64, exact_f64s, exact_opt_f64, expected_columns, load_vectors, words,
    Col, Columns,
};
use build_log_processing::{
    resolve_correction_inputs, BitsGridLookup, CalibrationProblem, CorrectionAssumptions,
    CorrectionKind, CorrectionUnavailable, GridBounds, GridBoundsOverride, GridUnusable,
    PositionStream, StoredXyWidths, XyCorrection, XyRefusal,
};
use serde_json::Value;

use xy_support::{case_of, codes, vision_parameter_reason, Case};

const CHUNK: &str = "xy_bitsgrid";

// ---------------------------------------------------------------- the grid of a case

/// The nodes of one channel, `[row = the Y index][column = the X index]`, from the flat list of the case.
fn nodes(grid: &Value, key: &str) -> Vec<Vec<f64>> {
    let rows = usize::try_from(grid["rows"].as_u64().expect("rows")).expect("rows");
    let cols = usize::try_from(grid["cols"].as_u64().expect("cols")).expect("cols");
    if rows == 0 || cols == 0 {
        return Vec::new();
    }
    let flat = exact_f64s(grid, key);
    assert_eq!(flat.len(), rows * cols, "the nodes are rows x columns");
    flat.chunks(cols).map(<[f64]>::to_vec).collect()
}

/// Vision's adapter, for the case's grid: the nodes over the domain of the case, with the user's override of the forward domain.
fn lookup_of(inputs: &Value) -> Result<BitsGridLookup, GridUnusable> {
    let grid = &inputs["grid"];
    let bounds = GridBounds {
        x_min: exact_f64(grid, "x_min"),
        x_max: exact_f64(grid, "x_max"),
        y_min: exact_f64(grid, "y_min"),
        y_max: exact_f64(grid, "y_max"),
    };
    let user = &inputs["grid_override"];
    let overrides = GridBoundsOverride {
        x_min: exact_opt_f64(user, "forward_x_min"),
        x_max: exact_opt_f64(user, "forward_x_max"),
        y_min: exact_opt_f64(user, "forward_y_min"),
        y_max: exact_opt_f64(user, "forward_y_max"),
    };
    BitsGridLookup::from_nodes(
        &nodes(grid, "forward_x"),
        &nodes(grid, "forward_y"),
        bounds,
        &overrides,
    )
}

// ---------------------------------------------------------------- Vision's words, composed from the library's reasons

/// The loader's words when a laser's pipeline cannot be built (`Hdf5BuildLoader::cached_corrector`), for laser 1.
fn not_applied_words(why: &str) -> String {
    format!("Laser 1: scanfield correction not applied — {why}. Falling back to uncorrected coordinates.")
}

/// Vision's words for a grid that cannot be used: **no data** (its pipeline says so when the grid is empty) or the corrector's own message when it refuses the grid.
fn grid_words(reason: &GridUnusable) -> String {
    match reason {
        GridUnusable::Empty => {
            "Grid correction mode selected but no correction data available".to_string()
        }
        GridUnusable::Refused { reason } => reason.clone(),
        other => panic!("a reason that a pure case cannot reach: {other:?}"),
    }
}

// ---------------------------------------------------------------- the layer reader's order, with the library's pieces

/// What the library gives for a case, as columns; and whether the words of the refusal are to be compared exactly.
struct Run {
    columns: Columns,
    exact_words: bool,
}

fn texts(lines: &[String]) -> Col {
    words(&lines.iter().map(String::as_str).collect::<Vec<_>>())
}

fn run_columns(
    not_applied: &[String],
    pipeline: &str,
    unavailable: &[String],
    x: &[f64],
    y: &[f64],
    exact_words: bool,
) -> Run {
    let mut columns = Columns::new();
    columns.insert("not_applied".into(), texts(not_applied));
    columns.insert("pipeline".into(), words(&[pipeline]));
    columns.insert("unavailable".into(), texts(unavailable));
    columns.insert("x_mm".into(), bits(x));
    columns.insert("y_mm".into(), bits(y));
    Run {
        columns,
        exact_words,
    }
}

fn widths() -> StoredXyWidths {
    StoredXyWidths::new(Some(32), Some(32), Some(32), Some(32))
}

/// The codes of the corrected stream, converted: the millimetres, or Vision's words for a length that differs.
fn convert(
    correction: &XyCorrection,
    pipeline: &str,
    not_applied: &[String],
    x: &[f64],
    y: &[f64],
) -> Run {
    match correction.correct(PositionStream::Commanded, x, y) {
        Ok(done) => run_columns(not_applied, pipeline, &[], done.x_mm(), done.y_mm(), true),
        Err(XyRefusal::LengthMismatch { x, y }) => run_columns(
            not_applied,
            pipeline,
            &[format!(
                "coordinate conversion failed: input length mismatch: expected {x}, found {y}"
            )],
            &[],
            &[],
            true,
        ),
        Err(other) => panic!("a refusal that a case cannot reach: {other:?}"),
    }
}

/// **Vision's fall-back:** the BitsGrid was refused, so the laser is converted by the identity pipeline, and says so. If the numbers are what was refused, the identity pipeline refuses them too.
fn fall_back(case: &Case, x: &[f64], y: &[f64], warning: String) -> Run {
    let assumptions = CorrectionAssumptions::new(CorrectionKind::Identity);
    match resolve_correction_inputs(
        Some(&case.parameters),
        &widths(),
        &case.filled,
        &assumptions,
    ) {
        Ok(inputs) => convert(
            &XyCorrection::new(inputs).expect("Identity is served"),
            "Identity",
            &[warning],
            x,
            y,
        ),
        Err(CorrectionUnavailable::BadCalibration(problem)) => {
            let reason = vision_parameter_reason(&problem)
                .expect("the fall-back is refused for a number that is not finite");
            run_columns(
                &[warning],
                "none",
                &[format!("invalid scanner calibration: {reason}")],
                &[],
                &[],
                true,
            )
        }
        Err(other) => panic!("a refusal that a case cannot reach: {other:?}"),
    }
}

/// `None` when the case is a depth that the library cannot be put in (see the header).
fn run(inputs: &Value) -> Option<Run> {
    let case = case_of(inputs)?;
    let (x, y) = (codes(&inputs["codes_x"]), codes(&inputs["codes_y"]));

    // 1. the grid is built first (Vision's adapter); a grid that cannot be built falls back
    let lookup = match lookup_of(inputs) {
        Ok(lookup) => lookup,
        Err(reason) => {
            return Some(fall_back(
                &case,
                &x,
                &y,
                not_applied_words(&grid_words(&reason)),
            ))
        }
    };
    // 2. then the scanner's numbers are validated
    let assumptions = CorrectionAssumptions::new(CorrectionKind::BitsGrid);
    let resolved = resolve_correction_inputs(
        Some(&case.parameters),
        &widths(),
        &case.filled,
        &assumptions,
    );
    let resolved = match resolved {
        Ok(resolved) => resolved,
        Err(CorrectionUnavailable::BadCalibration(problem)) => {
            match vision_parameter_reason(&problem) {
                Some(reason) => return Some(fall_back(&case, &x, &y, not_applied_words(&reason))),
                // a resolution that is out of range is refused by Vision's conversion, after the pipeline was built, in words of its own: the cause is what is compared
                None => {
                    assert!(
                        matches!(
                            problem,
                            CalibrationProblem::ResolutionOutOfRange { resolution: 0, .. }
                        ),
                        "{problem:?}"
                    );
                    return Some(run_columns(
                        &[],
                        "BitsGrid",
                        &[problem.to_string()],
                        &[],
                        &[],
                        false,
                    ));
                }
            }
        }
        Err(other) => panic!("a refusal that a case cannot reach: {other:?}"),
    };
    // 3. then the codes are converted
    let correction = XyCorrection::with_grid(resolved, lookup).expect("a bits grid is served");
    Some(convert(&correction, "BitsGrid", &[], &x, &y))
}

fn pure_cases(doc: &Value) -> Vec<&Value> {
    doc["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .filter(|c| c["kind"] == "pure")
        .collect()
}

fn recorded_text(expected: &Columns, column: &str) -> Vec<String> {
    match &expected[column] {
        Col::Text(t) => t.clone(),
        other => panic!("{column} is {other:?}"),
    }
}

// ---------------------------------------------------------------- the tests

#[test]
fn the_pure_cases_of_the_bitsgrid_vectors_pass_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let (mut compared, mut not_run, mut lines) = (0, Vec::new(), Vec::new());
    for case in pure_cases(&doc) {
        let label = case["case"].as_str().expect("case");
        let expected = expected_columns(case);
        let Some(run) = run(&case["inputs"]) else {
            not_run.push(label.to_string());
            continue;
        };
        let exact_words = run.exact_words;
        lines.extend(differences(label, &expected, &run.columns, &|name| {
            name == "unavailable" && !exact_words
        }));
        // a refusal whose words are not compared is still compared in its cause: Vision recorded a refusal, and a resolution of zero
        if !exact_words {
            let recorded = recorded_text(&expected, "unavailable");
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
        "the library's BitsGrid differs from Vision's vectors in {} places:\n{}",
        lines.len(),
        lines.join("\n")
    );
    assert_eq!(
        not_run,
        ["pure_a_source_wider_than_the_target_is_not_scaled_down"],
        "the one case that the library cannot be put in"
    );
    assert_eq!(compared, 23, "the file holds 24 pure cases, 23 of them run");
}

/// Which pipeline converted is part of what Vision recorded, so that a fall-back is not mistaken for a correction. The cases that fall back, and why, are named: **no other may join them unseen.**
#[test]
fn the_cases_that_fall_back_are_the_six_vision_recorded_and_the_rest_are_converted_by_the_grid() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let (mut identity, mut none) = (Vec::new(), Vec::new());
    for case in pure_cases(&doc) {
        let label = case["case"].as_str().expect("case").to_string();
        let Some(run) = run(&case["inputs"]) else {
            continue;
        };
        let pipeline = recorded_text(&run.columns, "pipeline");
        assert_eq!(
            pipeline,
            recorded_text(&expected_columns(case), "pipeline"),
            "{label}"
        );
        match pipeline[0].as_str() {
            "BitsGrid" => assert!(
                recorded_text(&run.columns, "not_applied").is_empty(),
                "{label}"
            ),
            "Identity" => identity.push(label),
            "none" => none.push(label),
            other => panic!("{label}: {other}"),
        }
    }
    identity.sort();
    none.sort();
    assert_eq!(
        identity,
        [
            "pure_a_grid_of_one_column",
            "pure_a_grid_of_one_row",
            "pure_no_correction_data_falls_back_to_the_identity_conversion_with_a_warning"
        ],
        "a grid that cannot be built falls back to the identity conversion, and says so"
    );
    assert_eq!(
        none,
        [
            "pure_a_non_finite_field_size_is_refused_although_the_lookup_ignores_it",
            "pure_a_non_finite_offset_is_refused_and_so_is_the_fall_back",
            "pure_a_non_finite_rotation_is_refused_although_the_lookup_ignores_it"
        ],
        "numbers that are not finite refuse the BitsGrid and then the fall-back"
    );
}

/// A BitsGrid has no use for a field size or a rotation and still refuses one that is not finite, as Vision does. The vectors hold the refusals; this says that they are the library's, from its inputs.
#[test]
fn a_bits_grid_refuses_a_field_size_and_a_rotation_that_are_not_finite_in_the_resolver() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    for (label, name) in [
        (
            "pure_a_non_finite_field_size_is_refused_although_the_lookup_ignores_it",
            "scanner.field_size_x",
        ),
        (
            "pure_a_non_finite_rotation_is_refused_although_the_lookup_ignores_it",
            "scanner.rotation",
        ),
    ] {
        let case = pure_cases(&doc)
            .into_iter()
            .find(|c| c["case"] == label)
            .expect("the case");
        let Case { parameters, filled } =
            case_of(&case["inputs"]).expect("a depth the library can be in");
        let assumptions = CorrectionAssumptions::new(CorrectionKind::BitsGrid);
        match resolve_correction_inputs(Some(&parameters), &widths(), &filled, &assumptions) {
            Err(CorrectionUnavailable::BadCalibration(CalibrationProblem::NotFinite {
                name: refused,
                ..
            })) => assert_eq!(refused, name, "{label}"),
            other => panic!("{label}: {other:?}"),
        }
    }
}
