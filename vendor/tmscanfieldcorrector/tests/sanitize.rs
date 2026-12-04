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

//! Black-box tests of `sanitize_grid`: trimming NaN borders, filling leftover
//! cells by linear extrapolation, and rejecting what cannot be repaired.
//! Public API only.
//!
//! The data is linear, so extrapolation reproduces it exactly and the expected
//! result is known in closed form.

mod common;

use common::*;
use tmscanfieldcorrector::{sanitize_grid, CorrectionError, RawGrid};

/// Linear in both indices, strictly monotonic along each axis.
fn fx(r: usize, c: usize) -> f64 {
    3.0 * c as f64 + 0.5 * r as f64
}
fn fy(r: usize, c: usize) -> f64 {
    2.0 * r as f64 - 0.25 * c as f64
}

fn ramp(rows: usize, cols: usize) -> RawGrid {
    let mk = |f: fn(usize, usize) -> f64| -> Vec<Vec<f64>> {
        (0..rows).map(|r| (0..cols).map(|c| f(r, c)).collect()).collect()
    };
    RawGrid {
        forward_x: mk(fx),
        forward_y: mk(fy),
        inverse_x: mk(|r, c| (r * 7 + c) as f64),
        inverse_y: mk(|r, c| (r + c * 5) as f64),
        x_min: -10.0,
        x_max: 15.0,
        y_min: 100.0,
        y_max: 130.0,
    }
}

fn knock_out(g: &mut RawGrid, r: usize, c: usize) {
    g.forward_x[r][c] = f64::NAN;
    g.forward_y[r][c] = f64::NAN;
}

#[test]
fn a_clean_grid_passes_through_unchanged() {
    let raw = ramp(7, 9);
    let out = sanitize_grid(raw.clone()).expect("clean grid");
    assert!(!out.was_trimmed());
    assert_eq!((out.rows, out.cols), (7, 9));
    assert_eq!(out.original_shape, (7, 9));
    assert_eq!(out.non_finite_cells, 0);
    assert_eq!(out.forward_x, raw.forward_x);
    assert_eq!(out.forward_y, raw.forward_y);
    assert_eq!(out.inverse_x, raw.inverse_x);
    assert_eq!(out.inverse_y, raw.inverse_y);
    assert_eq!((out.x_min, out.x_max, out.y_min, out.y_max), (-10.0, 15.0, 100.0, 130.0));
}

#[test]
fn nan_borders_of_any_width_are_trimmed_and_the_bounds_follow() {
    let mut rng = Rng::new(81);
    for _ in 0..300 {
        let (rows, cols) = (6 + rng.below(8), 6 + rng.below(8));
        let (top, bottom, left, right) = (rng.below(3), rng.below(3), rng.below(3), rng.below(3));
        let mut g = ramp(rows, cols);
        let mut knocked = 0;
        for r in 0..rows {
            for c in 0..cols {
                if r < top || r >= rows - bottom || c < left || c >= cols - right {
                    knock_out(&mut g, r, c);
                    knocked += 1;
                }
            }
        }
        let (x_step, y_step) = (25.0 / (cols - 1) as f64, 30.0 / (rows - 1) as f64);
        let out = sanitize_grid(g).expect("border-only NaN is repairable");

        let (kr, kc) = (rows - top - bottom, cols - left - right);
        let ctx = format!("{rows}x{cols} border t{top} b{bottom} l{left} r{right}");
        assert_eq!((out.rows, out.cols), (kr, kc), "{ctx}");
        assert_eq!(out.original_shape, (rows, cols), "{ctx}");
        assert_eq!(out.non_finite_cells, knocked, "{ctx}");
        assert_eq!(out.was_trimmed(), top + bottom + left + right > 0, "{ctx}");
        assert_close(out.x_min, -10.0 + left as f64 * x_step, 1e-9, &format!("x_min, {ctx}"));
        assert_close(out.x_max, -10.0 + (cols - 1 - right) as f64 * x_step, 1e-9, &format!("x_max, {ctx}"));
        assert_close(out.y_min, 100.0 + top as f64 * y_step, 1e-9, &format!("y_min, {ctx}"));
        assert_close(out.y_max, 100.0 + (rows - 1 - bottom) as f64 * y_step, 1e-9, &format!("y_max, {ctx}"));
        for r in 0..kr {
            for c in 0..kc {
                assert_eq!(out.forward_x[r][c], fx(r + top, c + left), "{ctx} fx[{r}][{c}]");
                assert_eq!(out.forward_y[r][c], fy(r + top, c + left), "{ctx} fy[{r}][{c}]");
                assert_eq!(out.inverse_x[r][c], ((r + top) * 7 + c + left) as f64, "{ctx} ix");
                assert_eq!(out.inverse_y[r][c], ((r + top) + (c + left) * 5) as f64, "{ctx} iy");
            }
        }
    }
}

#[test]
fn corner_cells_knocked_out_of_linear_data_are_restored_exactly() {
    let mut rng = Rng::new(83);
    for _ in 0..200 {
        let (rows, cols) = (6 + rng.below(6), 6 + rng.below(6));
        let mut g = ramp(rows, cols);
        // a disk inscribed in a square leaves the corners empty
        for (r, c) in [(0, 0), (0, 1), (1, 0), (0, cols - 1), (rows - 1, 0), (rows - 1, cols - 1), (rows - 1, cols - 2), (rows - 2, cols - 1)] {
            if rng.flag() {
                knock_out(&mut g, r, c);
            }
        }
        let out = sanitize_grid(g).expect("corner holes are repairable");
        assert!(!out.was_trimmed());
        for r in 0..rows {
            for c in 0..cols {
                assert_close(out.forward_x[r][c], fx(r, c), 1e-9, &format!("fx[{r}][{c}]"));
                assert_close(out.forward_y[r][c], fy(r, c), 1e-9, &format!("fy[{r}][{c}]"));
            }
        }
    }
}

#[test]
fn a_successful_result_is_always_finite_and_keeps_its_strict_monotonicity() {
    let mut rng = Rng::new(85);
    for _ in 0..200 {
        let (rows, cols) = (6 + rng.below(6), 6 + rng.below(6));
        let mut g = ramp(rows, cols);
        for _ in 0..rng.below(6) {
            knock_out(&mut g, rng.below(rows), rng.below(cols));
        }
        let Ok(out) = sanitize_grid(g) else { continue };
        assert!(out.forward_x.iter().chain(&out.forward_y).flatten().all(|v| v.is_finite()));
        for row in &out.forward_x {
            assert!(row.windows(2).all(|w| w[1] > w[0]), "forward_x must rise along each row");
        }
        for c in 0..out.cols {
            let col: Vec<f64> = out.forward_y.iter().map(|r| r[c]).collect();
            assert!(col.windows(2).all(|w| w[1] > w[0]), "forward_y must rise down each column");
        }
    }
}

#[test]
fn finite_cells_are_never_altered() {
    let mut rng = Rng::new(87);
    for _ in 0..100 {
        let (rows, cols) = (6 + rng.below(6), 6 + rng.below(6));
        let mut g = ramp(rows, cols);
        for _ in 0..rng.below(4) {
            knock_out(&mut g, rng.below(2) * (rows - 1), rng.below(2) * (cols - 1));
        }
        let raw = g.clone();
        let out = sanitize_grid(g).expect("repairable");
        assert!(!out.was_trimmed());
        for r in 0..rows {
            for c in 0..cols {
                if raw.forward_x[r][c].is_finite() && raw.forward_y[r][c].is_finite() {
                    assert_eq!(out.forward_x[r][c], raw.forward_x[r][c]);
                    assert_eq!(out.forward_y[r][c], raw.forward_y[r][c]);
                }
            }
        }
    }
}

#[test]
fn sanitising_twice_changes_nothing() {
    let mut g = ramp(9, 11);
    for r in 0..9 {
        for c in 0..11 {
            if r < 2 || c >= 9 {
                knock_out(&mut g, r, c);
            }
        }
    }
    knock_out(&mut g, 8, 0);
    let once = sanitize_grid(g).expect("first pass");
    let again = sanitize_grid(RawGrid {
        forward_x: once.forward_x.clone(),
        forward_y: once.forward_y.clone(),
        inverse_x: once.inverse_x.clone(),
        inverse_y: once.inverse_y.clone(),
        x_min: once.x_min,
        x_max: once.x_max,
        y_min: once.y_min,
        y_max: once.y_max,
    })
    .expect("second pass");
    assert!(!again.was_trimmed());
    assert_eq!(again.forward_x, once.forward_x);
    assert_eq!(again.forward_y, once.forward_y);
    assert_eq!(again.inverse_x, once.inverse_x);
    assert_eq!((again.x_min, again.x_max, again.y_min, again.y_max), (once.x_min, once.x_max, once.y_min, once.y_max));
}

#[test]
fn inverse_data_is_best_effort_and_never_fails_the_grid() {
    let mut g = ramp(6, 6);
    g.inverse_x = vec![vec![f64::NAN; 6]; 6];
    g.inverse_y = vec![vec![f64::NAN; 6]; 6];
    let out = sanitize_grid(g).expect("a NaN inverse must not reject a good forward grid");
    assert_eq!((out.inverse_x.len(), out.inverse_x[0].len()), (6, 6));
    assert_eq!((out.inverse_y.len(), out.inverse_y[0].len()), (6, 6));
}

// -- What cannot be repaired ─────────────────────────────────────────────────

#[test]
fn a_grid_with_nothing_finite_is_unusable() {
    let mut g = ramp(5, 5);
    for r in 0..5 {
        for c in 0..5 {
            knock_out(&mut g, r, c);
        }
    }
    assert!(matches!(sanitize_grid(g), Err(CorrectionError::UnusableGrid(_))));
}

#[test]
fn a_finite_region_thinner_than_two_cells_is_unusable() {
    // one finite row
    let mut row = ramp(5, 5);
    for r in 0..5 {
        for c in 0..5 {
            if r != 2 {
                knock_out(&mut row, r, c);
            }
        }
    }
    assert!(matches!(sanitize_grid(row), Err(CorrectionError::UnusableGrid(_))));

    // one finite column
    let mut col = ramp(5, 5);
    for r in 0..5 {
        for c in 0..5 {
            if c != 3 {
                knock_out(&mut col, r, c);
            }
        }
    }
    assert!(matches!(sanitize_grid(col), Err(CorrectionError::UnusableGrid(_))));
}

#[test]
fn a_hole_with_no_finite_neighbours_along_a_line_is_unusable() {
    let mut g = ramp(2, 2);
    g.forward_x[0][0] = f64::NAN;
    g.forward_y[1][1] = f64::NAN;
    assert!(matches!(sanitize_grid(g), Err(CorrectionError::UnusableGrid(_))));
}

#[test]
fn empty_ragged_and_mismatched_grids_are_rejected_without_panicking() {
    let empty = RawGrid {
        forward_x: vec![],
        forward_y: vec![],
        inverse_x: vec![],
        inverse_y: vec![],
        x_min: 0.0,
        x_max: 1.0,
        y_min: 0.0,
        y_max: 1.0,
    };
    assert!(sanitize_grid(empty).is_err());

    let mut ragged = ramp(4, 4);
    ragged.forward_x[2].pop();
    assert!(matches!(sanitize_grid(ragged), Err(CorrectionError::InvalidGrid(_))));

    let mut mismatch = ramp(4, 4);
    mismatch.forward_y.pop();
    assert!(matches!(sanitize_grid(mismatch), Err(CorrectionError::InvalidGrid(_))));

    let mut inverse = ramp(4, 4);
    inverse.inverse_x[0].push(0.0);
    assert!(matches!(sanitize_grid(inverse), Err(CorrectionError::InvalidGrid(_))));
}
