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

//! What the pure cases of Vision's X and Y vectors (`xy_correction.json`, Identity, and `xy_bitsgrid.json`, BitsGrid) have in common, so that the two tests read a case the same way.
//!
//! **The decisions that are Vision's are made here, as Vision's adapter will make them** (decision D27-18): its defaults for a calibration value that neither the file nor the user gives, and how it
//! words a refusal. **The library has no default**: it reports an absent value as absent, and these numbers are the adapter's.

#![allow(dead_code)] // each of the two tests that include this module uses a part of it

use build_log_conformance::vectors::{exact_f64, exact_opt_f64};
use build_log_model::{Axis, CorrectionOverride, LaserParameters, Quantity};
use build_log_processing::{resolve_xy_calibration, CalibrationProblem};
use serde_json::Value;

/// Vision's defaults for a calibration value that the file and the user do not give (Vision's `CalibrationParams::default()`).
pub const VISION_FIELD_SIZE_MM: f64 = 400.0;
pub const VISION_OFFSET_MM: f64 = 0.0;

/// The file's calibration of a case, as the parameter snapshot an adapter would hold: a value that the case leaves out is a value that the file does not have. The file's rotation is always given.
pub fn parameters_of(case: &Value) -> LaserParameters {
    let calibration = &case["calibration"];
    let mut p = LaserParameters::new();
    let mm =
        |key: &str| exact_opt_f64(calibration, key).map(|v| Quantity::from_file(v, Some("mm")));
    p.scanner.field_size_x = mm("field_size_x");
    p.scanner.field_size_y = mm("field_size_y");
    p.scanner.offset_x = mm("offset_x");
    p.scanner.offset_y = mm("offset_y");
    p.scanner.rotation = Some(Quantity::from_file(
        exact_f64(case, "file_rotation_deg"),
        Some("deg"),
    ));
    p
}

/// The user's overrides of a case.
pub fn override_of(value: &Value) -> CorrectionOverride {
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
    if let Some(v) = value["flip_x"].as_bool() {
        o = o.with_flip_x(v);
    }
    if let Some(v) = value["flip_y"].as_bool() {
        o = o.with_flip_y(v);
    }
    o
}

pub fn codes(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .expect("codes")
        .iter()
        .map(|c| f64::from(i32::try_from(c.as_i64().expect("a whole code")).expect("an i32 code")))
        .collect()
}

/// A resolution of the case's depth.
pub fn depth(case: &Value, key: &str) -> i64 {
    case["depth"][key].as_i64().expect("a resolution")
}

/// A case as the adapter gives it to the library: the file's calibration, and the user's overrides **with Vision's defaults added** where neither the file nor the user gives a value, **and with the
/// case's depth**: the corrected stream (commanded) has the case's own resolution and the other stream has the working one, so the common resolution is the case's.
pub struct Case {
    pub parameters: LaserParameters,
    pub filled: CorrectionOverride,
}

/// The case as the library is given it, or `None` when its depth is one the library cannot be put in: a stream whose own resolution is **wider** than the working resolution. Vision's function accepts
/// that depth, but its reader never makes it (the working resolution is the larger of the two streams'), and the library derives the working resolution that way.
pub fn case_of(inputs: &Value) -> Option<Case> {
    let (src_x, src_y) = (depth(inputs, "src_x"), depth(inputs, "src_y"));
    let (target_x, target_y) = (depth(inputs, "target_x"), depth(inputs, "target_y"));
    if src_x > target_x || src_y > target_y {
        return None;
    }
    Some(case_at_any_depth(inputs))
}

/// The case as the library is given it, **whatever its depth**. A stream wider than the working resolution is a state the Identity conversion cannot reproduce (its millimetres depend on the working
/// resolution), but the lookup of a BitsGrid does not scale the codes by a resolution, so there the library gives Vision's bits (see the BitsGrid test).
pub fn case_at_any_depth(inputs: &Value) -> Case {
    let (src_x, src_y) = (depth(inputs, "src_x"), depth(inputs, "src_y"));
    let (target_x, target_y) = (depth(inputs, "target_x"), depth(inputs, "target_y"));
    let parameters = parameters_of(inputs);
    let user = override_of(&inputs["override"]);
    // Vision's defaults, where neither the file nor the user gives a value
    let seen = resolve_xy_calibration(Some(&parameters), &user);
    let mut filled = user.clone();
    if seen.field_size_mm(Axis::X).is_none() {
        filled = filled.with_field_size_x_mm(VISION_FIELD_SIZE_MM);
    }
    if seen.field_size_mm(Axis::Y).is_none() {
        filled = filled.with_field_size_y_mm(VISION_FIELD_SIZE_MM);
    }
    if seen.offset_mm(Axis::X).is_none() {
        filled = filled.with_offset_x_mm(VISION_OFFSET_MM);
    }
    if seen.offset_mm(Axis::Y).is_none() {
        filled = filled.with_offset_y_mm(VISION_OFFSET_MM);
    }
    // the depth
    filled = filled
        .with_commanded_bit_resolution_x(src_x)
        .with_commanded_bit_resolution_y(src_y)
        .with_actual_bit_resolution_x(target_x)
        .with_actual_bit_resolution_y(target_y);
    Case { parameters, filled }
}

/// Vision's name for a value that its pipeline refuses (`invalid parameter: <name> must be finite, got <value>`): the library names a value as the snapshot does.
pub fn vision_name(name: &str) -> String {
    match name {
        "scanner.rotation" => "rotation_deg".to_string(),
        other => other.trim_start_matches("scanner.").to_string(),
    }
}

/// Vision's words for the library's reason that the numbers are refused, **as its pipeline words it**: `invalid parameter: <name> must be finite, got <value>`. A resolution that is out of range is
/// refused by Vision's reader or its conversion in words of its own, so the caller compares the cause (`None`).
pub fn vision_parameter_reason(problem: &CalibrationProblem) -> Option<String> {
    match problem {
        CalibrationProblem::NotFinite { name, value } => Some(format!(
            "invalid parameter: {} must be finite, got {value}",
            vision_name(name)
        )),
        _ => None,
    }
}
