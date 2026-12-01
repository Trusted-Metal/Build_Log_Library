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

// All of the crate's `unsafe` code is in `ffi.rs`. Without the `ffi` feature the compiler forbids `unsafe` anywhere, so a build with default features off (the
// Build Log Library's) cannot contain any.
#![cfg_attr(not(feature = "ffi"), forbid(unsafe_code))]

pub mod bits;
pub mod error;
pub mod float_trait;
pub mod fp_array;
pub mod grid;
pub mod interpolate;
pub mod grid_kdtree;
pub mod sanitize;
pub mod sfcorr;
pub mod gsfcorr;
#[cfg(feature = "zip")]
pub mod correction_zip_parser;
#[cfg(feature = "ffi")]
pub mod ffi;

pub use bits::StreamDepth;
pub use error::CorrectionError;
pub use sanitize::{sanitize_grid, RawGrid, SanitizedGrid};
pub use float_trait::{Float, ValidRangeDim, Dim2, Dim3};
pub use grid::{Grid, Limits};
pub use sfcorr::{MmFrame, GalvoCharacteristics, ScanFieldCorrector};
pub use gsfcorr::Geometric3axisCorrector;

/// The domain (lookup) dimensionality -- always 2.
pub const LOOKUPDIM: usize = 2;
