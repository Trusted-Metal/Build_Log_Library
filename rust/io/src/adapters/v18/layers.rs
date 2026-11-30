//! The layers of a V18 build.
//!
//! * **A layer is an id, and the ids may have gaps.** The layers of a build are those that any laser recorded (a laser's group `Layer_M` in `Monitoring_Data`) and those that
//!   the two clocks were read for at the start (`Clock_Offsets`), so a layer in which no laser fired is still a layer. A sensor's records are labelled with a layer, and the label
//!   of one that is not among these says nothing about the layer list: it is a record of a layer the build does not otherwise hold.
//! * **Layer 0 is not a layer.** It is the label of the records of before the build, and the Model's bucket that no layer owns.
//! * **A layer has no times of its own in the file yet.** Its lasers have theirs (their windows), and the clocks' readings at its start are `Clock_Offsets`, which the Model has no
//!   place for; the layer's `start` and `end` stay empty rather than take one laser's window for the layer's.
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

/// The id of the layer that a group name stands for: the layer prefix and nothing but digits after it. `None` for any other name.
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

/// The layers that the mount holds, by id: one listing of each laser's layers and one read of the clocks. No layer is opened.
pub fn layer_ids(mount: &Group) -> Result<BTreeSet<LayerId>, Error> {
    let mut found = BTreeSet::new();
    if let Some(lasers) = lasers_group(mount)? {
        for laser in lasers
            .member_names()
            .map_err(|e| from_binding("listing the lasers", e))?
        {
            if !laser.starts_with(layout::LASER_PREFIX) {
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
    if mount.link_exists(layout::CLOCK_OFFSETS) {
        let clocks = mount
            .group(layout::CLOCK_OFFSETS)
            .map_err(|e| from_binding("opening the clock readings", e))?;
        if clocks.link_exists(layout::CLOCK_LAYER) {
            let ids = clocks
                .dataset(layout::CLOCK_LAYER)
                .and_then(|d| d.read_raw::<u32>())
                .map_err(|e| from_binding("reading the layers of the clock readings", e))?;
            found.extend(
                ids.into_iter()
                    .filter(|id| *id != layout::NO_LAYER)
                    .map(LayerId),
            );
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
