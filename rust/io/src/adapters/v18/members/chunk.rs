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

//! Sensor records (section 5 of `docs/layouts/v18-members.md`): **chunks** in the order the records arrived, each closed at the end of a layer or when it is full, and at the end of
//! the build **one consolidated member** with every record sorted by sensor and time.
//!
//! A chunk's rows are sorted by sensor, then source time, then arrival, so a sensor's records are together in it. The consolidated member is built from the chunks with bounded
//! memory: each chunk is read once and its records are spilled to one file per sensor, then each sensor is sorted alone and written in row groups that never span two sensors.
//! What it holds at once is one sensor's records.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::digest::SetHash;
use arrow_array::{Array, ArrayRef, RecordBatch, StringArray, UInt32Array, UInt64Array};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use build_log_archive::ReadAt;
use build_log_model::Error;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use parquet::basic::Encoding;
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::schema::types::ColumnPath;

use super::super::layout::{self, ChunkEntry};
use super::leaves::add_record;
use super::pq::{base_properties, close, corrupt, parquet_error, Closed};
use super::Options;

fn schema() -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new(layout::SENSOR_NAME, DataType::Utf8, false),
        Field::new(layout::SOURCE_TS, DataType::UInt64, false),
        Field::new(layout::VALUE, DataType::Utf8, false),
        Field::new(layout::LAYER, DataType::UInt32, false),
    ]))
}

fn properties(
    options: &Options,
    keys: Vec<(&str, String)>,
    row_group: Option<usize>,
) -> Result<WriterProperties, Error> {
    let mut b = base_properties(options.zstd_level, keys)?
        .set_dictionary_enabled(false)
        .set_column_dictionary_enabled(ColumnPath::from(layout::SENSOR_NAME), true)
        .set_column_dictionary_enabled(ColumnPath::from(layout::LAYER), true)
        .set_column_encoding(
            ColumnPath::from(layout::SOURCE_TS),
            Encoding::DELTA_BINARY_PACKED,
        )
        .set_statistics_enabled(EnabledStatistics::Chunk);
    if let Some(rows) = row_group {
        b = b.set_max_row_group_row_count(Some(rows));
    }
    Ok(b.build())
}

fn batch(
    names: Vec<&str>,
    ts: Vec<u64>,
    values: Vec<&str>,
    labels: Vec<u32>,
) -> Result<RecordBatch, Error> {
    let columns: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from(names)),
        Arc::new(UInt64Array::from(ts)),
        Arc::new(StringArray::from(values)),
        Arc::new(UInt32Array::from(labels)),
    ];
    RecordBatch::try_new(schema(), columns)
        .map_err(|e| parquet_error("a block of sensor records", e))
}

/// One record as it arrived.
struct Rec {
    sensor: u32,
    ts: u64,
    layer: u32,
    value: String,
}

/// A closed chunk, and what its entry says of it.
pub(crate) struct ChunkClosed {
    pub closed: Closed,
    pub rows: u64,
    pub source_ts: [u64; 2],
    pub layer_id: [u32; 2],
    /// How many records of each sensor carry each layer label.
    pub places: BTreeMap<String, BTreeMap<u32, u64>>,
    /// The content digest's leaf of its records, in hex.
    pub leaf: String,
}

/// The records of the chunk being filled.
#[derive(Default)]
pub(crate) struct ChunkBuffer {
    names: Vec<String>,
    ids: HashMap<String, u32>,
    recs: Vec<Rec>,
    opened: Option<Instant>,
}

impl ChunkBuffer {
    pub fn push(&mut self, sensor: &str, ts: u64, layer: u32, value: String) {
        let id = match self.ids.get(sensor) {
            Some(id) => *id,
            None => {
                let id = self.names.len() as u32;
                self.names.push(sensor.to_string());
                self.ids.insert(sensor.to_string(), id);
                id
            }
        };
        if self.recs.is_empty() {
            self.opened = Some(Instant::now());
        }
        self.recs.push(Rec {
            sensor: id,
            ts,
            layer,
            value,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.recs.is_empty()
    }

    /// Whether it is full: as many records as a chunk holds, or open as long as a chunk may be.
    pub fn is_full(&self, options: &Options) -> bool {
        self.recs.len() >= options.sensor_chunk_records
            || self
                .opened
                .is_some_and(|t| t.elapsed() >= options.sensor_chunk_age)
    }

    /// Closes the chunk, sorted by sensor, time and arrival, and empties the buffer. `None` if it holds nothing.
    pub fn close(
        &mut self,
        options: &Options,
        keys: Vec<(&str, String)>,
    ) -> Result<Option<ChunkClosed>, Error> {
        if self.recs.is_empty() {
            return Ok(None);
        }
        let mut order: Vec<usize> = (0..self.recs.len()).collect();
        let names = &self.names;
        let recs = &self.recs;
        order.sort_by(|&a, &b| {
            names[recs[a].sensor as usize]
                .cmp(&names[recs[b].sensor as usize])
                .then(recs[a].ts.cmp(&recs[b].ts))
                .then(a.cmp(&b))
        });
        let b = batch(
            order
                .iter()
                .map(|&i| names[recs[i].sensor as usize].as_str())
                .collect(),
            order.iter().map(|&i| recs[i].ts).collect(),
            order.iter().map(|&i| recs[i].value.as_str()).collect(),
            order.iter().map(|&i| recs[i].layer).collect(),
        )?;
        let mut writer =
            ArrowWriter::try_new(Vec::new(), schema(), Some(properties(options, keys, None)?))
                .map_err(|e| parquet_error("starting a sensor chunk", e))?;
        writer
            .write(&b)
            .map_err(|e| parquet_error("writing a sensor chunk", e))?;
        let bytes = writer
            .into_inner()
            .map_err(|e| parquet_error("closing a sensor chunk", e))?;
        let ts = recs.iter().map(|r| r.ts);
        let labels = recs.iter().map(|r| r.layer);
        let mut places: BTreeMap<String, BTreeMap<u32, u64>> = BTreeMap::new();
        let mut set = SetHash::default();
        for r in recs {
            add_record(&mut set, &names[r.sensor as usize], r.ts, &r.value, r.layer);
            *places
                .entry(names[r.sensor as usize].clone())
                .or_default()
                .entry(r.layer)
                .or_default() += 1;
        }
        let closed = ChunkClosed {
            closed: close(bytes)?,
            rows: recs.len() as u64,
            source_ts: [ts.clone().min().unwrap_or(0), ts.max().unwrap_or(0)],
            layer_id: [labels.clone().min().unwrap_or(0), labels.max().unwrap_or(0)],
            places,
            leaf: crate::digest::to_hex(&set.leaf()),
        };
        self.recs.clear();
        self.opened = None;
        Ok(Some(closed))
    }
}

/// Where the consolidated member is written, and the spill files go, before it is appended: beside the archive.
pub(crate) fn temp_paths(archive: &Path) -> (PathBuf, PathBuf) {
    let mut member = archive.as_os_str().to_os_string();
    member.push(".by_sensor.tmp");
    let mut spill = archive.as_os_str().to_os_string();
    spill.push(".by_sensor.spill");
    (PathBuf::from(member), PathBuf::from(spill))
}

/// Removes what a consolidation that was interrupted left beside the archive.
pub(crate) fn remove_temps(archive: &Path) {
    let (member, spill) = temp_paths(archive);
    let _ = fs::remove_file(member);
    let _ = fs::remove_dir_all(spill);
}

fn io(what: &str) -> impl Fn(std::io::Error) -> Error + '_ {
    move |e| parquet_error(what, e)
}

/// Writes every record of `chunks` (read from `reader`, the archive) into the consolidated member at `out`, sorted by sensor, then source time, then arrival (the chunk, then its
/// row), in row groups of at most `options.by_sensor_rows` rows that never span two sensors. Returns how many records it holds.
pub(crate) fn consolidate<R: ReadAt + ?Sized>(
    reader: &R,
    chunks: &[ChunkEntry],
    out: &Path,
    spill: &Path,
    options: &Options,
    keys: Vec<(&str, String)>,
) -> Result<u64, Error> {
    fs::create_dir_all(spill).map_err(io("creating the spill folder of the sensor records"))?;
    // pass 1: every chunk once, its records to one spill file per sensor
    let mut files: HashMap<String, (PathBuf, BufWriter<File>)> = HashMap::new();
    for (ci, c) in chunks.iter().enumerate() {
        let mut bytes = vec![0u8; c.size as usize];
        reader
            .read_exact_at(c.offset, &mut bytes)
            .map_err(io("reading a sensor chunk"))?;
        let rows = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes))
            .and_then(|b| b.with_batch_size(1 << 16).build())
            .map_err(|e| parquet_error(&format!("reading `{}`", c.member), e))?;
        let mut row = 0u32;
        for batch in rows {
            let batch = batch.map_err(|e| parquet_error(&format!("reading `{}`", c.member), e))?;
            let col = |name: &str| {
                batch
                    .column_by_name(name)
                    .ok_or_else(|| corrupt(format!("`{}` has no column `{name}`", c.member)))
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
                let name = names.value(i);
                if !files.contains_key(name) {
                    let path = spill.join(format!("{}.bin", files.len()));
                    let file = File::create(&path)
                        .map_err(io("creating a spill file of the sensor records"))?;
                    files.insert(
                        name.to_string(),
                        (path, BufWriter::with_capacity(1 << 16, file)),
                    );
                }
                let (_, w) = files.get_mut(name).expect("it was just made");
                let value = values.value(i).as_bytes();
                let mut rec = Vec::with_capacity(28 + value.len());
                rec.extend_from_slice(&ts.value(i).to_le_bytes());
                rec.extend_from_slice(&(ci as u32).to_le_bytes());
                rec.extend_from_slice(&row.to_le_bytes());
                rec.extend_from_slice(&labels.value(i).to_le_bytes());
                rec.extend_from_slice(&(value.len() as u32).to_le_bytes());
                rec.extend_from_slice(value);
                w.write_all(&rec)
                    .map_err(io("writing a spill file of the sensor records"))?;
                row += 1;
            }
        }
    }
    // the spill files, in the order of their sensors' names
    let mut spilled: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (name, (path, w)) in files {
        w.into_inner()
            .map_err(|e| parquet_error("writing a spill file of the sensor records", e.error()))?;
        spilled.insert(name, path);
    }
    let writer_file = File::create(out).map_err(io("creating the consolidated sensor member"))?;
    let mut writer = ArrowWriter::try_new(
        BufWriter::with_capacity(1 << 20, writer_file),
        schema(),
        Some(properties(options, keys, Some(options.by_sensor_rows))?),
    )
    .map_err(|e| parquet_error("starting the consolidated sensor member", e))?;
    let mut total = 0u64;
    let rg = options.by_sensor_rows.max(1);
    for (name, path) in spilled {
        // pass 2: one sensor's records, sorted by time, then the chunk and the row it came from
        let mut recs: Vec<(u64, u32, u32, u32, String)> = Vec::new();
        let mut r = BufReader::with_capacity(
            1 << 16,
            File::open(&path).map_err(io("reading a spill file"))?,
        );
        let mut head = [0u8; 24];
        loop {
            match r.read_exact(&mut head) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(parquet_error("reading a spill file", e)),
            }
            let u32_at =
                |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().expect("four bytes"));
            let ts = u64::from_le_bytes(head[..8].try_into().expect("eight bytes"));
            let mut value = vec![0u8; u32_at(20) as usize];
            r.read_exact(&mut value)
                .map_err(io("reading a spill file"))?;
            let value = String::from_utf8(value)
                .map_err(|_| corrupt("a spilled value that is not UTF-8"))?;
            recs.push((ts, u32_at(8), u32_at(12), u32_at(16), value));
        }
        recs.sort_unstable_by_key(|r| (r.0, r.1, r.2));
        for group in recs.chunks(rg) {
            let b = batch(
                group.iter().map(|_| name.as_str()).collect(),
                group.iter().map(|r| r.0).collect(),
                group.iter().map(|r| r.4.as_str()).collect(),
                group.iter().map(|r| r.3).collect(),
            )?;
            writer
                .write(&b)
                .map_err(|e| parquet_error("writing the consolidated sensor member", e))?;
            // a row group of its own, so that none spans two sensors
            writer
                .flush()
                .map_err(|e| parquet_error("writing the consolidated sensor member", e))?;
            total += group.len() as u64;
        }
        let _ = fs::remove_file(&path);
    }
    let inner = writer
        .into_inner()
        .map_err(|e| parquet_error("closing the consolidated sensor member", e))?;
    inner
        .into_inner()
        .map_err(|e| parquet_error("closing the consolidated sensor member", e.error()))?
        .sync_all()
        .map_err(io("closing the consolidated sensor member"))?;
    let _ = fs::remove_dir_all(spill);
    Ok(total)
}
