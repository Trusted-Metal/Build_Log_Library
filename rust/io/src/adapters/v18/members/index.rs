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

//! `build/index.parquet`: one row per data member (a laser member, a sensor chunk, the consolidated sensor member) with where it is, its hashes, what it holds and its Parquet
//! footer, so that a reader of a finished file goes straight to any member (section 8 of `docs/layouts/v18-members.md`). Written at the end, and at a recovery.

use std::sync::Arc;

use arrow_array::{
    ArrayRef, BinaryArray, Int64Array, RecordBatch, StringArray, UInt32Array, UInt64Array,
    UInt8Array,
};
use arrow_schema::{DataType, Field, Schema};
use build_log_model::Error;
use parquet::arrow::ArrowWriter;

use super::super::layout::{self, AttachmentEntry, ChunkEntry, ColumnCrc, LaserEntry, LayerRecord};
use super::pq::{base_properties, parquet_error};

/// One row of the index.
pub(crate) struct IndexRow {
    pub kind: u8,
    pub layer: u32,
    pub laser: u32,
    pub chunk: u32,
    pub member: String,
    pub offset: u64,
    pub size: u64,
    pub rows: u64,
    pub sha256: String,
    pub crcs: Vec<ColumnCrc>,
    pub start_us: i64,
    pub end_us: i64,
    pub source_ts: [u64; 2],
    pub layer_id: [u32; 2],
    pub footer: Vec<u8>,
    /// A sensor chunk's places, as JSON; empty for any other member.
    pub places: String,
    /// The content digest's leaves, as JSON: a laser member's by channel, a sensor chunk's one leaf; empty for the consolidated member.
    pub leaves: String,
}

impl IndexRow {
    pub fn laser(layer: u32, e: &LaserEntry, footer: Vec<u8>) -> Self {
        IndexRow {
            kind: layout::KIND_LASER,
            layer,
            laser: e.laser,
            chunk: 0,
            member: e.member.clone(),
            offset: e.offset,
            size: e.size,
            rows: e.rows,
            sha256: e.sha256.clone(),
            crcs: e.crcs.clone(),
            start_us: e.start_laser_time,
            end_us: e.end_laser_time,
            source_ts: [0, 0],
            layer_id: [layer, layer],
            footer,
            places: String::new(),
            leaves: serde_json::to_string(&e.leaves).expect("the leaves always serialize"),
        }
    }

    pub fn chunk(layer: u32, e: &ChunkEntry, footer: Vec<u8>) -> Self {
        IndexRow {
            kind: layout::KIND_CHUNK,
            layer,
            laser: 0,
            chunk: e.chunk,
            member: e.member.clone(),
            offset: e.offset,
            size: e.size,
            rows: e.rows,
            sha256: e.sha256.clone(),
            crcs: e.crcs.clone(),
            start_us: 0,
            end_us: 0,
            source_ts: e.source_ts,
            layer_id: e.layer_id,
            footer,
            places: serde_json::to_string(&e.places).expect("the places always serialize"),
            leaves: serde_json::to_string(&e.leaf).expect("a leaf always serializes"),
        }
    }
}

impl IndexRow {
    pub fn attachment(e: &AttachmentEntry) -> Self {
        IndexRow {
            kind: layout::KIND_ATTACHMENT,
            layer: 0,
            laser: 0,
            chunk: 0,
            member: e.member.clone(),
            offset: e.offset,
            size: e.size,
            rows: 0,
            sha256: e.sha256.clone(),
            crcs: Vec::new(),
            start_us: 0,
            end_us: 0,
            source_ts: [0, 0],
            layer_id: [0, 0],
            footer: Vec::new(),
            places: String::new(),
            leaves: String::new(),
        }
    }
}

/// The rows of the laser members and the chunks of `records` (each chunk with the layer whose record lists it, 0 for those of `end.json`), with their footers from `footer`.
pub(crate) fn rows_of(
    records: &[LayerRecord],
    trailing: &[ChunkEntry],
    mut footer: impl FnMut(u64, u64) -> Result<Vec<u8>, Error>,
) -> Result<Vec<IndexRow>, Error> {
    let mut rows = Vec::new();
    for r in records {
        for e in &r.lasers {
            rows.push(IndexRow::laser(r.layer, e, footer(e.offset, e.size)?));
        }
        for c in &r.sensor_chunks {
            rows.push(IndexRow::chunk(r.layer, c, footer(c.offset, c.size)?));
        }
    }
    for c in trailing {
        rows.push(IndexRow::chunk(0, c, footer(c.offset, c.size)?));
    }
    Ok(rows)
}

/// The index member's bytes.
pub(crate) fn write(rows: &[IndexRow], zstd_level: i32) -> Result<Vec<u8>, Error> {
    let schema = Arc::new(Schema::new(vec![
        Field::new(layout::INDEX_KIND, DataType::UInt8, false),
        Field::new(layout::INDEX_LAYER, DataType::UInt32, false),
        Field::new(layout::INDEX_LASER, DataType::UInt32, false),
        Field::new(layout::INDEX_CHUNK, DataType::UInt32, false),
        Field::new(layout::INDEX_NAME, DataType::Utf8, false),
        Field::new(layout::INDEX_OFFSET, DataType::UInt64, false),
        Field::new(layout::INDEX_SIZE, DataType::UInt64, false),
        Field::new(layout::INDEX_ROWS, DataType::UInt64, false),
        Field::new(layout::INDEX_SHA256, DataType::Utf8, false),
        Field::new(layout::INDEX_CRCS, DataType::Utf8, false),
        Field::new(layout::INDEX_START, DataType::Int64, false),
        Field::new(layout::INDEX_END, DataType::Int64, false),
        Field::new(layout::INDEX_TS_MIN, DataType::UInt64, false),
        Field::new(layout::INDEX_TS_MAX, DataType::UInt64, false),
        Field::new(layout::INDEX_LAYER_ID_MIN, DataType::UInt32, false),
        Field::new(layout::INDEX_LAYER_ID_MAX, DataType::UInt32, false),
        Field::new(layout::INDEX_FOOTER, DataType::Binary, false),
        Field::new(layout::INDEX_PLACES, DataType::Utf8, false),
        Field::new(layout::INDEX_LEAVES, DataType::Utf8, false),
    ]));
    let crcs: Vec<String> = rows
        .iter()
        .map(|r| serde_json::to_string(&r.crcs).expect("a list of CRCs always serializes"))
        .collect();
    let columns: Vec<ArrayRef> = vec![
        Arc::new(UInt8Array::from_iter_values(rows.iter().map(|r| r.kind))),
        Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.layer))),
        Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.laser))),
        Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.chunk))),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.member.as_str()),
        )),
        Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.offset))),
        Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.size))),
        Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.rows))),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.sha256.as_str()),
        )),
        Arc::new(StringArray::from_iter_values(
            crcs.iter().map(String::as_str),
        )),
        Arc::new(Int64Array::from_iter_values(
            rows.iter().map(|r| r.start_us),
        )),
        Arc::new(Int64Array::from_iter_values(rows.iter().map(|r| r.end_us))),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.source_ts[0]),
        )),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.source_ts[1]),
        )),
        Arc::new(UInt32Array::from_iter_values(
            rows.iter().map(|r| r.layer_id[0]),
        )),
        Arc::new(UInt32Array::from_iter_values(
            rows.iter().map(|r| r.layer_id[1]),
        )),
        Arc::new(BinaryArray::from_iter_values(
            rows.iter().map(|r| r.footer.as_slice()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.places.as_str()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.leaves.as_str()),
        )),
    ];
    let batch =
        RecordBatch::try_new(schema.clone(), columns).map_err(|e| parquet_error("the index", e))?;
    let properties = base_properties(zstd_level, Vec::new())?.build();
    let mut writer = ArrowWriter::try_new(Vec::new(), schema, Some(properties))
        .map_err(|e| parquet_error("starting the index", e))?;
    writer
        .write(&batch)
        .map_err(|e| parquet_error("writing the index", e))?;
    writer
        .into_inner()
        .map_err(|e| parquet_error("closing the index", e))
}
