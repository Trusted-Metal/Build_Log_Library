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

use build_log_model::{Error, ErrorKind};
use realfft::RealFftPlanner;
use rustfft::num_complex::Complex;

pub(super) fn convolve_same(signal: &[f64], kernel: &[f64]) -> Result<Vec<f64>, Error> {
    if signal.is_empty() || kernel.is_empty() {
        return Ok(signal.to_vec());
    }
    let full_length = signal
        .len()
        .checked_add(kernel.len())
        .and_then(|length| length.checked_sub(1))
        .ok_or_else(|| internal_error("convolution length overflows"))?;
    let full = if signal.iter().chain(kernel).all(|value| value.is_finite()) {
        fft_full(signal, kernel, full_length)?
    } else {
        direct_full(signal, kernel, full_length)
    };
    let start = (kernel.len() - 1) / 2;
    let end = start + signal.len();
    Ok(full[start..end].to_vec())
}

fn fft_full(signal: &[f64], kernel: &[f64], full_length: usize) -> Result<Vec<f64>, Error> {
    let fft_length = full_length
        .checked_next_power_of_two()
        .ok_or_else(|| internal_error("FFT length overflows"))?;
    let mut signal_padded = vec![0.0; fft_length];
    signal_padded[..signal.len()].copy_from_slice(signal);
    let mut kernel_padded = vec![0.0; fft_length];
    kernel_padded[..kernel.len()].copy_from_slice(kernel);

    let mut planner = RealFftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(fft_length);
    let complex_length = fft_length / 2 + 1;
    let mut signal_spectrum = vec![Complex::new(0.0, 0.0); complex_length];
    let mut kernel_spectrum = vec![Complex::new(0.0, 0.0); complex_length];
    forward
        .process(&mut signal_padded, &mut signal_spectrum)
        .map_err(|error| internal_error(&format!("forward FFT failed: {error}")))?;
    forward
        .process(&mut kernel_padded, &mut kernel_spectrum)
        .map_err(|error| internal_error(&format!("kernel FFT failed: {error}")))?;

    let mut product: Vec<Complex<f64>> = signal_spectrum
        .iter()
        .zip(&kernel_spectrum)
        .map(|(signal, kernel)| signal * kernel)
        .collect();
    let inverse = planner.plan_fft_inverse(fft_length);
    let mut result = vec![0.0; fft_length];
    inverse
        .process(&mut product, &mut result)
        .map_err(|error| internal_error(&format!("inverse FFT failed: {error}")))?;
    let normalization = 1.0 / fft_length as f64;
    for value in &mut result {
        *value *= normalization;
    }
    result.truncate(full_length);
    if result.iter().any(|value| !value.is_finite()) {
        return Err(internal_error(
            "FFT convolution produced a non-finite result",
        ));
    }
    Ok(result)
}

fn direct_full(signal: &[f64], kernel: &[f64], full_length: usize) -> Vec<f64> {
    let mut result = vec![0.0; full_length];
    // Keep directional padding from spreading NaNs beyond the active taps.
    let first = kernel.iter().position(|&weight| weight != 0.0).unwrap_or(0);
    let end = kernel
        .iter()
        .rposition(|&weight| weight != 0.0)
        .map_or(kernel.len(), |last| last + 1);
    for (i, &signal_value) in signal.iter().enumerate() {
        for (j, &kernel_value) in kernel[first..end].iter().enumerate() {
            result[i + first + j] += signal_value * kernel_value;
        }
    }
    result
}

pub(super) fn internal_error(detail: &str) -> Error {
    Error::new(ErrorKind::Corrupt {
        detail: detail.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_same_convolution_matches_direct_convolution() {
        let signal: Vec<f64> = (0..57).map(|i| (i as f64 * 0.17).sin()).collect();
        let kernel = [0.1, 0.2, 0.4, 0.2, 0.1];
        let actual = convolve_same(&signal, &kernel).expect("FFT succeeds");
        let full = direct_full(&signal, &kernel, signal.len() + kernel.len() - 1);
        for (i, value) in actual.iter().enumerate() {
            assert!((value - full[i + 2]).abs() < 1e-10);
        }
    }

    #[test]
    fn non_finite_inputs_use_direct_convolution() {
        let mut signal = vec![1.0; 20];
        signal[10] = f64::NAN;
        let result = convolve_same(&signal, &[0.25, 0.5, 0.25]).expect("direct path succeeds");
        assert!(result[9].is_nan() && result[10].is_nan() && result[11].is_nan());
        assert_eq!(result[5], 1.0);
    }

    #[test]
    fn directional_padding_does_not_spread_non_finite_inputs_to_the_discarded_side() {
        let signal = [1.0, 1.0, f64::NAN, 1.0, 1.0];
        let forward = convolve_same(&signal, &[0.0, 0.5, 0.5]).unwrap();
        let backward = convolve_same(&signal, &[0.5, 0.5, 0.0]).unwrap();
        assert_eq!(forward[1], 1.0);
        assert!(forward[2].is_nan() && forward[3].is_nan());
        assert!(backward[1].is_nan() && backward[2].is_nan());
        assert_eq!(backward[3], 1.0);
    }

    #[test]
    fn empty_inputs_return_the_signal() {
        assert_eq!(convolve_same(&[], &[1.0]).unwrap(), Vec::<f64>::new());
        assert_eq!(convolve_same(&[1.0, 2.0], &[]).unwrap(), [1.0, 2.0]);
    }

    #[test]
    fn checked_fft_size_rejects_overflow() {
        assert!(fft_full(&[1.0], &[1.0], usize::MAX).is_err());
    }
}
