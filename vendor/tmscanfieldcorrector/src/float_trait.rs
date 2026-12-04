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

use num_traits;
use std::fmt;
use std::iter::Sum;

/// Floating-point trait that unifies f32 and f64 for generic code.
pub trait Float:
    num_traits::Float
    + Copy
    + Default
    + Send
    + Sync
    + fmt::Debug
    + fmt::Display
    + Sum
    + std::ops::AddAssign
    + std::ops::SubAssign
    + std::ops::MulAssign
    + std::ops::DivAssign
    + 'static
{
    fn from_f64(v: f64) -> Self;
    fn from_usize(v: usize) -> Self;
    fn to_f64(self) -> f64;
}

impl Float for f32 {
    #[inline]
    fn from_f64(v: f64) -> Self {
        v as f32
    }
    #[inline]
    fn from_usize(v: usize) -> Self {
        v as f32
    }
    #[inline]
    fn to_f64(self) -> f64 {
        self as f64
    }
}

impl Float for f64 {
    #[inline]
    fn from_f64(v: f64) -> Self {
        v
    }
    #[inline]
    fn from_usize(v: usize) -> Self {
        v as f64
    }
    #[inline]
    fn to_f64(self) -> f64 {
        self
    }
}

// --- Sealed trait for ValidRangeDim ---

mod sealed {
    pub trait Sealed {}
}

/// Marker trait constraining the range dimension to 2 or 3.
pub trait ValidRangeDim: sealed::Sealed + Copy + Clone + Send + Sync + 'static {
    const DIM: usize;
}

#[derive(Debug, Clone, Copy)]
pub struct Dim2;
#[derive(Debug, Clone, Copy)]
pub struct Dim3;

impl sealed::Sealed for Dim2 {}
impl sealed::Sealed for Dim3 {}

impl ValidRangeDim for Dim2 {
    const DIM: usize = 2;
}
impl ValidRangeDim for Dim3 {
    const DIM: usize = 3;
}
