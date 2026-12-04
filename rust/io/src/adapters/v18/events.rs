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

//! The OPC UA sensors of a V18 build, described: which signals were listened to and how many records each holds for each layer.
//!
//! * **A series is a sensor's group** under the sensors' group, named for the signal (a flat name, as in the fixture); its path is that one name. Every sensor is an event log on the
//!   PLC's clock (decision F34: from V18 on all sensor data is OPC UA). A group that holds no `Monitoring_Data` is not a sensor, and a sensor that holds no records is not a series.
//! * **No type is declared.** The values are text as the fixture stores them, and the file does not say what a number or a flag is, so the series has no declared type and the Model's
//!   typed view is not offered.
//! * **A series is recorded in places**, as the sensor's layer index says: the records that carry a layer's label, and, as the bucket that no layer owns, those that carry label 0
//!   (what happened before the build). The same series is in every place; the count of a place is the layer index's `Count`, and no record is read to say so.
//! * **A sensor that cannot be read is reported on the build and left out** (decision D13-21), and the build still opens.

use build_log_model::{
    BuildMeta, Error, ErrorKind, EventKind, EventPart, EventSeries, LayerId, Origin,
};
use hdf5::Group;

use super::layout;
use crate::hdf5::{from_binding, require_unsigned_column};
use crate::toolkit::content::is_about_the_content;

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

/// The layer index of a sensor: for each layer label, the first row, the last row and the number of rows that carry it. In the order of the labels.
pub(super) struct LayerIndex {
    pub layers: Vec<u32>,
    pub first: Vec<u64>,
    pub last: Vec<u64>,
    pub count: Vec<u64>,
}

/// A column of a sensor's records or of its layer index, which the reader needs: a dataset that is not there is a fault **of this sensor's content** (`Corrupt`), so that the sensor is
/// reported and left out and the build still opens. (The binding says "not present", which is an answer about a question, not about damage.)
pub(super) fn required_column(group: &Group, name: &str, of: &str) -> Result<hdf5::Dataset, Error> {
    if !group.link_exists(name) {
        return Err(corrupt(format!("{of} has no `{name}`")));
    }
    group
        .dataset(name)
        .map_err(|_| corrupt(format!("the `{name}` of {of} is not a dataset")))
}

/// The layer index of a sensor, whose group of records is `records`. **When the sensor has none it is derived from the records' own layer labels**: the writer makes the index when the build
/// ends, but it flushes the records as they come, so a capture that was interrupted leaves records and no index, and a reader that gave up would hide every such sensor. `None` only if
/// the group holds no records at all.
pub(super) fn read_layer_index(records: &Group) -> Result<Option<LayerIndex>, Error> {
    if !records.link_exists(layout::LAYER_INDEX) {
        return derive_layer_index(records);
    }
    let of = "a sensor's layer index";
    let index = records.group(layout::LAYER_INDEX).map_err(|_| {
        corrupt(format!(
            "the `{}` of a sensor is not a group",
            layout::LAYER_INDEX
        ))
    })?;
    // the columns are read as unsigned integers: a column of another type would be converted, and the rows it names would be other rows
    let column = |name: &str| -> Result<Vec<u64>, Error> {
        let dataset = required_column(&index, name, of)?;
        require_unsigned_column(&dataset, 64, &format!("the `{name}` of {of}"))?;
        dataset
            .read_raw::<u64>()
            .map_err(|e| from_binding("reading the layer index of a sensor", e))
    };
    let labels = required_column(&index, layout::LABEL, of)?;
    require_unsigned_column(&labels, 32, &format!("the `{}` of {of}", layout::LABEL))?;
    let layers = labels
        .read_raw::<u32>()
        .map_err(|e| from_binding("reading the layer index of a sensor", e))?;
    let found = LayerIndex {
        layers,
        first: column(layout::FIRST_ROW)?,
        last: column(layout::LAST_ROW)?,
        count: column(layout::COUNT)?,
    };
    let n = found.layers.len();
    if found.first.len() != n || found.last.len() != n || found.count.len() != n {
        return Err(corrupt(
            "the columns of a sensor's layer index differ in length".to_string(),
        ));
    }
    Ok(Some(found))
}

/// The layer index that the records say, for a sensor that has none: for each label (in the order of the labels) the first row, the last row and how many rows carry it. The records
/// of an interrupted capture are in the order they arrived, which may not be the order of their times; the rows of a place are put in time order when they are read
/// ([`super::event_columns`]), as they are in a build that ended. The rows are those that all three columns hold (an interruption can leave one shorter).
fn derive_layer_index(records: &Group) -> Result<Option<LayerIndex>, Error> {
    if !records.link_exists(layout::LAYER) {
        return Ok(None);
    }
    let of = "a sensor";
    let labels = required_column(records, layout::LAYER, of)?;
    require_unsigned_column(&labels, 32, &format!("the `{}` of {of}", layout::LAYER))?;
    let times = required_column(records, layout::SOURCE_TS, of)?;
    let values = required_column(records, layout::VALUE, of)?;
    let rows = labels.size().min(times.size()).min(values.size());
    let all = labels
        .read_raw::<u32>()
        .map_err(|e| from_binding("reading the layer labels of a sensor", e))?;
    let mut found: std::collections::BTreeMap<u32, (u64, u64, u64)> =
        std::collections::BTreeMap::new();
    for (row, label) in all.iter().take(rows).enumerate() {
        let row = row as u64;
        let entry = found.entry(*label).or_insert((row, row, 0));
        entry.1 = row;
        entry.2 += 1;
    }
    Ok(Some(LayerIndex {
        layers: found.keys().copied().collect(),
        first: found.values().map(|v| v.0).collect(),
        last: found.values().map(|v| v.1).collect(),
        count: found.values().map(|v| v.2).collect(),
    }))
}
/// One sensor as a series, or `None` if it holds no records.
fn read_series(name: &str, sensor: &Group) -> Result<Option<EventSeries>, Error> {
    let records = sensor
        .group(layout::SENSOR_RECORDS)
        .map_err(|e| from_binding("opening the records of a sensor", e))?;
    let Some(index) = read_layer_index(&records)? else {
        return Ok(None);
    };
    let mut series = EventSeries::new(EventKind::Sensor, vec![name.to_string()]);
    for (at, label) in index.layers.iter().enumerate() {
        let part = EventPart::new(index.count[at]);
        if *label == layout::NO_LAYER {
            series.no_layer = Some(part);
        } else {
            series.layers.insert(LayerId(*label), part);
        }
    }
    Ok(Some(series))
}

/// The sensors of the mount, as series, into `build`.
pub fn read_all(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    if !mount.link_exists(layout::SENSORS) {
        return Ok(());
    }
    let sensors = mount
        .group(layout::SENSORS)
        .map_err(|e| from_binding("opening the group of the sensors", e))?;
    let mut names = sensors
        .member_names()
        .map_err(|e| from_binding("listing the sensors", e))?;
    names.sort();
    for name in names {
        let Ok(group) = sensors.group(&name) else {
            continue;
        };
        if !group.link_exists(layout::SENSOR_RECORDS) {
            continue;
        }
        match read_series(&name, &group) {
            Ok(Some(series)) => build.events.push(series),
            Ok(None) => {}
            Err(error) if is_about_the_content(&error) => {
                build.origins.record("events", Origin::not_read(&error));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
