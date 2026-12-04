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
use crate::hdf5::{
    from_binding, keep_dataset_remainder, keep_group_remainder, keep_group_remainder_named,
    keep_node, keep_other_attributes, keep_other_nodes,
};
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
    // a laser that the file declares and that holds no layer is still a laser of the build, as it is in the overview
    add_lasers(mount, &mut build)?;
    events::read_all(mount, &mut build)?;
    keep_the_rest(mount, &mut build)?;
    Ok(build)
}

/// What the mount holds that is not typed: the groups the Model has no place for, and what each laser holds besides its layers.
fn keep_the_rest(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    keep_other_nodes(mount, &layout::READ_ON_THE_MOUNT, &[], &mut build.extra)?;
    keep_the_rest_of_the_sensors(mount, build)?;
    let Some(lasers) = layers::lasers_group(mount)? else {
        return Ok(());
    };
    // the attributes of the group of the lasers itself
    keep_group_remainder_named(
        &lasers,
        &[],
        &[],
        &[],
        &[layout::LASERS.to_string()],
        &mut build.extra,
    )?;
    for name in lasers
        .member_names()
        .map_err(|e| from_binding("listing the lasers", e))?
    {
        // a node under `Lasers` that is not a laser (a dataset, or a group with another name) is kept as it is, and is not opened as a laser
        if !layers::is_laser_name(&name) {
            keep_node(
                &lasers,
                &name,
                &[layout::LASERS.to_string()],
                &mut build.extra,
            )?;
            continue;
        }
        let laser = lasers
            .group(&name)
            .map_err(|e| from_binding("opening a laser", e))?;
        let laser_path = [layout::LASERS.to_string(), name.clone()];
        keep_group_remainder(
            &laser,
            &[layout::MONITORING_DATA],
            &[],
            &laser_path,
            &mut build.extra,
        )?;
        // the layers are read, and what `Monitoring_Data` holds besides them (its own attributes, any other node, a group that is not spelled as a layer) is kept
        if let Ok(layers_group) = laser.group(layout::MONITORING_DATA) {
            let names = layers_group
                .member_names()
                .map_err(|e| from_binding("listing the layers of a laser", e))?;
            let layer_names: Vec<&str> = names
                .iter()
                .filter(|n| matches!(layers::layer_id_of(n), Ok(Some(_))))
                .map(String::as_str)
                .collect();
            let mut at = laser_path.to_vec();
            at.push(layout::MONITORING_DATA.to_string());
            keep_group_remainder_named(
                &layers_group,
                &names,
                &layer_names,
                &[],
                &at,
                &mut build.extra,
            )?;
        }
    }
    Ok(())
}

/// What the sensors hold that the reader does not read, kept as it is: the attributes of the group of the sensors, a node under it that is not a sensor (a group with no
/// `Monitoring_Data` is not one), and, of a sensor, its attributes, its `Calibration_Data`, anything else in it, and what its records and its layer index hold besides the columns
/// that are read. The columns themselves are read, so they are kept only if they carry attributes.
fn keep_the_rest_of_the_sensors(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    if !mount.link_exists(layout::SENSORS) {
        return Ok(());
    }
    let sensors = mount
        .group(layout::SENSORS)
        .map_err(|e| from_binding("opening the group of the sensors", e))?;
    let base = [layout::SENSORS.to_string()];
    keep_group_remainder_named(&sensors, &[], &[], &[], &base, &mut build.extra)?;
    let mut names = sensors
        .member_names()
        .map_err(|e| from_binding("listing the sensors", e))?;
    names.sort();
    for name in names {
        let is_a_sensor = sensors
            .group(&name)
            .map(|g| g.link_exists(layout::SENSOR_RECORDS))
            .unwrap_or(false);
        if !is_a_sensor {
            keep_node(&sensors, &name, &base, &mut build.extra)?;
            continue;
        }
        let sensor = sensors
            .group(&name)
            .map_err(|e| from_binding("opening a sensor", e))?;
        let path = vec![layout::SENSORS.to_string(), name.clone()];
        keep_group_remainder(
            &sensor,
            &[layout::SENSOR_RECORDS],
            &[],
            &path,
            &mut build.extra,
        )?;
        let records = sensor
            .group(layout::SENSOR_RECORDS)
            .map_err(|e| from_binding("opening the records of a sensor", e))?;
        let mut records_path = path.clone();
        records_path.push(layout::SENSOR_RECORDS.to_string());
        keep_group_remainder(
            &records,
            &layout::READ_IN_SENSOR_RECORDS,
            &[],
            &records_path,
            &mut build.extra,
        )?;
        keep_attributes_of_columns(
            &records,
            &layout::READ_IN_SENSOR_RECORDS,
            &records_path,
            &mut build.extra,
        )?;
        if let Ok(index) = records.group(layout::LAYER_INDEX) {
            let mut index_path = records_path.clone();
            index_path.push(layout::LAYER_INDEX.to_string());
            keep_group_remainder(
                &index,
                &layout::READ_IN_LAYER_INDEX,
                &[],
                &index_path,
                &mut build.extra,
            )?;
            keep_attributes_of_columns(
                &index,
                &layout::READ_IN_LAYER_INDEX,
                &index_path,
                &mut build.extra,
            )?;
        }
    }
    Ok(())
}

/// The attributes that the columns of `group` carry, kept (a column that has none adds nothing).
fn keep_attributes_of_columns(
    group: &Group,
    columns: &[&str],
    at: &[String],
    extra: &mut build_log_model::Extra,
) -> Result<(), Error> {
    for column in columns {
        if let Ok(dataset) = group.dataset(column) {
            let mut path = at.to_vec();
            path.push(column.to_string());
            keep_dataset_remainder(&dataset, &[], &path, extra)?;
        }
    }
    Ok(())
}
