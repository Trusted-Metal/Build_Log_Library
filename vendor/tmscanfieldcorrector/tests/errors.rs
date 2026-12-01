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

//! The error type's contract: every `CorrectionError` variant has a readable
//! message, and the sanitiser never panics on hostile input. Public API only.
//!
//! The fuzz test is seeded, so a failure reproduces exactly. It catches panics
//! per case and reports the offending input rather than aborting at the first.
//! Random hostile input is rejected early most of the time, so the fuzz mixes in
//! mostly-valid input and *counts* how many cases get past validation: a fuzz
//! that never reaches the deeper code would pass without proving anything.

mod common;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use common::*;
use tmscanfieldcorrector::{sanitize_grid, CorrectionError, RawGrid, StreamDepth};

// --The error type ──────────────────────────────────────────────────────────

fn one_of_each() -> Vec<(&'static str, CorrectionError)> {
    vec![
        ("InvalidGrid", CorrectionError::InvalidGrid("rows are ragged".into())),
        ("InvalidParameter", CorrectionError::InvalidParameter("bit_depth must be in 1..=32".into())),
        ("Archive", CorrectionError::Archive("no manifest.json".into())),
        ("UnusableGrid", CorrectionError::UnusableGrid("all cells are non-finite".into())),
        ("InverseNotPrepared", CorrectionError::InverseNotPrepared),
        ("LengthMismatch", CorrectionError::LengthMismatch { expected: 3, found: 2 }),
    ]
}

#[test]
fn every_variant_has_a_readable_message_that_carries_its_detail() {
    for (name, e) in one_of_each() {
        let text = e.to_string();
        assert!(text.len() > 15, "{name}: message too terse: {text:?}");
        match &e {
            CorrectionError::InvalidGrid(m)
            | CorrectionError::InvalidParameter(m)
            | CorrectionError::Archive(m)
            | CorrectionError::UnusableGrid(m) => assert!(text.contains(m.as_str()), "{name}: {text:?}"),
            CorrectionError::LengthMismatch { expected, found } => {
                assert!(text.contains(&expected.to_string()) && text.contains(&found.to_string()), "{text:?}");
            }
            CorrectionError::InverseNotPrepared => assert!(text.contains("prepare_inverse"), "{text:?}"),
            // the enum is `#[non_exhaustive]`, so a test outside the crate needs this arm; the exhaustive check lives in the unit test of `src/error.rs`
            _ => panic!("{name}: a variant this test does not cover: {e:?}"),
        }
    }
}

#[test]
fn the_messages_of_different_variants_are_distinguishable() {
    let texts: Vec<String> = one_of_each().into_iter().map(|(_, e)| e.to_string()).collect();
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn the_error_is_a_well_behaved_std_error() {
    for (_, e) in one_of_each() {
        let cloned = e.clone();
        assert_eq!(cloned, e);
        assert!(!format!("{e:?}").is_empty());
        let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(e.clone());
        assert_eq!(boxed.to_string(), e.to_string());
        let as_string: String = e.clone().into();
        assert_eq!(as_string, e.to_string());
    }
    assert_ne!(CorrectionError::InverseNotPrepared, CorrectionError::LengthMismatch { expected: 1, found: 2 });
    assert_ne!(CorrectionError::InvalidGrid("a".into()), CorrectionError::InvalidGrid("b".into()));
}

#[test]
fn the_question_mark_operator_converts_to_string_errors() {
    fn run() -> Result<(), String> {
        StreamDepth::native(0, 20).validate()?;
        Ok(())
    }
    let err = run().expect_err("a zero bit resolution is invalid");
    assert!(err.contains("bit resolution"), "{err}");
}

const HOSTILE_FLOATS: [f64; 14] = [
    0.0,
    -0.0,
    1.0,
    -1.0,
    250.0,
    0.5,
    1e-300,
    -1e-300,
    1e300,
    -1e300,
    f64::NAN,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::MAX,
];
/// Values a sane caller might use. Mixed in so many cases get past validation.
const FRIENDLY_FLOATS: [f64; 10] = [0.0, 1.0, 5.0, 20.0, 40.0, 50.0, 250.0, 500.0, -87.5, 12.5];

fn pick<T: Copy>(rng: &mut Rng, pool: &[T]) -> T {
    pool[rng.below(pool.len())]
}

/// 60% friendly, 40% hostile.
fn float(rng: &mut Rng) -> f64 {
    if rng.below(10) < 6 {
        pick(rng, &FRIENDLY_FLOATS)
    } else {
        pick(rng, &HOSTILE_FLOATS)
    }
}

/// Run `case` for each seed; fail listing every seed that panicked.
///
/// Set `TMSFC_FUZZ_SEED=<n>` to run only that seed, unprotected, so the panic and
/// its backtrace are shown; `fuzz_debug()` then also turns on case printing.
fn expect_no_panics(name: &str, n: usize, case: impl Fn(&mut Rng)) {
    if let Some(seed) = std::env::var("TMSFC_FUZZ_SEED").ok().and_then(|s| s.parse::<u64>().ok()) {
        case(&mut Rng::new(0xC0FF_EE00 + seed));
        return;
    }
    let mut failures = Vec::new();
    for seed in 0..n as u64 {
        let mut rng = Rng::new(0xC0FF_EE00 + seed);
        if catch_unwind(AssertUnwindSafe(|| case(&mut rng))).is_err() {
            failures.push(format!("seed {seed}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{name}: {} of {n} cases panicked ({}). Re-run one with TMSFC_FUZZ_SEED=<n>.",
        failures.len(),
        failures.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
    );
}

fn fuzz_debug() -> bool {
    std::env::var_os("TMSFC_FUZZ_SEED").is_some()
}

/// `at_least` is a floor on how many of `n` cases must reach the deep path.
fn assert_reached(what: &str, reached: &AtomicUsize, at_least: usize, n: usize) {
    if fuzz_debug() {
        return; // a single replayed seed cannot meet a coverage floor
    }
    let got = reached.load(Relaxed);
    assert!(got >= at_least, "{what}: only {got} of {n} cases got past validation (need {at_least}); the fuzz is too shallow");
}

#[test]
fn fuzz_raw_grids_never_panic_in_the_sanitiser() {
    let (repaired, rejected) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let n = 3000;
    expect_no_panics("sanitize", n, |rng| {
        let (rows, cols) = (rng.below(8), rng.below(8));
        let cell = |rng: &mut Rng| {
            if rng.below(4) == 0 {
                pick(rng, &HOSTILE_FLOATS)
            } else {
                rng.range(-10.0, 10.0)
            }
        };
        let mk = |rng: &mut Rng, rows: usize, cols: usize| -> Vec<Vec<f64>> {
            (0..rows).map(|_| (0..cols).map(|_| cell(rng)).collect()).collect()
        };
        // occasionally ragged or mismatched
        let skew = rng.below(8) == 0;
        let g = RawGrid {
            forward_x: mk(rng, rows, cols),
            forward_y: mk(rng, rows + usize::from(skew), cols),
            inverse_x: mk(rng, rows, cols),
            inverse_y: mk(rng, rows, cols + usize::from(skew)),
            x_min: float(rng),
            x_max: float(rng),
            y_min: float(rng),
            y_max: float(rng),
        };
        match sanitize_grid(g) {
            Ok(out) => {
                repaired.fetch_add(1, Relaxed);
                assert!(out.forward_x.iter().chain(&out.forward_y).flatten().all(|v| v.is_finite()));
            }
            Err(_) => {
                rejected.fetch_add(1, Relaxed);
            }
        }
    });
    assert_reached("grids repaired", &repaired, 20, n);
    assert_reached("grids rejected", &rejected, 20, n);
}
