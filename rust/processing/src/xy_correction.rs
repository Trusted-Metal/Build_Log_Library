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

//! The correction of a laser's X and Y from codes to millimetres (IP-28 phase L3b): **Identity**, end to end.
//!
//! * **Layer:** Processing. It works on numbers and Model values only, so it runs without HDF5.
//! * **Requirement:** BL-PR-03 (a value says where it came from; what cannot be produced says why).
//!
//! An [`XyCorrection`] is **built from the resolved inputs** ([`CorrectionInputs`], phase L3a) and then **applied to one stream's codes at a time** ([`XyCorrection::correct`]): the library reports
//! each stream, and a caller that has both gives each in turn. What the file and the user gave, with the origin of each value, stays with the correction ([`XyCorrection::inputs`]), so a result can
//! always say what it was made from.
//!
//! # The arithmetic: Vision's, in Vision's order
//!
//! For each stream, on codes read as numbers, **in this order** (the order of the floating-point operations decides the last bit, and the vectors compare every bit):
//!
//! 1. **Rotate the codes** by the scanner's rotation, about zero, if its angle in radians is larger than [`f64::EPSILON`]: `x' = x cos - y sin`, `y' = x sin + y cos`. This is done on the **raw codes**,
//!    before the scaling and the offset, as Vision's pipeline does it.
//! 2. **Scale up** to the axis's common resolution when the stream's own is lower: the codes of a `src`-bit axis are multiplied by `(2^target - 1) / (2^src - 1)`. A stream is never scaled down. This is
//!    the corrector's `upscale_in_place`.
//! 3. **Codes to millimetres**: `mm = code x field_size / (2^target - 1) - offset`, the corrector's `bits_to_mm`, which the Z conversion calls too ([`crate::z_conversion`]).
//! 4. **Flip**: an axis that is flipped is negated, last, so the flip mirrors the result about zero (a `+0.0` becomes `-0.0`).
//!
//! The resolutions are the ones L3a worked out: the stream's own (narrower-dataset rule applied) and the axis's common resolution, which is that of the stream that is given when the other is not
//! (the mirror rule, see [`crate::correction_inputs`]). **Sine and cosine are the platform's** (`f64::sin` and `f64::cos`): a rotation other than a multiple of a right angle may differ in the last bit
//! between two platforms' maths libraries.
//!
//! # What is served
//!
//! **Identity only.** BitsGrid arrives with phase L3c; the other kinds are never served. A request for a kind that is not served is [`CorrectionUnavailable::NotSupported`], and **never a silent
//! fallback to an uncorrected or differently corrected result.**

use std::fmt;

use build_log_model::Axis;

use crate::correction_inputs::{
    CalibrationProblem, CorrectionInputs, CorrectionKind, CorrectionUnavailable, PositionStream,
};
use crate::stage::Stage;
use tmscanfieldcorrector::bits::{bits_to_mm, upscale_in_place};

/// Why the codes of a stream cannot be corrected.
// open-domain: the refusals grow with the kinds that are served, and a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum XyRefusal {
    /// The X and Y codes of a stream are not the same number of samples.
    LengthMismatch { x: usize, y: usize },
}

impl fmt::Display for XyRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XyRefusal::LengthMismatch { x, y } => write!(
                f,
                "the X and Y codes differ in length: {x} X codes and {y} Y codes"
            ),
        }
    }
}

impl std::error::Error for XyRefusal {}

/// The corrected X and Y of one stream, in millimetres in the build-plate frame, at the stage [`Stage::Corrected`].
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectedXy {
    stream: PositionStream,
    x_mm: Vec<f64>,
    y_mm: Vec<f64>,
}

impl CorrectedXy {
    /// The stage these values are at: the codes have been corrected and converted, and not shifted in time.
    pub fn stage(&self) -> Stage {
        Stage::Corrected
    }

    /// The stream these values are of.
    pub fn stream(&self) -> PositionStream {
        self.stream
    }

    pub fn x_mm(&self) -> &[f64] {
        &self.x_mm
    }

    pub fn y_mm(&self) -> &[f64] {
        &self.y_mm
    }

    /// The X and Y series, taken.
    pub fn into_parts(self) -> (Vec<f64>, Vec<f64>) {
        (self.x_mm, self.y_mm)
    }
}

/// The working and the stored resolution of one stream, per axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Depth {
    src_x: u32,
    src_y: u32,
    target_x: u32,
    target_y: u32,
}

/// The correction of one laser's X and Y: checked, so that applying it to equal-length codes cannot fail.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct XyCorrection {
    inputs: CorrectionInputs,
    field_size_x_mm: f64,
    field_size_y_mm: f64,
    offset_x_mm: f64,
    offset_y_mm: f64,
    rotation_deg: f64,
    flip_x: bool,
    flip_y: bool,
    commanded: Depth,
    actual: Depth,
}

fn missing(name: &'static str) -> CorrectionUnavailable {
    CorrectionUnavailable::BadCalibration(CalibrationProblem::Missing { name })
}

impl XyCorrection {
    /// The correction for resolved inputs, or the reason it cannot be made. **Identity is served;** a BitsGrid input is [`CorrectionUnavailable::NotSupported`] until phase L3c, and so is any kind that
    /// the library does not serve.
    pub fn new(inputs: CorrectionInputs) -> Result<XyCorrection, CorrectionUnavailable> {
        let kind = inputs.kind();
        if kind != CorrectionKind::Identity {
            return Err(CorrectionUnavailable::NotSupported(kind));
        }
        // L3a requires these for Identity, so they are there; a gap is reported and never a panic
        let x = inputs.axis(Axis::X).ok_or_else(|| missing("axis X"))?;
        let y = inputs.axis(Axis::Y).ok_or_else(|| missing("axis Y"))?;
        let field_size_x_mm = x
            .field_size_mm()
            .ok_or_else(|| missing("scanner.field_size_x"))?
            .value();
        let field_size_y_mm = y
            .field_size_mm()
            .ok_or_else(|| missing("scanner.field_size_y"))?
            .value();
        let rotation_deg = inputs
            .rotation_deg()
            .ok_or_else(|| missing("scanner.rotation"))?
            .value();
        let flip_x = inputs
            .flip(Axis::X)
            .ok_or_else(|| missing("flip X"))?
            .value();
        let flip_y = inputs
            .flip(Axis::Y)
            .ok_or_else(|| missing("flip Y"))?
            .value();
        let depth = |stream: PositionStream| Depth {
            src_x: x.depth(stream).effective(),
            src_y: y.depth(stream).effective(),
            target_x: x.common_target(),
            target_y: y.common_target(),
        };
        let (offset_x_mm, offset_y_mm) = (x.offset_mm().value(), y.offset_mm().value());
        let (commanded, actual) = (
            depth(PositionStream::Commanded),
            depth(PositionStream::Actual),
        );
        Ok(XyCorrection {
            field_size_x_mm,
            field_size_y_mm,
            offset_x_mm,
            offset_y_mm,
            rotation_deg,
            flip_x,
            flip_y,
            commanded,
            actual,
            inputs,
        })
    }

    /// What this correction was made from: every value with its origin, and what the caller should know about how they were worked out.
    pub fn inputs(&self) -> &CorrectionInputs {
        &self.inputs
    }

    fn depth(&self, stream: PositionStream) -> Depth {
        match stream {
            PositionStream::Commanded => self.commanded,
            PositionStream::Actual => self.actual,
        }
    }

    /// The millimetres of one stream's codes. `x_codes` and `y_codes` are the same length, or the codes are refused.
    pub fn correct(
        &self,
        stream: PositionStream,
        x_codes: &[f64],
        y_codes: &[f64],
    ) -> Result<CorrectedXy, XyRefusal> {
        let mut x = x_codes.to_vec();
        let mut y = y_codes.to_vec();
        self.correct_in_place(stream, &mut x, &mut y)?;
        Ok(CorrectedXy {
            stream,
            x_mm: x,
            y_mm: y,
        })
    }

    /// As [`XyCorrection::correct`], on buffers that hold the codes and are converted in place to millimetres: no allocation.
    pub fn correct_in_place(
        &self,
        stream: PositionStream,
        x: &mut [f64],
        y: &mut [f64],
    ) -> Result<(), XyRefusal> {
        if x.len() != y.len() {
            return Err(XyRefusal::LengthMismatch {
                x: x.len(),
                y: y.len(),
            });
        }
        let depth = self.depth(stream);

        // 1. the rotation, of the raw codes
        let radians = self.rotation_deg.to_radians();
        if radians.abs() > f64::EPSILON {
            rotate_in_place(x, y, radians);
        }
        // 2. up to the common resolution of each axis
        upscale_in_place(x, depth.src_x, depth.target_x);
        upscale_in_place(y, depth.src_y, depth.target_y);
        // 3. codes to millimetres, the offset subtracted
        for v in x.iter_mut() {
            *v = bits_to_mm(*v, self.field_size_x_mm, depth.target_x, self.offset_x_mm);
        }
        for v in y.iter_mut() {
            *v = bits_to_mm(*v, self.field_size_y_mm, depth.target_y, self.offset_y_mm);
        }
        // 4. the flips, last
        flip_in_place(x, self.flip_x);
        flip_in_place(y, self.flip_y);
        Ok(())
    }
}

/// Rotates every `(x, y)` pair by `radians`.
fn rotate_in_place(x: &mut [f64], y: &mut [f64], radians: f64) {
    let (cos, sin) = (radians.cos(), radians.sin());
    for (xv, yv) in x.iter_mut().zip(y.iter_mut()) {
        let (xf, yf) = (*xv, *yv);
        *xv = xf * cos - yf * sin;
        *yv = xf * sin + yf * cos;
    }
}

fn flip_in_place(values: &mut [f64], flip: bool) {
    if flip {
        for v in values.iter_mut() {
            *v = -*v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::correction_inputs::{
        resolve_correction_inputs, CorrectionAssumptions, PositionStreams, StoredXyWidths,
    };
    use build_log_model::{CorrectionOverride, LaserParameters, Quantity};

    /// A laser as the March miniature records it: a 600 mm field, offsets (-87.5, 23.5), no rotation, 20 bits everywhere.
    fn march() -> LaserParameters {
        let mut p = LaserParameters::new();
        let mm = |v: f64| Some(Quantity::from_file(v, Some("mm")));
        p.scanner.field_size_x = mm(600.0);
        p.scanner.field_size_y = mm(600.0);
        p.scanner.offset_x = mm(-87.5);
        p.scanner.offset_y = mm(23.5);
        p.scanner.rotation = Some(Quantity::from_file(0.0, Some("deg")));
        for galvo in [&mut p.galvo_x, &mut p.galvo_y] {
            galvo.commanded_bit_resolution = Some(20);
            galvo.actual_bit_resolution = Some(20);
        }
        p
    }

    fn correction_for(
        p: &LaserParameters,
        overrides: &CorrectionOverride,
        streams: PositionStreams,
    ) -> XyCorrection {
        let assumptions =
            CorrectionAssumptions::new(CorrectionKind::Identity).with_streams(streams);
        let widths = StoredXyWidths::new(Some(32), Some(32), Some(32), Some(32));
        let inputs = resolve_correction_inputs(Some(p), &widths, overrides, &assumptions)
            .expect("usable inputs");
        XyCorrection::new(inputs).expect("Identity is served")
    }

    fn march_correction(overrides: &CorrectionOverride) -> XyCorrection {
        correction_for(&march(), overrides, PositionStreams::both())
    }

    const CODES_X: [f64; 6] = [0.0, 1.0, -1.0, 262_143.0, 524_288.0, 1_048_575.0];
    const CODES_Y: [f64; 6] = [5.0, -5.0, 100.0, 262_144.0, -262_144.0, 1_000_000.0];

    fn bits_of(values: &[f64]) -> Vec<u64> {
        values.iter().map(|v| v.to_bits()).collect()
    }

    #[test]
    fn without_a_rotation_or_a_flip_a_code_is_converted_with_the_defining_formula_to_the_last_bit()
    {
        let corrected = march_correction(&CorrectionOverride::new())
            .correct(PositionStream::Commanded, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        let x: Vec<f64> = CODES_X
            .iter()
            .map(|c| (c * 600.0 / 1_048_575.0) - -87.5)
            .collect();
        let y: Vec<f64> = CODES_Y
            .iter()
            .map(|c| (c * 600.0 / 1_048_575.0) - 23.5)
            .collect();
        assert_eq!(bits_of(corrected.x_mm()), bits_of(&x));
        assert_eq!(bits_of(corrected.y_mm()), bits_of(&y));
        assert_eq!(corrected.stage(), Stage::Corrected);
        assert_eq!(corrected.stream(), PositionStream::Commanded);
    }

    #[test]
    fn the_rotation_is_of_the_raw_codes_before_the_scaling_and_the_offset() {
        let ovr = CorrectionOverride::new().with_rotation_deg(33.3);
        let corrected = march_correction(&ovr)
            .correct(PositionStream::Actual, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        let rad = 33.3_f64.to_radians();
        let (cos, sin) = (rad.cos(), rad.sin());
        for i in 0..CODES_X.len() {
            let (xf, yf) = (CODES_X[i], CODES_Y[i]);
            // the same operations, written out: rotate the code, then scale, then take the offset off
            let rx = xf * cos - yf * sin;
            let ry = xf * sin + yf * cos;
            assert_eq!(
                corrected.x_mm()[i].to_bits(),
                ((rx * 600.0 / 1_048_575.0) - -87.5).to_bits()
            );
            assert_eq!(
                corrected.y_mm()[i].to_bits(),
                ((ry * 600.0 / 1_048_575.0) - 23.5).to_bits()
            );
        }
        // the offset is not rotated: a rotation of the codes alone moves a zero code to the offset
        let zero = march_correction(&ovr)
            .correct(PositionStream::Actual, &[0.0], &[0.0])
            .expect("equal lengths");
        assert_eq!((zero.x_mm()[0], zero.y_mm()[0]), (87.5, -23.5));
    }

    #[test]
    fn a_rotation_too_small_to_matter_is_not_applied_and_the_comparison_is_in_radians() {
        // 1e-20 degrees is about 1.7e-22 radians, below the epsilon: no rotation, so the same bits as none
        let tiny = march_correction(&CorrectionOverride::new().with_rotation_deg(1e-20))
            .correct(PositionStream::Commanded, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        let none = march_correction(&CorrectionOverride::new())
            .correct(PositionStream::Commanded, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        assert_eq!(bits_of(tiny.x_mm()), bits_of(none.x_mm()));
        assert_eq!(bits_of(tiny.y_mm()), bits_of(none.y_mm()));
        // a rotation of 180 degrees mirrors both axes of the code about zero (to rounding), so it is applied
        let half_turn = march_correction(&CorrectionOverride::new().with_rotation_deg(180.0))
            .correct(PositionStream::Commanded, &[1_048_575.0], &[0.0])
            .expect("equal lengths");
        assert!((half_turn.x_mm()[0] - (-600.0 - -87.5)).abs() < 1e-9);
    }

    #[test]
    fn a_stream_of_a_lower_resolution_is_scaled_up_to_the_common_resolution_and_never_down() {
        // commanded 16 bits, actual 20 bits: the commanded codes are scaled by (2^20-1)/(2^16-1) and converted at 20 bits
        let mut p = march();
        for galvo in [&mut p.galvo_x, &mut p.galvo_y] {
            galvo.commanded_bit_resolution = Some(16);
        }
        let correction = correction_for(&p, &CorrectionOverride::new(), PositionStreams::both());
        let commanded = correction
            .correct(PositionStream::Commanded, &[65_535.0], &[1.0])
            .expect("equal lengths");
        let factor: f64 = 1_048_575.0 / 65_535.0;
        let expected: f64 = (65_535.0 * factor * 600.0 / 1_048_575.0) - -87.5;
        assert_eq!(commanded.x_mm()[0].to_bits(), expected.to_bits());
        // the 20-bit stream is not scaled
        let actual = correction
            .correct(PositionStream::Actual, &[1_048_575.0], &[1.0])
            .expect("equal lengths");
        assert_eq!(actual.x_mm()[0], 600.0 - -87.5);
    }

    #[test]
    fn a_stream_given_alone_is_converted_at_its_own_resolution_which_is_what_the_mirror_rule_is_for(
    ) {
        // the same laser as above, only the commanded stream given: the common resolution is 16 and there is no scaling
        let mut p = march();
        for galvo in [&mut p.galvo_x, &mut p.galvo_y] {
            galvo.commanded_bit_resolution = Some(16);
        }
        let alone = correction_for(
            &p,
            &CorrectionOverride::new(),
            PositionStreams::new(true, false),
        );
        let codes = [65_535.0, 40_000.0, 1.0, -7.0];
        let out = alone
            .correct(PositionStream::Commanded, &codes, &codes)
            .expect("equal lengths");
        for (i, code) in codes.iter().enumerate() {
            assert_eq!(
                out.x_mm()[i].to_bits(),
                ((code * 600.0 / 65_535.0) - -87.5).to_bits()
            );
        }
        // the scaled-up conversion (both streams given) is the same arithmetic to rounding: it can differ in the last bit of a code, which is why the rule is pinned by the vectors
        let both = correction_for(&p, &CorrectionOverride::new(), PositionStreams::both());
        let scaled = both
            .correct(PositionStream::Commanded, &codes, &codes)
            .expect("equal lengths");
        for i in 0..codes.len() {
            assert!((out.x_mm()[i] - scaled.x_mm()[i]).abs() < 1e-9);
        }
        // the inputs that made it say so
        assert!(alone
            .inputs()
            .axis(Axis::X)
            .map(|a| a.depth(PositionStream::Actual).mirrored())
            .expect("X"));
    }

    #[test]
    fn the_flips_come_last_and_mirror_the_whole_result_including_the_offset_and_a_zero() {
        let plain = march_correction(&CorrectionOverride::new())
            .correct(PositionStream::Commanded, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        let both = march_correction(
            &CorrectionOverride::new()
                .with_flip_x(true)
                .with_flip_y(true),
        )
        .correct(PositionStream::Commanded, &CODES_X, &CODES_Y)
        .expect("equal lengths");
        for i in 0..CODES_X.len() {
            assert_eq!(both.x_mm()[i].to_bits(), (-plain.x_mm()[i]).to_bits());
            assert_eq!(both.y_mm()[i].to_bits(), (-plain.y_mm()[i]).to_bits());
        }
        // one axis only
        let x_only = march_correction(&CorrectionOverride::new().with_flip_x(true))
            .correct(PositionStream::Commanded, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        assert_eq!(bits_of(x_only.y_mm()), bits_of(plain.y_mm()));
        assert_ne!(bits_of(x_only.x_mm()), bits_of(plain.x_mm()));
        // a zero that comes out of the conversion is +0.0, and the flip makes it -0.0
        let zero_offset = CorrectionOverride::new()
            .with_offset_x_mm(0.0)
            .with_flip_x(true);
        let out = march_correction(&zero_offset)
            .correct(PositionStream::Commanded, &[0.0], &[0.0])
            .expect("equal lengths");
        assert_eq!(out.x_mm()[0].to_bits(), (-0.0_f64).to_bits());
    }

    #[test]
    fn codes_of_different_lengths_are_refused_and_nothing_is_left_half_converted() {
        let correction = march_correction(&CorrectionOverride::new());
        let refusal = correction
            .correct(PositionStream::Commanded, &CODES_X, &CODES_Y[..4])
            .expect_err("different lengths");
        assert_eq!(refusal, XyRefusal::LengthMismatch { x: 6, y: 4 });
        assert_eq!(
            refusal.to_string(),
            "the X and Y codes differ in length: 6 X codes and 4 Y codes"
        );
        // in place: the buffers are untouched when the lengths differ
        let mut x = CODES_X.to_vec();
        let mut y = CODES_Y[..4].to_vec();
        assert!(correction
            .correct_in_place(PositionStream::Commanded, &mut x, &mut y)
            .is_err());
        assert_eq!(x, CODES_X.to_vec());
        // no codes is not an error
        let empty = correction
            .correct(PositionStream::Actual, &[], &[])
            .expect("no codes");
        assert!(empty.x_mm().is_empty() && empty.y_mm().is_empty());
    }

    #[test]
    fn the_copy_and_the_in_place_conversion_give_the_same_bits() {
        let correction = march_correction(&CorrectionOverride::new().with_rotation_deg(-45.0));
        let copied = correction
            .correct(PositionStream::Actual, &CODES_X, &CODES_Y)
            .expect("equal lengths");
        let mut x = CODES_X.to_vec();
        let mut y = CODES_Y.to_vec();
        correction
            .correct_in_place(PositionStream::Actual, &mut x, &mut y)
            .expect("equal lengths");
        assert_eq!(bits_of(&x), bits_of(copied.x_mm()));
        assert_eq!(bits_of(&y), bits_of(copied.y_mm()));
        let (px, py) = copied.into_parts();
        assert_eq!((bits_of(&px), bits_of(&py)), (bits_of(&x), bits_of(&y)));
    }

    #[test]
    fn only_identity_is_served_and_the_other_kinds_are_refused_and_not_replaced() {
        let widths = StoredXyWidths::new(Some(32), Some(32), Some(32), Some(32));
        let bits_grid = resolve_correction_inputs(
            Some(&march()),
            &widths,
            &CorrectionOverride::new(),
            &CorrectionAssumptions::new(CorrectionKind::BitsGrid),
        )
        .expect("the inputs of a BitsGrid are resolved (L3a)");
        // its correction is not built until phase L3c, and it is not an Identity in its place
        assert_eq!(
            XyCorrection::new(bits_grid).expect_err("not built yet"),
            CorrectionUnavailable::NotSupported(CorrectionKind::BitsGrid)
        );
    }

    #[test]
    fn a_correction_remembers_what_it_was_made_from() {
        let correction = march_correction(&CorrectionOverride::new().with_flip_y(true));
        let inputs = correction.inputs();
        assert_eq!(inputs.kind(), CorrectionKind::Identity);
        assert_eq!(
            inputs.flip(Axis::Y).map(|f| f.value()),
            Some(true),
            "the user's flip is in the inputs"
        );
        assert_eq!(
            inputs
                .axis(Axis::X)
                .map(|a| (a.field_size_mm().map(|f| f.value()), a.offset_mm().value())),
            Some((Some(600.0), -87.5))
        );
    }
}
