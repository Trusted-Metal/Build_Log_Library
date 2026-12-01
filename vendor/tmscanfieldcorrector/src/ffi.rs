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

//! C FFI layer -- exposes every symbol declared in `sfcorr_c.h`.
//!
//! All functions are `unsafe extern "C"` with `#[no_mangle]`.
//! Opaque handles are heap-allocated via `Box::into_raw` / `Box::from_raw`.
//!
//! # Safety
//!
//! Every function in this module is `unsafe`. **The C header `src/sfcorr_c.h` is the authority for each function's arguments**: the exact type of every handle (for example
//! `sfc_d3_override_inverse_cache` takes a `Grid_d2_Handle`, a two-dimensional grid, although its corrector is three-dimensional), the size of every array (for example
//! `domain_shape[SFC_LOOKUPDIM]`, two values, and `out_shape[SFC_LOOKUPDIM+1]`, three), and who owns what a function returns (the grid that `sfc_*_canonical_grid` returns is the
//! caller's, and is destroyed with `grid_*_destroy`). The caller must meet what the header declares. This section adds only the rules that apply to every function:
//!
//! * **A handle must be live:** a pointer that one of `grid_*_create`, `sfc_*_create`, `sfc_*_create_empty`, `sfc_*_clone`, `sfc_*_canonical_grid` or `g3c_*_create` returned, and that has
//!   not been passed to the matching `grid_*_destroy`, `sfc_*_destroy` or `g3c_*_destroy`. A null handle is accepted only where a function says so (the `*_destroy` functions do).
//! * **A handle must be of exactly the type that the header declares for that parameter**, including the element type (`d` is `f64`, `f` is `f32`) and the number of dimensions. A
//!   handle of another type is undefined behaviour, and nothing in the call can detect it.
//! * **Every other pointer must be non-null, properly aligned, and valid for reads (or for writes where the function writes) for as many elements as the header declares for it.**
//!   Where a function takes a count `n`, it counts points: the buffers are interleaved, with two values per point for the `_2d_` functions and three for the `_3d_` functions.
//! * **Rust's aliasing rules apply:** a function that changes a handle (one that fills or flushes a cache, or overrides a grid) needs exclusive access to it for the call.
//!
//! The documentation of each function points here, so that clippy's `missing_safety_doc` check stays on for every function added later.

use std::panic::catch_unwind;
use std::ptr;
use std::slice;

use crate::float_trait::{Dim2, Dim3};
use crate::gsfcorr::Geometric3axisCorrector;
use crate::grid::{Grid, Limits};
use crate::sfcorr::{GalvoCharacteristics, MmFrame, ScanFieldCorrector};

// ===================== Repr-C mirror types =====================

#[repr(C)]
pub struct Limits_f {
    pub low: f32,
    pub high: f32,
}

#[repr(C)]
pub struct Limits_d {
    pub low: f64,
    pub high: f64,
}

#[repr(C)]
pub struct GalvoCharacteristics_d {
    pub xfov: f64,
    pub yfov: f64,
    pub zfov: f64,
    pub bit_resolution: usize,
    pub laser_x_coordinate: f64,
    pub laser_y_coordinate: f64,
    pub z_bias_bits: f64,
    pub scanner_rotation_deg: f64,
    pub flip_x: i32,
    pub flip_y: i32,
    pub x_first: i32,
}

#[repr(C)]
pub struct GalvoCharacteristics_f {
    pub xfov: f32,
    pub yfov: f32,
    pub zfov: f32,
    pub bit_resolution: usize,
    pub laser_x_coordinate: f32,
    pub laser_y_coordinate: f32,
    pub z_bias_bits: f32,
    pub scanner_rotation_deg: f32,
    pub flip_x: i32,
    pub flip_y: i32,
    pub x_first: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(non_camel_case_types)]
pub enum SFC_mm_frame {
    SFC_BUILD = 0,
    SFC_LASER = 1,
}

// ---- conversion helpers ----

fn to_mm_frame(f: SFC_mm_frame) -> MmFrame {
    match f {
        SFC_mm_frame::SFC_LASER => MmFrame::Laser,
        SFC_mm_frame::SFC_BUILD => MmFrame::Build,
    }
}

fn gc_from_d(gc: &GalvoCharacteristics_d) -> GalvoCharacteristics<f64> {
    GalvoCharacteristics {
        xfov: gc.xfov,
        yfov: gc.yfov,
        zfov: gc.zfov,
        bit_resolution: gc.bit_resolution,
        laser_x_coordinate: gc.laser_x_coordinate,
        laser_y_coordinate: gc.laser_y_coordinate,
        z_bias_bits: gc.z_bias_bits,
        scanner_rotation_deg: gc.scanner_rotation_deg,
        flip_x: gc.flip_x != 0,
        flip_y: gc.flip_y != 0,
        x_first: gc.x_first != 0,
    }
}

fn gc_from_f(gc: &GalvoCharacteristics_f) -> GalvoCharacteristics<f32> {
    GalvoCharacteristics {
        xfov: gc.xfov,
        yfov: gc.yfov,
        zfov: gc.zfov,
        bit_resolution: gc.bit_resolution,
        laser_x_coordinate: gc.laser_x_coordinate,
        laser_y_coordinate: gc.laser_y_coordinate,
        z_bias_bits: gc.z_bias_bits,
        scanner_rotation_deg: gc.scanner_rotation_deg,
        flip_x: gc.flip_x != 0,
        flip_y: gc.flip_y != 0,
        x_first: gc.x_first != 0,
    }
}

fn make_limits_d(lims: &[Limits_d; 2]) -> [Limits<f64>; 2] {
    [
        Limits { low: lims[0].low, high: lims[0].high },
        Limits { low: lims[1].low, high: lims[1].high },
    ]
}

fn make_limits_f(lims: &[Limits_f; 2]) -> [Limits<f32>; 2] {
    [
        Limits { low: lims[0].low, high: lims[0].high },
        Limits { low: lims[1].low, high: lims[1].high },
    ]
}

// ===================== Grid =====================

// ---- Create/Destroy ----

macro_rules! grid_create {
    ($name:ident, $T:ty, $D:ty, $Lim:ty, $make_lims:ident) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            domain_shape: *const usize,
            domain_limits: *const $Lim,
        ) -> *mut std::ffi::c_void {
            catch_unwind(|| {
                let shape = [*domain_shape, *domain_shape.add(1)];
                let lims_arr: &[$Lim; 2] = &*(domain_limits as *const [$Lim; 2]);
                let lims = $make_lims(lims_arr);
                // `Grid::new` returns a `Result`: a handle is a grid, never a `Result` (the other creators below do the same).
                match Grid::<$T, $D>::new(shape, lims) {
                    Ok(g) => Box::into_raw(Box::new(g)) as *mut std::ffi::c_void,
                    Err(_) => ptr::null_mut(),
                }
            })
            .unwrap_or(ptr::null_mut())
        }
    };
}

grid_create!(grid_d2_create, f64, Dim2, Limits_d, make_limits_d);
grid_create!(grid_d3_create, f64, Dim3, Limits_d, make_limits_d);
grid_create!(grid_f2_create, f32, Dim2, Limits_f, make_limits_f);
grid_create!(grid_f3_create, f32, Dim3, Limits_f, make_limits_f);

macro_rules! grid_destroy {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *mut std::ffi::c_void) {
            if !h.is_null() {
                drop(Box::from_raw(h as *mut Grid<$T, $D>));
            }
        }
    };
}

grid_destroy!(grid_d2_destroy, f64, Dim2);
grid_destroy!(grid_d3_destroy, f64, Dim3);
grid_destroy!(grid_f2_destroy, f32, Dim2);
grid_destroy!(grid_f3_destroy, f32, Dim3);

// ---- Shape ----

macro_rules! grid_shape {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *const std::ffi::c_void, out_shape: *mut usize) {
            let g = &*(h as *const Grid<$T, $D>);
            let s = g.data_shape();
            *out_shape = s[0];
            *out_shape.add(1) = s[1];
            *out_shape.add(2) = s[2];
        }
    };
}

grid_shape!(grid_d2_shape, f64, Dim2);
grid_shape!(grid_d3_shape, f64, Dim3);
grid_shape!(grid_f2_shape, f32, Dim2);
grid_shape!(grid_f3_shape, f32, Dim3);

// ---- Domain origin / cell ----

macro_rules! grid_domain_origin {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *const std::ffi::c_void, out: *mut $T) {
            let g = &*(h as *const Grid<$T, $D>);
            let o = g.domain_origin();
            *out = o[0];
            *out.add(1) = o[1];
        }
    };
}

grid_domain_origin!(grid_d2_domain_origin, f64, Dim2);
grid_domain_origin!(grid_d3_domain_origin, f64, Dim3);
grid_domain_origin!(grid_f2_domain_origin, f32, Dim2);
grid_domain_origin!(grid_f3_domain_origin, f32, Dim3);

macro_rules! grid_domain_cell {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *const std::ffi::c_void, out: *mut $T) {
            let g = &*(h as *const Grid<$T, $D>);
            let c = g.domain_cell_shape();
            *out = c[0];
            *out.add(1) = c[1];
        }
    };
}

grid_domain_cell!(grid_d2_domain_cell, f64, Dim2);
grid_domain_cell!(grid_d3_domain_cell, f64, Dim3);
grid_domain_cell!(grid_f2_domain_cell, f32, Dim2);
grid_domain_cell!(grid_f3_domain_cell, f32, Dim3);

// ---- Element set/get ----

macro_rules! grid_set {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            i: usize,
            j: usize,
            k: usize,
            v: $T,
        ) -> i32 {
            catch_unwind(|| {
                let g = &mut *(h as *mut Grid<$T, $D>);
                g.set([i, j, k], v);
                0i32
            })
            .unwrap_or(-1)
        }
    };
}

grid_set!(grid_d_set, f64, Dim2);
grid_set!(grid_d_set3, f64, Dim3);
grid_set!(grid_f_set, f32, Dim2);
grid_set!(grid_f_set3, f32, Dim3);

macro_rules! grid_get {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            i: usize,
            j: usize,
            k: usize,
            out_v: *mut $T,
        ) -> i32 {
            catch_unwind(|| {
                let g = &*(h as *const Grid<$T, $D>);
                *out_v = g.get([i, j, k]);
                0i32
            })
            .unwrap_or(-1)
        }
    };
}

grid_get!(grid_d_get, f64, Dim2);
grid_get!(grid_d_get3, f64, Dim3);
grid_get!(grid_f_get, f32, Dim2);
grid_get!(grid_f_get3, f32, Dim3);

// ---- Bulk write flat ----

macro_rules! grid_write_flat {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            data: *const $T,
            n_elems: usize,
        ) -> i32 {
            catch_unwind(|| {
                let g = &mut *(h as *mut Grid<$T, $D>);
                let sl = slice::from_raw_parts(data, n_elems);
                g.insert_flatdata(sl.to_vec());
                0i32
            })
            .unwrap_or(-1)
        }
    };
}

grid_write_flat!(grid_d_write_flat, f64, Dim2);
grid_write_flat!(grid_d_write_flat3, f64, Dim3);
grid_write_flat!(grid_f_write_flat, f32, Dim2);
grid_write_flat!(grid_f_write_flat3, f32, Dim3);

// ===================== ScanFieldCorrector =====================

// ---- Create empty ----

macro_rules! sfc_create_empty {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name() -> *mut std::ffi::c_void {
            let sfc = Box::new(ScanFieldCorrector::<$T, $D>::new_empty());
            Box::into_raw(sfc) as *mut std::ffi::c_void
        }
    };
}

sfc_create_empty!(sfc_d2_create_empty, f64, Dim2);
sfc_create_empty!(sfc_d3_create_empty, f64, Dim3);
sfc_create_empty!(sfc_f2_create_empty, f32, Dim2);
sfc_create_empty!(sfc_f3_create_empty, f32, Dim3);

// ---- Create from grid ----

macro_rules! sfc_create {
    ($name:ident, $T:ty, $D:ty, $GC:ty, $gc_convert:ident) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            grid_h: *mut std::ffi::c_void,
            grid_frame: SFC_mm_frame,
            gc: $GC,
            inv_scale: $T,
        ) -> *mut std::ffi::c_void {
            catch_unwind(|| {
                let grid = &*(grid_h as *const Grid<$T, $D>);
                let gc_rust = $gc_convert(&gc);
                let frame = to_mm_frame(grid_frame);
                match ScanFieldCorrector::<$T, $D>::new(grid.clone(), frame, gc_rust, inv_scale) {
                    Ok(sfc) => Box::into_raw(Box::new(sfc)) as *mut std::ffi::c_void,
                    Err(_) => ptr::null_mut(),
                }
            })
            .unwrap_or(ptr::null_mut())
        }
    };
}

sfc_create!(sfc_d2_create, f64, Dim2, GalvoCharacteristics_d, gc_from_d);
sfc_create!(sfc_d3_create, f64, Dim3, GalvoCharacteristics_d, gc_from_d);
sfc_create!(sfc_f2_create, f32, Dim2, GalvoCharacteristics_f, gc_from_f);
sfc_create!(sfc_f3_create, f32, Dim3, GalvoCharacteristics_f, gc_from_f);

// ---- Destroy ----

macro_rules! sfc_destroy {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *mut std::ffi::c_void) {
            if !h.is_null() {
                drop(Box::from_raw(h as *mut ScanFieldCorrector<$T, $D>));
            }
        }
    };
}

sfc_destroy!(sfc_d2_destroy, f64, Dim2);
sfc_destroy!(sfc_d3_destroy, f64, Dim3);
sfc_destroy!(sfc_f2_destroy, f32, Dim2);
sfc_destroy!(sfc_f3_destroy, f32, Dim3);

// ---- Clone ----

macro_rules! sfc_clone {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *const std::ffi::c_void) -> *mut std::ffi::c_void {
            catch_unwind(|| {
                let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
                match sfc.deep_clone() {
                    Ok(c) => Box::into_raw(Box::new(c)) as *mut std::ffi::c_void,
                    Err(_) => ptr::null_mut(),
                }
            })
            .unwrap_or(ptr::null_mut())
        }
    };
}

sfc_clone!(sfc_d2_clone, f64, Dim2);
sfc_clone!(sfc_d3_clone, f64, Dim3);
sfc_clone!(sfc_f2_clone, f32, Dim2);
sfc_clone!(sfc_f3_clone, f32, Dim3);

// ---- bits_per_mm_origin ----

macro_rules! sfc_bits_per_mm {
    ($name:ident, $T:ty, $D:ty, $rd:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *const std::ffi::c_void, out: *mut $T) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
            let bpm = sfc.bits_per_mm_origin();
            for i in 0..$rd {
                *out.add(i) = bpm[i];
            }
        }
    };
}

sfc_bits_per_mm!(sfc_d2_bits_per_mm_origin, f64, Dim2, 2);
sfc_bits_per_mm!(sfc_d3_bits_per_mm_origin, f64, Dim3, 3);
sfc_bits_per_mm!(sfc_f2_bits_per_mm_origin, f32, Dim2, 2);
sfc_bits_per_mm!(sfc_f3_bits_per_mm_origin, f32, Dim3, 3);

// ---- canonical_grid ----

macro_rules! sfc_canonical_grid {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *const std::ffi::c_void) -> *mut std::ffi::c_void {
            catch_unwind(|| {
                let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
                let g = sfc.canonical_grid();
                Box::into_raw(Box::new(g)) as *mut std::ffi::c_void
            })
            .unwrap_or(ptr::null_mut())
        }
    };
}

sfc_canonical_grid!(sfc_d2_canonical_grid, f64, Dim2);
sfc_canonical_grid!(sfc_d3_canonical_grid, f64, Dim3);
sfc_canonical_grid!(sfc_f2_canonical_grid, f32, Dim2);
sfc_canonical_grid!(sfc_f3_canonical_grid, f32, Dim3);

// ---- correct / inverse single (2D) ----

macro_rules! sfc_correct_2d {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xy: *const $T,
            out_bits: *mut $T,
        ) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
            let input = [*in_xy, *in_xy.add(1)];
            let result = sfc.correct_2d(&input);
            *out_bits = result[0];
            *out_bits.add(1) = result[1];
        }
    };
}

sfc_correct_2d!(sfc_d2_correct, f64, Dim2);
sfc_correct_2d!(sfc_f2_correct, f32, Dim2);
sfc_correct_2d!(sfc_d3_correct_xy, f64, Dim3);
sfc_correct_2d!(sfc_f3_correct_xy, f32, Dim3);

macro_rules! sfc_inverse_2d {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            in_bits: *const $T,
            out_xy: *mut $T,
        ) {
            let sfc = &mut *(h as *mut ScanFieldCorrector<$T, $D>);
            let input = [*in_bits, *in_bits.add(1)];
            let result = sfc.inverse_2d(&input);
            *out_xy = result[0];
            *out_xy.add(1) = result[1];
        }
    };
}

sfc_inverse_2d!(sfc_d2_inverse, f64, Dim2);
sfc_inverse_2d!(sfc_f2_inverse, f32, Dim2);
sfc_inverse_2d!(sfc_d3_inverse_xy, f64, Dim3);
sfc_inverse_2d!(sfc_f3_inverse_xy, f32, Dim3);

// ---- correct / inverse single (3D) ----

/// # Safety
///
/// See the contract in the documentation of the module.
#[no_mangle]
pub unsafe extern "C" fn sfc_d3_correct(
    h: *const std::ffi::c_void,
    in_xyz: *const f64,
    out_bits: *mut f64,
) {
    let sfc = &*(h as *const ScanFieldCorrector<f64, Dim3>);
    let input = [*in_xyz, *in_xyz.add(1), *in_xyz.add(2)];
    let r = sfc.correct_3d(&input);
    *out_bits = r[0];
    *out_bits.add(1) = r[1];
    *out_bits.add(2) = r[2];
}

/// # Safety
///
/// See the contract in the documentation of the module.
#[no_mangle]
pub unsafe extern "C" fn sfc_f3_correct(
    h: *const std::ffi::c_void,
    in_xyz: *const f32,
    out_bits: *mut f32,
) {
    let sfc = &*(h as *const ScanFieldCorrector<f32, Dim3>);
    let input = [*in_xyz, *in_xyz.add(1), *in_xyz.add(2)];
    let r = sfc.correct_3d(&input);
    *out_bits = r[0];
    *out_bits.add(1) = r[1];
    *out_bits.add(2) = r[2];
}

/// # Safety
///
/// See the contract in the documentation of the module.
#[no_mangle]
pub unsafe extern "C" fn sfc_d3_inverse(
    h: *mut std::ffi::c_void,
    in_bits: *const f64,
    out_xyz: *mut f64,
) {
    let sfc = &mut *(h as *mut ScanFieldCorrector<f64, Dim3>);
    let input = [*in_bits, *in_bits.add(1), *in_bits.add(2)];
    let r = sfc.inverse_3d(&input);
    *out_xyz = r[0];
    *out_xyz.add(1) = r[1];
    *out_xyz.add(2) = r[2];
}

/// # Safety
///
/// See the contract in the documentation of the module.
#[no_mangle]
pub unsafe extern "C" fn sfc_f3_inverse(
    h: *mut std::ffi::c_void,
    in_bits: *const f32,
    out_xyz: *mut f32,
) {
    let sfc = &mut *(h as *mut ScanFieldCorrector<f32, Dim3>);
    let input = [*in_bits, *in_bits.add(1), *in_bits.add(2)];
    let r = sfc.inverse_3d(&input);
    *out_xyz = r[0];
    *out_xyz.add(1) = r[1];
    *out_xyz.add(2) = r[2];
}

// ---- correct / inverse batch (2D) ----

macro_rules! sfc_correct_2d_batch {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xy: *const $T,
            out_bits: *mut $T,
            n: usize,
        ) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
            for k in 0..n {
                let input = [*in_xy.add(k * 2), *in_xy.add(k * 2 + 1)];
                let r = sfc.correct_2d(&input);
                *out_bits.add(k * 2) = r[0];
                *out_bits.add(k * 2 + 1) = r[1];
            }
        }
    };
}

sfc_correct_2d_batch!(sfc_d2_correct_batch, f64, Dim2);
sfc_correct_2d_batch!(sfc_f2_correct_batch, f32, Dim2);
sfc_correct_2d_batch!(sfc_d3_correct_xy_batch, f64, Dim3);
sfc_correct_2d_batch!(sfc_f3_correct_xy_batch, f32, Dim3);

macro_rules! sfc_inverse_2d_batch {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            in_bits: *const $T,
            out_xy: *mut $T,
            n: usize,
        ) {
            let sfc = &mut *(h as *mut ScanFieldCorrector<$T, $D>);
            for k in 0..n {
                let input = [*in_bits.add(k * 2), *in_bits.add(k * 2 + 1)];
                let r = sfc.inverse_2d(&input);
                *out_xy.add(k * 2) = r[0];
                *out_xy.add(k * 2 + 1) = r[1];
            }
        }
    };
}

sfc_inverse_2d_batch!(sfc_d2_inverse_batch, f64, Dim2);
sfc_inverse_2d_batch!(sfc_f2_inverse_batch, f32, Dim2);
sfc_inverse_2d_batch!(sfc_d3_inverse_xy_batch, f64, Dim3);
sfc_inverse_2d_batch!(sfc_f3_inverse_xy_batch, f32, Dim3);

// ---- correct / inverse batch (3D) ----

macro_rules! sfc_correct_3d_batch {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xyz: *const $T,
            out_bits: *mut $T,
            n: usize,
        ) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, Dim3>);
            for k in 0..n {
                let base = k * 3;
                let input = [*in_xyz.add(base), *in_xyz.add(base + 1), *in_xyz.add(base + 2)];
                let r = sfc.correct_3d(&input);
                *out_bits.add(base) = r[0];
                *out_bits.add(base + 1) = r[1];
                *out_bits.add(base + 2) = r[2];
            }
        }
    };
}

sfc_correct_3d_batch!(sfc_d3_correct_batch, f64);
sfc_correct_3d_batch!(sfc_f3_correct_batch, f32);

macro_rules! sfc_inverse_3d_batch {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            in_bits: *const $T,
            out_xyz: *mut $T,
            n: usize,
        ) {
            let sfc = &mut *(h as *mut ScanFieldCorrector<$T, Dim3>);
            for k in 0..n {
                let base = k * 3;
                let input = [*in_bits.add(base), *in_bits.add(base + 1), *in_bits.add(base + 2)];
                let r = sfc.inverse_3d(&input);
                *out_xyz.add(base) = r[0];
                *out_xyz.add(base + 1) = r[1];
                *out_xyz.add(base + 2) = r[2];
            }
        }
    };
}

sfc_inverse_3d_batch!(sfc_d3_inverse_batch, f64);
sfc_inverse_3d_batch!(sfc_f3_inverse_batch, f32);

// ---- Cache control ----

macro_rules! sfc_flush_inv {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *mut std::ffi::c_void) {
            let sfc = &mut *(h as *mut ScanFieldCorrector<$T, $D>);
            sfc.flush_inv_cache();
        }
    };
}

sfc_flush_inv!(sfc_d2_flush_inverse_cache, f64, Dim2);
sfc_flush_inv!(sfc_d3_flush_inverse_cache, f64, Dim3);
sfc_flush_inv!(sfc_f2_flush_inverse_cache, f32, Dim2);
sfc_flush_inv!(sfc_f3_flush_inverse_cache, f32, Dim3);

macro_rules! sfc_override_inv {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            inv_grid_h: *mut std::ffi::c_void,
        ) {
            let sfc = &mut *(h as *mut ScanFieldCorrector<$T, $D>);
            let inv_grid = &*(inv_grid_h as *const Grid<$T, Dim2>);
            sfc.override_inv_cache(inv_grid);
        }
    };
}

sfc_override_inv!(sfc_d2_override_inverse_cache, f64, Dim2);
sfc_override_inv!(sfc_d3_override_inverse_cache, f64, Dim3);
sfc_override_inv!(sfc_f2_override_inverse_cache, f32, Dim2);
sfc_override_inv!(sfc_f3_override_inverse_cache, f32, Dim3);

// ---- Override grid ----

macro_rules! sfc_override_grid {
    ($name:ident, $T:ty, $D:ty, $GC:ty, $gc_convert:ident) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *mut std::ffi::c_void,
            new_grid_h: *mut std::ffi::c_void,
            grid_frame: SFC_mm_frame,
            gc: $GC,
        ) {
            let sfc = &mut *(h as *mut ScanFieldCorrector<$T, $D>);
            let grid = &*(new_grid_h as *const Grid<$T, $D>);
            let gc_rust = $gc_convert(&gc);
            sfc.override_grid(grid.clone(), to_mm_frame(grid_frame), gc_rust);
        }
    };
}

sfc_override_grid!(sfc_d2_override_grid, f64, Dim2, GalvoCharacteristics_d, gc_from_d);
sfc_override_grid!(sfc_d3_override_grid, f64, Dim3, GalvoCharacteristics_d, gc_from_d);
sfc_override_grid!(sfc_f2_override_grid, f32, Dim2, GalvoCharacteristics_f, gc_from_f);
sfc_override_grid!(sfc_f3_override_grid, f32, Dim3, GalvoCharacteristics_f, gc_from_f);

// ---- lookup_inverse (single) ----

macro_rules! sfc_lookup_inverse_2d {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xy: *mut $T,
        ) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
            let input = [*in_bits, *in_bits.add(1)];
            let r = sfc.lookup_inverse_2d(&input);
            *out_xy = r[0];
            *out_xy.add(1) = r[1];
        }
    };
}

sfc_lookup_inverse_2d!(sfc_d2_lookup_inverse, f64, Dim2);
sfc_lookup_inverse_2d!(sfc_f2_lookup_inverse, f32, Dim2);
sfc_lookup_inverse_2d!(sfc_d3_lookup_inverse_xy, f64, Dim3);
sfc_lookup_inverse_2d!(sfc_f3_lookup_inverse_xy, f32, Dim3);

// 3D lookup_inverse single
/// # Safety
///
/// See the contract in the documentation of the module.
#[no_mangle]
pub unsafe extern "C" fn sfc_d3_lookup_inverse(
    h: *const std::ffi::c_void,
    in_bits: *const f64,
    out_xyz: *mut f64,
) {
    let sfc = &*(h as *const ScanFieldCorrector<f64, Dim3>);
    let input = [*in_bits, *in_bits.add(1), *in_bits.add(2)];
    let r = sfc.lookup_inverse_3d(&input);
    *out_xyz = r[0];
    *out_xyz.add(1) = r[1];
    *out_xyz.add(2) = r[2];
}

/// # Safety
///
/// See the contract in the documentation of the module.
#[no_mangle]
pub unsafe extern "C" fn sfc_f3_lookup_inverse(
    h: *const std::ffi::c_void,
    in_bits: *const f32,
    out_xyz: *mut f32,
) {
    let sfc = &*(h as *const ScanFieldCorrector<f32, Dim3>);
    let input = [*in_bits, *in_bits.add(1), *in_bits.add(2)];
    let r = sfc.lookup_inverse_3d(&input);
    *out_xyz = r[0];
    *out_xyz.add(1) = r[1];
    *out_xyz.add(2) = r[2];
}

// ---- lookup_inverse (batch) ----

macro_rules! sfc_lookup_inverse_2d_batch {
    ($name:ident, $T:ty, $D:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xy: *mut $T,
            n: usize,
        ) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, $D>);
            for k in 0..n {
                let input = [*in_bits.add(k * 2), *in_bits.add(k * 2 + 1)];
                let r = sfc.lookup_inverse_2d(&input);
                *out_xy.add(k * 2) = r[0];
                *out_xy.add(k * 2 + 1) = r[1];
            }
        }
    };
}

sfc_lookup_inverse_2d_batch!(sfc_d2_lookup_inverse_batch, f64, Dim2);
sfc_lookup_inverse_2d_batch!(sfc_f2_lookup_inverse_batch, f32, Dim2);
sfc_lookup_inverse_2d_batch!(sfc_d3_lookup_inverse_xy_batch, f64, Dim3);
sfc_lookup_inverse_2d_batch!(sfc_f3_lookup_inverse_xy_batch, f32, Dim3);

macro_rules! sfc_lookup_inverse_3d_batch {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xyz: *mut $T,
            n: usize,
        ) {
            let sfc = &*(h as *const ScanFieldCorrector<$T, Dim3>);
            for k in 0..n {
                let base = k * 3;
                let input = [*in_bits.add(base), *in_bits.add(base + 1), *in_bits.add(base + 2)];
                let r = sfc.lookup_inverse_3d(&input);
                *out_xyz.add(base) = r[0];
                *out_xyz.add(base + 1) = r[1];
                *out_xyz.add(base + 2) = r[2];
            }
        }
    };
}

sfc_lookup_inverse_3d_batch!(sfc_d3_lookup_inverse_batch, f64);
sfc_lookup_inverse_3d_batch!(sfc_f3_lookup_inverse_batch, f32);

// ===================== Geometric3axisCorrector =====================

macro_rules! g3c_create {
    ($name:ident, $T:ty, $RD:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            working_distance: $T,
            dist_x_y_galvos: $T,
            y_galvo_to_exit: $T,
            xy_rotation_range_deg: $T,
            bit_depth: usize,
            laser_x: $T,
            laser_y: $T,
            z_bias_bits: $T,
            zmin: $T,
            zmax: $T,
            scanner_rotation_deg: $T,
            flip_x: i32,
            flip_y: i32,
            x_first: i32,
        ) -> *mut std::ffi::c_void {
            catch_unwind(|| {
                let g3c = Geometric3axisCorrector::<$T, $RD>::new(
                    working_distance,
                    dist_x_y_galvos,
                    y_galvo_to_exit,
                    xy_rotation_range_deg,
                    bit_depth,
                    laser_x,
                    laser_y,
                    z_bias_bits,
                    zmin,
                    zmax,
                    scanner_rotation_deg,
                    flip_x != 0,
                    flip_y != 0,
                    x_first != 0,
                );
                Box::into_raw(Box::new(g3c)) as *mut std::ffi::c_void
            })
            .unwrap_or(ptr::null_mut())
        }
    };
}

g3c_create!(g3c_d2_create, f64, 2);
g3c_create!(g3c_d3_create, f64, 3);
g3c_create!(g3c_f2_create, f32, 2);
g3c_create!(g3c_f3_create, f32, 3);

macro_rules! g3c_destroy {
    ($name:ident, $T:ty, $RD:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(h: *mut std::ffi::c_void) {
            if !h.is_null() {
                drop(Box::from_raw(
                    h as *mut Geometric3axisCorrector<$T, $RD>,
                ));
            }
        }
    };
}

g3c_destroy!(g3c_d2_destroy, f64, 2);
g3c_destroy!(g3c_d3_destroy, f64, 3);
g3c_destroy!(g3c_f2_destroy, f32, 2);
g3c_destroy!(g3c_f3_destroy, f32, 3);

// ---- G3C correct/inverse 2D single ----

macro_rules! g3c_correct_2d {
    ($name:ident, $T:ty, $RD:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xy: *const $T,
            out_bits: *mut $T,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, $RD>);
            let input = [*in_xy, *in_xy.add(1)];
            let r = g3c.correct_2d(&input);
            *out_bits = r[0];
            *out_bits.add(1) = r[1];
        }
    };
}

g3c_correct_2d!(g3c_d2_correct, f64, 2);
g3c_correct_2d!(g3c_f2_correct, f32, 2);
g3c_correct_2d!(g3c_d3_correct_xy, f64, 3);
g3c_correct_2d!(g3c_f3_correct_xy, f32, 3);

macro_rules! g3c_inverse_2d {
    ($name:ident, $T:ty, $RD:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xy: *mut $T,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, $RD>);
            let input = [*in_bits, *in_bits.add(1)];
            let r = g3c.inverse_2d(&input);
            *out_xy = r[0];
            *out_xy.add(1) = r[1];
        }
    };
}

g3c_inverse_2d!(g3c_d2_inverse, f64, 2);
g3c_inverse_2d!(g3c_f2_inverse, f32, 2);
g3c_inverse_2d!(g3c_d3_inverse_xy, f64, 3);
g3c_inverse_2d!(g3c_f3_inverse_xy, f32, 3);

// ---- G3C correct/inverse 3D single ----

macro_rules! g3c_correct_3d {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xyz: *const $T,
            out_bits: *mut $T,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, 3>);
            let input = [*in_xyz, *in_xyz.add(1), *in_xyz.add(2)];
            let r = g3c.correct_3d(&input);
            *out_bits = r[0];
            *out_bits.add(1) = r[1];
            *out_bits.add(2) = r[2];
        }
    };
}

g3c_correct_3d!(g3c_d3_correct, f64);
g3c_correct_3d!(g3c_f3_correct, f32);

macro_rules! g3c_inverse_3d {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xyz: *mut $T,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, 3>);
            let input = [*in_bits, *in_bits.add(1), *in_bits.add(2)];
            let r = g3c.inverse_3d(&input);
            *out_xyz = r[0];
            *out_xyz.add(1) = r[1];
            *out_xyz.add(2) = r[2];
        }
    };
}

g3c_inverse_3d!(g3c_d3_inverse, f64);
g3c_inverse_3d!(g3c_f3_inverse, f32);

// ---- G3C batch (2D) ----

macro_rules! g3c_correct_2d_batch {
    ($name:ident, $T:ty, $RD:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xy: *const $T,
            out_bits: *mut $T,
            n: usize,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, $RD>);
            for k in 0..n {
                let input = [*in_xy.add(k * 2), *in_xy.add(k * 2 + 1)];
                let r = g3c.correct_2d(&input);
                *out_bits.add(k * 2) = r[0];
                *out_bits.add(k * 2 + 1) = r[1];
            }
        }
    };
}

g3c_correct_2d_batch!(g3c_d2_correct_batch, f64, 2);
g3c_correct_2d_batch!(g3c_f2_correct_batch, f32, 2);
g3c_correct_2d_batch!(g3c_d3_correct_xy_batch, f64, 3);
g3c_correct_2d_batch!(g3c_f3_correct_xy_batch, f32, 3);

macro_rules! g3c_inverse_2d_batch {
    ($name:ident, $T:ty, $RD:expr) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xy: *mut $T,
            n: usize,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, $RD>);
            for k in 0..n {
                let input = [*in_bits.add(k * 2), *in_bits.add(k * 2 + 1)];
                let r = g3c.inverse_2d(&input);
                *out_xy.add(k * 2) = r[0];
                *out_xy.add(k * 2 + 1) = r[1];
            }
        }
    };
}

g3c_inverse_2d_batch!(g3c_d2_inverse_batch, f64, 2);
g3c_inverse_2d_batch!(g3c_f2_inverse_batch, f32, 2);
g3c_inverse_2d_batch!(g3c_d3_inverse_xy_batch, f64, 3);
g3c_inverse_2d_batch!(g3c_f3_inverse_xy_batch, f32, 3);

// ---- G3C batch (3D) ----

macro_rules! g3c_correct_3d_batch {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_xyz: *const $T,
            out_bits: *mut $T,
            n: usize,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, 3>);
            for k in 0..n {
                let base = k * 3;
                let input = [
                    *in_xyz.add(base),
                    *in_xyz.add(base + 1),
                    *in_xyz.add(base + 2),
                ];
                let r = g3c.correct_3d(&input);
                *out_bits.add(base) = r[0];
                *out_bits.add(base + 1) = r[1];
                *out_bits.add(base + 2) = r[2];
            }
        }
    };
}

g3c_correct_3d_batch!(g3c_d3_correct_batch, f64);
g3c_correct_3d_batch!(g3c_f3_correct_batch, f32);

macro_rules! g3c_inverse_3d_batch {
    ($name:ident, $T:ty) => {
        /// # Safety
        ///
        /// See the contract in the documentation of the module.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            h: *const std::ffi::c_void,
            in_bits: *const $T,
            out_xyz: *mut $T,
            n: usize,
        ) {
            let g3c = &*(h as *const Geometric3axisCorrector<$T, 3>);
            for k in 0..n {
                let base = k * 3;
                let input = [
                    *in_bits.add(base),
                    *in_bits.add(base + 1),
                    *in_bits.add(base + 2),
                ];
                let r = g3c.inverse_3d(&input);
                *out_xyz.add(base) = r[0];
                *out_xyz.add(base + 1) = r[1];
                *out_xyz.add(base + 2) = r[2];
            }
        }
    };
}

g3c_inverse_3d_batch!(g3c_d3_inverse_batch, f64);
g3c_inverse_3d_batch!(g3c_f3_inverse_batch, f32);
