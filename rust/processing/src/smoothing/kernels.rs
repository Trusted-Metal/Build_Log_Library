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

use super::{invalid, KernelDirection, KernelOrder, KernelShape, SmoothingParams};
use build_log_model::Error;
use std::f64::consts::LN_2;

fn gaussian_edges(width_samples: f64) -> Result<Vec<f64>, Error> {
    let raw = width_samples.ceil();
    if !raw.is_finite() || raw >= usize::MAX as f64 {
        return Err(invalid(
            "generate_kernel",
            "the requested Gaussian kernel is too large",
        ));
    }
    let mut edge_count = raw as usize + 1;
    if !edge_count.is_multiple_of(2) {
        edge_count = edge_count.checked_add(1).ok_or_else(|| {
            invalid(
                "generate_kernel",
                "the requested Gaussian kernel length overflows",
            )
        })?;
    }
    let half_width = 0.5 * (edge_count - 1) as f64;
    Ok((0..edge_count).map(|i| i as f64 - half_width).collect())
}

fn erf(x: f64) -> f64 {
    if x.abs() < 1e-15 {
        return 0.0;
    }
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let p = 0.3275911;
    let (a1, a2, a3, a4, a5) = (
        0.254829592,
        -0.284496736,
        1.421413741,
        -1.453152027,
        1.061405429,
    );
    let t = 1.0 / (1.0 + p * x);
    let t2 = t * t;
    let t3 = t2 * t;
    let t4 = t3 * t;
    let t5 = t4 * t;
    let value = 1.0 - (a1 * t + a2 * t2 + a3 * t3 + a4 * t4 + a5 * t5) * (-x * x).exp();
    sign * value
}

fn normalize_smoothing(kernel: &mut [f64]) {
    let sum = kernel.iter().sum::<f64>();
    if sum.abs() > 1e-15 {
        for value in kernel {
            *value /= sum;
        }
    }
}

fn normalize_derivative(kernel: &mut [f64]) {
    let center = kernel.len() / 2;
    let mean = kernel.iter().sum::<f64>() / kernel.len() as f64;
    for value in kernel.iter_mut() {
        *value -= mean;
    }
    let norm = (0..kernel.len())
        .map(|i| kernel[kernel.len() - 1 - i] * (i as f64 - center as f64))
        .sum::<f64>();
    if norm.abs() > 1e-15 {
        let scale = 1.0 / norm;
        for value in kernel {
            *value *= scale;
        }
    }
}

fn checked_boxcar_width(params: &SmoothingParams) -> Result<usize, Error> {
    let width = (params.fwhm * params.sample_scale).round().max(3.0);
    if !width.is_finite() || width >= usize::MAX as f64 {
        return Err(invalid(
            "generate_kernel",
            "the requested Boxcar kernel is too large",
        ));
    }
    let width = width as usize;
    if width.is_multiple_of(2) {
        width.checked_add(1).ok_or_else(|| {
            invalid(
                "generate_kernel",
                "the requested Boxcar kernel length overflows",
            )
        })
    } else {
        Ok(width)
    }
}

fn gaussian_kernel(params: &SmoothingParams, order: KernelOrder) -> Result<Vec<f64>, Error> {
    let sigma = (params.fwhm / params.sample_scale) / (8.0 * LN_2).sqrt();
    if sigma == 0.0 {
        return Ok(match order {
            KernelOrder::Smoothing => vec![1.0],
            KernelOrder::Derivative => vec![0.0],
        });
    }
    let edges = gaussian_edges(6.0 * sigma)?;
    let length = edges.len() - 1;
    if order == KernelOrder::Smoothing {
        let sqrt_two_inverse = std::f64::consts::FRAC_1_SQRT_2;
        let mut previous = 0.5 * erf(sqrt_two_inverse * edges[0] / sigma);
        let mut kernel = Vec::with_capacity(length);
        for edge in edges.iter().skip(1) {
            let current = 0.5 * erf(sqrt_two_inverse * edge / sigma);
            kernel.push(current - previous);
            previous = current;
        }
        return Ok(kernel);
    }
    if length < 3 {
        return Ok(vec![0.0]);
    }
    let gaussian_norm = (2.0 * std::f64::consts::PI).sqrt().recip();
    let density = |x: f64| (-0.5 * x * x).exp() * gaussian_norm;
    let mut previous = density(edges[0] / sigma);
    let mut kernel = Vec::with_capacity(length);
    for edge in edges.iter().skip(1) {
        let current = density(edge / sigma);
        kernel.push(-(current - previous));
        previous = current;
    }
    Ok(kernel)
}

fn boxcar_kernel(params: &SmoothingParams, order: KernelOrder) -> Result<Vec<f64>, Error> {
    let length = checked_boxcar_width(params)?;
    if order == KernelOrder::Smoothing {
        return Ok(vec![1.0 / length as f64; length]);
    }
    let center = length / 2;
    let numerator = center
        .checked_mul(center + 1)
        .and_then(|value| value.checked_mul(2 * center + 1))
        .ok_or_else(|| {
            invalid(
                "generate_kernel",
                "the requested Boxcar derivative normalization overflows",
            )
        })?;
    let norm = numerator as f64 / 3.0;
    let kernel = (0..length)
        .map(|i| (i as f64 - center as f64) / norm)
        .collect();
    Ok(kernel)
}

fn direct_directional_kernel(
    mut kernel: Vec<f64>,
    direction: KernelDirection,
    order: KernelOrder,
) -> Vec<f64> {
    let center = kernel.len() / 2;
    let active = match direction {
        KernelDirection::Bidirectional => &mut kernel[..],
        KernelDirection::Forward => {
            let (discarded, active) = kernel.split_at_mut(center);
            discarded.fill(0.0);
            active
        }
        KernelDirection::Backward => {
            let (active, discarded) = kernel.split_at_mut(center + 1);
            discarded.fill(0.0);
            active
        }
    };
    match order {
        KernelOrder::Smoothing => normalize_smoothing(active),
        KernelOrder::Derivative => normalize_derivative(active),
    }
    kernel
}

pub(super) fn generate(params: &SmoothingParams, order: KernelOrder) -> Result<Vec<f64>, Error> {
    let raw = match params.shape {
        KernelShape::Gaussian => gaussian_kernel(params, order)?,
        KernelShape::Boxcar => boxcar_kernel(params, order)?,
    };
    Ok(direct_directional_kernel(raw, params.direction, order))
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_log_model::{ErrorKind, Location};

    fn params(shape: KernelShape, direction: KernelDirection, fwhm: f64) -> SmoothingParams {
        SmoothingParams::new(shape, direction, fwhm, 1.0, 50)
    }

    #[test]
    fn gaussian_and_boxcar_smoothing_kernels_are_normalized() {
        for shape in [KernelShape::Gaussian, KernelShape::Boxcar] {
            let kernel = generate(
                &params(shape, KernelDirection::Bidirectional, 9.0),
                KernelOrder::Smoothing,
            )
            .expect("valid kernel");
            assert!((kernel.iter().sum::<f64>() - 1.0).abs() < 1e-10);
        }
    }

    #[test]
    fn derivative_kernels_reproduce_a_unit_sample_ramp() {
        for shape in [KernelShape::Gaussian, KernelShape::Boxcar] {
            let kernel = generate(
                &params(shape, KernelDirection::Bidirectional, 9.0),
                KernelOrder::Derivative,
            )
            .expect("valid kernel");
            let center = kernel.len() / 2;
            let derivative = (0..kernel.len())
                .map(|i| kernel[kernel.len() - 1 - i] * (i as f64 - center as f64))
                .sum::<f64>();
            assert!((derivative - 1.0).abs() < 1e-10);
            assert!(kernel.iter().sum::<f64>().abs() < 1e-10);
        }
    }

    #[test]
    fn directional_derivative_kernels_reproduce_a_unit_sample_ramp() {
        for shape in [KernelShape::Gaussian, KernelShape::Boxcar] {
            for direction in [
                KernelDirection::Bidirectional,
                KernelDirection::Forward,
                KernelDirection::Backward,
            ] {
                let kernel = generate(&params(shape, direction, 9.0), KernelOrder::Derivative)
                    .expect("valid kernel");
                let center = kernel.len() / 2;
                let derivative = (0..kernel.len())
                    .map(|i| kernel[kernel.len() - 1 - i] * (i as f64 - center as f64))
                    .sum::<f64>();
                assert!(
                    (derivative - 1.0).abs() < 1e-10,
                    "{shape:?}/{direction:?}: {derivative}"
                );
                assert!(kernel.iter().sum::<f64>().abs() < 1e-10);
            }
        }
    }

    #[test]
    fn directional_gaussian_smoothing_kernels_are_mirrors() {
        let forward = generate(
            &params(KernelShape::Gaussian, KernelDirection::Forward, 10.0),
            KernelOrder::Smoothing,
        )
        .expect("valid kernel");
        let backward = generate(
            &params(KernelShape::Gaussian, KernelDirection::Backward, 10.0),
            KernelOrder::Smoothing,
        )
        .expect("valid kernel");
        assert_eq!(forward.len(), backward.len());
        let center = forward.len() / 2;
        assert!(forward[..center].iter().all(|&weight| weight == 0.0));
        assert!(forward[center + 1..].iter().all(|&weight| weight > 0.0));
        for (a, b) in forward.iter().zip(backward.iter().rev()) {
            assert!((a - b).abs() < 1e-12);
        }
    }

    #[test]
    fn gaussian_kernels_are_invariant_under_unit_changes() {
        let reference = params(KernelShape::Gaussian, KernelDirection::Bidirectional, 10.0);
        for (fwhm, sample_scale) in [(1e-12, 1e-13), (1e308, 1e307)] {
            let rescaled = reference.with_fwhm(fwhm).with_sample_scale(sample_scale);
            for order in [KernelOrder::Smoothing, KernelOrder::Derivative] {
                let expected = generate(&reference, order).unwrap();
                let actual = generate(&rescaled, order).unwrap();
                assert_eq!(actual.len(), expected.len());
                for (actual, expected) in actual.iter().zip(expected) {
                    assert!((actual - expected).abs() < 1e-12);
                }
            }
        }
    }

    #[test]
    fn zero_width_and_minimum_boxcar_width_match_the_reference() {
        let gaussian = params(KernelShape::Gaussian, KernelDirection::Bidirectional, 0.0);
        assert_eq!(generate(&gaussian, KernelOrder::Smoothing).unwrap(), [1.0]);
        assert_eq!(generate(&gaussian, KernelOrder::Derivative).unwrap(), [0.0]);
        let boxcar = params(KernelShape::Boxcar, KernelDirection::Bidirectional, 0.0);
        assert_eq!(generate(&boxcar, KernelOrder::Smoothing).unwrap().len(), 3);
    }

    #[test]
    fn non_unit_sample_scale_keeps_the_prototype_shape_specific_behavior() {
        let gaussian = generate(
            &SmoothingParams::new(
                KernelShape::Gaussian,
                KernelDirection::Bidirectional,
                10.0,
                2.0,
                50,
            ),
            KernelOrder::Smoothing,
        )
        .unwrap();
        let boxcar = generate(
            &SmoothingParams::new(
                KernelShape::Boxcar,
                KernelDirection::Bidirectional,
                10.0,
                2.0,
                50,
            ),
            KernelOrder::Smoothing,
        )
        .unwrap();
        assert_eq!(gaussian.len(), 13);
        assert_eq!(boxcar.len(), 21);
    }

    #[test]
    fn non_finite_kernel_options_are_validation_errors() {
        let params = SmoothingParams::default().with_fwhm(f64::NAN);
        let error = super::super::generate_kernel(&params, KernelOrder::Smoothing)
            .expect_err("NaN FWHM is invalid");
        assert!(
            matches!(error.kind(), ErrorKind::ValidationError { violations } if violations.len() == 1)
        );
        assert!(matches!(
            error.kind(),
            ErrorKind::ValidationError { violations }
                if violations[0].message.contains("finite")
                    && violations[0].location == Location::new().with_operation("generate_kernel")
        ));
    }
}
