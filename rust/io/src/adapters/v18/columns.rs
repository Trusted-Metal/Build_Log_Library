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

//! Where the samples of V18 are stored: the **locator** that the column engine asks.
//!
//! The engine (`crate::columns`) knows the rules for every version, and the toolkit ([`crate::toolkit::columns`]) finds a laser's channel for a version laid out as a
//! [`LaserLayout`] says; this file only holds what is V18's: its layout ([`super::lasers`]) and the mount that the locator asks. **A column in the delta coding** (the coordinates, F33) is
//! stored as `uint32` and is read as the `int32` it stands for: the engine decodes it, and the cache keeps the decoded blocks.

use std::sync::Arc;

use build_log_model::{BuildMeta, ColumnRequest, Error};
use hdf5::Group;

use super::lasers::laser_layout;
use super::KEY;
use crate::columns::{Located, Locator};
use crate::toolkit::columns::locate;
use crate::toolkit::lasers::LaserLayout;
use crate::toolkit::meta::Meta;

/// Finds the datasets of the columns of a V18 build: its metadata says what is recorded, and its mount says where.
pub struct V18Locator {
    meta: Arc<Meta>,
    pub(super) mount: Group,
    layout: LaserLayout,
}

impl V18Locator {
    /// A locator for a build that is already whole.
    pub fn new(build: Arc<BuildMeta>, mount: Group) -> Self {
        V18Locator::with_meta(Meta::eager(build), mount)
    }

    /// A locator that shares the metadata of its source: a request for a column asks it for the layer it names and no other.
    pub fn with_meta(meta: Arc<Meta>, mount: Group) -> Self {
        V18Locator {
            meta,
            mount,
            layout: laser_layout(),
        }
    }
}

impl Locator for V18Locator {
    fn version(&self) -> &str {
        KEY
    }

    fn locate(&self, request: &ColumnRequest) -> Result<Located, Error> {
        let layer = self.meta.layer(request.layer)?;
        locate(layer.as_deref(), &self.mount, &self.layout, request)
    }
}
