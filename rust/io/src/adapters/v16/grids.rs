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

//! Where the correction grids of V16 are stored (IP-24 phase 24B, task T24.2; decision D24-11): the one thing of the **locator** that is V16's, the group that holds a laser's grids. The toolkit finds the
//! dataset ([`crate::toolkit::grids`], which two versions use, decision D12-12) and the engine reads it (`crate::columns::read_grid`).
//!
//! * **A grid belongs to the laser's own group** below the calibration: `Laser_Calibration_N` is laser N's, and V16 has no optical train. The grid is a dataset of that group, by the name its descriptor gives.
//!
//! Every name comes from [`super::layout`].

use super::layout;
use crate::toolkit::grids::GridHome;

/// Where V16 keeps the grids of a laser.
pub(super) const GRID_HOME: GridHome = GridHome {
    calibration: layout::CALIBRATION_DATA,
    home_prefix: layout::CALIBRATION_PREFIX,
};
