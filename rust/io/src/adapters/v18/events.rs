//! The OPC UA sensors of a V18 build, described: which signals were listened to, what type each declares, and how many records each holds for each layer.
//!
//! * **A series is a sensor's group** under the sensors' group, named for the signal; its path is that one name. Every sensor is an event log on the PLC's clock (decision F34:
//!   from V18 on all sensor data is OPC UA). A sensor that holds no records is not a series.
//! * **The declared type is the sensor's `Value_Type`**: a floating-point sensor is `Double` and a flag is `Boolean`; the other two types (`i64`, `str`) are named as the file
//!   spells them, and the Model keeps them as it keeps any kind it has no name for.
//! * **A series is recorded in places**, as the sensor's layer index says: the records that carry a layer's label, and, as the bucket that no layer owns, those that carry label 0
//!   (what happened before the build). The same series is in every place; the count of a place is the layer index's `Count`, and no record is read to say so.
//! * **A sensor that cannot be read is reported on the build and left out** (decision D13-21), and the build still opens.

use build_log_model::{
    BuildMeta, Error, ErrorKind, EventDataType, EventKind, EventPart, EventSeries, LayerId, Origin,
};
use hdf5::Group;

use super::layout;
use crate::hdf5::from_binding;
use crate::toolkit::content::is_about_the_content;
use crate::toolkit::values::optional_text;

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

/// The type that a sensor declares, from its `Value_Type`. `None` is a sensor with no declared type.
pub(super) fn declared_type(sensor: &Group) -> Result<Option<EventDataType>, Error> {
    Ok(
        optional_text(sensor, layout::VALUE_TYPE)?.map(|word| match word.as_str() {
            layout::TYPE_F64 => EventDataType::Double,
            layout::TYPE_BOOL => EventDataType::Boolean,
            layout::TYPE_I64 => EventDataType::Other("Int64".to_string()),
            layout::TYPE_STR => EventDataType::Other("String".to_string()),
            _ => EventDataType::Other(word),
        }),
    )
}

/// The layer index of a sensor: for each layer label, the first row, the last row and the number of rows that carry it. In the order of the labels.
pub(super) struct LayerIndex {
    pub layers: Vec<u32>,
    pub first: Vec<u64>,
    pub last: Vec<u64>,
    pub count: Vec<u64>,
}

pub(super) fn read_layer_index(sensor: &Group) -> Result<Option<LayerIndex>, Error> {
    if !sensor.link_exists(layout::LAYER_INDEX) {
        return Ok(None);
    }
    let index = sensor
        .group(layout::LAYER_INDEX)
        .map_err(|e| from_binding("opening the layer index of a sensor", e))?;
    let column = |name: &str| -> Result<Vec<u64>, Error> {
        index
            .dataset(name)
            .and_then(|d| d.read_raw::<u64>())
            .map_err(|e| from_binding("reading the layer index of a sensor", e))
    };
    let layers = index
        .dataset(layout::INDEX_LAYER)
        .and_then(|d| d.read_raw::<u32>())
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
fn read_series(path: &[String], sensor: &Group) -> Result<Option<EventSeries>, Error> {
    let Some(index) = read_layer_index(sensor)? else {
        return Ok(None);
    };
    let mut series = EventSeries::new(EventKind::Sensor, path.to_vec());
    if let Some(declared) = declared_type(sensor)? {
        series = series.with_data_type(declared);
    }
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

/// The sensors at and below `group`, as series, into `build`. **A group that holds records is a sensor; any other group is a folder of its path**, so a sensor is found at any depth
/// and its series' path is the names from the group of the sensors down to it.
fn read_below(group: &Group, path: &[String], build: &mut BuildMeta) -> Result<(), Error> {
    let mut names = group
        .member_names()
        .map_err(|e| from_binding("listing the sensors", e))?;
    names.sort();
    for name in names {
        let Ok(child) = group.group(&name) else {
            continue;
        };
        let mut here = path.to_vec();
        here.push(name);
        if !child.link_exists(layout::SENSOR_RECORDS) {
            read_below(&child, &here, build)?;
            continue;
        }
        match read_series(&here, &child) {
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

/// The sensors of the mount, as series, into `build`.
pub fn read_all(mount: &Group, build: &mut BuildMeta) -> Result<(), Error> {
    if !mount.link_exists(layout::SENSORS) {
        return Ok(());
    }
    let sensors = mount
        .group(layout::SENSORS)
        .map_err(|e| from_binding("opening the group of the sensors", e))?;
    read_below(&sensors, &[], build)
}
