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

//! Galvo-bit <-> millimetre conversion and bit-depth reconciliation.
//!
//! These are the primitives that a conversion from galvo codes to millimetres is
//! built from. They are public so a caller that only needs unit conversion can
//! use them directly.

use crate::error::CorrectionError;

/// Largest bit resolution accepted anywhere in this crate.
pub const MAX_BIT_RESOLUTION: u32 = 32;

/// Largest code value of a `bit_res`-bit axis: `2^bit_res - 1`.
///
/// `bit_res` must be in `1..=32` (see [`validate_bit_resolution`]).
#[inline]
#[must_use]
pub fn max_code(bit_res: u32) -> f64 {
    ((1_u64 << bit_res) - 1) as f64
}

/// Check that `bit_res` is a usable axis resolution (`1..=32`).
///
/// # Errors
/// [`CorrectionError::InvalidParameter`] naming `what` when out of range.
pub fn validate_bit_resolution(what: &str, bit_res: u32) -> Result<(), CorrectionError> {
    if (1..=MAX_BIT_RESOLUTION).contains(&bit_res) {
        Ok(())
    } else {
        Err(CorrectionError::InvalidParameter(format!(
            "{what} bit resolution must be in 1..={MAX_BIT_RESOLUTION}, got {bit_res}"
        )))
    }
}

/// Convert a galvo code to millimetres.
///
/// `mm = bit * field_size / (2^bit_res - 1) - offset`
///
/// `offset` is the scanner offset in mm: the scanner's position in the
/// build-plate frame. The formula subtracts it as given; the sign convention
/// belongs to the caller.
#[inline]
#[must_use]
pub fn bits_to_mm(bit: f64, field_size: f64, bit_res: u32, offset: f64) -> f64 {
    (bit * field_size / max_code(bit_res)) - offset
}

/// Inverse of [`bits_to_mm`].
#[inline]
#[must_use]
pub fn mm_to_bits(mm: f64, field_size: f64, bit_res: u32, offset: f64) -> f64 {
    (mm + offset) * max_code(bit_res) / field_size
}

/// Factor that maps codes of a `src_res`-bit axis onto a `target_res`-bit
/// axis, or `None` when no scaling applies (`src_res >= target_res` or
/// `src_res == 0`). Streams are only ever scaled *up*.
#[inline]
#[must_use]
pub fn upscale_factor(src_res: u32, target_res: u32) -> Option<f64> {
    (src_res > 0 && src_res < target_res).then(|| max_code(target_res) / max_code(src_res))
}

/// Scale `buf` in place from `src_res` to `target_res` bits (no-op when
/// [`upscale_factor`] returns `None`).
///
/// Example: some machines store the commanded stream as 16-bit and the actual
/// stream as 20-bit; without this step the two plot at different scales.
pub fn upscale_in_place(buf: &mut [f64], src_res: u32, target_res: u32) {
    if let Some(factor) = upscale_factor(src_res, target_res) {
        for v in buf.iter_mut() {
            *v *= factor;
        }
    }
}

/// Per-axis bit resolutions of one stream, and the common resolution it is
/// reconciled to before correction.
///
/// `target_*` is normally the larger of the commanded and actual stream
/// resolutions (see [`StreamDepth::common_target`]) so both streams end up on
/// the same scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamDepth {
    /// Resolution of the stored X codes.
    pub src_x: u32,
    /// Resolution of the stored Y codes.
    pub src_y: u32,
    /// Resolution X is scaled to.
    pub target_x: u32,
    /// Resolution Y is scaled to.
    pub target_y: u32,
}

impl StreamDepth {
    /// A stream whose stored resolution is also the working resolution.
    #[must_use]
    pub fn native(res_x: u32, res_y: u32) -> Self {
        Self { src_x: res_x, src_y: res_y, target_x: res_x, target_y: res_y }
    }

    /// Depth for a stream with resolution `src` on a pair of streams whose
    /// common working resolution is the per-axis maximum of `a` and `b`.
    #[must_use]
    pub fn common_target(src: (u32, u32), a: (u32, u32), b: (u32, u32)) -> Self {
        Self {
            src_x: src.0,
            src_y: src.1,
            target_x: a.0.max(b.0),
            target_y: a.1.max(b.1),
        }
    }

    /// # Errors
    /// [`CorrectionError::InvalidParameter`] if any resolution is outside `1..=32`.
    pub fn validate(&self) -> Result<(), CorrectionError> {
        validate_bit_resolution("source X", self.src_x)?;
        validate_bit_resolution("source Y", self.src_y)?;
        validate_bit_resolution("target X", self.target_x)?;
        validate_bit_resolution("target Y", self.target_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_code_matches_power_of_two_minus_one() {
        assert_eq!(max_code(1), 1.0);
        assert_eq!(max_code(16), 65_535.0);
        assert_eq!(max_code(20), 1_048_575.0);
        assert_eq!(max_code(32), 4_294_967_295.0);
    }

    #[test]
    fn bits_to_mm_known_values() {
        // Mid-scale of a 20-bit, 250 mm axis with no offset is half the field.
        let half = (max_code(20) / 2.0).round();
        assert!((bits_to_mm(half, 250.0, 20, 0.0) - 125.0).abs() < 1e-3);
        // Offset is subtracted.
        assert!((bits_to_mm(0.0, 250.0, 20, -87.5) - 87.5).abs() < 1e-12);
        assert!((bits_to_mm(0.0, 250.0, 20, 87.5) + 87.5).abs() < 1e-12);
    }

    #[test]
    fn mm_to_bits_round_trips() {
        for &(bit, field, res, off) in &[
            (123_456.0, 250.0, 20, 0.0),
            (-400_000.0, 280.0, 20, -87.5),
            (30_000.0, 500.0, 16, 12.25),
        ] {
            let mm = bits_to_mm(bit, field, res, off);
            let back = mm_to_bits(mm, field, res, off);
            assert!((back - bit).abs() < 1e-6, "{bit} -> {mm} -> {back}");
        }
    }

    #[test]
    fn upscale_only_goes_up() {
        assert_eq!(upscale_factor(20, 20), None);
        assert_eq!(upscale_factor(20, 16), None);
        assert_eq!(upscale_factor(0, 20), None);
        let f = upscale_factor(16, 20).expect("16 -> 20 scales");
        assert!((f - 1_048_575.0 / 65_535.0).abs() < 1e-12);

        let mut buf = [65_535.0, -65_535.0, 0.0];
        upscale_in_place(&mut buf, 16, 20);
        assert!((buf[0] - 1_048_575.0).abs() < 1e-6);
        assert!((buf[1] + 1_048_575.0).abs() < 1e-6);
        assert_eq!(buf[2], 0.0);

        let mut same = [5.0];
        upscale_in_place(&mut same, 20, 20);
        assert_eq!(same[0], 5.0);
    }

    #[test]
    fn bit_resolution_validation() {
        assert!(validate_bit_resolution("x", 0).is_err());
        assert!(validate_bit_resolution("x", 33).is_err());
        assert!(validate_bit_resolution("x", 1).is_ok());
        assert!(validate_bit_resolution("x", 32).is_ok());
    }

    #[test]
    fn common_target_is_per_axis_max() {
        let d = StreamDepth::common_target((16, 16), (16, 18), (20, 17));
        assert_eq!(d, StreamDepth { src_x: 16, src_y: 16, target_x: 20, target_y: 18 });
        assert!(d.validate().is_ok());
        assert!(StreamDepth::native(0, 20).validate().is_err());
    }
}
