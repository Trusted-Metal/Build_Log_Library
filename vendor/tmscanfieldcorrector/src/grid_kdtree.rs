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
use kiddo::SquaredEuclidean;

/// 2-D KD-tree built from a Grid's range values (x, y columns).
/// Each point stores its original grid indices `(row, col)`.
///
/// Mirrors the C++ `KDTree2D<Tfloat, range_dim>`.
pub struct KdTree2D {
    tree: kiddo::KdTree<f64, 2>,
    /// Parallel array: for tree point `i`, stores `(grid_row, grid_col)`.
    indices: Vec<[usize; LOOKUPDIM]>,
}

impl KdTree2D {
    /// Build a KD-tree from the first two range columns of a grid.
    pub fn from_grid<T: Float, D: ValidRangeDim>(data: &Grid<T, D>) -> Self {
        let ds = data.domain_shape();
        let n = ds[0] * ds[1];
        let mut tree = kiddo::KdTree::<f64, 2>::with_capacity(n);
        let mut indices = Vec::with_capacity(n);

        let mut idx = 0u64;
        for i in 0..ds[0] {
            for j in 0..ds[1] {
                let x = data.get([i, j, 0]).to_f64();
                let y = data.get([i, j, 1]).to_f64();
                tree.add(&[x, y], idx);
                indices.push([i, j]);
                idx += 1;
            }
        }
        Self { tree, indices }
    }

    /// Nearest-neighbor query. Returns `[grid_row, grid_col]`.
    pub fn query(&self, x: f64, y: f64) -> [usize; LOOKUPDIM] {
        let nearest = self.tree.nearest_one::<SquaredEuclidean>(&[x, y]);
        self.indices[nearest.item as usize]
    }

    /// Nearest-neighbor query from an array.
    pub fn query_arr(&self, xy: [f64; LOOKUPDIM]) -> [usize; LOOKUPDIM] {
        self.query(xy[0], xy[1])
    }
}
