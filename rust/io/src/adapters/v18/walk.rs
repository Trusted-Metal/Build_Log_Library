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

//! How V18 reads its metadata for the toolkit's lazy source: the build's own level with the ids of its layers, one layer by itself, and every layer. Each is the reader that the whole
//! walk uses ([`super::read`], [`super::layers`]), called for what is asked and nothing more.

use build_log_model::{BuildMeta, BuildOverview, Error, ErrorKind, LayerDetail, LayerId};
use hdf5::Group;
use std::collections::BTreeSet;

use super::{layers, read};
use crate::toolkit::meta::Walk;

/// The reader of a V18 mount: the mount, and the ids of its layers, listed once when the file is opened.
pub struct V18Walk {
    mount: Group,
    ids: BTreeSet<LayerId>,
}

impl V18Walk {
    /// Lists the layers of the mount (one listing, no layer opened).
    pub fn open(mount: &Group) -> Result<V18Walk, Error> {
        Ok(V18Walk {
            mount: mount.clone(),
            ids: layers::layer_ids(mount)?,
        })
    }
}

impl Walk for V18Walk {
    fn overview(&self) -> Result<BuildOverview, Error> {
        read::read_overview(&self.mount, self.ids.iter().copied().collect())
    }

    fn layer(&self, id: LayerId) -> Result<LayerDetail, Error> {
        if !self.ids.contains(&id) {
            return Err(Error::new(ErrorKind::InvalidIndex {
                what: "a layer that the build does not hold".to_string(),
            }));
        }
        layers::read_layer_detail(&self.mount, id)
    }

    fn full(&self) -> Result<BuildMeta, Error> {
        read::read_build(&self.mount)
    }
}
