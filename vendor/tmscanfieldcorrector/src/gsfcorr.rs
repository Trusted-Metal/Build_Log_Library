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

use crate::float_trait::Float;
use crate::LOOKUPDIM;
use std::f64::consts::PI;

const RAD_PER_DEG: f64 = PI / 180.0;

/// Geometric 3-axis galvo corrector.
///
/// Converts between build-plate mm coordinates and galvo bit coordinates
/// using a geometric model of the scanner optics.
///
/// Mirrors the C++ `GSFCorr::Geometric3axisCorrector<Tfloat, range_dim>`.
///
/// `RD` is the range dimension (2 or 3). When `RD == 2`, z-axis correction
/// is not performed.
pub struct Geometric3axisCorrector<T: Float, const RD: usize> {
    xflip: bool,
    yflip: bool,
    xfirst: bool,
    r_y: T,
    intergalvodist: T,
    cos_rot: T,
    sin_rot: T,
    bits_per_rad_x: T,
    bits_per_rad_y: T,
    bits_per_mm_z: T,
    rad_per_bits_x: T,
    rad_per_bits_y: T,
    mm_per_bits_z: T,
    x_laser: T,
    y_laser: T,
    z_bias: T,
}

impl<T: Float, const RD: usize> Geometric3axisCorrector<T, RD> {
    /// Create a default (identity-ish) corrector.
    pub fn new_default() -> Self {
        let one = T::one();
        let zero = T::zero();
        Self {
            xflip: false,
            yflip: false,
            xfirst: true,
            r_y: one,
            intergalvodist: zero,
            cos_rot: one,
            sin_rot: zero,
            bits_per_rad_x: one,
            bits_per_rad_y: one,
            bits_per_mm_z: one,
            rad_per_bits_x: one,
            rad_per_bits_y: one,
            mm_per_bits_z: one,
            x_laser: zero,
            y_laser: zero,
            z_bias: zero,
        }
    }

    /// Construct from physical scanner parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        working_distance: T,
        dist_x_y_galvos: T,
        y_galvo_to_exit: T,
        xy_rotation_range_deg: T,
        bit_depth: usize,
        laser_x_coordinate: T,
        laser_y_coordinate: T,
        z_bias_bits: T,
        zmin: T,
        zmax: T,
        scanner_rotation_deg: T,
        flip_x: bool,
        flip_y: bool,
        x_first: bool,
    ) -> Self {
        let r_y = working_distance + y_galvo_to_exit;
        let intergalvodist = dist_x_y_galvos;
        let rot_rad = T::from_f64(scanner_rotation_deg.to_f64() * RAD_PER_DEG);
        let cos_rot = rot_rad.cos();
        let sin_rot = rot_rad.sin();

        let bit_max = T::from_usize((1usize << bit_depth) - 1);
        let two = T::from_f64(2.0);
        let rot_range_rad = T::from_f64(xy_rotation_range_deg.to_f64() * RAD_PER_DEG);

        let bits_per_rad_x = bit_max / (two * rot_range_rad);
        let bits_per_rad_y = bits_per_rad_x;
        let rad_per_bits_x = (two * rot_range_rad) / bit_max;
        let rad_per_bits_y = rad_per_bits_x;

        let bits_per_mm_z = bit_max / (zmax - zmin);
        let mm_per_bits_z = (zmax - zmin) / bit_max;

        Self {
            xflip: flip_x,
            yflip: flip_y,
            xfirst: x_first,
            r_y,
            intergalvodist,
            cos_rot,
            sin_rot,
            bits_per_rad_x,
            bits_per_rad_y,
            bits_per_mm_z,
            rad_per_bits_x,
            rad_per_bits_y,
            mm_per_bits_z,
            x_laser: laser_x_coordinate,
            y_laser: laser_y_coordinate,
            z_bias: z_bias_bits,
        }
    }

    // --- helpers ---

    fn xsign(&self) -> T {
        if self.xflip {
            T::from_f64(-1.0)
        } else {
            T::one()
        }
    }

    fn ysign(&self) -> T {
        if self.yflip {
            T::from_f64(-1.0)
        } else {
            T::one()
        }
    }

    fn xoutidx(&self) -> usize {
        if self.xfirst { 0 } else { 1 }
    }

    fn youtidx(&self) -> usize {
        if self.xfirst { 1 } else { 0 }
    }

    /// Rotate and translate from build-plate to scanner frame, returning (xprime, yprime).
    fn to_scanner_frame(&self, x_in: T, y_in: T) -> (T, T) {
        let x = x_in - self.x_laser;
        let y = y_in - self.y_laser;
        let xp = self.cos_rot * x + self.sin_rot * y;
        let yp = T::from_f64(-1.0) * self.sin_rot * x + self.cos_rot * y;
        (xp, yp)
    }

    fn compute_theta_xy(&self, xprime: T, yprime: T) -> (T, T) {
        let theta_y = (yprime / self.r_y).atan();
        let hyp = (yprime * yprime + self.r_y * self.r_y).sqrt();
        let theta_x = (xprime / (hyp + self.intergalvodist)).atan();
        (theta_x, theta_y)
    }

    fn inverse_scanner_frame(&self, xprime: T, yprime: T) -> (T, T) {
        let x = xprime * self.cos_rot - yprime * self.sin_rot + self.x_laser;
        let y = xprime * self.sin_rot + yprime * self.cos_rot + self.y_laser;
        (x, y)
    }

    fn theta_to_prime(&self, theta_x: T, theta_y: T) -> (T, T) {
        let yprime = self.r_y * theta_y.tan();
        let hyp = (yprime * yprime + self.r_y * self.r_y).sqrt();
        let xprime = (hyp + self.intergalvodist) * theta_x.tan();
        (xprime, yprime)
    }

    fn z_optical_correction(&self, theta_x: T, xprime: T, yprime: T) -> T {
        let optical_distance_0 = self.intergalvodist + self.r_y;
        let r_x_at_y = self.intergalvodist * theta_x.sin();
        let one = T::one();
        let two = T::from_f64(2.0);
        let base = ((xprime - r_x_at_y) / self.r_y).powf(two)
            + (yprime / self.r_y).powf(two);
        
        (self.intergalvodist / theta_x.cos()
            + self.r_y * (one + base).sqrt())
            - optical_distance_0
    }

    // === 2-D correct / inverse (always available) ===

    pub fn correct_2d(&self, coords: &[T; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        let (xp, yp) = self.to_scanner_frame(coords[0], coords[1]);
        let (theta_x, theta_y) = self.compute_theta_xy(xp, yp);
        let xs = self.xsign();
        let ys = self.ysign();
        let mut result = [T::zero(); LOOKUPDIM];
        result[self.xoutidx()] = xs * theta_x * self.bits_per_rad_x;
        result[self.youtidx()] = ys * theta_y * self.bits_per_rad_y;
        result
    }

    pub fn correct_2d_batch(&self, incoords: &[[T; LOOKUPDIM]]) -> Vec<[T; LOOKUPDIM]> {
        incoords.iter().map(|c| self.correct_2d(c)).collect()
    }

    pub fn inverse_2d(&self, incoords: &[T; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        let xs = self.xsign();
        let ys = self.ysign();
        let xinidx = if self.xfirst { 0 } else { 1 };
        let yinidx = if self.xfirst { 1 } else { 0 };

        let theta_x = incoords[xinidx] * self.rad_per_bits_x * xs;
        let theta_y = incoords[yinidx] * self.rad_per_bits_y * ys;

        let (xprime, yprime) = self.theta_to_prime(theta_x, theta_y);
        let (x, y) = self.inverse_scanner_frame(xprime, yprime);
        [x, y]
    }

    pub fn inverse_2d_batch(&self, incoords: &[[T; LOOKUPDIM]]) -> Vec<[T; LOOKUPDIM]> {
        incoords.iter().map(|c| self.inverse_2d(c)).collect()
    }
}

// === 3-D correct / inverse (only for RD == 3) ===

impl<T: Float> Geometric3axisCorrector<T, 3> {
    pub fn correct_3d(&self, coords: &[T; 3]) -> [T; 3] {
        let (xp, yp) = self.to_scanner_frame(coords[0], coords[1]);
        let (theta_x, theta_y) = self.compute_theta_xy(xp, yp);
        let xs = self.xsign();
        let ys = self.ysign();
        let mut result = [T::zero(); 3];
        result[self.xoutidx()] = xs * theta_x * self.bits_per_rad_x;
        result[self.youtidx()] = ys * theta_y * self.bits_per_rad_y;

        result[2] = coords[2];
        let change = self.z_optical_correction(theta_x, xp, yp);
        result[2] += change;
        result[2] *= self.bits_per_mm_z;
        result[2] += self.z_bias;
        result
    }

    pub fn correct_3d_batch(&self, incoords: &[[T; 3]]) -> Vec<[T; 3]> {
        incoords.iter().map(|c| self.correct_3d(c)).collect()
    }

    pub fn inverse_3d(&self, incoords: &[T; 3]) -> [T; 3] {
        let xs = self.xsign();
        let ys = self.ysign();
        let xinidx = if self.xfirst { 0 } else { 1 };
        let yinidx = if self.xfirst { 1 } else { 0 };

        let theta_x = incoords[xinidx] * self.rad_per_bits_x * xs;
        let theta_y = incoords[yinidx] * self.rad_per_bits_y * ys;

        let (xprime, yprime) = self.theta_to_prime(theta_x, theta_y);
        let (x, y) = self.inverse_scanner_frame(xprime, yprime);

        let mut result = [x, y, incoords[2]];
        let change = self.z_optical_correction(theta_x, xprime, yprime);
        result[2] -= self.z_bias;
        result[2] *= self.mm_per_bits_z;
        result[2] -= change;
        result
    }

    pub fn inverse_3d_batch(&self, incoords: &[[T; 3]]) -> Vec<[T; 3]> {
        incoords.iter().map(|c| self.inverse_3d(c)).collect()
    }
}
