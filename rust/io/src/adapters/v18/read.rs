//! Reading a V18 build into the Model (IP-05). The **build level**: the identity, the declared layer count, the layer thickness, how the build ended, and the lasers that it
//! names. The layers ([`super::layers`]) and the sensors ([`super::events`]) are read with the whole build; what the file holds that the Model has no place for (the clock readings, the
//! image index, the loss events, a laser's own non-sample groups, an attribute nobody typed) is kept in `extra` and never dropped.
//!
//! Every path is relative to the mount (decision D04-9), and every name comes from [`super::layout`].

use build_log_model::{
    BuildIdentity, BuildMeta, BuildOverview, Error, LaserKey, LaserMeta, LayerId, Outcome, Quantity,
};
use hdf5::Group;

use super::events;
use super::layers;
use super::layout;
use crate::hdf5::{from_binding, keep_group_remainder, keep_other_attributes, keep_other_nodes};
use crate::toolkit::values::{optional_float, optional_integer, optional_text};

/// The build's own level, with no layer and no sensor: the identity, the declared layer count, the layer thickness, how the build ended, and what the mount holds that is not
/// typed. **The whole walk and the overview both start from this.**
fn read_build_level(mount: &Group) -> Result<BuildMeta, Error> {
    let identity = BuildIdentity {
        build_id: optional_text(mount, layout::BUILD_ID)?,
        date: optional_text(mount, layout::DATE)?,
        username: optional_text(mount, layout::USERNAME)?,
        alloy: optional_text(mount, layout::ALLOY)?,
        part_count: optional_integer(mount, layout::NUMBER_OF_PARTS)?,
        project_id: optional_text(mount, layout::PROJECT_ID)?,
        source_mcf_name: optional_text(mount, layout::SOURCE_MCF_NAME)?,
        source_mcf_hash: optional_text(mount, layout::SOURCE_MCF_HASH)?,
    };
    let mut build = BuildMeta::new(identity);
    build.layers_declared = optional_integer(mount, layout::LAYER_QUANTITY)?;
    let units = optional_text(mount, layout::LAYER_THICKNESS_UNITS)?;
    build.layer_thickness = optional_float(mount, layout::LAYER_THICKNESS)?
        .map(|value| Quantity::from_file(value, units.as_deref()));
    // how the build ended, as the file says it: a flag that is 1 only when the build was marked finished. A file with no flag has no outcome, and a build that says 0 is not
    // complete: it must never read as if it were.
    build.quality.outcome = match optional_integer(mount, layout::BUILD_COMPLETE)? {
        None => Outcome::NotRecorded,
        Some(1) => Outcome::Complete,
        Some(0) => Outcome::InProgress,
        Some(other) => Outcome::Other(other.to_string()),
    };
    keep_other_attributes(mount, &layout::TYPED_ON_THE_MOUNT, &mut build.extra)?;
    Ok(build)
}

/// The lasers that the build names, each as a laser with no channel yet (the channels come with the layers).
fn add_lasers(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    let Some(group) = layers::lasers_group(mount)? else {
        return Ok(());
    };
    let mut names = group
        .member_names()
        .map_err(|e| from_binding("listing the lasers", e))?;
    names.sort();
    for name in names {
        let Some(digits) = name.strip_prefix(layout::LASER_PREFIX) else {
            continue;
        };
        let Ok(number) = digits.parse::<u32>() else {
            continue;
        };
        if build.laser(&LaserKey::new(&name, number)).is_none() {
            build.add_laser(LaserMeta::new(LaserKey::new(&name, number)));
        }
    }
    Ok(())
}

/// The overview of the build whose data is under `mount`: its own level, the ids of its layers and the lasers that it names. **It reads no layer.**
pub fn read_overview(mount: &Group, layers: Vec<LayerId>) -> Result<BuildOverview, Error> {
    let mut level = read_build_level(mount)?;
    add_lasers(mount, &mut level)?;
    Ok(BuildOverview::from_level(&level, layers))
}

/// The whole build whose data is under `mount`: its own level, and every layer, laser, channel and sensor.
pub fn read_build(mount: &Group) -> Result<BuildMeta, Error> {
    let mut build = read_build_level(mount)?;
    layers::read_layers(mount, &mut build)?;
    events::read_all(mount, &mut build)?;
    keep_the_rest(mount, &mut build)?;
    Ok(build)
}

/// What the mount holds that is not typed: the groups the Model has no place for, and what each laser holds besides its layers.
fn keep_the_rest(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    keep_other_nodes(mount, &layout::READ_ON_THE_MOUNT, &[], &mut build.extra)?;
    let Some(lasers) = layers::lasers_group(mount)? else {
        return Ok(());
    };
    for name in lasers
        .member_names()
        .map_err(|e| from_binding("listing the lasers", e))?
    {
        let laser = lasers
            .group(&name)
            .map_err(|e| from_binding("opening a laser", e))?;
        keep_group_remainder(
            &laser,
            &[layout::MONITORING_DATA],
            &[layout::SAMPLE_PERIOD],
            &[layout::LASERS.to_string(), name.clone()],
            &mut build.extra,
        )?;
    }
    Ok(())
}
