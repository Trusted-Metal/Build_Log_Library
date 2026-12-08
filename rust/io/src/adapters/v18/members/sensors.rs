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

//! The records of one place of a sensor (the records that carry one layer label, or label 0 for before the build), as the event columns of the Model.
//!
//! * **From the consolidated member** when the file has one: its row groups each hold one sensor, so only those of the sensor asked for are read, and their records are already in
//!   time order (then arrival).
//! * **From the chunks** otherwise (a file whose consolidated member was not written): only the chunks whose places hold the sensor and the label are read, and the records are put in
//!   time order, then the order they arrived in, which is the consolidated member's order.
//! * **The rules are V18's** (as HDF5): a place's records in time order; a range of indices of them, or a time range on the PLC's clock in nanoseconds; the values as the text they are
//!   stored as, with no typed view (no type is declared).

use std::sync::Arc;

use arrow_array::{Array, StringArray, UInt32Array, UInt64Array};
use build_log_archive::ReadAt;
use build_log_model::{
    ColumnRange, Error, ErrorKind, EventColumns, EventKind, EventPlace, EventRequest, ReadContext,
    Shared, TimeValue,
};
use parquet::file::metadata::ParquetMetaDataReader;
use parquet::file::statistics::Statistics;

use super::super::layout;
use super::contents::{Contents, FileBytes, Place};
use super::pq::{corrupt, parquet_error, read_footer};
use super::read::{read_columns, Scan};

fn not_present(what: &str) -> Error {
    Error::new(ErrorKind::NotPresent {
        what: what.to_string(),
    })
}

/// One record: its source time, where it came from (for the order of records of one time), and its value.
struct Found {
    ts: u64,
    order: (usize, usize),
    value: String,
}

/// The records of `name` with label `label` in the batches of one member, `member_at` being the member's place in the order of arrival.
fn collect(
    batches: &[arrow_array::RecordBatch],
    name: &str,
    label: u32,
    member_at: usize,
    out: &mut Vec<Found>,
) -> Result<(), Error> {
    let mut row = 0usize;
    for batch in batches {
        let col = |n: &str| {
            batch
                .column_by_name(n)
                .ok_or_else(|| corrupt(format!("a sensor member has no column `{n}`")))
        };
        let names = col(layout::SENSOR_NAME)?;
        let names = names
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or_else(|| corrupt("a sensor name that is not text"))?;
        let ts = col(layout::SOURCE_TS)?;
        let ts = ts
            .as_any()
            .downcast_ref::<UInt64Array>()
            .ok_or_else(|| corrupt("a source time that is not uint64"))?;
        let values = col(layout::VALUE)?;
        let values = values
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or_else(|| corrupt("a value that is not text"))?;
        let labels = col(layout::LAYER)?;
        let labels = labels
            .as_any()
            .downcast_ref::<UInt32Array>()
            .ok_or_else(|| corrupt("a layer label that is not uint32"))?;
        for i in 0..batch.num_rows() {
            if names.value(i) == name && labels.value(i) == label {
                out.push(Found {
                    ts: ts.value(i),
                    order: (member_at, row),
                    value: values.value(i).to_string(),
                });
            }
            row += 1;
        }
    }
    Ok(())
}

const COLUMNS: [&str; 4] = [
    layout::SENSOR_NAME,
    layout::SOURCE_TS,
    layout::VALUE,
    layout::LAYER,
];

/// The row groups of the consolidated member that can hold records of `name` with the label `label`, by their statistics.
fn groups_of(
    bytes: &dyn ReadAt,
    place: &Place,
    name: &str,
    label: u32,
) -> Result<Vec<usize>, Error> {
    let footer = match &place.footer {
        Some(f) => Arc::clone(f),
        None => Arc::new(read_footer(bytes, place.offset, place.size)?),
    };
    let meta = ParquetMetaDataReader::decode_metadata(&footer)
        .map_err(|e| parquet_error("reading the consolidated sensor member", e))?;
    let schema = meta.file_metadata().schema_descr();
    let find = |wanted: &str| {
        (0..schema.num_columns())
            .find(|&i| schema.column(i).name() == wanted)
            .ok_or_else(|| {
                corrupt(format!(
                    "the consolidated sensor member has no column {wanted}"
                ))
            })
    };
    let (names, labels) = (find(layout::SENSOR_NAME)?, find(layout::LAYER)?);
    let mut groups = Vec::new();
    for (g, group) in meta.row_groups().iter().enumerate() {
        let holds_name = match group.column(names).statistics() {
            Some(Statistics::ByteArray(s)) => match (s.min_opt(), s.max_opt()) {
                (Some(lo), Some(hi)) => {
                    lo.data() <= name.as_bytes() && name.as_bytes() <= hi.data()
                }
                _ => true,
            },
            _ => true,
        };
        // labels are stored as UInt32, which Parquet keeps as Int32 with the same bits
        let holds_label = match group.column(labels).statistics() {
            Some(Statistics::Int32(s)) => match (s.min_opt(), s.max_opt()) {
                (Some(lo), Some(hi)) => (*lo as u32) <= label && label <= (*hi as u32),
                _ => true,
            },
            _ => true,
        };
        if holds_name && holds_label {
            groups.push(g);
        }
    }
    Ok(groups)
}

/// Reads the columns of the place `request` names.
pub(crate) fn read_events(
    bytes: &FileBytes,
    contents: &Contents,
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
    let label = match request.place {
        EventPlace::Layer(layer) => layer.0,
        EventPlace::NoLayer => layout::NO_LAYER,
        _ => return Err(not_present("a place that V18 does not have")),
    };
    let known = contents.chunks.iter().any(|c| c.places.contains_key(name));
    if !known {
        return Err(not_present("the series"));
    }
    let holding: Vec<usize> = contents
        .chunks
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.places
                .get(name)
                .is_some_and(|l| l.get(&label).is_some_and(|n| *n > 0))
        })
        .map(|(k, _)| k)
        .collect();
    if holding.is_empty() {
        return Err(not_present("the series in this place"));
    }
    let mut found = Vec::new();
    // the consolidated member is read only with its CRC-32s, which the index carries; without the index (a file followed or recovered) the chunks answer, each with its own
    match contents.by_sensor.as_ref().filter(|p| !p.crcs.is_empty()) {
        Some(place) => {
            let groups = groups_of(bytes.as_ref(), place, name, label)?;
            let mut scan = Scan::new();
            let batches = read_columns(bytes, place, &COLUMNS, Some(groups), context, &mut scan)?;
            scan.finish(context);
            collect(&batches, name, label, 0, &mut found)?;
        }
        None => {
            // the rows to be read are the rows of the chunks that hold the series, so the progress of a read over many chunks runs from 0 to that total
            let mut scan = Scan::of(holding.iter().map(|&k| contents.chunks[k].rows).sum());
            for k in holding {
                let batches = read_columns(
                    bytes,
                    &contents.chunks[k].place,
                    &COLUMNS,
                    None,
                    context,
                    &mut scan,
                )?;
                collect(&batches, name, label, k, &mut found)?;
            }
            scan.finish(context);
            found.sort_by_key(|f| (f.ts, f.order));
        }
    }

    match &request.range {
        ColumnRange::All => {}
        ColumnRange::Indices(wanted) => {
            if wanted.start > wanted.end || wanted.end > found.len() as u64 {
                return Err(Error::new(ErrorKind::InvalidIndex {
                    what: format!(
                        "the records {}..{} are outside a place of {} records",
                        wanted.start,
                        wanted.end,
                        found.len()
                    ),
                }));
            }
            found = found
                .drain(wanted.start as usize..wanted.end as usize)
                .collect();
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
            found.retain(|f| {
                let t = f.ts as i128;
                t >= from.value as i128 && t <= to.value as i128
            });
        }
        _ => {
            return Err(Error::new(ErrorKind::UnsupportedInVersion {
                version: super::super::KEY.to_string(),
                feature: "a kind of range that this reader does not know".to_string(),
            }))
        }
    }
    let timestamps: Vec<u64> = found.iter().map(|f| f.ts).collect();
    let values: Vec<String> = found.into_iter().map(|f| f.value).collect();
    Ok(EventColumns::new(Shared::new(timestamps)).with_values(Shared::new(values), None))
}
