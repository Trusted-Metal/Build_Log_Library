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

use std::fmt;

/// Every way a correction operation that validates its input can fail.
///
/// A function that returns this type says so. Not every public function of the
/// crate validates its input: one that does not can still panic on bad input.
///
/// The enum is `#[non_exhaustive]`: a variant can be added later without breaking
/// a caller, so match on it with a wildcard arm.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CorrectionError {
    /// A correction grid has a bad shape, non-finite boundary samples, a
    /// non-orthogonal layout or non-monotonic values.
    InvalidGrid(String),
    /// A scalar parameter is out of range (bit resolution, field size,
    /// inverse-grid scale, ...).
    InvalidParameter(String),
    /// A correction ZIP archive could not be read or parsed.
    Archive(String),
    /// A grid is unusable even after sanitising (all NaN, no finite interior,
    /// isolated NaN regions with no finite neighbours).
    UnusableGrid(String),
    /// The cached inverse grid was requested before
    /// `ScanFieldCorrector::prepare_inverse`.
    InverseNotPrepared,
    /// Paired X/Y (or X/Y/Z) input slices have different lengths.
    LengthMismatch { expected: usize, found: usize },
}

impl fmt::Display for CorrectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGrid(m) => write!(f, "invalid correction grid: {m}"),
            Self::InvalidParameter(m) => write!(f, "invalid parameter: {m}"),
            Self::Archive(m) => write!(f, "correction archive error: {m}"),
            Self::UnusableGrid(m) => write!(f, "unusable correction grid: {m}"),
            Self::InverseNotPrepared => {
                write!(f, "inverse grid not prepared; call prepare_inverse() first")
            }
            Self::LengthMismatch { expected, found } => {
                write!(f, "input length mismatch: expected {expected}, found {found}")
            }
        }
    }
}

impl std::error::Error for CorrectionError {}

impl From<CorrectionError> for String {
    fn from(e: CorrectionError) -> Self {
        e.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inside the crate `#[non_exhaustive]` does not apply, so the compiler checks this match: adding a variant to `CorrectionError` fails to compile here until the variant is
    /// named (and so, by `every_variant_is_listed`, covered). A test outside the crate cannot match exhaustively.
    fn name_of(e: &CorrectionError) -> &'static str {
        match e {
            CorrectionError::InvalidGrid(_) => "InvalidGrid",
            CorrectionError::InvalidParameter(_) => "InvalidParameter",
            CorrectionError::Archive(_) => "Archive",
            CorrectionError::UnusableGrid(_) => "UnusableGrid",
            CorrectionError::InverseNotPrepared => "InverseNotPrepared",
            CorrectionError::LengthMismatch { .. } => "LengthMismatch",
        }
    }

    #[test]
    fn every_variant_is_listed() {
        let all = [
            CorrectionError::InvalidGrid(String::new()),
            CorrectionError::InvalidParameter(String::new()),
            CorrectionError::Archive(String::new()),
            CorrectionError::UnusableGrid(String::new()),
            CorrectionError::InverseNotPrepared,
            CorrectionError::LengthMismatch { expected: 0, found: 0 },
        ];
        let names: std::collections::BTreeSet<_> = all.iter().map(name_of).collect();
        assert_eq!(names.len(), all.len(), "each variant has its own name");
    }
}
