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

//! Where the records of a V18 sensor are stored, and how they are read.
//!
//! * **A sensor's records are one set of columns for the whole build**, sorted by the source time, and **a place is the records that carry a layer's label** (or, for the bucket that
//!   no layer owns, label 0). The sensor's layer index says where the first and the last of them are; the rows between can carry another label (a record that arrived late), so the
//!   labels of those rows are read and the rows of the place are the ones that match. A place's records are in time order, because the set is.
//! * **A time range is read** (it is not in V17's files): the records of the place whose source time lies in `from..=to`, found in the place's own times.
//! * **The values are text**, as they are stored; a record that had no value is the empty text.
//! * **The file answers**: a sensor or a place that the file does not have is `NotPresent`, without walking the build's layers.

use build_log_model::{
    ColumnRange, Error, ErrorKind, EventColumns, EventKind, EventPlace, EventRequest, ReadContext,
    Shared, TimeValue,
};
use hdf5::types::VarLenUnicode;
use hdf5::Group;

use super::events::{read_layer_index, required_column};
use super::layout;
use crate::hdf5::{from_binding, require_unsigned_column};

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

/// Reads the columns of the place `request` names: the times, and the values as text, for the records asked for.
pub(super) fn read_events(
    mount: &Group,
    request: &EventRequest,
    context: &ReadContext,
) -> Result<EventColumns, Error> {
    context.check_cancelled()?;
    let [name] = request.path.as_slice() else {
        return Err(not_present("a series that V18 has"));
    };
    if request.kind != EventKind::Sensor {
        return Err(not_present("a series that V18 has"));
    }
    let label = label_of(request.place)?;
    if !mount.link_exists(layout::SENSORS) {
        return Err(not_present("the series"));
    }
    let sensors = mount
        .group(layout::SENSORS)
        .map_err(|e| from_binding("opening the group of the sensors", e))?;
    if !sensors.link_exists(name) {
        return Err(not_present("the series"));
    }
    let records = sensors
        .group(name)
        .and_then(|sensor| sensor.group(layout::SENSOR_RECORDS))
        .map_err(|_| not_present("the series"))?;
    let index = read_layer_index(&records)?.ok_or_else(|| not_present("the series"))?;
    let at = index
        .layers
        .iter()
        .position(|l| *l == label)
        .ok_or_else(|| not_present("the series in this place"))?;
    let (first, last) = (index.first[at] as usize, index.last[at] as usize);
    let read = |what: &str| {
        let what = what.to_string();
        move |e| from_binding(&what, e)
    };

    // the rows of the place: those between the first and the last that carry the label. The columns are read as the unsigned integers they are stored as: a column of another
    // type would be converted by the read, and the records it selects would be other records
    let layer_column = required_column(&records, layout::LAYER, "a sensor")?;
    require_unsigned_column(
        &layer_column,
        32,
        &format!("the `{}` of a sensor", layout::LAYER),
    )?;
    let time_column = required_column(&records, layout::SOURCE_TS, "a sensor")?;
    require_unsigned_column(
        &time_column,
        64,
        &format!("the `{}` of a sensor", layout::SOURCE_TS),
    )?;
    let rows_in_column = time_column.size();
    if last >= rows_in_column || last >= layer_column.size() || first > last {
        return Err(corrupt(format!(
            "the layer index of a sensor names the rows {first}..={last}, and the sensor has {rows_in_column} records"
        )));
    }
    let labels = layer_column
        .read_slice_1d::<u32, _>(first..=last)
        .map_err(read("reading the layer labels of a sensor"))?;
    let times = time_column
        .read_slice_1d::<u64, _>(first..=last)
        .map_err(read("reading the source times of a sensor"))?;
    let mut rows: Vec<usize> = labels
        .iter()
        .enumerate()
        .filter(|(_, l)| **l == label)
        .map(|(i, _)| i)
        .collect();
    // in time order: the order of a build that ended, whose records were sorted when it did. The records of an interrupted capture are in the order they arrived; the sort is by
    // time and then by row, which is the order the writer sorts by, so the two read alike
    rows.sort_by_key(|i| (times[*i], *i));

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
            // the source clock is the PLC's, in nanoseconds: a bound in another unit is not compared as if it were, and a range ends at or after its start
            let clock = TimeValue::from_file(0, Some("ns"));
            if !from.is_comparable_to(&clock)
                || !to.is_comparable_to(&clock)
                || from.value > to.value
            {
                return Err(Error::new(ErrorKind::InvalidIndex {
                    what: "a time range must use nanoseconds and end at or after its start"
                        .to_string(),
                }));
            }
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
    let columns = EventColumns::new(Shared::new(timestamps));
    let (Some(&low), Some(&high)) = (rows.iter().min(), rows.iter().max()) else {
        return Ok(columns.with_values(Shared::new(Vec::new()), None));
    };
    context.check_cancelled()?;
    let texts = records
        .dataset(layout::VALUE)
        .and_then(|d| d.read_slice_1d::<VarLenUnicode, _>(first + low..=first + high))
        .map_err(read("reading the values of a sensor"))?;
    if texts.len() != high - low + 1 {
        return Err(corrupt(
            "the values of a sensor are fewer than its times".to_string(),
        ));
    }
    let chosen: Vec<String> = rows
        .iter()
        .map(|i| texts[i - low].as_str().to_string())
        .collect();
    Ok(columns.with_values(Shared::new(chosen), None))
}
