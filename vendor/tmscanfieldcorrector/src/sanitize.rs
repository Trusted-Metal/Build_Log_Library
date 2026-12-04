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

//! Make vendor correction grids usable.
//!
//! Vendor files often pad the calibrated region with NaN: a rectangular
//! border around a smaller measured area, or a disk inscribed in a square.
//! [`ScanFieldCorrector`](crate::ScanFieldCorrector) needs a finite,
//! strictly monotonic grid, so [`sanitize_grid`] trims the NaN border, fills
//! the remaining corner cells by linear extrapolation (which keeps a padded
//! grid monotonic where neighbor averaging would not) and rejects what it
//! cannot fix. It does not guarantee a strictly monotonic result on every real
//! grid: on one vendor grid some filled-in steps still ran against the grid's
//! main direction, and the engine refuses such a grid. Check the result before
//! relying on it being monotonic.

use crate::error::CorrectionError;

/// A correction grid as plain nested vectors, `rows x cols` (row = Y index,
/// column = X index), with its domain bounds.
///
/// All four value arrays must have identical shape. Pass zero-filled inverse
/// arrays when no inverse data exists.
#[derive(Debug, Clone, PartialEq)]
pub struct RawGrid {
    pub forward_x: Vec<Vec<f64>>,
    pub forward_y: Vec<Vec<f64>>,
    pub inverse_x: Vec<Vec<f64>>,
    pub inverse_y: Vec<Vec<f64>>,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

/// Result of [`sanitize_grid`]: a finite grid plus a record of what changed.
#[derive(Debug, Clone, PartialEq)]
pub struct SanitizedGrid {
    pub forward_x: Vec<Vec<f64>>,
    pub forward_y: Vec<Vec<f64>>,
    pub inverse_x: Vec<Vec<f64>>,
    pub inverse_y: Vec<Vec<f64>>,
    /// Domain bounds after trimming (unchanged when nothing was trimmed).
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    /// Rows of the sanitised grid.
    pub rows: usize,
    /// Columns of the sanitised grid.
    pub cols: usize,
    /// `(rows, cols)` before trimming.
    pub original_shape: (usize, usize),
    /// Cells of the input where either forward channel was non-finite.
    pub non_finite_cells: usize,
}

impl SanitizedGrid {
    /// `true` when the NaN border was trimmed.
    #[must_use]
    pub fn was_trimmed(&self) -> bool {
        self.original_shape != (self.rows, self.cols)
    }
}

fn shape_of(a: &[Vec<f64>]) -> Result<(usize, usize), CorrectionError> {
    let rows = a.len();
    let cols = a.first().map_or(0, Vec::len);
    if a.iter().any(|r| r.len() != cols) {
        return Err(CorrectionError::InvalidGrid("ragged rows".into()));
    }
    Ok((rows, cols))
}

/// Linearly extrapolate non-finite cells at both ends of a line from the two
/// nearest finite cells. Interior gaps are left alone.
fn fill_line(line: &mut [f64]) {
    let n = line.len();
    if n < 2 {
        return;
    }

    let mut finite = line.iter().enumerate().filter(|(_, v)| v.is_finite()).map(|(i, _)| i);
    if let (Some(a), Some(b)) = (finite.next(), finite.next()) {
        let slope = (line[b] - line[a]) / (b - a) as f64;
        for k in (0..a).rev() {
            line[k] = line[a] - (a - k) as f64 * slope;
        }
    }

    let mut finite_rev = (0..n).rev().filter(|&i| line[i].is_finite());
    if let (Some(b), Some(a)) = (finite_rev.next(), finite_rev.next()) {
        let slope = (line[b] - line[a]) / (b - a) as f64;
        for k in (b + 1)..n {
            line[k] = line[b] + (k - b) as f64 * slope;
        }
    }
}

fn fill_rows(arr: &mut [Vec<f64>]) {
    for row in arr.iter_mut() {
        fill_line(row);
    }
}

fn fill_cols(arr: &mut [Vec<f64>]) {
    let Some(first) = arr.first() else { return };
    let ncols = first.len();
    let mut col = vec![0.0_f64; arr.len()];
    for c in 0..ncols {
        for (r, row) in arr.iter().enumerate() {
            col[r] = row[c];
        }
        fill_line(&mut col);
        for (r, row) in arr.iter_mut().enumerate() {
            row[c] = col[r];
        }
    }
}

/// Fill non-finite cells; returns `true` when every cell is finite afterwards.
fn fill_nans(arr: &mut [Vec<f64>]) -> bool {
    if arr.is_empty() {
        return true;
    }
    // A second round covers a corner cell that was NaN along both its row and
    // its column in the first round.
    fill_rows(arr);
    fill_cols(arr);
    fill_cols(arr);
    fill_rows(arr);
    arr.iter().flatten().all(|v| v.is_finite())
}

fn trim(arr: &[Vec<f64>], r0: usize, r1: usize, c0: usize, c1: usize) -> Vec<Vec<f64>> {
    arr[r0..=r1].iter().map(|row| row[c0..=c1].to_vec()).collect()
}

/// Trim the NaN border of `grid`, fill leftover NaN cells and validate.
///
/// Steps:
/// 1. Reject grids whose value arrays differ in shape or whose every cell has
///    a non-finite forward value.
/// 2. Trim to the bounding box of cells where **both** forward channels are
///    finite, shrinking the domain bounds proportionally. Fewer than 2 rows or
///    2 columns left is an error.
/// 3. Extrapolate remaining non-finite forward cells (rows, then columns).
///    Isolated regions with no two finite neighbours along a line are an error.
/// 4. Extrapolate the inverse arrays too (best effort - a failure here is
///    not an error, because inverse data is only a fallback).
///
/// # Errors
/// [`CorrectionError::InvalidGrid`] for mismatched or ragged shapes, and
/// [`CorrectionError::UnusableGrid`] for the cases in steps 1-3.
pub fn sanitize_grid(grid: RawGrid) -> Result<SanitizedGrid, CorrectionError> {
    let RawGrid {
        mut forward_x,
        mut forward_y,
        mut inverse_x,
        mut inverse_y,
        mut x_min,
        mut x_max,
        mut y_min,
        mut y_max,
    } = grid;

    let shape = shape_of(&forward_x)?;
    for (name, a) in [("forward_y", &forward_y), ("inverse_x", &inverse_x), ("inverse_y", &inverse_y)] {
        if shape_of(a)? != shape {
            return Err(CorrectionError::InvalidGrid(format!(
                "{name} shape differs from forward_x {shape:?}"
            )));
        }
    }
    let (rows, cols) = shape;

    let mut non_finite_cells = 0_usize;
    let (mut min_r, mut max_r, mut min_c, mut max_c) = (rows, 0_usize, cols, 0_usize);
    for r in 0..rows {
        for c in 0..cols {
            if forward_x[r][c].is_finite() && forward_y[r][c].is_finite() {
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_c = min_c.min(c);
                max_c = max_c.max(c);
            } else {
                non_finite_cells += 1;
            }
        }
    }

    if rows * cols == 0 || non_finite_cells == rows * cols {
        return Err(CorrectionError::UnusableGrid(format!(
            "all {} cells are non-finite",
            rows * cols
        )));
    }

    let (final_rows, final_cols) = if max_r >= min_r && max_c >= min_c {
        (max_r - min_r + 1, max_c - min_c + 1)
    } else {
        (0, 0)
    };
    if final_rows < 2 || final_cols < 2 {
        return Err(CorrectionError::UnusableGrid(
            "no finite interior region of at least 2x2 cells".into(),
        ));
    }

    if (final_rows, final_cols) != (rows, cols) {
        let x_step = (x_max - x_min) / cols.saturating_sub(1).max(1) as f64;
        let y_step = (y_max - y_min) / rows.saturating_sub(1).max(1) as f64;
        let (nx_min, nx_max) = (x_min + min_c as f64 * x_step, x_min + max_c as f64 * x_step);
        let (ny_min, ny_max) = (y_min + min_r as f64 * y_step, y_min + max_r as f64 * y_step);
        x_min = nx_min;
        x_max = nx_max;
        y_min = ny_min;
        y_max = ny_max;

        forward_x = trim(&forward_x, min_r, max_r, min_c, max_c);
        forward_y = trim(&forward_y, min_r, max_r, min_c, max_c);
        inverse_x = trim(&inverse_x, min_r, max_r, min_c, max_c);
        inverse_y = trim(&inverse_y, min_r, max_r, min_c, max_c);
    }

    if !fill_nans(&mut forward_x) || !fill_nans(&mut forward_y) {
        return Err(CorrectionError::UnusableGrid(
            "interior contains an isolated non-finite region with no finite neighbours".into(),
        ));
    }
    let _ = fill_nans(&mut inverse_x);
    let _ = fill_nans(&mut inverse_y);

    Ok(SanitizedGrid {
        rows: forward_x.len(),
        cols: forward_x.first().map_or(0, Vec::len),
        forward_x,
        forward_y,
        inverse_x,
        inverse_y,
        x_min,
        x_max,
        y_min,
        y_max,
        original_shape: (rows, cols),
        non_finite_cells,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(rows: usize, cols: usize, f: impl Fn(usize, usize) -> f64) -> Vec<Vec<f64>> {
        (0..rows).map(|r| (0..cols).map(|c| f(r, c)).collect()).collect()
    }

    fn raw(fx: Vec<Vec<f64>>, fy: Vec<Vec<f64>>) -> RawGrid {
        let (rows, cols) = (fx.len(), fx[0].len());
        RawGrid {
            forward_x: fx,
            forward_y: fy,
            inverse_x: vec![vec![0.0; cols]; rows],
            inverse_y: vec![vec![0.0; cols]; rows],
            x_min: 0.0,
            x_max: (cols - 1) as f64,
            y_min: 0.0,
            y_max: (rows - 1) as f64,
        }
    }

    #[test]
    fn clean_grid_is_untouched() {
        let fx = ramp(4, 5, |_, c| c as f64);
        let fy = ramp(4, 5, |r, _| r as f64);
        let out = sanitize_grid(raw(fx.clone(), fy.clone())).expect("clean grid");
        assert!(!out.was_trimmed());
        assert_eq!(out.forward_x, fx);
        assert_eq!(out.forward_y, fy);
        assert_eq!((out.rows, out.cols), (4, 5));
        assert_eq!(out.non_finite_cells, 0);
    }

    #[test]
    fn nan_border_is_trimmed_and_bounds_shrink() {
        let (rows, cols) = (7, 9);
        let mut fx = ramp(rows, cols, |_, c| c as f64);
        let mut fy = ramp(rows, cols, |r, _| r as f64);
        for r in 0..rows {
            for c in 0..cols {
                if r < 2 || r >= rows - 1 || c < 3 || c >= cols - 2 {
                    fx[r][c] = f64::NAN;
                    fy[r][c] = f64::NAN;
                }
            }
        }
        let out = sanitize_grid(raw(fx, fy)).expect("border-only NaN");
        assert!(out.was_trimmed());
        assert_eq!(out.original_shape, (7, 9));
        // kept rows 2..=5 (4 rows) and cols 3..=6 (4 cols)
        assert_eq!((out.rows, out.cols), (4, 4));
        assert_eq!((out.x_min, out.x_max), (3.0, 6.0));
        assert_eq!((out.y_min, out.y_max), (2.0, 5.0));
        assert_eq!(out.forward_x[0][0], 3.0);
        assert_eq!(out.forward_y[0][0], 2.0);
        assert_eq!(out.inverse_x.len(), 4);
        assert_eq!(out.inverse_x[0].len(), 4);
    }

    #[test]
    fn disk_shaped_padding_is_filled_by_extrapolation_and_stays_monotonic() {
        // Linear ramps, with the four corners knocked out like a disk
        // inscribed in a square.
        let (rows, cols) = (8, 8);
        let mut fx = ramp(rows, cols, |_, c| c as f64 * 2.0);
        let mut fy = ramp(rows, cols, |r, _| r as f64 * 3.0);
        for &(r, c) in &[(0, 0), (0, 7), (7, 0), (7, 7), (0, 1), (1, 0), (7, 6), (6, 7)] {
            fx[r][c] = f64::NAN;
            fy[r][c] = f64::NAN;
        }
        let out = sanitize_grid(raw(fx, fy)).expect("corner NaN is fillable");
        assert!(!out.was_trimmed());
        assert!(out.non_finite_cells > 0);
        // Extrapolating a linear ramp reproduces it exactly.
        for r in 0..rows {
            for c in 0..cols {
                assert!((out.forward_x[r][c] - c as f64 * 2.0).abs() < 1e-9, "x[{r}][{c}]");
                assert!((out.forward_y[r][c] - r as f64 * 3.0).abs() < 1e-9, "y[{r}][{c}]");
            }
        }
        for row in &out.forward_x {
            assert!(row.windows(2).all(|w| w[1] > w[0]));
        }
    }

    #[test]
    fn all_nan_is_unusable() {
        let fx = vec![vec![f64::NAN; 4]; 4];
        let fy = vec![vec![f64::NAN; 4]; 4];
        assert!(matches!(
            sanitize_grid(raw(fx, fy)),
            Err(CorrectionError::UnusableGrid(_))
        ));
    }

    #[test]
    fn single_finite_row_is_unusable() {
        let mut fx = vec![vec![f64::NAN; 5]; 5];
        let mut fy = vec![vec![f64::NAN; 5]; 5];
        for c in 0..5 {
            fx[2][c] = c as f64;
            fy[2][c] = 1.0;
        }
        assert!(matches!(
            sanitize_grid(raw(fx, fy)),
            Err(CorrectionError::UnusableGrid(_))
        ));
    }

    #[test]
    fn isolated_interior_nan_with_no_line_support_is_unusable() {
        // 2x2 finite block surrounded by finite cells, but one interior cell
        // whose row and column each have fewer than two finite neighbours.
        let mut fx = ramp(2, 2, |_, c| c as f64);
        let mut fy = ramp(2, 2, |r, _| r as f64);
        fx[0][0] = f64::NAN;
        fy[1][1] = f64::NAN;
        let res = sanitize_grid(raw(fx, fy));
        assert!(matches!(res, Err(CorrectionError::UnusableGrid(_))), "{res:?}");
    }

    #[test]
    fn mismatched_and_ragged_shapes_are_rejected() {
        let mut g = raw(ramp(3, 3, |_, c| c as f64), ramp(3, 3, |r, _| r as f64));
        g.inverse_x = vec![vec![0.0; 3]; 2];
        assert!(matches!(sanitize_grid(g), Err(CorrectionError::InvalidGrid(_))));

        let mut g = raw(ramp(3, 3, |_, c| c as f64), ramp(3, 3, |r, _| r as f64));
        g.forward_x[1].pop();
        assert!(matches!(sanitize_grid(g), Err(CorrectionError::InvalidGrid(_))));
    }

    #[test]
    fn inverse_nan_is_best_effort() {
        let fx = ramp(4, 4, |_, c| c as f64);
        let fy = ramp(4, 4, |r, _| r as f64);
        let mut g = raw(fx, fy);
        g.inverse_x = vec![vec![f64::NAN; 4]; 4];
        let out = sanitize_grid(g).expect("inverse NaN must not fail the grid");
        assert_eq!(out.rows, 4);
    }
}
