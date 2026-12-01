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

//! Tests of the C interface (`src/ffi.rs`), called directly from Rust (IP-29, decision D29-17: no Python in the CI).
//!
//! What they pin: the **names and signatures** of the functions they call (a change breaks the build), the behaviour of the grid, corrector and Geometric families on valid input, **bit for bit
//! against the Rust API they wrap**, and the **failure convention** of the C interface: a creation that fails returns NULL, as the C++ library's wrapper does (a catch-all that returns `nullptr`)
//! and as the Python wrapper expects (`grid_*_create returned NULL`).
//!
//! Not covered: the other three element types of the corrector and Geometric families (the grid family is tested in all four), the inverse tables, and the list of exported symbols of the built
//! library (a check of the dynamic library, not of the functions).

use std::ffi::c_void;
use std::ptr;

use tmscanfieldcorrector::ffi::*;
use tmscanfieldcorrector::{Dim2, GalvoCharacteristics, Geometric3axisCorrector, Grid, Limits, MmFrame, ScanFieldCorrector};

/// Nodes per axis of the synthetic correction grid (the one the migration's baseline uses: two distinct scales in galvo bits).
const N: usize = 17;

fn range_values(i: usize, j: usize) -> (f64, f64) {
    let d0 = -100.0 + 200.0 * i as f64 / (N - 1) as f64;
    let d1 = -100.0 + 200.0 * j as f64 / (N - 1) as f64;
    (3495.0 * d0 + 12.0 * d1 + 0.01 * d1 * d1 + 0.5 * d0 * d0, 3400.0 * d1 + 9.0 * d0 + 0.015 * d0 * d0)
}

fn galvo_through_the_interface() -> GalvoCharacteristics_d {
    GalvoCharacteristics_d {
        xfov: 300.0,
        yfov: 300.0,
        zfov: 100.0,
        bit_resolution: 20,
        laser_x_coordinate: 0.0,
        laser_y_coordinate: 0.0,
        z_bias_bits: 0.0,
        scanner_rotation_deg: 0.0,
        flip_x: 0,
        flip_y: 0,
        x_first: 1,
    }
}

fn galvo_in_rust() -> GalvoCharacteristics<f64> {
    GalvoCharacteristics {
        xfov: 300.0,
        yfov: 300.0,
        zfov: 100.0,
        bit_resolution: 20,
        laser_x_coordinate: 0.0,
        laser_y_coordinate: 0.0,
        z_bias_bits: 0.0,
        scanner_rotation_deg: 0.0,
        flip_x: false,
        flip_y: false,
        x_first: true,
    }
}

/// Points inside the grid's domain: a lattice of five by five.
fn lattice() -> Vec<[f64; 2]> {
    let steps = [-90.0, -45.0, 0.0, 45.0, 90.0];
    steps.iter().flat_map(|&x| steps.iter().map(move |&y| [x, y])).collect()
}

fn same_bits(got: f64, expected: f64, what: &str) {
    assert_eq!(got.to_bits(), expected.to_bits(), "{what}: {got} against {expected}");
}

/// The synthetic grid, made and filled through the C interface.
unsafe fn grid_through_the_interface() -> *mut c_void {
    let shape = [N, N];
    let limits = [Limits_d { low: -100.0, high: 100.0 }, Limits_d { low: -100.0, high: 100.0 }];
    let h = grid_d2_create(shape.as_ptr(), limits.as_ptr());
    assert!(!h.is_null(), "grid_d2_create returned NULL for a valid shape");
    for i in 0..N {
        for j in 0..N {
            let (a, b) = range_values(i, j);
            assert_eq!(grid_d_set(h, i, j, 0, a), 0);
            assert_eq!(grid_d_set(h, i, j, 1, b), 0);
        }
    }
    h
}

/// The same grid, and the corrector built from it, through the Rust API.
fn corrector_in_rust() -> ScanFieldCorrector<f64, Dim2> {
    let limits = [Limits { low: -100.0_f64, high: 100.0 }, Limits { low: -100.0_f64, high: 100.0 }];
    let mut grid: Grid<f64, Dim2> = Grid::new([N, N], limits).unwrap_or_else(|e| panic!("{e}"));
    for i in 0..N {
        for j in 0..N {
            let (a, b) = range_values(i, j);
            grid.set([i, j, 0], a);
            grid.set([i, j, 1], b);
        }
    }
    ScanFieldCorrector::new(grid, MmFrame::Laser, galvo_in_rust(), 2.0).unwrap_or_else(|e| panic!("{e}"))
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------- the grid family

/// A grid of each element type and dimension: its shape (always three values, even for a two-dimensional grid), its origin and cell, and a value written and read back.
macro_rules! grid_family {
    ($test:ident, $create:ident, $shape:ident, $origin:ident, $cell:ident, $set:ident, $get:ident, $destroy:ident, $Lim:ident, $T:ty, $range:expr) => {
        #[test]
        fn $test() {
            unsafe {
                let shape = [4usize, 5];
                let limits = [$Lim { low: 0.0, high: 3.0 }, $Lim { low: 0.0, high: 4.0 }];
                let h = $create(shape.as_ptr(), limits.as_ptr());
                assert!(!h.is_null(), concat!(stringify!($create), " returned NULL for a valid shape"));
                let mut out = [0usize; 3];
                $shape(h, out.as_mut_ptr());
                assert_eq!(out, [4, 5, $range]);
                let mut origin: [$T; 2] = [9.0; 2];
                $origin(h, origin.as_mut_ptr());
                assert_eq!(origin, [0.0, 0.0]);
                let mut cell: [$T; 2] = [9.0; 2];
                $cell(h, cell.as_mut_ptr());
                assert_eq!(cell, [1.0, 1.0]);
                assert_eq!($set(h, 3, 4, $range - 1, 2.5), 0);
                let mut v: $T = 0.0;
                assert_eq!($get(h, 3, 4, $range - 1, &mut v), 0);
                assert_eq!(v, 2.5);
                $destroy(h);
            }
        }
    };
}

grid_family!(an_f64_grid_with_two_range_values, grid_d2_create, grid_d2_shape, grid_d2_domain_origin, grid_d2_domain_cell, grid_d_set, grid_d_get, grid_d2_destroy, Limits_d, f64, 2);
grid_family!(an_f64_grid_with_three_range_values, grid_d3_create, grid_d3_shape, grid_d3_domain_origin, grid_d3_domain_cell, grid_d_set3, grid_d_get3, grid_d3_destroy, Limits_d, f64, 3);
grid_family!(an_f32_grid_with_two_range_values, grid_f2_create, grid_f2_shape, grid_f2_domain_origin, grid_f2_domain_cell, grid_f_set, grid_f_get, grid_f2_destroy, Limits_f, f32, 2);
grid_family!(an_f32_grid_with_three_range_values, grid_f3_create, grid_f3_shape, grid_f3_domain_origin, grid_f3_domain_cell, grid_f_set3, grid_f_get3, grid_f3_destroy, Limits_f, f32, 3);

/// **The hazard this file exists for.** `Grid::new` refuses a shape with fewer than two nodes on an axis. A creation that fails must return NULL: a handle is a grid, never the `Result` that
/// `Grid::new` returns. On `master` before the fix `grid_create!` boxed that `Result` and handed out a non-null handle that was really an error; every later call on it read the error as a grid.
/// The test does not touch a handle that it should not have, so that it fails cleanly on the old code.
macro_rules! no_handle_for_a_short_shape {
    ($test:ident, $create:ident, $Lim:ident) => {
        #[test]
        fn $test() {
            unsafe {
                let limits = [$Lim { low: 0.0, high: 1.0 }, $Lim { low: 0.0, high: 1.0 }];
                for shape in [[1usize, 5], [5, 1], [0, 0]] {
                    let h = $create(shape.as_ptr(), limits.as_ptr());
                    assert!(h.is_null(), "{} gave a handle for the shape {:?}, which Grid::new refuses", stringify!($create), shape);
                }
            }
        }
    };
}

no_handle_for_a_short_shape!(an_f64_grid_with_a_short_shape_gives_no_handle_2, grid_d2_create, Limits_d);
no_handle_for_a_short_shape!(an_f64_grid_with_a_short_shape_gives_no_handle_3, grid_d3_create, Limits_d);
no_handle_for_a_short_shape!(an_f32_grid_with_a_short_shape_gives_no_handle_2, grid_f2_create, Limits_f);
no_handle_for_a_short_shape!(an_f32_grid_with_a_short_shape_gives_no_handle_3, grid_f3_create, Limits_f);

#[test]
fn every_destroy_function_accepts_a_null_handle() {
    unsafe {
        grid_d2_destroy(ptr::null_mut());
        grid_d3_destroy(ptr::null_mut());
        grid_f2_destroy(ptr::null_mut());
        grid_f3_destroy(ptr::null_mut());
        sfc_d2_destroy(ptr::null_mut());
        sfc_d3_destroy(ptr::null_mut());
        sfc_f2_destroy(ptr::null_mut());
        sfc_f3_destroy(ptr::null_mut());
        g3c_d2_destroy(ptr::null_mut());
        g3c_d3_destroy(ptr::null_mut());
        g3c_f2_destroy(ptr::null_mut());
        g3c_f3_destroy(ptr::null_mut());
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------- the corrector family

#[test]
fn the_corrector_made_through_the_interface_equals_the_rust_one_bit_for_bit() {
    unsafe {
        let grid = grid_through_the_interface();
        let sfc = sfc_d2_create(grid, SFC_mm_frame::SFC_LASER, galvo_through_the_interface(), 2.0);
        assert!(!sfc.is_null(), "sfc_d2_create returned NULL for a usable grid");
        // the corrector keeps its own copy of the grid: the grid handle can go
        grid_d2_destroy(grid);

        let rust = corrector_in_rust();
        let points = lattice();
        for p in &points {
            let mut out = [0.0f64; 2];
            sfc_d2_correct(sfc, p.as_ptr(), out.as_mut_ptr());
            let expected = rust.correct_2d(p);
            same_bits(out[0], expected[0], &format!("x of {p:?}"));
            same_bits(out[1], expected[1], &format!("y of {p:?}"));
        }

        // a batch: `n` counts points, and the buffers hold two values per point
        let flat: Vec<f64> = points.iter().flatten().copied().collect();
        let mut batch = vec![0.0f64; flat.len()];
        sfc_d2_correct_batch(sfc, flat.as_ptr(), batch.as_mut_ptr(), points.len());
        for (k, p) in points.iter().enumerate() {
            let expected = rust.correct_2d(p);
            same_bits(batch[2 * k], expected[0], &format!("batch x of {p:?}"));
            same_bits(batch[2 * k + 1], expected[1], &format!("batch y of {p:?}"));
        }

        // a clone answers the same, and outlives the corrector it came from
        let copy = sfc_d2_clone(sfc);
        assert!(!copy.is_null(), "sfc_d2_clone returned NULL");
        sfc_d2_destroy(sfc);
        for p in &points {
            let mut out = [0.0f64; 2];
            sfc_d2_correct(copy, p.as_ptr(), out.as_mut_ptr());
            let expected = rust.correct_2d(p);
            same_bits(out[0], expected[0], &format!("clone x of {p:?}"));
            same_bits(out[1], expected[1], &format!("clone y of {p:?}"));
        }

        // the canonical grid is a new grid handle that the caller owns and destroys with `grid_d2_destroy` (the header says so)
        let canonical = sfc_d2_canonical_grid(copy);
        assert!(!canonical.is_null(), "sfc_d2_canonical_grid returned NULL");
        let mut shape = [0usize; 3];
        grid_d2_shape(canonical, shape.as_mut_ptr());
        assert_eq!(shape, [N, N, 2]);
        grid_d2_destroy(canonical);
        sfc_d2_destroy(copy);
    }
}

#[test]
fn a_grid_the_engine_cannot_use_gives_no_corrector() {
    unsafe {
        // all zeros: no axis can be told from the other
        let shape = [N, N];
        let limits = [Limits_d { low: -100.0, high: 100.0 }, Limits_d { low: -100.0, high: 100.0 }];
        let grid = grid_d2_create(shape.as_ptr(), limits.as_ptr());
        assert!(!grid.is_null());
        let sfc = sfc_d2_create(grid, SFC_mm_frame::SFC_LASER, galvo_through_the_interface(), 2.0);
        assert!(sfc.is_null(), "sfc_d2_create returned a handle for a grid that the engine refuses");
        grid_d2_destroy(grid);
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------------------------------------- the Geometric family

#[test]
fn the_geometric_correctors_made_through_the_interface_equal_the_rust_ones_bit_for_bit() {
    unsafe {
        let points = lattice();

        // two range dimensions: forward, inverse and a batch
        let h = g3c_d2_create(540.0, 12.0, 30.0, 20.0, 20, 0.0, 0.0, 0.0, -50.0, 50.0, 0.0, 0, 0, 1);
        assert!(!h.is_null(), "g3c_d2_create returned NULL");
        let rust2 = Geometric3axisCorrector::<f64, 2>::new(540.0, 12.0, 30.0, 20.0, 20, 0.0, 0.0, 0.0, -50.0, 50.0, 0.0, false, false, true);
        for p in &points {
            let mut bits = [0.0f64; 2];
            g3c_d2_correct(h, p.as_ptr(), bits.as_mut_ptr());
            let expected = rust2.correct_2d(p);
            same_bits(bits[0], expected[0], &format!("bits x of {p:?}"));
            same_bits(bits[1], expected[1], &format!("bits y of {p:?}"));
            let mut back = [0.0f64; 2];
            g3c_d2_inverse(h, expected.as_ptr(), back.as_mut_ptr());
            let inverse = rust2.inverse_2d(&expected);
            same_bits(back[0], inverse[0], &format!("inverse x of {p:?}"));
            same_bits(back[1], inverse[1], &format!("inverse y of {p:?}"));
        }
        let flat: Vec<f64> = points.iter().flatten().copied().collect();
        let mut batch = vec![0.0f64; flat.len()];
        g3c_d2_correct_batch(h, flat.as_ptr(), batch.as_mut_ptr(), points.len());
        for (k, p) in points.iter().enumerate() {
            let expected = rust2.correct_2d(p);
            same_bits(batch[2 * k], expected[0], &format!("batch x of {p:?}"));
            same_bits(batch[2 * k + 1], expected[1], &format!("batch y of {p:?}"));
        }
        g3c_d2_destroy(h);

        // three range dimensions: the full correction and its X and Y part
        let h3 = g3c_d3_create(540.0, 12.0, 30.0, 20.0, 20, 0.0, 0.0, 0.0, -50.0, 50.0, 0.0, 0, 0, 1);
        assert!(!h3.is_null(), "g3c_d3_create returned NULL");
        let rust3 = Geometric3axisCorrector::<f64, 3>::new(540.0, 12.0, 30.0, 20.0, 20, 0.0, 0.0, 0.0, -50.0, 50.0, 0.0, false, false, true);
        for p in &points {
            let mut xy = [0.0f64; 2];
            g3c_d3_correct_xy(h3, p.as_ptr(), xy.as_mut_ptr());
            let expected_xy = rust3.correct_2d(p);
            same_bits(xy[0], expected_xy[0], &format!("xy bits x of {p:?}"));
            same_bits(xy[1], expected_xy[1], &format!("xy bits y of {p:?}"));
            for z in [-40.0, 0.0, 40.0] {
                let input = [p[0], p[1], z];
                let mut out = [0.0f64; 3];
                g3c_d3_correct(h3, input.as_ptr(), out.as_mut_ptr());
                let expected = rust3.correct_3d(&input);
                for axis in 0..3 {
                    same_bits(out[axis], expected[axis], &format!("bits {axis} of {input:?}"));
                }
            }
        }
        g3c_d3_destroy(h3);
    }
}
