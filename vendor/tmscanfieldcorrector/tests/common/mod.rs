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

//! Helpers shared by the integration tests. Public API only.
//!
//! Every test file includes this with `mod common;` and uses a subset, so
//! unused-item warnings are silenced here.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tmscanfieldcorrector::{Dim2, Grid, Limits, StreamDepth};

/// `2^res - 1`, written out here rather than taken from the crate so the tests
/// do not depend on the helper they are checking.
pub fn max_code(res: u32) -> f64 {
    ((1_u64 << res) - 1) as f64
}

/// Small deterministic generator (splitmix64). Every test seeds its own, so a
/// failure reproduces exactly.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Uniform in `[lo, hi)`.
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn flag(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    /// A code spread over the signed range of a `res`-bit axis.
    pub fn code(&mut self, res: u32) -> i32 {
        let half = max_code(res) / 2.0;
        self.range(-half, half) as i32
    }

    pub fn codes(&mut self, n: usize, res: u32) -> Vec<i32> {
        (0..n).map(|_| self.code(res)).collect()
    }
}

pub fn assert_close(actual: f64, expected: f64, tol: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: expected {expected}, got {actual} (|diff| = {:e}, tol {tol:e})",
        (actual - expected).abs()
    );
}

pub fn assert_all_close(actual: &[f64], expected: &[f64], tol: f64, what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what}: length");
    for (i, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert_close(*a, *e, tol, &format!("{what}[{i}]"));
    }
}

pub fn depth20() -> StreamDepth {
    StreamDepth::native(20, 20)
}

/// A grid whose domain is `[-half, half]` on both axes and whose two range
/// channels are `f(i, j)` evaluated at each node's domain position
/// `(axis0, axis1)`. `n` nodes per axis.
pub fn grid_from_fn(
    n: usize,
    half: f64,
    f: impl Fn(f64, f64) -> (f64, f64),
) -> Grid<f64, Dim2> {
    let lim = [Limits { low: -half, high: half }, Limits { low: -half, high: half }];
    let mut g = Grid::<f64, Dim2>::new([n, n], lim).expect("valid grid");
    let step = 2.0 * half / (n - 1) as f64;
    for i in 0..n {
        for j in 0..n {
            let (a, b) = (-half + i as f64 * step, -half + j as f64 * step);
            let (vx, vy) = f(a, b);
            g.set([i, j, 0], vx);
            g.set([i, j, 1], vy);
        }
    }
    g
}

/// An mm-domain grid that maps every position to itself (axis 0 = X, axis 1 = Y,
/// channel 0 = X, channel 1 = Y).
pub fn identity_mm_grid(n: usize, half: f64) -> Grid<f64, Dim2> {
    grid_from_fn(n, half, |x, y| (x, y))
}

/// Like [`grid_from_fn`] but with `n0` x `n1` nodes, so the two axes can differ.
pub fn rect_grid_from_fn(
    n0: usize,
    n1: usize,
    half: f64,
    f: impl Fn(f64, f64) -> (f64, f64),
) -> Grid<f64, Dim2> {
    let lim = [Limits { low: -half, high: half }, Limits { low: -half, high: half }];
    let mut g = Grid::<f64, Dim2>::new([n0, n1], lim).expect("valid grid");
    let (s0, s1) = (2.0 * half / (n0 - 1) as f64, 2.0 * half / (n1 - 1) as f64);
    for i in 0..n0 {
        for j in 0..n1 {
            let (vx, vy) = f(-half + i as f64 * s0, -half + j as f64 * s1);
            g.set([i, j, 0], vx);
            g.set([i, j, 1], vy);
        }
    }
    g
}

/// A bits-domain grid (`domain[0]` = X code, `domain[1]` = Y code) that maps a
/// code to the scanner-frame mm of an ideal `field`-mm, `res`-bit axis, then
/// applies the 2x2 matrix `a` (identity = no distortion).
pub fn bits_grid(n: usize, res: u32, field: f64, a: [[f64; 2]; 2]) -> Grid<f64, Dim2> {
    let half = max_code(res) / 2.0;
    grid_from_fn(n, half, |cx, cy| {
        let (mx, my) = (cx * field / max_code(res), cy * field / max_code(res));
        (a[0][0] * mx + a[0][1] * my, a[1][0] * mx + a[1][1] * my)
    })
}

pub const IDENTITY_2X2: [[f64; 2]; 2] = [[1.0, 0.0], [0.0, 1.0]];

/// A file in the system temp directory that is removed when dropped.
pub struct TempFile(PathBuf);

impl TempFile {
    pub fn new(tag: &str, ext: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!(
            "tmsfc_it_{tag}_{}_{n}.{ext}",
            std::process::id()
        )))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        self.0.to_str().expect("temp path is UTF-8")
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Parse a CSV of reference vectors: `#` lines and blank lines are skipped.
pub fn read_vectors(file: &str) -> Vec<Vec<String>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors").join(file);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split(',').map(|s| s.trim().to_string()).collect())
        .collect()
}

pub fn f(s: &str) -> f64 {
    s.parse().unwrap_or_else(|e| panic!("bad float {s:?}: {e}"))
}

pub fn u(s: &str) -> u32 {
    s.parse().unwrap_or_else(|e| panic!("bad integer {s:?}: {e}"))
}

pub fn i(s: &str) -> i32 {
    s.parse().unwrap_or_else(|e| panic!("bad integer {s:?}: {e}"))
}

pub fn flag(s: &str) -> bool {
    match s {
        "1" => true,
        "0" => false,
        other => panic!("bad flag {other:?}"),
    }
}
