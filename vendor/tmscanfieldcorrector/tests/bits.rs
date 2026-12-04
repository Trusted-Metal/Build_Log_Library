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

//! Black-box tests of the unit-conversion helpers in `tmscanfieldcorrector::bits`.
//! Public API only.

mod common;

use common::*;
use tmscanfieldcorrector::bits::{
    bits_to_mm, max_code as crate_max_code, mm_to_bits, upscale_factor, upscale_in_place,
    validate_bit_resolution, MAX_BIT_RESOLUTION,
};
use tmscanfieldcorrector::{CorrectionError, StreamDepth};

#[test]
fn max_code_is_two_to_the_resolution_minus_one_for_every_valid_resolution() {
    for res in 1..=32 {
        assert_eq!(crate_max_code(res), max_code(res), "res {res}");
    }
    assert_eq!(crate_max_code(1), 1.0);
    assert_eq!(crate_max_code(16), 65_535.0);
    assert_eq!(crate_max_code(20), 1_048_575.0);
    assert_eq!(crate_max_code(32), 4_294_967_295.0);
    assert_eq!(MAX_BIT_RESOLUTION, 32);
}

#[test]
fn bits_to_mm_matches_the_defining_formula() {
    let mut rng = Rng::new(101);
    for _ in 0..500 {
        let res = 1 + rng.below(32) as u32;
        let (code, field, offset) = (rng.range(-1e6, 1e6), rng.range(0.1, 1000.0), rng.range(-300.0, 300.0));
        let expected = code * field / max_code(res) - offset;
        assert_close(bits_to_mm(code, field, res, offset), expected, 1e-9 * expected.abs().max(1.0), "mm");
    }
}

#[test]
fn bits_to_mm_hand_values() {
    assert_eq!(bits_to_mm(0.0, 250.0, 20, 0.0), 0.0);
    assert_eq!(bits_to_mm(0.0, 250.0, 20, 10.0), -10.0);
    assert_close(bits_to_mm(1_048_575.0, 250.0, 20, 0.0), 250.0, 1e-12, "full scale");
    assert_close(bits_to_mm(65_535.0, 100.0, 16, 5.0), 95.0, 1e-12, "16-bit full scale");
    assert_close(bits_to_mm(-1_048_575.0, 250.0, 20, 0.0), -250.0, 1e-12, "negative full scale");
}

#[test]
fn mm_to_bits_inverts_bits_to_mm() {
    let mut rng = Rng::new(103);
    for _ in 0..500 {
        let res = 1 + rng.below(32) as u32;
        let (code, field, offset) = (rng.range(-1e6, 1e6), rng.range(0.1, 1000.0), rng.range(-300.0, 300.0));
        let back = mm_to_bits(bits_to_mm(code, field, res, offset), field, res, offset);
        assert_close(back, code, 1e-6 * code.abs().max(1.0), &format!("res {res}"));
    }
}

#[test]
fn upscale_factor_is_defined_only_for_a_real_increase() {
    for (src, tgt) in [(20, 20), (20, 16), (32, 1), (0, 20), (0, 0)] {
        assert_eq!(upscale_factor(src, tgt), None, "{src} -> {tgt}");
    }
    let f = upscale_factor(16, 20).expect("16 -> 20");
    assert_close(f, max_code(20) / max_code(16), 1e-12, "factor");
}

#[test]
fn upscaling_maps_full_scale_to_full_scale_and_composes() {
    for (src, tgt) in [(1, 8), (12, 16), (16, 20), (20, 32)] {
        let f = upscale_factor(src, tgt).expect("increase");
        assert_close(max_code(src) * f, max_code(tgt), 1e-6 * max_code(tgt), &format!("{src} -> {tgt}"));
    }
    // 16 -> 18 -> 20 equals 16 -> 20
    let two_step = upscale_factor(16, 18).expect("a") * upscale_factor(18, 20).expect("b");
    assert_close(two_step, upscale_factor(16, 20).expect("c"), 1e-9, "composition");
}

#[test]
fn upscale_in_place_scales_only_when_it_should() {
    let mut up = [65_535.0, -65_535.0, 0.0, 100.0];
    upscale_in_place(&mut up, 16, 20);
    assert_close(up[0], 1_048_575.0, 1e-6, "+full");
    assert_close(up[1], -1_048_575.0, 1e-6, "-full");
    assert_eq!(up[2], 0.0);

    for (src, tgt) in [(20, 20), (20, 16), (0, 20)] {
        let mut same = [1.0, -2.5, 3.0];
        upscale_in_place(&mut same, src, tgt);
        assert_eq!(same, [1.0, -2.5, 3.0], "{src} -> {tgt}");
    }
    let mut empty: [f64; 0] = [];
    upscale_in_place(&mut empty, 16, 20);
}

#[test]
fn only_resolutions_one_to_thirty_two_are_valid() {
    for res in 0..=40 {
        let result = validate_bit_resolution("axis", res);
        if (1..=32).contains(&res) {
            assert_eq!(result, Ok(()), "res {res}");
        } else {
            match result {
                Err(CorrectionError::InvalidParameter(m)) => {
                    assert!(m.contains("axis"), "the message names what was checked: {m}");
                }
                other => panic!("res {res}: {other:?}"),
            }
        }
    }
    assert!(validate_bit_resolution("axis", u32::MAX).is_err());
}

#[test]
fn stream_depth_constructors_and_validation() {
    let native = StreamDepth::native(16, 18);
    assert_eq!(native, StreamDepth { src_x: 16, src_y: 18, target_x: 16, target_y: 18 });
    assert_eq!(native.validate(), Ok(()));

    // the working resolution is the per-axis maximum over the two streams
    let d = StreamDepth::common_target((16, 16), (16, 18), (20, 17));
    assert_eq!(d, StreamDepth { src_x: 16, src_y: 16, target_x: 20, target_y: 18 });
    assert_eq!(d.validate(), Ok(()));
    // order does not matter
    assert_eq!(StreamDepth::common_target((16, 16), (20, 17), (16, 18)), d);

    for bad in [
        StreamDepth::native(0, 20),
        StreamDepth::native(20, 0),
        StreamDepth::native(33, 20),
        StreamDepth { src_x: 20, src_y: 20, target_x: 0, target_y: 20 },
        StreamDepth { src_x: 20, src_y: 20, target_x: 20, target_y: 99 },
    ] {
        assert!(matches!(bad.validate(), Err(CorrectionError::InvalidParameter(_))), "{bad:?}");
    }
}
