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

//! CPU smoothing of selected numeric columns, with their CDM native sample indices preserved.
//!
//! The operations accept and return [`SelectedColumn`] values rather than creating a second
//! position/request/result model. Pass one position axis at a time; callers retain the channel,
//! stream and unit identity. Smoothing can be applied to X, Y or Z. Velocity is the derivative
//! of the original X or Y series, and [`speed_xy`] combines the resulting velocity components.
//!
//! Kernel widths are defined on the supplied sample grid. For a width expressed on the native
//! grid, a caller using a strided selection adjusts the width before calling. The native sample
//! period is separately required by [`velocity_column`], which scales by the uniform step in the
//! column's [`NativeIndex`]. Irregular indices are refused; split data at acquisition gaps before
//! smoothing it.
//!
//! # Compatibility
//!
//! The CPU implementation retains the source algorithm's shape-specific `sample_scale`
//! convention: it is physical width per sample for Gaussian kernels, and samples per physical
//! unit for Boxcar kernels. They coincide at 1.0. At the edges, linear extrapolation supplies
//! samples outside the column. Directional kernels use the original center, so Forward uses
//! current and earlier samples and Backward uses current and later samples.

mod convolution;
mod kernels;

use build_log_model::{
    ColumnData, Error, ErrorKind, Location, NativeIndex, SelectedColumn, Shared, Violation,
};

/// Whether kernel weights are symmetric or use one causal half.
// closed: the supported kernel directions are bidirectional, forward and backward
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KernelDirection {
    /// The full symmetric kernel.
    #[default]
    Bidirectional,
    /// Keep the kernel from its center onward, using current and earlier samples.
    Forward,
    /// Keep the kernel through its center, using current and later samples.
    Backward,
}

/// The supported kernel family.
// closed: the CPU smoothing algorithms support Gaussian and Boxcar kernels
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KernelShape {
    /// Gaussian area weights and their first derivative.
    #[default]
    Gaussian,
    /// Uniform weights and a linear first derivative.
    Boxcar,
}

/// The kernel's order.
// closed: smoothing uses a zero-order kernel and velocity uses a first-order kernel
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelOrder {
    /// Weights sum to one.
    Smoothing,
    /// Weights sum to zero and return one for a unit sample ramp.
    Derivative,
}

/// Controls shared by smoothing and derivative operations.
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SmoothingParams {
    shape: KernelShape,
    direction: KernelDirection,
    fwhm: f64,
    sample_scale: f64,
    fit_n: usize,
}

impl SmoothingParams {
    /// Default number of samples in each OLS edge fit.
    pub const DEFAULT_FIT_N: usize = 50;

    pub fn new(
        shape: KernelShape,
        direction: KernelDirection,
        fwhm: f64,
        sample_scale: f64,
        fit_n: usize,
    ) -> Self {
        Self {
            shape,
            direction,
            fwhm,
            sample_scale,
            fit_n,
        }
    }

    pub fn with_shape(mut self, shape: KernelShape) -> Self {
        self.shape = shape;
        self
    }

    pub fn with_direction(mut self, direction: KernelDirection) -> Self {
        self.direction = direction;
        self
    }

    pub fn with_fwhm(mut self, fwhm: f64) -> Self {
        self.fwhm = fwhm;
        self
    }

    pub fn with_sample_scale(mut self, sample_scale: f64) -> Self {
        self.sample_scale = sample_scale;
        self
    }

    pub fn with_fit_n(mut self, fit_n: usize) -> Self {
        self.fit_n = fit_n;
        self
    }

    pub fn shape(&self) -> KernelShape {
        self.shape
    }

    pub fn direction(&self) -> KernelDirection {
        self.direction
    }

    pub fn fwhm(&self) -> f64 {
        self.fwhm
    }

    pub fn sample_scale(&self) -> f64 {
        self.sample_scale
    }

    pub fn fit_n(&self) -> usize {
        self.fit_n
    }
}

impl Default for SmoothingParams {
    fn default() -> Self {
        Self::new(
            KernelShape::default(),
            KernelDirection::default(),
            10.0,
            1.0,
            Self::DEFAULT_FIT_N,
        )
    }
}

fn validation_error(operation: &str, detail: impl Into<String>) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(detail).at(Location::new().with_operation(operation))],
    })
}

pub(super) fn invalid(operation: &str, detail: impl Into<String>) -> Error {
    validation_error(operation, detail)
}

fn validate_params(params: &SmoothingParams, operation: &str) -> Result<(), Error> {
    if !params.fwhm.is_finite() || params.fwhm < 0.0 {
        return Err(invalid(operation, "fwhm must be finite and >= 0"));
    }
    if !params.sample_scale.is_finite() || params.sample_scale <= 0.0 {
        return Err(invalid(operation, "sample_scale must be finite and > 0"));
    }
    Ok(())
}

fn values_f64<'a>(input: &'a SelectedColumn, operation: &str) -> Result<&'a [f64], Error> {
    match &input.values {
        ColumnData::F64(values) => Ok(values.as_slice()),
        _ => Err(invalid(operation, "input column must have F64 values")),
    }
}

fn validate_native_index(
    index: &NativeIndex,
    values_len: usize,
    operation: &str,
) -> Result<Option<u64>, Error> {
    let mismatch = |detail: &str| invalid(operation, detail);
    match index {
        NativeIndex::Strided { step, len } => {
            if *step == 0 {
                return Err(mismatch("native index stride must be positive"));
            }
            let index_len = usize::try_from(*len)
                .map_err(|_| mismatch("native index length does not fit this platform"))?;
            if index_len != values_len {
                return Err(mismatch(
                    "column value count does not match its native index count",
                ));
            }
            if *len > 0 {
                len.checked_sub(1)
                    .and_then(|last| last.checked_mul(*step))
                    .ok_or_else(|| mismatch("native index arithmetic overflows"))?;
            }
            Ok(Some(*step))
        }
        NativeIndex::Listed(indices) => {
            let values = indices.as_slice();
            if values.len() != values_len {
                return Err(mismatch(
                    "column value count does not match its native index count",
                ));
            }
            if values.len() < 2 {
                return Ok(None);
            }
            let step = values[1]
                .checked_sub(values[0])
                .filter(|step| *step > 0)
                .ok_or_else(|| mismatch("listed native indices must increase"))?;
            for pair in values.windows(2) {
                if pair[1].checked_sub(pair[0]) != Some(step) {
                    return Err(mismatch(
                        "listed native indices must have a constant positive step",
                    ));
                }
            }
            Ok(Some(step))
        }
        _ => Err(mismatch(
            "native index variant is not supported by smoothing",
        )),
    }
}

fn validate_period(period_s: f64, operation: &str) -> Result<(), Error> {
    if !period_s.is_finite() || period_s <= 0.0 {
        return Err(invalid(operation, "native_period_s must be finite and > 0"));
    }
    Ok(())
}

fn padded_signal(data: &[f64], kernel_len: usize, fit_n: usize) -> Result<Vec<f64>, Error> {
    if data.is_empty() || kernel_len <= 1 {
        return Ok(data.to_vec());
    }
    let pad = (kernel_len - 1) / 2;
    if pad == 0 {
        return Ok(data.to_vec());
    }
    let padded_len = data
        .len()
        .checked_add(
            pad.checked_mul(2)
                .ok_or_else(|| invalid("smooth_column", "edge padding length overflows"))?,
        )
        .ok_or_else(|| invalid("smooth_column", "edge padding length overflows"))?;
    let fit_count = fit_n.max(2).min(data.len());
    let left_x: Vec<f64> = (0..fit_count).map(|i| i as f64).collect();
    let left_y = &data[..fit_count];
    let (left_a, left_b) = crate::time_shift::ols_fit(&left_x, left_y);
    let right_start = data.len().saturating_sub(fit_count);
    let right_x: Vec<f64> = (right_start..data.len()).map(|i| i as f64).collect();
    let right_y = &data[right_start..];
    let (right_a, right_b) = crate::time_shift::ols_fit(&right_x, right_y);

    let mut padded = Vec::with_capacity(padded_len);
    for i in 0..pad {
        let x = -(pad as f64) + i as f64;
        padded.push(left_a + left_b * x);
    }
    padded.extend_from_slice(data);
    for i in 0..pad {
        let x = data.len() as f64 + i as f64;
        padded.push(right_a + right_b * x);
    }
    Ok(padded)
}

fn apply_kernel(data: &[f64], kernel: &[f64], fit_n: usize) -> Result<Vec<f64>, Error> {
    if data.is_empty() || kernel.is_empty() {
        return Ok(data.to_vec());
    }
    let padded = padded_signal(data, kernel.len(), fit_n)?;
    let convolved = convolution::convolve_same(&padded, kernel)
        .map_err(|error| error.at(Location::new().with_operation("smooth_column")))?;
    let start = (convolved.len().saturating_sub(data.len())) / 2;
    let end = start
        .checked_add(data.len())
        .ok_or_else(|| invalid("smooth_column", "trim range overflows"))?;
    Ok(convolved[start..end].to_vec())
}

/// Generate the normalized Gaussian or Boxcar smoothing/derivative kernel.
///
/// Directional kernels have zeros on the discarded side to preserve the center tap.
pub fn generate_kernel(params: &SmoothingParams, order: KernelOrder) -> Result<Vec<f64>, Error> {
    validate_params(params, "generate_kernel")?;
    kernels::generate(params, order)
}

/// Smooth one F64 column and preserve its native sample indices.
pub fn smooth_column(
    input: &SelectedColumn,
    params: &SmoothingParams,
) -> Result<SelectedColumn, Error> {
    validate_params(params, "smooth_column")?;
    let values = values_f64(input, "smooth_column")?;
    validate_native_index(&input.native_index, values.len(), "smooth_column")?;
    let kernel = kernels::generate(params, KernelOrder::Smoothing)?;
    let result = apply_kernel(values, &kernel, params.fit_n)?;
    Ok(SelectedColumn::new(
        ColumnData::F64(Shared::new(result)),
        input.native_index.clone(),
    ))
}

/// Derive velocity from one F64 position column using its native sample period.
///
/// The input must have uniformly spaced native indices. The effective period is the explicit
/// `native_period_s` multiplied by that index step. A singleton listed index has no inferable
/// step and is refused; a singleton strided index carries its step explicitly.
pub fn velocity_column(
    input: &SelectedColumn,
    params: &SmoothingParams,
    native_period_s: f64,
) -> Result<SelectedColumn, Error> {
    validate_params(params, "velocity_column")?;
    validate_period(native_period_s, "velocity_column")?;
    let values = values_f64(input, "velocity_column")?;
    let step = validate_native_index(&input.native_index, values.len(), "velocity_column")?;
    let kernel = kernels::generate(params, KernelOrder::Derivative)?;
    let Some(step) = step else {
        if values.is_empty() {
            return Ok(SelectedColumn::new(
                ColumnData::F64(Shared::new(Vec::new())),
                input.native_index.clone(),
            ));
        }
        return Err(invalid(
            "velocity_column",
            "a singleton listed native index does not establish a sampling interval",
        ));
    };
    let dt = native_period_s * step as f64;
    if !dt.is_finite() || dt <= 0.0 {
        return Err(invalid(
            "velocity_column",
            "the stride-adjusted sample period must be finite and > 0",
        ));
    }
    let scale = 1.0 / dt;
    let result = apply_kernel(values, &kernel, params.fit_n)?
        .into_iter()
        .map(|derivative| derivative * scale)
        .collect();
    Ok(SelectedColumn::new(
        ColumnData::F64(Shared::new(result)),
        input.native_index.clone(),
    ))
}

/// Compute XY speed from aligned F64 velocity columns, in the same units per second.
pub fn speed_xy(vx: &SelectedColumn, vy: &SelectedColumn) -> Result<SelectedColumn, Error> {
    let x = values_f64(vx, "speed_xy")?;
    let y = values_f64(vy, "speed_xy")?;
    validate_native_index(&vx.native_index, x.len(), "speed_xy")?;
    validate_native_index(&vy.native_index, y.len(), "speed_xy")?;
    if x.len() != y.len() || !same_indices(&vx.native_index, &vy.native_index) {
        return Err(invalid(
            "speed_xy",
            "velocity columns must have the same native sample indices",
        ));
    }
    let speed = x.iter().zip(y).map(|(&x, &y)| x.hypot(y)).collect();
    Ok(SelectedColumn::new(
        ColumnData::F64(Shared::new(speed)),
        vx.native_index.clone(),
    ))
}

fn same_indices(left: &NativeIndex, right: &NativeIndex) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter().eq(right.iter())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(values: Vec<f64>, native_index: NativeIndex) -> SelectedColumn {
        SelectedColumn::new(ColumnData::F64(Shared::new(values)), native_index)
    }

    #[test]
    fn smooth_column_preserves_linear_signal_and_original_indices() {
        let input = selected(
            (0..80).map(|i| 2.0 + 0.25 * i as f64).collect(),
            NativeIndex::Strided { step: 3, len: 80 },
        );
        let output = smooth_column(&input, &SmoothingParams::default()).unwrap();
        assert_eq!(output.native_index, input.native_index);
        let values = output.values.as_f64().unwrap();
        for (actual, expected) in values.iter().zip(input.values.as_f64().unwrap()) {
            assert!((actual - expected).abs() < 1e-8);
        }
    }

    #[test]
    fn gaussian_step_matches_the_reference_samples() {
        let input = selected(
            (0..24).map(|i| if i < 12 { 0.0 } else { 1.0 }).collect(),
            NativeIndex::Strided { step: 1, len: 24 },
        );
        let params = SmoothingParams::new(
            KernelShape::Gaussian,
            KernelDirection::Bidirectional,
            4.0,
            1.0,
            4,
        );
        let output = smooth_column(&input, &params).unwrap();
        let actual = &output.values.as_f64().unwrap()[8..16];
        let expected = [
            0.019098, 0.070025, 0.188227, 0.384105, 0.615895, 0.811773, 0.929975, 0.980902,
        ];
        for (actual, expected) in actual.iter().zip(expected) {
            assert!((actual - expected).abs() < 5e-7, "{actual} != {expected}");
        }
    }

    #[test]
    fn velocity_uses_the_native_index_stride() {
        let input = selected(
            (0..200).map(|i| 0.02 * (i * 4) as f64).collect(),
            NativeIndex::Strided { step: 4, len: 200 },
        );
        let velocity = velocity_column(&input, &SmoothingParams::default(), 1e-5).unwrap();
        for value in velocity.values.as_f64().unwrap().iter().skip(5).take(190) {
            assert!((value - 2000.0).abs() < 1e-5);
        }
        assert_eq!(velocity.native_index, input.native_index);
    }

    #[test]
    fn irregular_native_indices_are_refused_by_smoothing() {
        let input = selected(
            vec![1.0, 2.0, 3.0],
            NativeIndex::Listed(Shared::new(vec![2, 4, 7])),
        );
        let error = smooth_column(&input, &SmoothingParams::default()).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::ValidationError { .. }));
    }

    #[test]
    fn listed_singleton_is_smoothable_but_has_no_velocity_period() {
        let input = selected(vec![5.0], NativeIndex::Listed(Shared::new(vec![9])));
        let smoothed = smooth_column(&input, &SmoothingParams::default()).unwrap();
        assert!((smoothed.values.as_f64().unwrap()[0] - 5.0).abs() < 1e-12);
        assert!(velocity_column(&input, &SmoothingParams::default(), 1e-5).is_err());
    }

    #[test]
    fn empty_columns_remain_empty_without_inventing_a_sampling_step() {
        let input = selected(Vec::new(), NativeIndex::Listed(Shared::new(Vec::new())));
        assert!(velocity_column(&input, &SmoothingParams::default(), 1e-5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn empty_velocity_still_rejects_an_unrepresentable_kernel() {
        let input = selected(Vec::new(), NativeIndex::Listed(Shared::new(Vec::new())));
        let params = SmoothingParams::new(
            KernelShape::Boxcar,
            KernelDirection::Bidirectional,
            f64::MAX,
            2.0,
            50,
        );
        assert!(velocity_column(&input, &params, 1e-5).is_err());
    }

    #[test]
    fn unsupported_dtype_and_index_length_mismatch_are_explicit_errors() {
        let non_f64 = SelectedColumn::new(
            ColumnData::I16(Shared::new(vec![1, 2])),
            NativeIndex::Strided { step: 1, len: 2 },
        );
        assert!(smooth_column(&non_f64, &SmoothingParams::default()).is_err());

        let mismatched = selected(vec![1.0, 2.0], NativeIndex::Strided { step: 1, len: 3 });
        assert!(smooth_column(&mismatched, &SmoothingParams::default()).is_err());
    }

    #[test]
    fn speed_requires_exact_native_index_alignment() {
        let vx = selected(vec![3.0, 3.0], NativeIndex::Strided { step: 2, len: 2 });
        let vy = selected(vec![4.0, 4.0], NativeIndex::Listed(Shared::new(vec![0, 3])));
        assert!(speed_xy(&vx, &vy).is_err());
        let aligned = selected(vec![4.0, 4.0], NativeIndex::Listed(Shared::new(vec![0, 2])));
        assert_eq!(
            speed_xy(&vx, &aligned).unwrap().values.as_f64().unwrap(),
            [5.0, 5.0]
        );
    }

    #[test]
    fn directional_boxcar_uses_only_the_selected_side_of_an_impulse() {
        let input = selected(
            (0..30).map(|i| if i == 15 { 1.0 } else { 0.0 }).collect(),
            NativeIndex::Strided { step: 1, len: 30 },
        );
        for (direction, start) in [
            (KernelDirection::Forward, 15),
            (KernelDirection::Backward, 11),
        ] {
            let params = SmoothingParams::new(KernelShape::Boxcar, direction, 9.0, 1.0, 4);
            let smoothed = smooth_column(&input, &params).unwrap();
            let velocity = velocity_column(&input, &params, 1.0).unwrap();
            for (i, (&value, &derivative)) in smoothed
                .values
                .as_f64()
                .unwrap()
                .iter()
                .zip(velocity.values.as_f64().unwrap())
                .enumerate()
            {
                let (expected_value, expected_derivative) = if (start..start + 5).contains(&i) {
                    (0.2, (2.0 - (i - start) as f64) / 10.0)
                } else {
                    (0.0, 0.0)
                };
                assert!((value - expected_value).abs() < 1e-12);
                assert!((derivative - expected_derivative).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn directional_gaussian_extrapolates_at_the_used_edge() {
        let params = SmoothingParams::new(
            KernelShape::Gaussian,
            KernelDirection::Forward,
            10.0,
            1.0,
            4,
        );
        let input = selected(
            (0..100).map(|i| i as f64).collect(),
            NativeIndex::Strided { step: 1, len: 100 },
        );
        for direction in [KernelDirection::Forward, KernelDirection::Backward] {
            let params = params.with_direction(direction);
            let smoothed = smooth_column(&input, &params).unwrap();
            let values = smoothed.values.as_f64().unwrap();
            let offset = values[50] - 50.0;
            assert!(match direction {
                KernelDirection::Forward => offset < 0.0,
                KernelDirection::Backward => offset > 0.0,
                KernelDirection::Bidirectional => false,
            });
            assert!((values[0] - offset).abs() < 1e-10);
            assert!((values[99] - 99.0 - offset).abs() < 1e-10);
        }
    }
}
