//! The layer record (section 6 of the draft spec) and the consolidated index `build/index.parquet` (section 8). A layer record
//! is appended after every member of its layer and is what makes the layer complete; the index is written at the end (or at
//! recovery) from the layer records, with each member's Parquet footer so that a reader of a finished file touches no member
//! before it reads it.

use std::sync::Arc;

use arrow_array::{
    Array, ArrayRef, BinaryArray, RecordBatch, StringArray, UInt32Array, UInt64Array, UInt8Array,
};
use arrow_schema::{DataType, Field, Schema};
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use serde::{Deserialize, Serialize};

use crate::layout::Res;
use crate::members::{ChunkStats, ColCrc};

/// Where a member is and what it hashes to.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemberRef {
    pub member: String,
    /// where the member's data starts in the archive (after its local header)
    pub offset: u64,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub crcs: Vec<ColCrc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LaserRef {
    pub laser: u32,
    pub rows: u64,
    #[serde(flatten)]
    pub m: MemberRef,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SensorRef {
    pub chunk: u32,
    #[serde(flatten)]
    pub m: MemberRef,
    #[serde(flatten)]
    pub stats: ChunkStats,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerRecord {
    pub layer: u32,
    /// when the layer ended, microseconds since the epoch (the benchmark measures what a live reader sees against it)
    pub ended_us: u64,
    pub lasers: Vec<LaserRef>,
    pub sensor_chunks: Vec<SensorRef>,
}

pub fn layer_record_name(layer: u32) -> String {
    format!("build/layers/layer_{layer:05}.json")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One row of the index: a laser member (kind 0) or a sensor chunk (kind 1), with its footer when the writer kept it.
#[derive(Clone, Debug)]
pub struct IndexRow {
    pub kind: u8,
    pub layer: u32,
    pub laser: u32,
    pub chunk: u32,
    pub rows: u64,
    pub m: MemberRef,
    pub stats: ChunkStats,
    pub footer: Vec<u8>,
}

impl IndexRow {
    pub fn from_records(
        records: &[LayerRecord],
        footers: &dyn Fn(&str) -> Vec<u8>,
    ) -> Vec<IndexRow> {
        let mut out = Vec::new();
        for r in records {
            for l in &r.lasers {
                out.push(IndexRow {
                    kind: 0,
                    layer: r.layer,
                    laser: l.laser,
                    chunk: 0,
                    rows: l.rows,
                    m: l.m.clone(),
                    stats: ChunkStats::default(),
                    footer: footers(&l.m.member),
                });
            }
            for s in &r.sensor_chunks {
                out.push(IndexRow {
                    kind: 1,
                    layer: r.layer,
                    laser: 0,
                    chunk: s.chunk,
                    rows: s.stats.rows,
                    m: s.m.clone(),
                    stats: s.stats.clone(),
                    footer: footers(&s.m.member),
                });
            }
        }
        out
    }
}

/// `build/index.parquet`: one row per data member.
pub fn write_index(rows: &[IndexRow]) -> Res<Vec<u8>> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("kind", DataType::UInt8, false),
        Field::new("layer", DataType::UInt32, false),
        Field::new("laser", DataType::UInt32, false),
        Field::new("chunk", DataType::UInt32, false),
        Field::new("member", DataType::Utf8, false),
        Field::new("offset", DataType::UInt64, false),
        Field::new("size", DataType::UInt64, false),
        Field::new("rows", DataType::UInt64, false),
        Field::new("sha256", DataType::Utf8, false),
        Field::new("crcs", DataType::Utf8, false),
        Field::new("min_ts", DataType::UInt64, false),
        Field::new("max_ts", DataType::UInt64, false),
        Field::new("min_layer", DataType::UInt32, false),
        Field::new("max_layer", DataType::UInt32, false),
        Field::new("footer", DataType::Binary, false),
    ]));
    let cols: Vec<ArrayRef> = vec![
        Arc::new(UInt8Array::from_iter_values(rows.iter().map(|r| r.kind))),
        Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.layer))),
        Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.laser))),
        Arc::new(UInt32Array::from_iter_values(rows.iter().map(|r| r.chunk))),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.m.member.as_str()),
        )),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.m.offset),
        )),
        Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.m.size))),
        Arc::new(UInt64Array::from_iter_values(rows.iter().map(|r| r.rows))),
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|r| r.m.sha256.as_str()),
        )),
        Arc::new(StringArray::from_iter_values(
            rows.iter()
                .map(|r| serde_json::to_string(&r.m.crcs).unwrap_or_default()),
        )),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.stats.min_ts),
        )),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|r| r.stats.max_ts),
        )),
        Arc::new(UInt32Array::from_iter_values(
            rows.iter().map(|r| r.stats.min_layer),
        )),
        Arc::new(UInt32Array::from_iter_values(
            rows.iter().map(|r| r.stats.max_layer),
        )),
        Arc::new(BinaryArray::from_iter_values(
            rows.iter().map(|r| r.footer.as_slice()),
        )),
    ];
    let mut w = ArrowWriter::try_new(Vec::new(), schema.clone(), None)?;
    w.write(&RecordBatch::try_new(schema, cols)?)?;
    Ok(w.into_inner()?)
}

pub fn read_index(bytes: Vec<u8>) -> Res<Vec<IndexRow>> {
    let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes))?
        .with_batch_size(1 << 20)
        .build()?;
    let mut out = Vec::new();
    for batch in reader {
        let b = batch?;
        macro_rules! col {
            ($i:expr, $t:ty) => {
                b.column($i)
                    .as_any()
                    .downcast_ref::<$t>()
                    .ok_or("index column type")?
            };
        }
        let (kind, layer, laser, chunk) = (
            col!(0, UInt8Array),
            col!(1, UInt32Array),
            col!(2, UInt32Array),
            col!(3, UInt32Array),
        );
        let (member, offset, size, rows) = (
            col!(4, StringArray),
            col!(5, UInt64Array),
            col!(6, UInt64Array),
            col!(7, UInt64Array),
        );
        let (sha, crcs) = (col!(8, StringArray), col!(9, StringArray));
        let (min_ts, max_ts, min_l, max_l) = (
            col!(10, UInt64Array),
            col!(11, UInt64Array),
            col!(12, UInt32Array),
            col!(13, UInt32Array),
        );
        let footer = col!(14, BinaryArray);
        for i in 0..b.num_rows() {
            out.push(IndexRow {
                kind: kind.value(i),
                layer: layer.value(i),
                laser: laser.value(i),
                chunk: chunk.value(i),
                rows: rows.value(i),
                m: MemberRef {
                    member: member.value(i).to_string(),
                    offset: offset.value(i),
                    size: size.value(i),
                    sha256: sha.value(i).to_string(),
                    crcs: serde_json::from_str(crcs.value(i)).unwrap_or_default(),
                },
                stats: ChunkStats {
                    rows: rows.value(i),
                    min_ts: min_ts.value(i),
                    max_ts: max_ts.value(i),
                    min_layer: min_l.value(i),
                    max_layer: max_l.value(i),
                },
                footer: footer.value(i).to_vec(),
            });
        }
        let _ = b.column(0).len();
    }
    Ok(out)
}
