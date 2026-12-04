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

use crate::error::CorrectionError;
use crate::float_trait::{Float, ValidRangeDim};
use crate::LOOKUPDIM;

/// Upper bound on `rows * cols * range_dim`, so a corrupt or hostile file
/// cannot request an enormous allocation. Real correction grids are ~10^6.
pub const MAX_GRID_ELEMENTS: usize = 1 << 24;

/// Domain limits for one axis.
#[derive(Debug, Clone, Copy)]
pub struct Limits<T: Float> {
    pub low: T,
    pub high: T,
}

/// A regular 2-D grid whose domain is 2-D and whose range is `D::DIM`-dimensional.
///
/// Data is stored in row-major order with shape `[shape[0], shape[1], D::DIM]`.
/// Mirrors the C++ `Grid::Grid<Tfloat, range_dim>`.
#[derive(Debug, Clone)]
pub struct Grid<T: Float, D: ValidRangeDim> {
    shape: [usize; 3], // [rows, cols, range_dim]
    data: Vec<T>,
    starts: [T; LOOKUPDIM],
    steps: [T; LOOKUPDIM],
    _phantom: std::marker::PhantomData<D>,
}

impl<T: Float, D: ValidRangeDim> Grid<T, D> {
    /// Create a new grid filled with NaN (default/empty).
    pub fn new_empty() -> Self {
        Self {
            shape: [0, 0, D::DIM],
            data: vec![T::nan()],
            starts: [T::zero(); LOOKUPDIM],
            steps: [T::zero(); LOOKUPDIM],
            _phantom: std::marker::PhantomData,
        }
    }

    /// Create a new grid with the given domain shape and limits.
    ///
    /// Returns an error if either dimension of `domain_shape` is less than 2,
    /// which would cause a subtraction underflow or a division-by-zero when
    /// computing the grid step size.
    pub fn new(
        domain_shape: [usize; LOOKUPDIM],
        domain_limits: [Limits<T>; LOOKUPDIM],
    ) -> Result<Self, CorrectionError> {
        for (axis, &n) in domain_shape.iter().enumerate() {
            if n < 2 {
                return Err(CorrectionError::InvalidGrid(format!(
                    "Grid::new: domain_shape[{axis}] must be >= 2, got {n}"
                )));
            }
        }
        let shape = [domain_shape[0], domain_shape[1], D::DIM];
        let flat_size = shape
            .iter()
            .try_fold(1usize, |acc, &n| acc.checked_mul(n))
            .filter(|&n| n <= MAX_GRID_ELEMENTS)
            .ok_or_else(|| {
                CorrectionError::InvalidGrid(format!(
                    "Grid::new: shape {shape:?} exceeds the maximum of {MAX_GRID_ELEMENTS} elements"
                ))
            })?;
        let data = vec![T::zero(); flat_size];
        let starts = [domain_limits[0].low, domain_limits[1].low];
        let steps = [
            (domain_limits[0].high - domain_limits[0].low)
                / T::from_usize(domain_shape[0] - 1),
            (domain_limits[1].high - domain_limits[1].low)
                / T::from_usize(domain_shape[1] - 1),
        ];
        Ok(Self {
            shape,
            data,
            starts,
            steps,
            _phantom: std::marker::PhantomData,
        })
    }

    /// Get a single element by `[row, col, range_index]`.
    pub fn get(&self, idx: [usize; 3]) -> T {
        self.data[self.flatten3(idx)]
    }

    /// Set a single element by `[row, col, range_index]`.
    pub fn set(&mut self, idx: [usize; 3], val: T) {
        let flat = self.flatten3(idx);
        self.data[flat] = val;
    }

    /// Get all range values at `[row, col]`.
    pub fn get_range(&self, idx: [usize; LOOKUPDIM]) -> Vec<T> {
        let base = self.flatten2(idx);
        (0..D::DIM).map(|k| self.data[base + k]).collect()
    }

    /// Get the 2-element domain shape `[rows, cols]`.
    pub fn domain_shape(&self) -> [usize; LOOKUPDIM] {
        [self.shape[0], self.shape[1]]
    }

    /// Range dimensions (= `D::DIM`).
    pub fn range_dimensions(&self) -> usize {
        self.shape[2]
    }

    /// Full data shape `[rows, cols, range_dim]`.
    pub fn data_shape(&self) -> [usize; 3] {
        self.shape
    }

    /// Compute the domain coordinate for a given grid index.
    pub fn domain_point(&self, idx: [usize; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        [
            self.starts[0] + self.steps[0] * T::from_usize(idx[0]),
            self.starts[1] + self.steps[1] * T::from_usize(idx[1]),
        ]
    }

    /// Origin of the domain (minimum coordinates).
    pub fn domain_origin(&self) -> [T; LOOKUPDIM] {
        self.starts
    }

    /// Cell spacing along each domain axis.
    pub fn domain_cell_shape(&self) -> [T; LOOKUPDIM] {
        self.steps
    }

    /// Domain limits along each axis.
    pub fn domain_limits(&self) -> [Limits<T>; LOOKUPDIM] {
        [
            Limits {
                low: self.starts[0],
                high: self.starts[0] + self.steps[0] * T::from_usize(self.shape[0] - 1),
            },
            Limits {
                low: self.starts[1],
                high: self.starts[1] + self.steps[1] * T::from_usize(self.shape[1] - 1),
            },
        ]
    }

    /// Return a copy of the flat data buffer.
    pub fn copy_flatdata(&self) -> Vec<T> {
        self.data.clone()
    }

    /// Replace the flat data buffer. Panics if size mismatches.
    pub fn insert_flatdata(&mut self, new_data: Vec<T>) {
        assert_eq!(
            new_data.len(),
            self.data.len(),
            "Size mismatch between source data and target grid."
        );
        self.data = new_data;
    }

    /// Borrow the underlying flat data slice.
    pub fn flat_data(&self) -> &[T] {
        &self.data
    }

    /// Mutable borrow of the underlying flat data slice.
    pub fn flat_data_mut(&mut self) -> &mut [T] {
        &mut self.data
    }

    // --- private helpers ---

    fn flatten3(&self, idx: [usize; 3]) -> usize {
        idx[0] * self.shape[1] * self.shape[2] + idx[1] * self.shape[2] + idx[2]
    }

    fn flatten2(&self, idx: [usize; LOOKUPDIM]) -> usize {
        idx[0] * self.shape[1] * self.shape[2] + idx[1] * self.shape[2]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::float_trait::Dim2;

    #[test]
    fn test_grid_creation_and_access() {
        let lims = [
            Limits { low: 0.0_f64, high: 10.0 },
            Limits { low: 0.0, high: 20.0 },
        ];
        let mut g: Grid<f64, Dim2> = Grid::new([11, 21], lims).expect("valid shape");
        g.set([0, 0, 0], 42.0);
        assert_eq!(g.get([0, 0, 0]), 42.0);
        assert_eq!(g.domain_shape(), [11, 21]);
        assert_eq!(g.range_dimensions(), 2);
        let origin = g.domain_origin();
        assert_eq!(origin, [0.0, 0.0]);
    }

    #[test]
    fn test_grid_rejects_oversized_shape() {
        let lims = [
            Limits { low: 0.0_f64, high: 1.0 },
            Limits { low: 0.0, high: 1.0 },
        ];
        assert!(Grid::<f64, Dim2>::new([usize::MAX, 4], lims).is_err());
        assert!(Grid::<f64, Dim2>::new([1 << 20, 1 << 20], lims).is_err());
    }
}
