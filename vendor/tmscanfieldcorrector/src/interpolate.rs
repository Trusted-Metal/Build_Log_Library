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

use crate::float_trait::{Float, ValidRangeDim};
use crate::grid::Grid;
use crate::LOOKUPDIM;

/// Precomputed bilinear weights and the lower-corner indices for a single
/// `(row, col)` lookup. Computed once per coordinate; reused for every
/// manifest entry to avoid redundant work.
struct BilinearWeights<T: Float> {
    i: usize,
    j: usize,
    c00: T,
    c01: T,
    c10: T,
    c11: T,
}

#[inline]
fn compute_weights<T: Float, D: ValidRangeDim>(
    srccoords: [T; LOOKUPDIM],
    data: &Grid<T, D>,
) -> BilinearWeights<T> {
    let rowsrc = srccoords[0];
    let colsrc = srccoords[1];
    let starts = data.domain_origin();
    let steps = data.domain_cell_shape();
    let dshape = data.data_shape();

    let i_signed = ((rowsrc - starts[0]) / steps[0]).floor();
    let j_signed = ((colsrc - starts[1]) / steps[1]).floor();

    let i_max = (dshape[0] as i64 - 2).max(0) as usize;
    let j_max = (dshape[1] as i64 - 2).max(0) as usize;

    let i = clamp_to_usize(i_signed, 0, i_max);
    let j = clamp_to_usize(j_signed, 0, j_max);

    let beta = (rowsrc - starts[0]) / steps[0] - T::from_usize(i);
    let alpha = (colsrc - starts[1]) / steps[1] - T::from_usize(j);
    let one = T::one();
    let one_minus_alpha = one - alpha;
    let one_minus_beta = one - beta;

    BilinearWeights {
        i,
        j,
        c00: one_minus_alpha * one_minus_beta,
        c01: alpha * one_minus_beta,
        c10: one_minus_alpha * beta,
        c11: alpha * beta,
    }
}

#[inline]
fn interp_at<T: Float, D: ValidRangeDim>(
    w: &BilinearWeights<T>,
    data: &Grid<T, D>,
    k: usize,
) -> T {
    let p00 = data.get([w.i, w.j, k]);
    let p01 = data.get([w.i, w.j + 1, k]);
    let p10 = data.get([w.i + 1, w.j, k]);
    let p11 = data.get([w.i + 1, w.j + 1, k]);
    fma(p00, w.c00, fma(p01, w.c01, fma(p10, w.c10, p11 * w.c11)))
}

/// Bilinear interpolation on a 2-D Grid.
///
/// `srccoords` -- continuous domain coordinates `[row, col]`.
/// `data`      -- the grid to interpolate from.
/// `manifest`  -- which range indices to extract (e.g. `[0, 1]` for x,y).
///
/// Returns the interpolated values in the order of `manifest`.
///
/// **Note**: this allocates a `Vec`. Hot paths should prefer
/// [`interpolate_into`] or [`interpolate_pair`].
pub fn interpolate<T: Float, D: ValidRangeDim>(
    srccoords: [T; LOOKUPDIM],
    data: &Grid<T, D>,
    manifest: &[usize],
) -> Vec<T> {
    let w = compute_weights(srccoords, data);
    manifest.iter().map(|&k| interp_at(&w, data, k)).collect()
}

/// Allocation-free bilinear interpolation. Writes one value per `manifest`
/// entry into `targets`. `targets.len()` must be `>= manifest.len()`.
pub fn interpolate_into<T: Float, D: ValidRangeDim>(
    srccoords: [T; LOOKUPDIM],
    data: &Grid<T, D>,
    manifest: &[usize],
    targets: &mut [T],
) {
    let w = compute_weights(srccoords, data);
    for (dst, &k) in targets.iter_mut().zip(manifest.iter()) {
        *dst = interp_at(&w, data, k);
    }
}

/// Allocation-free bilinear interpolation for the common 2-axis case.
/// Equivalent to `interpolate(srccoords, data, &[k0, k1])` but returns a
/// stack-allocated array.
#[inline]
pub fn interpolate_pair<T: Float, D: ValidRangeDim>(
    srccoords: [T; LOOKUPDIM],
    data: &Grid<T, D>,
    k0: usize,
    k1: usize,
) -> [T; 2] {
    let w = compute_weights(srccoords, data);
    [interp_at(&w, data, k0), interp_at(&w, data, k1)]
}

/// Allocation-free bilinear interpolation for a single channel.
#[inline]
pub fn interpolate_one<T: Float, D: ValidRangeDim>(
    srccoords: [T; LOOKUPDIM],
    data: &Grid<T, D>,
    k: usize,
) -> T {
    let w = compute_weights(srccoords, data);
    interp_at(&w, data, k)
}

#[inline]
fn fma<T: Float>(a: T, b: T, c: T) -> T {
    a * b + c
}

fn clamp_to_usize<T: Float>(val: T, lo: usize, hi: usize) -> usize {
    let v = val.to_f64() as i64;
    v.max(lo as i64).min(hi as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::float_trait::Dim2;
    use crate::grid::{Grid, Limits};

    #[test]
    fn test_interpolation_identity() {
        // 3x3 grid where range values equal the domain coords
        let lims = [
            Limits { low: 0.0_f64, high: 2.0 },
            Limits { low: 0.0, high: 2.0 },
        ];
        let mut g: Grid<f64, Dim2> = Grid::new([3, 3], lims).expect("valid shape");
        for i in 0..3_usize {
            for j in 0..3_usize {
                g.set([i, j, 0], i as f64);
                g.set([i, j, 1], j as f64);
            }
        }
        // Interpolate at a grid point
        let r = interpolate([1.0, 1.0], &g, &[0, 1]);
        assert!((r[0] - 1.0).abs() < 1e-12);
        assert!((r[1] - 1.0).abs() < 1e-12);

        // Interpolate at midpoint
        let r2 = interpolate([0.5, 0.5], &g, &[0, 1]);
        assert!((r2[0] - 0.5).abs() < 1e-12);
        assert!((r2[1] - 0.5).abs() < 1e-12);
    }
}
