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

/// The layer index of a sensor, whose group of records is `records`. `None` if it has none.
pub(super) fn read_layer_index(records: &Group) -> Result<Option<LayerIndex>, Error> {
    if !records.link_exists(layout::LAYER_INDEX) {
        return Ok(None);
    }
    let index = records
        .group(layout::LAYER_INDEX)
        .map_err(|e| from_binding("opening the layer index of a sensor", e))?;
    // the columns are read as unsigned integers: a column of another type would be converted, and the rows it names would be other rows
    let column = |name: &str| -> Result<Vec<u64>, Error> {
        let dataset = index
            .dataset(name)
            .map_err(|e| from_binding("reading the layer index of a sensor", e))?;
        require_unsigned_column(
            &dataset,
            64,
            &format!("the `{name}` of a sensor's layer index"),
        )?;
        dataset
            .read_raw::<u64>()
            .map_err(|e| from_binding("reading the layer index of a sensor", e))
    };
    let labels = index
        .dataset(layout::LABEL)
        .map_err(|e| from_binding("reading the layer index of a sensor", e))?;
    require_unsigned_column(
        &labels,
        32,
        &format!("the `{}` of a sensor's layer index", layout::LABEL),
    )?;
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
