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

use crate::float_trait::{Float, ValidRangeDim, Dim2, Dim3};
use crate::fp_array::FpArray;
use crate::grid::{Grid, Limits};
use crate::grid_kdtree::KdTree2D;
use crate::interpolate::interpolate;
use crate::LOOKUPDIM;
use std::f64::consts::PI;

const RAD_PER_DEG: f64 = PI / 180.0;

/// Build-plate or laser coordinate frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmFrame {
    Build,
    Laser,
}

/// Scanner galvo characteristics.
#[derive(Debug, Clone, Copy)]
pub struct GalvoCharacteristics<T: Float> {
    pub xfov: T,
    pub yfov: T,
    pub zfov: T,
    pub bit_resolution: usize,
    pub laser_x_coordinate: T,
    pub laser_y_coordinate: T,
    pub z_bias_bits: T,
    pub scanner_rotation_deg: T,
    pub flip_x: bool,
    pub flip_y: bool,
    pub x_first: bool,
}

/// Scanfield correction engine.
///
/// Mirrors the C++ `SFCorr::ScanFieldCorrector<Tfloat, range_dim>`.
pub struct ScanFieldCorrector<T: Float, D: ValidRangeDim> {
    correction_grid: Grid<T, D>,
    grid_frame: MmFrame,
    inverse_grid: Option<Grid<T, Dim2>>,
    inverse_tree: Option<KdTree2D>,
    inverse_grid_shape: [usize; LOOKUPDIM],
    base_inverse_grid_shape: [usize; LOOKUPDIM],

    init_gc: GalvoCharacteristics<T>,
    igscale: T,

    xbitspermm: T,
    ybitspermm: T,
    zbitspermm: T,
    x_laser_mm: T,
    y_laser_mm: T,
    z_bias_bits: T,
    romat: [[T; LOOKUPDIM]; LOOKUPDIM],
    xy_indices: bool,
    flip_x: bool,
    flip_y: bool,
    x_first: bool,
    ix_range: usize,
    iy_range: usize,
    ix_dom: usize,
    iy_dom: usize,

    _phantom: std::marker::PhantomData<D>,
}

// ---- helpers ----

fn clamp_val<I: Ord>(v: I, lo: I, hi: I) -> I {
    if v < lo { lo } else if v > hi { hi } else { v }
}

fn cross2d<T: Float>(v1: FpArray<T, 2>, v2: FpArray<T, 2>) -> T {
    v1[0] * v2[1] - v1[1] * v2[0]
}

fn tfroms<T: Float>(
    s: T,
    p: FpArray<T, 2>,
    p_00: FpArray<T, 2>,
    p_01: FpArray<T, 2>,
    p_10: FpArray<T, 2>,
    p_11: FpArray<T, 2>,
) -> T {
    let one = T::one();
    let _1ms = one - s;
    let xden = _1ms * (p_00[0] - p_01[0]) + s * (p_10[0] - p_11[0]);
    let yden = _1ms * (p_00[1] - p_01[1]) + s * (p_10[1] - p_11[1]);
    if xden.abs() > yden.abs() {
        (_1ms * (p_00[0] - p[0]) + s * (p_10[0] - p[0])) / xden
    } else {
        (_1ms * (p_00[1] - p[1]) + s * (p_10[1] - p[1])) / yden
    }
}

// ---- impl for all D ----

impl<T: Float, D: ValidRangeDim> ScanFieldCorrector<T, D> {
    /// Create a default (empty) corrector.
    pub fn new_empty() -> Self {
        let one = T::one();
        let zero = T::zero();
        Self {
            correction_grid: Grid::new_empty(),
            grid_frame: MmFrame::Laser,
            inverse_grid: None,
            inverse_tree: None,
            inverse_grid_shape: [0, 0],
            base_inverse_grid_shape: [0, 0],
            init_gc: GalvoCharacteristics {
                xfov: one,
                yfov: one,
                zfov: one,
                bit_resolution: 20,
                laser_x_coordinate: zero,
                laser_y_coordinate: zero,
                z_bias_bits: zero,
                scanner_rotation_deg: zero,
                flip_x: false,
                flip_y: false,
                x_first: true,
            },
            igscale: T::from_f64(2.0),
            xbitspermm: one,
            ybitspermm: one,
            zbitspermm: one,
            x_laser_mm: zero,
            y_laser_mm: zero,
            z_bias_bits: zero,
            romat: [[one, zero], [zero, one]],
            xy_indices: true,
            flip_x: false,
            flip_y: false,
            x_first: true,
            ix_range: 0,
            iy_range: 1,
            ix_dom: 0,
            iy_dom: 1,
            _phantom: std::marker::PhantomData,
        }
    }

    /// Construct a corrector from a correction grid, frame, galvo characteristics
    /// and inverse-grid scale factor.
    pub fn new(
        range_grid: Grid<T, D>,
        grid_frame: MmFrame,
        gc: GalvoCharacteristics<T>,
        inverse_grid_scale: T,
    ) -> Result<Self, String> {
        let mut sfc = Self::new_empty();

        if !sfc.grid_parse(&range_grid) {
            return Err("Correction grid values must be monotonic in both axes".into());
        }

        let igs_f64 = inverse_grid_scale.to_f64();
        if !(igs_f64 > 1.0 && igs_f64 < 8.0) {
            return Err("inverse_grid_scale must be > 1 and < 8".into());
        }

        let domain_shape = range_grid.domain_shape();
        sfc.inverse_grid_shape = [
            (((domain_shape[0] - 1) as f64 * igs_f64).ceil() as usize) + 1,
            (((domain_shape[1] - 1) as f64 * igs_f64).ceil() as usize) + 1,
        ];
        sfc.base_inverse_grid_shape = sfc.inverse_grid_shape;
        sfc.igscale = inverse_grid_scale;
        sfc.inverse_tree = Some(KdTree2D::from_grid(&range_grid));
        sfc.correction_grid = range_grid;

        sfc.base_init(grid_frame, &gc);
        sfc.init_gc = gc;

        Ok(sfc)
    }

    /// Deep clone (mirrors C++ explicit `clone()` method).
    pub fn deep_clone(&self) -> Result<Self, String> {
        Self::new(
            self.correction_grid.clone(),
            self.grid_frame,
            self.init_gc,
            self.igscale,
        )
    }

    pub fn bits_per_mm_origin(&self) -> Vec<T> {
        let mut r = vec![self.xbitspermm, self.ybitspermm];
        if D::DIM > 2 {
            r.push(self.zbitspermm);
        }
        r
    }

    // ---- coordinate transforms ----

    fn buildmmtogridmm(&self, coords: &mut [T; LOOKUPDIM]) {
        coords[0] -= self.x_laser_mm;
        coords[1] -= self.y_laser_mm;
        let c0 = self.romat[0][0] * coords[0] + self.romat[0][1] * coords[1];
        let c1 = self.romat[1][0] * coords[0] + self.romat[1][1] * coords[1];
        coords[0] = if self.ix_dom == 0 { c0 } else { c1 };
        coords[1] = if self.ix_dom == 0 { c1 } else { c0 };
    }

    fn gridmmtobuildmm(&self, coords: &mut [T; LOOKUPDIM]) {
        let c0 = if self.ix_dom == 0 { coords[0] } else { coords[1] };
        let c1 = if self.ix_dom == 0 { coords[1] } else { coords[0] };
        // Inverse of romat = transpose (it's orthogonal)
        coords[0] = self.romat[0][0] * c0 + self.romat[1][0] * c1 + self.x_laser_mm;
        coords[1] = self.romat[0][1] * c0 + self.romat[1][1] * c1 + self.y_laser_mm;
    }

    // ---- correct: 2-D (always available) ----

    pub fn correct_2d(&self, coordinates: &[T; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        let mut interparg = [coordinates[self.ix_dom], coordinates[self.iy_dom]];
        self.buildmmtogridmm(&mut interparg);

        let vals = interpolate(
            interparg,
            &self.correction_grid,
            &[self.ix_range, self.iy_range],
        );
        [vals[0], vals[1]]
    }

    pub fn correct_2d_batch(&self, incoords: &[[T; LOOKUPDIM]]) -> Vec<[T; LOOKUPDIM]> {
        incoords.iter().map(|c| self.correct_2d(c)).collect()
    }

    // ---- lookup_inverse ----

    fn lookup_inverse_raw(&self, incoords: &[T; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        let tree = self
            .inverse_tree
            .as_ref()
            .expect("lookup_inverse called but inverse tree is not initialized");

        let x = incoords[self.ix_range].to_f64();
        let y = incoords[self.iy_range].to_f64();
        let ij = tree.query(incoords[0].to_f64(), incoords[1].to_f64());

        let ds = self.correction_grid.domain_shape();
        let mut i = ij[0].min(ds[0] - 2);
        let mut j = ij[1].min(ds[1] - 2);

        // Adjust i to bracket x along the x-galvo axis
        {
            let idx_lo: [usize; LOOKUPDIM] = [i, j];
            let idx_hi: [usize; LOOKUPDIM] = if !self.xy_indices {
                [i + 1, j]
            } else {
                [i, j + 1]
            };
            let p_lo = self.correction_grid.get([idx_lo[0], idx_lo[1], self.ix_range]);
            let p_hi = self.correction_grid.get([idx_hi[0], idx_hi[1], self.ix_range]);
            let xv = T::from_f64(x);
            if !((p_lo < xv && xv < p_hi) || (p_lo > xv && xv > p_hi)) {
                if (xv < p_lo && p_lo < p_hi) || (xv > p_lo && p_lo > p_hi) {
                    if !self.xy_indices {
                        i = clamp_val(i as i64 - 1, 0, ds[0] as i64 - 2) as usize;
                    } else {
                        j = clamp_val(j as i64 - 1, 0, ds[1] as i64 - 2) as usize;
                    }
                } else {
                    if !self.xy_indices {
                        i = clamp_val(i + 1, 0, ds[0] - 2);
                    } else {
                        j = clamp_val(j + 1, 0, ds[1] - 2);
                    }
                }
            }
        }

        // Adjust j to bracket y along the y-galvo axis
        {
            let idx_lo: [usize; LOOKUPDIM] = [i, j];
            let idx_hi: [usize; LOOKUPDIM] = if !self.xy_indices {
                [i, j + 1]
            } else {
                [i + 1, j]
            };
            let p_lo = self.correction_grid.get([idx_lo[0], idx_lo[1], self.iy_range]);
            let p_hi = self.correction_grid.get([idx_hi[0], idx_hi[1], self.iy_range]);
            let yv = T::from_f64(y);
            if !((p_lo < yv && yv < p_hi) || (p_lo > yv && yv > p_hi)) {
                if (yv < p_lo && p_lo < p_hi) || (yv > p_lo && p_lo > p_hi) {
                    if !self.xy_indices {
                        j = clamp_val(j as i64 - 1, 0, ds[1] as i64 - 2) as usize;
                    } else {
                        i = clamp_val(i as i64 - 1, 0, ds[0] as i64 - 2) as usize;
                    }
                } else {
                    if !self.xy_indices {
                        j = clamp_val(j + 1, 0, ds[1] - 2);
                    } else {
                        i = clamp_val(i + 1, 0, ds[0] - 2);
                    }
                }
            }
        }

        // Inverse bilinear interpolation
        let mut p_00 = FpArray::<T, 2>::zero();
        let mut p_01 = FpArray::<T, 2>::zero();
        let mut p_10 = FpArray::<T, 2>::zero();
        let mut p_11 = FpArray::<T, 2>::zero();

        // x-galvo values
        p_00[0] = self.correction_grid.get([i, j, self.ix_range]);
        if !self.xy_indices {
            p_10[0] = self.correction_grid.get([i + 1, j, self.ix_range]);
            p_01[0] = self.correction_grid.get([i, j + 1, self.ix_range]);
        } else {
            p_10[0] = self.correction_grid.get([i, j + 1, self.ix_range]);
            p_01[0] = self.correction_grid.get([i + 1, j, self.ix_range]);
        }
        p_11[0] = self.correction_grid.get([i + 1, j + 1, self.ix_range]);

        // y-galvo values
        p_00[1] = self.correction_grid.get([i, j, self.iy_range]);
        if !self.xy_indices {
            p_10[1] = self.correction_grid.get([i + 1, j, self.iy_range]);
            p_01[1] = self.correction_grid.get([i, j + 1, self.iy_range]);
        } else {
            p_10[1] = self.correction_grid.get([i, j + 1, self.iy_range]);
            p_01[1] = self.correction_grid.get([i + 1, j, self.iy_range]);
        }
        p_11[1] = self.correction_grid.get([i + 1, j + 1, self.iy_range]);

        let p = FpArray::new([T::from_f64(x), T::from_f64(y)]);

        let dp1 = p_00 - p;
        let dp2_a = p_00 - p_01;
        let a_val = cross2d(dp1, dp2_a);

        let dp2_b = p_10 - p_11;
        let mut b_val = cross2d(dp1, dp2_b);

        let dp1_c = p_10 - p;
        let dp2_c = p_00 - p_01;
        b_val += cross2d(dp1_c, dp2_c);
        b_val *= T::from_f64(0.5);

        let dp2_d = p_10 - p_11;
        let c_val = cross2d(dp1_c, dp2_d);

        let two = T::from_f64(2.0);
        let denom = a_val - two * b_val + c_val;
        let testscale = (a_val.abs() + two * b_val.abs() + c_val.abs()) / T::from_f64(3.0);
        let eps1024 = T::from_f64(1024.0) * T::epsilon();

        let (s, t);
        if denom.abs() > testscale * eps1024 {
            let term1 = (a_val - b_val) / denom;
            let disc = b_val * b_val - a_val * c_val;
            let term2 = disc.sqrt() / denom;
            let splus = term1 + term2;
            let sminus = term1 - term2;

            let tplus = tfroms(splus, p, p_00, p_01, p_10, p_11);
            let tminus = tfroms(sminus, p, p_00, p_01, p_10, p_11);

            let s0 = T::from_f64(x) / self.xbitspermm;
            let t0 = T::from_f64(y) / self.ybitspermm;

            let d_plus = (tplus - t0) * (tplus - t0) + (splus - s0) * (splus - s0);
            let d_minus = (tminus - t0) * (tminus - t0) + (sminus - s0) * (sminus - s0);

            if d_plus <= d_minus {
                s = splus;
                t = tplus;
            } else {
                s = sminus;
                t = tminus;
            }
        } else {
            let ac_diff = a_val - c_val;
            let half = T::from_f64(0.5);
            if ac_diff.abs() > half * (a_val.abs() + c_val.abs()) * eps1024 {
                s = a_val / ac_diff;
                t = tfroms(s, p, p_00, p_01, p_10, p_11);
            } else {
                panic!("Bilinear inverse failed.");
            }
        }

        let starts = self.correction_grid.domain_origin();
        let steps = self.correction_grid.domain_cell_shape();

        [
            steps[0] * (t + T::from_usize(i)) + starts[0],
            steps[1] * (s + T::from_usize(j)) + starts[1],
        ]
    }

    pub fn lookup_inverse_2d(&self, incoords: &[T; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        let mut result = self.lookup_inverse_raw(incoords);
        self.gridmmtobuildmm(&mut result);
        result
    }

    // ---- cached inverse ----

    pub fn inverse_2d(&mut self, incoords: &[T; LOOKUPDIM]) -> [T; LOOKUPDIM] {
        self.fill_inv_cache();
        let inv = self.inverse_grid.as_ref().unwrap();
        let vals = interpolate(*incoords, inv, &[0, 1]);
        [vals[0], vals[1]]
    }

    pub fn inverse_2d_batch(&mut self, incoords: &[[T; LOOKUPDIM]]) -> Vec<[T; LOOKUPDIM]> {
        self.fill_inv_cache();
        let inv = self.inverse_grid.as_ref().unwrap();
        incoords
            .iter()
            .map(|c| {
                let vals = interpolate(*c, inv, &[0, 1]);
                [vals[0], vals[1]]
            })
            .collect()
    }

    pub fn flush_inv_cache(&mut self) {
        self.inverse_grid = None;
        self.inverse_grid_shape = self.base_inverse_grid_shape;
    }

    pub fn override_inv_cache(&mut self, new_inverse: &Grid<T, Dim2>) {
        let ds = new_inverse.domain_shape();
        let dl = new_inverse.domain_limits();
        let mut ig = Grid::<T, Dim2>::new(ds, dl)
            .expect("domain shape comes from an existing valid grid; shape is always >= 2");
        ig.insert_flatdata(new_inverse.copy_flatdata());
        self.inverse_grid_shape = ds;
        self.inverse_grid = Some(ig);
    }

    pub fn override_grid(
        &mut self,
        new_grid: Grid<T, D>,
        grid_frame: MmFrame,
        gc: GalvoCharacteristics<T>,
    ) {
        self.correction_grid = new_grid;
        self.ix_range = 0;
        self.iy_range = 1;
        self.ix_dom = 0;
        self.iy_dom = 1;
        self.flip_x = false;
        self.flip_y = false;
        self.xy_indices = true;
        self.x_first = true;
        self.base_init(grid_frame, &gc);
        self.inverse_tree = None;
        self.flush_inv_cache();
    }

    // ---- canonical grid ----

    pub fn canonical_grid(&self) -> Grid<T, D> {
        let base_starts = self.correction_grid.domain_origin();
        let base_steps = self.correction_grid.domain_cell_shape();
        let base_shape = self.correction_grid.domain_shape();

        let (outshape, outlims, transpose) = if self.xy_indices {
            let outlims = self.compute_outlims(base_starts, base_steps, base_shape);
            (base_shape, outlims, false)
        } else {
            let outlims = self.compute_outlims_transposed(base_starts, base_steps, base_shape);
            ([base_shape[1], base_shape[0]], outlims, true)
        };

        let mut out = Grid::<T, D>::new(outshape, outlims)
            .expect("outshape is derived from an existing grid's shape; always >= 2");
        let out_ds = out.domain_shape();

        // Determine if we need to reverse traversal order along each axis
        let _out_steps = out.domain_cell_shape();
        let need_reverse_0 = if self.xy_indices {
            base_steps[0] < T::zero()
        } else {
            base_steps[1] < T::zero()
        };
        let need_reverse_1 = if self.xy_indices {
            base_steps[1] < T::zero()
        } else {
            base_steps[0] < T::zero()
        };

        for i_out in 0..out_ds[0] {
            for j_out in 0..out_ds[1] {
                let i_src = if need_reverse_0 { out_ds[0] - 1 - i_out } else { i_out };
                let j_src = if need_reverse_1 { out_ds[1] - 1 - j_out } else { j_out };

                let (si, sj) = if transpose { (j_src, i_src) } else { (i_src, j_src) };

                for k in 0..D::DIM {
                    out.set([i_out, j_out, k], self.correction_grid.get([si, sj, k]));
                }
            }
        }

        out
    }

    // ---- internal initialization ----

    fn base_init(&mut self, grid_frame: MmFrame, gc: &GalvoCharacteristics<T>) {
        self.grid_frame = grid_frame;
        self.init_gc = *gc;
        self.flush_inv_cache();

        let bit_max = T::from_usize((1usize << gc.bit_resolution) - 1);
        self.xbitspermm = bit_max / gc.xfov;
        self.ybitspermm = bit_max / gc.yfov;
        self.zbitspermm = bit_max / gc.zfov;

        self.x_laser_mm = gc.laser_x_coordinate;
        self.y_laser_mm = gc.laser_y_coordinate;
        self.z_bias_bits = gc.z_bias_bits;

        self.flip_x = gc.flip_x;
        self.flip_y = gc.flip_y;

        if gc.x_first != self.x_first {
            std::mem::swap(&mut self.ix_range, &mut self.iy_range);
        }

        let angle_rad = T::from_f64(gc.scanner_rotation_deg.to_f64() * RAD_PER_DEG);
        let cos_r = angle_rad.cos();
        let sin_r = angle_rad.sin();
        let neg1 = T::from_f64(-1.0);

        self.romat = [[cos_r, sin_r], [neg1 * sin_r, cos_r]];

        if self.flip_x {
            self.romat[0][0] *= neg1;
            self.romat[0][1] *= neg1;
        }
        if self.flip_y {
            self.romat[1][0] *= neg1;
            self.romat[1][1] *= neg1;
        }

        if grid_frame == MmFrame::Build {
            self.x_laser_mm = T::zero();
            self.y_laser_mm = T::zero();
            self.romat = [[T::one(), T::zero()], [T::zero(), T::one()]];
        }
    }

    fn grid_parse(&mut self, grid: &Grid<T, D>) -> bool {
        let shape = grid.domain_shape();
        let domain_stepsize = grid.domain_cell_shape();

        let topcenter = grid.get_range([0, shape[1] / 2]);
        let bottomcenter = grid.get_range([shape[0] - 1, shape[1] / 2]);
        let centerleft = grid.get_range([shape[0] / 2, 0]);
        let centerright = grid.get_range([shape[0] / 2, shape[1] - 1]);

        let gridheight = domain_stepsize[0] * T::from_usize(shape[0]);
        let gridwidth = domain_stepsize[1] * T::from_usize(shape[1]);

        let fullbits_per_rowmm = [
            (bottomcenter[0] - topcenter[0]) / gridheight,
            (bottomcenter[1] - topcenter[1]) / gridheight,
        ];
        let fullbits_per_colmm = [
            (centerright[0] - centerleft[0]) / gridwidth,
            (centerright[1] - centerleft[1]) / gridwidth,
        ];

        
        
        

        let (normal_order, bits_per_rowmm, bits_per_colmm) = if fullbits_per_rowmm[0].abs()
            > fullbits_per_rowmm[1].abs()
            && fullbits_per_colmm[0].abs() < fullbits_per_colmm[1].abs()
        {
            (true, fullbits_per_rowmm[0], fullbits_per_colmm[1])
        } else if fullbits_per_rowmm[0].abs() < fullbits_per_rowmm[1].abs()
            && fullbits_per_colmm[0].abs() > fullbits_per_colmm[1].abs()
        {
            (false, fullbits_per_rowmm[1], fullbits_per_colmm[0])
        } else {
            panic!("Invalid correction grid: could not find a mapping of domain axis to range index.");
        };

        let one = T::one();
        let neg1 = T::from_f64(-1.0);
        let zero = T::zero();

        if bits_per_rowmm.abs() < bits_per_colmm.abs() {
            self.xy_indices = true;
            self.x_first = normal_order;
            self.xbitspermm = bits_per_rowmm.abs();
            self.ybitspermm = bits_per_colmm.abs();
        } else if bits_per_rowmm.abs() > bits_per_colmm.abs() {
            self.xy_indices = false;
            self.x_first = !normal_order;
            self.xbitspermm = bits_per_colmm.abs();
            self.ybitspermm = bits_per_rowmm.abs();
        } else {
            panic!("Invalid correction grid: could not determine galvo order in optical train.");
        }

        let xdir: T = if (if self.xy_indices { bits_per_rowmm } else { bits_per_colmm }
            * (if self.xy_indices { gridheight } else { gridwidth }))
            > zero
        {
            one
        } else {
            neg1
        };
        let ydir: T = if (if self.xy_indices { bits_per_colmm } else { bits_per_rowmm }
            * (if self.xy_indices { gridwidth } else { gridheight }))
            > zero
        {
            one
        } else {
            neg1
        };

        self.ix_range = if self.x_first { 0 } else { 1 };
        self.iy_range = if self.x_first { 1 } else { 0 };
        self.ix_dom = if self.xy_indices { 0 } else { 1 };
        self.iy_dom = if self.xy_indices { 1 } else { 0 };

        // Monotonicity check
        if !self.xy_indices {
            for i_x in 0..shape[1] - 1 {
                for i_y in 0..shape[0] - 1 {
                    let dx = grid.get([i_y, i_x + 1, self.ix_range])
                        - grid.get([i_y, i_x, self.ix_range]);
                    let dy = grid.get([i_y + 1, i_x + 1, self.iy_range])
                        - grid.get([i_y, i_x, self.iy_range]);
                    if dx * xdir <= zero || dy * ydir <= zero {
                        return false;
                    }
                }
            }
            let i_y = shape[0] - 1;
            for i_x in 0..shape[1] - 1 {
                let dx = grid.get([i_y, i_x + 1, self.ix_range])
                    - grid.get([i_y, i_x, self.ix_range]);
                if dx * xdir <= zero {
                    return false;
                }
            }
            let i_x = shape[1] - 1;
            for i_y_v in 0..shape[0] - 1 {
                let dy = grid.get([i_y_v + 1, i_x, self.iy_range])
                    - grid.get([i_y_v, i_x, self.iy_range]);
                if dy * ydir <= zero {
                    return false;
                }
            }
        } else {
            for i_x in 0..shape[1] - 1 {
                for i_y in 0..shape[0] - 1 {
                    let dx = grid.get([i_x + 1, i_y, self.ix_range])
                        - grid.get([i_x, i_y, self.ix_range]);
                    let dy = grid.get([i_x + 1, i_y + 1, self.iy_range])
                        - grid.get([i_x, i_y, self.iy_range]);
                    if dx * xdir <= zero || dy * ydir <= zero {
                        return false;
                    }
                }
            }
            let i_y = shape[0] - 1;
            for i_x in 0..shape[1] - 1 {
                let dx = grid.get([i_x + 1, i_y, self.ix_range])
                    - grid.get([i_x, i_y, self.ix_range]);
                if dx * xdir <= zero {
                    return false;
                }
            }
            let i_x = shape[1] - 1;
            for i_y_v in 0..shape[0] - 1 {
                let dy = grid.get([i_x, i_y_v + 1, self.iy_range])
                    - grid.get([i_x, i_y_v, self.iy_range]);
                if dy * ydir <= zero {
                    return false;
                }
            }
        }

        true
    }

    fn fill_inv_cache(&mut self) {
        // Check if cache is already valid
        if let Some(ref inv) = self.inverse_grid {
            if inv.domain_shape() == self.inverse_grid_shape {
                return;
            }
        }

        let starts = self.correction_grid.domain_origin();
        let steps = self.correction_grid.domain_cell_shape();
        let fwd_ds = self.correction_grid.domain_shape();

        // Compute bounding box of corrected boundary points
        let mut rlo = T::infinity();
        let mut rhi = T::neg_infinity();
        let mut clo = T::infinity();
        let mut chi = T::neg_infinity();

        let boundary_len = 2 * (fwd_ds[0] + fwd_ds[1] - 2);
        for k in 0..boundary_len {
            let (bi, bj) = if k < fwd_ds[0] - 1 {
                (k, 0)
            } else if k < fwd_ds[0] + fwd_ds[1] - 2 {
                (fwd_ds[0] - 1, k - (fwd_ds[0] - 1))
            } else if k < 2 * fwd_ds[0] + fwd_ds[1] - 3 {
                (
                    fwd_ds[0] - 1 - (k - (fwd_ds[0] + fwd_ds[1] - 2)),
                    fwd_ds[1] - 1,
                )
            } else {
                (0, fwd_ds[1] - 1 - (k - (2 * fwd_ds[0] + fwd_ds[1] - 3)))
            };

            let mut scratch = [
                starts[0] + steps[0] * T::from_usize(bi),
                starts[1] + steps[1] * T::from_usize(bj),
            ];
            self.gridmmtobuildmm(&mut scratch);
            let corrected = self.correct_2d(&scratch);

            rlo = if corrected[0] < rlo { corrected[0] } else { rlo };
            rhi = if corrected[0] > rhi { corrected[0] } else { rhi };
            clo = if corrected[1] < clo { corrected[1] } else { clo };
            chi = if corrected[1] > chi { corrected[1] } else { chi };
        }

        let lims = [Limits { low: rlo, high: rhi }, Limits { low: clo, high: chi }];
        let mut inv_grid = Grid::<T, Dim2>::new(self.inverse_grid_shape, lims)
            .expect("inverse_grid_shape is validated at construction time (inverse_grid_scale > 1)");

        let inv_starts = inv_grid.domain_origin();
        let inv_steps = inv_grid.domain_cell_shape();

        for i in 0..self.inverse_grid_shape[0] {
            for j in 0..self.inverse_grid_shape[1] {
                let pt = [
                    inv_starts[0] + inv_steps[0] * T::from_usize(i),
                    inv_starts[1] + inv_steps[1] * T::from_usize(j),
                ];
                let result = self.lookup_inverse_2d(&pt);
                inv_grid.set([i, j, 0], result[0]);
                inv_grid.set([i, j, 1], result[1]);
            }
        }

        self.inverse_grid = Some(inv_grid);
    }

    fn compute_outlims(
        &self,
        starts: [T; 2],
        steps: [T; 2],
        shape: [usize; 2],
    ) -> [Limits<T>; 2] {
        let zero = T::zero();
        let end0 = starts[0] + steps[0] * T::from_usize(shape[0] - 1);
        let end1 = starts[1] + steps[1] * T::from_usize(shape[1] - 1);
        [
            if steps[0] > zero {
                Limits { low: starts[0], high: end0 }
            } else {
                Limits { low: end0, high: starts[0] }
            },
            if steps[1] > zero {
                Limits { low: starts[1], high: end1 }
            } else {
                Limits { low: end1, high: starts[1] }
            },
        ]
    }

    fn compute_outlims_transposed(
        &self,
        starts: [T; 2],
        steps: [T; 2],
        shape: [usize; 2],
    ) -> [Limits<T>; 2] {
        let zero = T::zero();
        let end0 = starts[0] + steps[0] * T::from_usize(shape[0] - 1);
        let end1 = starts[1] + steps[1] * T::from_usize(shape[1] - 1);
        // Transposed: output axis 0 maps to source axis 1, and vice versa
        [
            if steps[1] > zero {
                Limits { low: starts[1], high: end1 }
            } else {
                Limits { low: end1, high: starts[1] }
            },
            if steps[0] > zero {
                Limits { low: starts[0], high: end0 }
            } else {
                Limits { low: end0, high: starts[0] }
            },
        ]
    }
}

// ---- 3-D specific methods ----

impl<T: Float> ScanFieldCorrector<T, Dim3> {
    pub fn correct_3d(&self, coordinates: &[T; 3]) -> [T; 3] {
        let mut interparg = [coordinates[self.ix_dom], coordinates[self.iy_dom]];
        self.buildmmtogridmm(&mut interparg);
        let vals = interpolate(
            interparg,
            &self.correction_grid,
            &[self.ix_range, self.iy_range, 2],
        );
        let mut result = [vals[0], vals[1], vals[2]];
        result[2] = result[2] + self.zbitspermm * coordinates[2] + self.z_bias_bits;
        result
    }

    pub fn correct_3d_batch(&self, incoords: &[[T; 3]]) -> Vec<[T; 3]> {
        incoords.iter().map(|c| self.correct_3d(c)).collect()
    }

    pub fn lookup_inverse_3d(&self, incoords: &[T; 3]) -> [T; 3] {
        let lookup2d = [incoords[0], incoords[1]];
        let xy_inv = self.lookup_inverse_2d(&lookup2d);
        let zcorrect = [xy_inv[0], xy_inv[1], T::zero()];
        let xydz = self.correct_3d(&zcorrect);
        [xy_inv[0], xy_inv[1], (incoords[2] - xydz[2]) / self.zbitspermm]
    }

    pub fn inverse_3d(&mut self, incoords: &[T; 3]) -> [T; 3] {
        self.fill_inv_cache();
        let inv = self.inverse_grid.as_ref().unwrap();
        let interparg = [incoords[0], incoords[1]];
        let xy_vals = interpolate(interparg, inv, &[0, 1]);

        let z_interparg = [xy_vals[0], xy_vals[1]];
        let z_vals = interpolate(z_interparg, &self.correction_grid, &[2]);

        [
            xy_vals[0],
            xy_vals[1],
            (incoords[2] - z_vals[0] - self.z_bias_bits) / self.zbitspermm,
        ]
    }

    pub fn inverse_3d_batch(&mut self, incoords: &[[T; 3]]) -> Vec<[T; 3]> {
        self.fill_inv_cache();
        let mut results = Vec::with_capacity(incoords.len());
        for c in incoords {
            let inv = self.inverse_grid.as_ref().unwrap();
            let interparg = [c[0], c[1]];
            let xy_vals = interpolate(interparg, inv, &[0, 1]);

            let z_interparg = [xy_vals[0], xy_vals[1]];
            let z_vals = interpolate(z_interparg, &self.correction_grid, &[2]);

            results.push([
                xy_vals[0],
                xy_vals[1],
                (c[2] - z_vals[0] - self.z_bias_bits) / self.zbitspermm,
            ]);
        }
        results
    }
}
