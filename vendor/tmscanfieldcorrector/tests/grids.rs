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

//! Black-box tests of the `Grid` container and of bilinear interpolation. Public API only.
//!
//! Most checks use *affine* grids. Bilinear interpolation reproduces an affine
//! map exactly (inside the grid and, because it extrapolates linearly, outside
//! it too), so the expected value is known in closed form.

mod common;

use common::*;
use tmscanfieldcorrector::interpolate::{interpolate, interpolate_into, interpolate_one, interpolate_pair};
use tmscanfieldcorrector::{CorrectionError, Dim2, Grid, Limits};

/// An affine distortion: `(x, y) -> (a x + b y + e, c x + d y + f)`.
fn affine(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> impl Fn(f64, f64) -> (f64, f64) {
    move |x, y| (a * x + b * y + e, c * x + d * y + f)
}

// -- The Grid container ------------------------------------------------------
#[test]
fn a_grid_stores_and_returns_values_by_node() {
    let mut g = Grid::<f64, Dim2>::new(
        [3, 4],
        [Limits { low: 0.0, high: 2.0 }, Limits { low: 10.0, high: 13.0 }],
    )
    .expect("grid");
    assert_eq!(g.domain_shape(), [3, 4]);
    assert_eq!(g.data_shape(), [3, 4, 2]);
    assert_eq!(g.domain_origin(), [0.0, 10.0]);
    assert_eq!(g.domain_cell_shape(), [1.0, 1.0]);
    for i in 0..3 {
        for j in 0..4 {
            g.set([i, j, 0], (i * 10 + j) as f64);
            g.set([i, j, 1], -((i * 10 + j) as f64));
        }
    }
    assert_eq!(g.get([2, 3, 0]), 23.0);
    assert_eq!(g.get([2, 3, 1]), -23.0);
    assert_eq!(g.flat_data().len(), 3 * 4 * 2);
}

#[test]
fn a_grid_needs_at_least_two_nodes_per_axis() {
    let lim = [Limits { low: 0.0, high: 1.0 }; 2];
    for shape in [[0, 5], [5, 0], [1, 5], [5, 1], [1, 1]] {
        let res = Grid::<f64, Dim2>::new(shape, lim);
        assert!(matches!(res, Err(CorrectionError::InvalidGrid(_))), "{shape:?}: {res:?}");
    }
    assert!(Grid::<f64, Dim2>::new([2, 2], lim).is_ok());
}

#[test]
fn an_oversized_grid_is_refused_without_allocating_it() {
    let lim = [Limits { low: 0.0, high: 1.0 }; 2];
    let res = Grid::<f64, Dim2>::new([1 << 20, 1 << 20], lim);
    assert!(matches!(res, Err(CorrectionError::InvalidGrid(_))), "{res:?}");
    let res = Grid::<f64, Dim2>::new([usize::MAX, usize::MAX], lim);
    assert!(matches!(res, Err(CorrectionError::InvalidGrid(_))), "{res:?}");
}

// -- Bilinear interpolation --------------------------------------------------
fn quadratic_grid() -> Grid<f64, Dim2> {
    grid_from_fn(6, 5.0, |x, y| (x * x + 0.5 * y, x * y - 3.0))
}

#[test]
fn interpolation_returns_the_node_value_at_a_node() {
    let g = quadratic_grid();
    let step = 2.0;
    for i in 0..6 {
        for j in 0..6 {
            let (a, b) = (-5.0 + i as f64 * step, -5.0 + j as f64 * step);
            let r = interpolate_pair([a, b], &g, 0, 1);
            assert_close(r[0], a * a + 0.5 * b, 1e-12, "channel 0");
            assert_close(r[1], a * b - 3.0, 1e-12, "channel 1");
        }
    }
}

#[test]
fn interpolation_at_a_cell_centre_is_the_mean_of_its_four_corners() {
    let g = quadratic_grid();
    for (i, j) in [(0, 0), (2, 3), (4, 4)] {
        let (a0, b0) = (-5.0 + i as f64 * 2.0, -5.0 + j as f64 * 2.0);
        let corners = [(a0, b0), (a0 + 2.0, b0), (a0, b0 + 2.0), (a0 + 2.0, b0 + 2.0)];
        let mean0: f64 = corners.iter().map(|&(a, b)| a * a + 0.5 * b).sum::<f64>() / 4.0;
        let r = interpolate_one([a0 + 1.0, b0 + 1.0], &g, 0);
        assert_close(r, mean0, 1e-12, "cell centre");
    }
}

#[test]
fn interpolation_reproduces_an_affine_map_everywhere_including_outside_the_grid() {
    let g = grid_from_fn(5, 10.0, affine(2.0, -0.5, 0.25, 3.0, 1.0, -4.0));
    let mut rng = Rng::new(51);
    for _ in 0..500 {
        let (a, b) = (rng.range(-40.0, 40.0), rng.range(-40.0, 40.0));
        let r = interpolate_pair([a, b], &g, 0, 1);
        assert_close(r[0], 2.0 * a - 0.5 * b + 1.0, 1e-9, "channel 0");
        assert_close(r[1], 0.25 * a + 3.0 * b - 4.0, 1e-9, "channel 1");
    }
}

#[test]
fn the_interpolation_entry_points_agree() {
    let g = quadratic_grid();
    let mut rng = Rng::new(53);
    for _ in 0..100 {
        let at = [rng.range(-6.0, 6.0), rng.range(-6.0, 6.0)];
        let pair = interpolate_pair(at, &g, 0, 1);
        let vec = interpolate(at, &g, &[0, 1]);
        let mut into = [0.0; 2];
        interpolate_into(at, &g, &[0, 1], &mut into);
        assert_eq!(vec, pair.to_vec());
        assert_eq!(into, pair);
        assert_eq!(interpolate_one(at, &g, 1), pair[1]);
        // the manifest picks and orders channels
        assert_eq!(interpolate(at, &g, &[1, 0]), vec![pair[1], pair[0]]);
    }
}
