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

use crate::float_trait::Float;
use std::ops::{Add, Sub, Mul, Div, Neg, AddAssign, SubAssign, MulAssign, DivAssign, Index, IndexMut};

/// Fixed-size floating-point array with element-wise and scalar arithmetic.
/// Mirrors the C++ `fp_array<T, N>`.
#[derive(Debug, Clone, Copy)]
pub struct FpArray<T: Float, const N: usize> {
    pub data: [T; N],
}

impl<T: Float, const N: usize> FpArray<T, N> {
    pub fn new(data: [T; N]) -> Self {
        Self { data }
    }

    pub fn zero() -> Self {
        Self {
            data: [T::zero(); N],
        }
    }
}

impl<T: Float, const N: usize> Default for FpArray<T, N> {
    fn default() -> Self {
        Self::zero()
    }
}

impl<T: Float, const N: usize> From<[T; N]> for FpArray<T, N> {
    fn from(data: [T; N]) -> Self {
        Self { data }
    }
}

impl<T: Float, const N: usize> From<FpArray<T, N>> for [T; N] {
    fn from(a: FpArray<T, N>) -> [T; N] {
        a.data
    }
}

impl<T: Float, const N: usize> Index<usize> for FpArray<T, N> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        &self.data[i]
    }
}

impl<T: Float, const N: usize> IndexMut<usize> for FpArray<T, N> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        &mut self.data[i]
    }
}

// --- Element-wise array * array ---

impl<T: Float, const N: usize> Add for FpArray<T, N> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] += rhs.data[i];
        }
        out
    }
}

impl<T: Float, const N: usize> Sub for FpArray<T, N> {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] -= rhs.data[i];
        }
        out
    }
}

impl<T: Float, const N: usize> Mul for FpArray<T, N> {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] *= rhs.data[i];
        }
        out
    }
}

impl<T: Float, const N: usize> Div for FpArray<T, N> {
    type Output = Self;
    fn div(self, rhs: Self) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] /= rhs.data[i];
        }
        out
    }
}

impl<T: Float, const N: usize> Neg for FpArray<T, N> {
    type Output = Self;
    fn neg(self) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] = T::zero() - out.data[i];
        }
        out
    }
}

// --- Compound assignment: array *= array ---

impl<T: Float, const N: usize> AddAssign for FpArray<T, N> {
    fn add_assign(&mut self, rhs: Self) {
        for i in 0..N {
            self.data[i] = self.data[i] + rhs.data[i];
        }
    }
}

impl<T: Float, const N: usize> SubAssign for FpArray<T, N> {
    fn sub_assign(&mut self, rhs: Self) {
        for i in 0..N {
            self.data[i] = self.data[i] - rhs.data[i];
        }
    }
}

impl<T: Float, const N: usize> MulAssign for FpArray<T, N> {
    fn mul_assign(&mut self, rhs: Self) {
        for i in 0..N {
            self.data[i] = self.data[i] * rhs.data[i];
        }
    }
}

impl<T: Float, const N: usize> DivAssign for FpArray<T, N> {
    fn div_assign(&mut self, rhs: Self) {
        for i in 0..N {
            self.data[i] = self.data[i] / rhs.data[i];
        }
    }
}

// --- Scalar operations ---

impl<T: Float, const N: usize> FpArray<T, N> {
    pub fn add_scalar(self, s: T) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] += s;
        }
        out
    }

    pub fn sub_scalar(self, s: T) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] -= s;
        }
        out
    }

    pub fn mul_scalar(self, s: T) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] *= s;
        }
        out
    }

    pub fn div_scalar(self, s: T) -> Self {
        let mut out = self;
        for i in 0..N {
            out.data[i] /= s;
        }
        out
    }

    pub fn scalar_sub(s: T, a: Self) -> Self {
        let mut out = a;
        for i in 0..N {
            out.data[i] = s - out.data[i];
        }
        out
    }

    pub fn scalar_div(s: T, a: &Self) -> Self {
        let mut out = Self::zero();
        for i in 0..N {
            out.data[i] = s / a.data[i];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_ops() {
        let a = FpArray::new([1.0_f64, 2.0, 3.0]);
        let b = FpArray::new([4.0, 5.0, 6.0]);
        let c = a + b;
        assert_eq!(c.data, [5.0, 7.0, 9.0]);

        let d = a - b;
        assert_eq!(d.data, [-3.0, -3.0, -3.0]);

        let e = a.mul_scalar(2.0);
        assert_eq!(e.data, [2.0, 4.0, 6.0]);
    }
}
