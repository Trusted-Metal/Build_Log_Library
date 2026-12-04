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

//! The layers of a V18 build.
//!
//! * **A layer is an id, and the ids may have gaps.** The layers of a build are those that any laser recorded (a laser's group `Layer_M` in `Monitoring_Data`). A sensor's records are
//!   labelled with a layer, and the label of one that is not among these says nothing about the layer list: it is a record of a layer the build does not otherwise hold.
//! * **Layer 0 is not a layer.** It is the label of the records of before the build, and the Model's bucket that no layer owns.
//! * **A layer has no times of its own in the file yet.** Its lasers have theirs (their windows); the layer's `start` and `end` stay empty rather than take one laser's window for
//!   the layer's.
//! * **What a layer holds is its lasers' groups**, read by the toolkit's laser reader (`lasers_group`); the sensors are the build's, not the layer's.

use std::collections::BTreeSet;

use build_log_model::{BuildMeta, Error, ErrorKind, LayerDetail, LayerId, LayerMeta, Location};
use hdf5::Group;

use super::lasers;
use super::layout;
use crate::hdf5::from_binding;

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

/// Whether a name under the lasers is a laser's: the laser prefix and a nonempty run of ASCII digits after it, as the collector reads it. `Laser_Summary` is not a laser, and is kept as
/// what it is.
pub(super) fn is_laser_name(name: &str) -> bool {
    name.strip_prefix(layout::LASER_PREFIX)
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// The id of the layer that a group name stands for: the layer prefix and the id's digits, **spelled as the writer spells them** (no leading zero), and nothing else. `None` for any other
/// name, `Layer_00001` included: the lookup of a layer's group is by the id, so a name that the id does not give back would be listed as a layer and read as an empty one. Such a group is
/// not a layer here; it is kept as it is, with what it holds.
pub(super) fn layer_id_of(name: &str) -> Result<Option<LayerId>, Error> {
    let Some(digits) = name.strip_prefix(layout::LAYER_PREFIX) else {
        return Ok(None);
    };
    if digits.is_empty()
        || !digits.chars().all(|c| c.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return Ok(None);
    }
    digits
        .parse::<u32>()
        .map(|n| Some(LayerId(n)))
        .map_err(|_| {
            Error::new(ErrorKind::OutOfWidth {
                value: digits.to_string(),
                stored_as: "a layer id (a 32-bit unsigned number)".to_string(),
            })
        })
}

/// The group of the lasers, if the build has one: a build of sensors alone has none.
pub(super) fn lasers_group(mount: &Group) -> Result<Option<Group>, Error> {
    if !mount.link_exists(layout::LASERS) {
        return Ok(None);
    }
    mount
        .group(layout::LASERS)
        .map(Some)
        .map_err(|e| from_binding("opening the group of the lasers", e))
}

/// The layers that the mount holds, by id: one listing of each laser's layers. No layer is opened.
pub fn layer_ids(mount: &Group) -> Result<BTreeSet<LayerId>, Error> {
    let mut found = BTreeSet::new();
    if let Some(lasers) = lasers_group(mount)? {
        for laser in lasers
            .member_names()
            .map_err(|e| from_binding("listing the lasers", e))?
        {
            if !is_laser_name(&laser) {
                continue;
            }
            let group = lasers
                .group(&laser)
                .map_err(|e| from_binding("opening a laser", e))?;
            if !group.link_exists(layout::MONITORING_DATA) {
                continue;
            }
            let layers = group
                .group(layout::MONITORING_DATA)
                .map_err(|e| from_binding("opening the layers of a laser", e))?;
            for name in layers
                .member_names()
                .map_err(|e| from_binding("listing the layers of a laser", e))?
            {
                if let Some(id) = layer_id_of(&name)? {
                    found.insert(id);
                }
            }
        }
    }
    Ok(found)
}

/// One layer by itself: its lasers, read by the toolkit from the laser groups that name it.
pub fn read_layer_detail(mount: &Group, id: LayerId) -> Result<LayerDetail, Error> {
    let located = |error: Error| {
        error.at(Location::new()
            .with_layer(id)
            .with_operation("reading a layer"))
    };
    let mut collector = lasers::collector(mount);
    let mut layer = LayerMeta::new(id);
    if let Some(group) = lasers_group(mount).map_err(located)? {
        collector
            .read_layer_across(&group, &mut layer)
            .map_err(located)?;
    }
    Ok(LayerDetail::new(layer, collector.into_layer_parts(id)))
}

/// Every layer of the build, with its lasers, into `build`.
pub fn read_layers(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    let mut collector = lasers::collector(mount);
    let group = lasers_group(mount)?;
    for id in layer_ids(mount)? {
        let located = |error: Error| {
            error.at(Location::new()
                .with_layer(id)
                .with_operation("reading a layer"))
        };
        let mut layer = LayerMeta::new(id);
        if let Some(group) = &group {
            collector
                .read_layer_across(group, &mut layer)
                .map_err(located)?;
        }
        if build.layers.insert(id, layer).is_some() {
            return Err(located(corrupt(format!(
                "two groups are named for the layer {id}"
            ))));
        }
    }
    collector.finish(build);
    Ok(())
}
