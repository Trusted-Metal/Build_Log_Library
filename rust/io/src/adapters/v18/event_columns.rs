//! Where the records of a V18 sensor are stored, and how they are read.
//!
//! * **A sensor's records are one set of columns for the whole build**, sorted by the source time, and **a place is the records that carry a layer's label** (or, for the bucket that
//!   no layer owns, label 0). The sensor's layer index says where the first and the last of them are; the rows between can carry another label (a record that arrived late), so the
//!   labels of those rows are read and the rows of the place are the ones that match. A place's records are in time order, because the set is.
//! * **A time range is read** (it is not in V17's files): the records of the place whose source time lies in `from..=to`, found in the place's own times.
//! * **The values are text**, as the Model's events are: a number is the shortest text that reads back as the same number, a flag is `True` or `False`, and a record whose value was null
//!   is the empty text, which does not parse and so is invalid in the typed view and never zero.
//! * **The file answers**: a sensor or a place that the file does not have is `NotPresent`, without walking the build's layers.

use std::ops::Range;

use build_log_model::{
    ColumnRange, Error, ErrorKind, EventColumns, EventKind, EventPlace, EventRequest, ReadContext,
    Shared,
};
use hdf5::types::VarLenUnicode;
use hdf5::{Dataset, Group};

use super::events::{declared_type, read_layer_index};
use super::layout;
use crate::hdf5::from_binding;

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

fn not_present(what: &str) -> Error {
    Error::new(ErrorKind::NotPresent {
        what: what.to_string(),
    })
}

/// The label of the records that a place holds.
fn label_of(place: EventPlace) -> Result<u32, Error> {
    match place {
        EventPlace::Layer(layer) => Ok(layer.0),
        EventPlace::NoLayer => Ok(layout::NO_LAYER),
        _ => Err(not_present("a place that V18 does not have")),
    }
}

/// The text of the values `rows` of a sensor's `Value` column, by the sensor's type.
fn value_texts(
    records: &Group,
    kind: &str,
    rows: Range<usize>,
    null: &[bool],
) -> Result<Vec<String>, Error> {
    let values: Dataset = records
        .dataset(layout::VALUE)
        .map_err(|e| from_binding("opening the values of a sensor", e))?;
    let read = |e| from_binding("reading the values of a sensor", e);
    let texts: Vec<String> = match kind {
        layout::TYPE_F64 => values
            .read_slice_1d::<f64, _>(rows)
            .map_err(read)?
            .iter()
            .map(|v| v.to_string())
            .collect(),
        layout::TYPE_I64 => values
            .read_slice_1d::<i64, _>(rows)
            .map_err(read)?
            .iter()
            .map(|v| v.to_string())
            .collect(),
        layout::TYPE_BOOL => values
            .read_slice_1d::<u8, _>(rows)
            .map_err(read)?
            .iter()
            .map(|v| if *v != 0 { "True" } else { "False" }.to_string())
            .collect(),
        layout::TYPE_STR => values
            .read_slice_1d::<VarLenUnicode, _>(rows)
            .map_err(read)?
            .iter()
            .map(|v| v.as_str().to_string())
            .collect(),
        other => {
            return Err(corrupt(format!(
                "a sensor declares the value type `{other}`, which this reader does not know"
            )))
        }
    };
    Ok(texts
        .into_iter()
        .zip(null)
        .map(|(text, is_null)| if *is_null { String::new() } else { text })
        .collect())
}

/// Reads the columns of the place `request` names: the times, and the values as text, for the records asked for.
pub(super) fn read_events(
    mount: &Group,
    request: &EventRequest,
    context: &ReadContext,
) -> Result<EventColumns, Error> {
    context.check_cancelled()?;
    if request.kind != EventKind::Sensor || request.path.is_empty() {
        return Err(not_present("a series that V18 has"));
    }
    let label = label_of(request.place)?;
    if !mount.link_exists(layout::SENSORS) {
        return Err(not_present("the series"));
    }
    let sensors = mount
        .group(layout::SENSORS)
        .map_err(|e| from_binding("opening the group of the sensors", e))?;
    // the groups above a sensor are the folders of its path: `Chamber/Temp_C` is the group `Temp_C` in the group `Chamber`
    let at_path = request.path.join("/");
    if !sensors.link_exists(&at_path) {
        return Err(not_present("the series"));
    }
    let sensor = sensors
        .group(&at_path)
        .map_err(|e| from_binding("opening a sensor", e))?;
    let index = read_layer_index(&sensor)?.ok_or_else(|| not_present("the series"))?;
    let at = index
        .layers
        .iter()
        .position(|l| *l == label)
        .ok_or_else(|| not_present("the series in this place"))?;
    let (first, last) = (index.first[at] as usize, index.last[at] as usize);
    let records = sensor
        .group(layout::SENSOR_RECORDS)
        .map_err(|_| corrupt("the sensor has a layer index and no records".to_string()))?;
    let read = |what: &str| {
        let what = what.to_string();
        move |e| from_binding(&what, e)
    };

    // the rows of the place: those between the first and the last that carry the label
    let labels = records
        .dataset(layout::LAYER)
        .and_then(|d| d.read_slice_1d::<u32, _>(first..=last))
        .map_err(read("reading the layer labels of a sensor"))?;
    let times = records
        .dataset(layout::SOURCE_TS)
        .and_then(|d| d.read_slice_1d::<u64, _>(first..=last))
        .map_err(read("reading the source times of a sensor"))?;
    let mut rows: Vec<usize> = labels
        .iter()
        .enumerate()
        .filter(|(_, l)| **l == label)
        .map(|(i, _)| i)
        .collect();

    // which of the place's records were asked for
    match &request.range {
        ColumnRange::All => {}
        ColumnRange::Indices(wanted) => {
            if wanted.start > wanted.end || wanted.end > rows.len() as u64 {
                return Err(Error::new(ErrorKind::InvalidIndex {
                    what: format!(
                        "the records {}..{} are outside a place of {} records",
                        wanted.start,
                        wanted.end,
                        rows.len()
                    ),
                }));
            }
            rows = rows[wanted.start as usize..wanted.end as usize].to_vec();
        }
        ColumnRange::Time { from, to } => {
            rows.retain(|i| {
                let t = times[*i] as i128;
                t >= from.value as i128 && t <= to.value as i128
            });
        }
        _ => {
            return Err(Error::new(ErrorKind::UnsupportedInVersion {
                version: super::KEY.to_string(),
                feature: "a kind of range that this reader does not know".to_string(),
            }))
        }
    }

    let timestamps: Vec<u64> = rows.iter().map(|i| times[*i]).collect();
    let mut columns = EventColumns::new(Shared::new(timestamps));
    let (Some(&low), Some(&high)) = (rows.first(), rows.last()) else {
        return Ok(columns.with_values(Shared::new(Vec::new()), declared_type(&sensor)?.as_ref()));
    };
    context.check_cancelled()?;
    let flags = records
        .dataset(layout::FLAGS)
        .and_then(|d| d.read_slice_1d::<u8, _>(first + low..=first + high))
        .map_err(read("reading the flags of a sensor"))?;
    let kind = crate::toolkit::values::optional_text(&sensor, layout::VALUE_TYPE)?
        .ok_or_else(|| corrupt("a sensor with records declares no value type".to_string()))?;
    let all_null: Vec<bool> = flags.iter().map(|f| f & layout::FLAG_NULL != 0).collect();
    let texts = value_texts(&records, &kind, first + low..first + high + 1, &all_null)?;
    let chosen: Vec<String> = rows.iter().map(|i| texts[i - low].clone()).collect();
    columns = columns.with_values(Shared::new(chosen), declared_type(&sensor)?.as_ref());
    Ok(columns)
}
