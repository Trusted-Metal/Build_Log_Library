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

//! The layers of a V17 build (IP-13 phase 13C).
//!
//! * **A layer's id is the number in its group's name**, and the ids may have gaps: the special-layer miniature holds layers 1964 to 1967 and 2006 to 2008 of a
//!   build that declares 2,110. Declared and present are counted separately; neither is derived from the other.
//! * **Times are the integers as written**, in no unit: the files do not state one, and tauri's own releases differ (decision D02-19).
//! * **A layer has two thicknesses, the actual and the commanded, and each is reported on its own.** A value that V17 writes when it does not know (`0.0`) is
//!   not a thickness: the field stays empty and the origin of that thickness keeps the raw value (decision J4). An attribute the file does not have says
//!   nothing at all.
//! * **Every other attribute of a layer's group is kept in the layer's `extra`**, and so is every child of it that is neither a laser's group, an image group nor the
//!   events (phases 13D, 13F and 13K); the lasers are read by [`super::lasers`], the camera images by [`super::images`] and the OPC UA events by [`super::events`]. A child of the layers' group that is not named for a layer is kept in the build's `extra`.

use std::collections::BTreeMap;

use build_log_model::{
    BuildMeta, Error, ErrorKind, LayerDetail, LayerId, LayerMeta, Location, TimeValue,
};
use hdf5::Group;

use super::events::Events;
use super::images::Images;
use super::lasers;
use super::layout;
use crate::hdf5::{from_binding, keep_group_remainder, keep_other_attributes, keep_other_nodes};
use crate::toolkit::lasers::LaserCollector;
use crate::toolkit::values::{optional_float, optional_integer};

/// What V17 writes for a thickness it does not know (decision J4). A thickness of `1.0` is a real one in V17.
const THICKNESS_PLACEHOLDERS: [f64; 1] = [0.0];

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

/// The id of the layer that a group name stands for: the layer prefix and nothing but digits after it. `None` for any other name, and an error for digits that
/// do not fit a layer id.
fn layer_id_of(name: &str) -> Result<Option<LayerId>, Error> {
    let Some(digits) = name.strip_prefix(layout::LAYER_PREFIX) else {
        return Ok(None);
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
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

/// Reads the layers that the mount holds into `build`, and the events inside them. A mount without its layers' group is `Corrupt`.
pub fn read_layers(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    let mut events = Events::new();
    read_layers_with(mount, build, &mut events)?;
    events.finish(build);
    Ok(())
}

/// The same, collecting the events into `events`, so that the caller can add the events that no layer owns before they are added to the build.
pub fn read_layers_with(
    mount: &Group,
    build: &mut BuildMeta,
    events: &mut Events,
) -> Result<(), Error> {
    if !mount.link_exists(layout::MONITORING_DATA) {
        return Err(corrupt(format!(
            "the build has no `{}` group, which holds its layers",
            layout::MONITORING_DATA
        )));
    }
    let monitoring = mount
        .group(layout::MONITORING_DATA)
        .map_err(|e| from_binding("opening the group of the layers", e))?;
    let names = monitoring
        .member_names()
        .map_err(|e| from_binding("listing the layers", e))?;
    let mut lasers = lasers::collector(mount);
    let mut images = Images::new();
    let mut layer_names: Vec<&str> = Vec::new();
    for name in &names {
        let Some(id) = layer_id_of(name)? else {
            continue;
        };
        layer_names.push(name);
        let located = |error: Error| {
            error.at(Location::new()
                .with_layer(id)
                .with_operation("reading a layer"))
        };
        let layer = read_one(&monitoring, name, id, &mut lasers, &mut images, events)?;
        if build.layers.insert(id, layer).is_some() {
            return Err(located(corrupt(format!(
                "two groups are named for the layer {id}"
            ))));
        }
    }
    lasers.finish(build);
    images.finish(build);
    // what the layers' group holds besides the layers: its own attributes and the children that are not named for a layer
    keep_group_remainder(
        &monitoring,
        &layer_names,
        &[],
        &[layout::MONITORING_DATA.to_string()],
        &mut build.extra,
    )
}

/// One layer as the whole walk reads it: the layer's group, its own attributes, its lasers, its images and its events (into the collectors that the caller keeps), and,
/// in `extra`, whatever else the group holds. **The whole walk and the read of one layer both use this**, so a layer is read the same way by either.
fn read_one(
    monitoring: &Group,
    name: &str,
    id: LayerId,
    lasers: &mut LaserCollector,
    images: &mut Images,
    events: &mut Events,
) -> Result<LayerMeta, Error> {
    let located = |error: Error| {
        error.at(Location::new()
            .with_layer(id)
            .with_operation("reading a layer"))
    };
    let group = monitoring
        .group(name)
        .map_err(|e| located(from_binding("opening a layer", e)))?;
    let mut layer = read_layer(&group, id).map_err(located)?;
    // the children of the layer that are typed: the lasers and the images. Whatever else the layer holds is kept.
    let mut typed = lasers.read_layer(&group, &mut layer).map_err(located)?;
    typed.extend(images.read_layer(&group, &mut layer).map_err(located)?);
    typed.extend(events.read_layer(&group, &mut layer).map_err(located)?);
    let typed: Vec<&str> = typed.iter().map(String::as_str).collect();
    keep_other_nodes(&group, &typed, &[], &mut layer.extra).map_err(located)?;
    Ok(layer)
}

/// The layers that the mount holds, by id, with the name of each one's group (IP-26 phase 26K): one listing of the layers' group, and no layer is opened. A mount without
/// its layers' group is `Corrupt`, and so are two groups named for one layer.
pub fn layer_names(mount: &Group) -> Result<BTreeMap<LayerId, String>, Error> {
    if !mount.link_exists(layout::MONITORING_DATA) {
        return Err(corrupt(format!(
            "the build has no `{}` group, which holds its layers",
            layout::MONITORING_DATA
        )));
    }
    let monitoring = mount
        .group(layout::MONITORING_DATA)
        .map_err(|e| from_binding("opening the group of the layers", e))?;
    let names = monitoring
        .member_names()
        .map_err(|e| from_binding("listing the layers", e))?;
    let mut found = BTreeMap::new();
    for name in names {
        let Some(id) = layer_id_of(&name)? else {
            continue;
        };
        if found.insert(id, name).is_some() {
            return Err(
                corrupt(format!("two groups are named for the layer {id}")).at(Location::new()
                    .with_layer(id)
                    .with_operation("reading a layer")),
            );
        }
    }
    Ok(found)
}

/// One layer by itself (IP-26 phase 26K): what the whole walk reads for it, with collectors of its own, so that nothing of another layer is read. `name` is the name of
/// the layer's group, from [`layer_names`].
pub fn read_layer_detail(mount: &Group, id: LayerId, name: &str) -> Result<LayerDetail, Error> {
    let monitoring = mount
        .group(layout::MONITORING_DATA)
        .map_err(|e| from_binding("opening the group of the layers", e))?;
    let mut lasers = lasers::collector(mount);
    let mut images = Images::new();
    let mut events = Events::new();
    let layer = read_one(&monitoring, name, id, &mut lasers, &mut images, &mut events)?;
    Ok(LayerDetail::new(layer, lasers.into_layer_parts(id)))
}

/// One layer: its times, its two thicknesses and, in `extra`, what else its group holds.
fn read_layer(group: &Group, id: LayerId) -> Result<LayerMeta, Error> {
    let mut layer = LayerMeta::new(id);
    layer.start = optional_integer(group, layout::START_LAYER_TIME)?
        .map(|value| TimeValue::from_file(value, None));
    layer.end = optional_integer(group, layout::END_LAYER_TIME)?
        .map(|value| TimeValue::from_file(value, None));
    if let Some(value) = optional_float(group, layout::ACTUAL_LAYER_THICKNESS)? {
        layer.set_actual_thickness_from_file(value, None, &THICKNESS_PLACEHOLDERS);
    }
    if let Some(value) = optional_float(group, layout::COMMANDED_LAYER_THICKNESS)? {
        layer.set_commanded_thickness_from_file(value, None, &THICKNESS_PLACEHOLDERS);
    }
    keep_other_attributes(group, &layout::TYPED_ON_A_LAYER, &mut layer.extra)?;
    Ok(layer)
}
