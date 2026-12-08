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

//! One laser's samples in one layer, as a Parquet member: written as the samples arrive and closed when the layer ends (section 4 of `docs/layouts/v18-members.md`).
//!
//! The position channels are `DELTA_BINARY_PACKED` (as small as V18's own delta coding on real data, and readable by any Parquet tool), power is plain (a byte-stream split, like
//! HDF5's shuffle, nearly doubles real power) and state a dictionary; one row group; pages of `page_rows` samples, the unit a sample range is read in; zstd.
//!
//! **The last samples are held back.** ClearBox Capture trims the idle run at the end of a layer only when the layer ends ([`LaserMember::discard`]), and a Parquet page cannot be
//! taken back once it is encoded, so the newest `holdback` samples wait unencoded; a trim of no more than them costs nothing. A longer trim is still right: the member is decoded
//! and written again without the trimmed samples, once, when the layer ends.

use std::collections::BTreeMap;
use std::sync::Arc;

use arrow_array::{Array, ArrayRef, Float32Array, Int32Array, RecordBatch, UInt8Array};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use build_log_model::Error;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use parquet::basic::Encoding;
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::schema::types::ColumnPath;

use super::super::input::{LaserBlock, PositionChannels};
use super::super::layout;
use super::leaves::ChannelHashes;
use super::pq::{base_properties, close, parquet_error, Closed};
use super::Options;

/// A closed laser member and what its layer record says of it.
pub(crate) struct LaserClosed {
    pub closed: Closed,
    pub rows: u64,
    pub on_rows: u64,
    pub bbox: BTreeMap<String, [i32; 2]>,
    /// The content digest's leaf of each channel, by name, in hex.
    pub leaves: BTreeMap<String, String>,
}

/// The smallest and largest value of each position channel, how many samples had the laser on, and the hash of each channel's values: of the samples encoded, in order.
#[derive(Default)]
struct Summary {
    on_rows: u64,
    bbox: [Option<[i32; 2]>; 6],
    hashes: ChannelHashes,
}

impl Summary {
    fn add(&mut self, positions: &[Option<&[i32]>; 6], power: &[f32], state: &[u8]) {
        self.hashes.add(positions, power, state);
        self.on_rows += state.iter().filter(|s| **s != 0).count() as u64;
        for (k, values) in positions.iter().enumerate() {
            let Some(values) = values else { continue };
            let (Some(lo), Some(hi)) = (values.iter().min(), values.iter().max()) else {
                continue;
            };
            self.bbox[k] = Some(match self.bbox[k] {
                Some([a, b]) => [a.min(*lo), b.max(*hi)],
                None => [*lo, *hi],
            });
        }
    }
}

fn schema(channels: PositionChannels) -> SchemaRef {
    let mut fields: Vec<Field> = layout::POSITIONS
        .iter()
        .enumerate()
        .filter(|(k, _)| channels.has(*k))
        .map(|(_, name)| Field::new(*name, DataType::Int32, false))
        .collect();
    fields.push(Field::new(layout::POWER, DataType::Float32, false));
    fields.push(Field::new(layout::STATE, DataType::UInt8, false));
    Arc::new(Schema::new(fields))
}

fn properties(
    options: &Options,
    channels: PositionChannels,
    keys: Vec<(&str, String)>,
) -> Result<WriterProperties, Error> {
    let mut b = base_properties(options.zstd_level, keys)?
        .set_dictionary_enabled(false)
        // one row group per member, the layer; pages of `page_rows` samples
        .set_max_row_group_row_count(None)
        .set_max_row_group_bytes(None)
        .set_data_page_row_count_limit(options.page_rows)
        .set_data_page_size_limit(1 << 30)
        .set_write_batch_size(options.page_rows)
        .set_statistics_enabled(if options.page_statistics {
            EnabledStatistics::Page
        } else {
            EnabledStatistics::Chunk
        });
    for (k, name) in layout::POSITIONS.iter().enumerate() {
        if channels.has(k) {
            b = b.set_column_encoding(ColumnPath::from(*name), Encoding::DELTA_BINARY_PACKED);
        }
    }
    b = b
        .set_column_encoding(ColumnPath::from(layout::POWER), Encoding::PLAIN)
        .set_column_dictionary_enabled(ColumnPath::from(layout::STATE), true);
    Ok(b.build())
}

/// The samples of one laser in the open layer.
pub(crate) struct LaserMember {
    channels: PositionChannels,
    schema: SchemaRef,
    properties: WriterProperties,
    writer: ArrowWriter<Vec<u8>>,
    held_positions: [Vec<i32>; 6],
    held_power: Vec<f32>,
    held_state: Vec<u8>,
    encoded: usize,
    /// How many of the encoded samples to keep, when a trim reached into them.
    keep_encoded: Option<usize>,
    trimmed: bool,
    summary: Summary,
    holdback: usize,
    page_rows: usize,
}

impl LaserMember {
    pub fn new(
        options: &Options,
        channels: PositionChannels,
        keys: Vec<(&str, String)>,
    ) -> Result<Self, Error> {
        let schema = schema(channels);
        let properties = properties(options, channels, keys)?;
        let writer = ArrowWriter::try_new(Vec::new(), schema.clone(), Some(properties.clone()))
            .map_err(|e| parquet_error("starting a laser member", e))?;
        Ok(LaserMember {
            channels,
            schema,
            properties,
            writer,
            held_positions: Default::default(),
            held_power: Vec::new(),
            held_state: Vec::new(),
            encoded: 0,
            keep_encoded: None,
            trimmed: false,
            summary: Summary::default(),
            holdback: options.trim_holdback,
            page_rows: options.page_rows,
        })
    }

    /// The samples it holds now, trims included.
    pub fn rows(&self) -> usize {
        self.keep_encoded.unwrap_or(self.encoded) + self.held_power.len()
    }

    /// Whether it was trimmed, after which no sample is taken.
    pub fn is_trimmed(&self) -> bool {
        self.trimmed
    }

    /// Takes a block (whose channels the writer has checked), and encodes whole pages of what is older than the samples held back.
    pub fn append(&mut self, block: &LaserBlock<'_>) -> Result<(), Error> {
        for (held, samples) in self.held_positions.iter_mut().zip(block.positions) {
            if let Some(samples) = samples {
                held.extend_from_slice(samples);
            }
        }
        self.held_power.extend_from_slice(block.power);
        self.held_state.extend_from_slice(block.state);
        let ready =
            self.held_power.len().saturating_sub(self.holdback) / self.page_rows * self.page_rows;
        if ready > 0 {
            self.encode(ready)?;
        }
        Ok(())
    }

    /// Encodes the oldest `n` held samples.
    fn encode(&mut self, n: usize) -> Result<(), Error> {
        let mut columns: Vec<ArrayRef> = Vec::with_capacity(8);
        let mut taken: [Vec<i32>; 6] = Default::default();
        for k in 0..6 {
            if self.channels.has(k) {
                taken[k] = self.held_positions[k].drain(..n).collect();
            }
        }
        let power: Vec<f32> = self.held_power.drain(..n).collect();
        let state: Vec<u8> = self.held_state.drain(..n).collect();
        let views: [Option<&[i32]>; 6] =
            std::array::from_fn(|k| self.channels.has(k).then_some(taken[k].as_slice()));
        self.summary.add(&views, &power, &state);
        for (k, values) in taken.into_iter().enumerate() {
            if self.channels.has(k) {
                columns.push(Arc::new(Int32Array::from(values)));
            }
        }
        columns.push(Arc::new(Float32Array::from(power)));
        columns.push(Arc::new(UInt8Array::from(state)));
        let batch = RecordBatch::try_new(self.schema.clone(), columns)
            .map_err(|e| parquet_error("a block of laser samples", e))?;
        self.writer
            .write(&batch)
            .map_err(|e| parquet_error("writing a laser member", e))?;
        self.encoded += n;
        Ok(())
    }

    /// Drops the last `n` samples and takes no more (the caller has checked that it holds `n`).
    pub fn discard(&mut self, n: usize) {
        let held = self.held_power.len();
        let from_held = n.min(held);
        for values in &mut self.held_positions {
            values.truncate(values.len().saturating_sub(from_held));
        }
        self.held_power.truncate(held - from_held);
        self.held_state.truncate(held - from_held);
        if n > held {
            self.keep_encoded = Some(self.encoded - (n - held));
        }
        self.trimmed = true;
    }

    /// Closes the member: `None` if it holds no sample.
    pub fn close(mut self) -> Result<Option<LaserClosed>, Error> {
        let rest = self.held_power.len();
        if rest > 0 {
            self.encode(rest)?;
        }
        let rows = self.rows();
        if rows == 0 {
            return Ok(None);
        }
        let bytes = self
            .writer
            .into_inner()
            .map_err(|e| parquet_error("closing a laser member", e))?;
        let (bytes, summary) = match self.keep_encoded {
            None => (bytes, self.summary),
            Some(keep) => rewrite(bytes, keep, self.channels, &self.schema, &self.properties)?,
        };
        let bbox = summary
            .bbox
            .iter()
            .enumerate()
            .filter_map(|(k, b)| b.map(|b| (layout::POSITIONS[k].to_string(), b)))
            .collect();
        Ok(Some(LaserClosed {
            closed: close(bytes)?,
            rows: rows as u64,
            on_rows: summary.on_rows,
            bbox,
            leaves: summary.hashes.finish(),
        }))
    }
}

/// A member written again with only its first `keep` samples: a trim that reached past the samples held back.
fn rewrite(
    bytes: Vec<u8>,
    keep: usize,
    channels: PositionChannels,
    schema: &SchemaRef,
    properties: &WriterProperties,
) -> Result<(Vec<u8>, Summary), Error> {
    let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes))
        .and_then(|b| b.with_batch_size(1 << 16).build())
        .map_err(|e| parquet_error("reading a laser member back to trim it", e))?;
    let mut writer = ArrowWriter::try_new(Vec::new(), schema.clone(), Some(properties.clone()))
        .map_err(|e| parquet_error("writing a trimmed laser member", e))?;
    let mut summary = Summary::default();
    let mut left = keep;
    for batch in reader {
        if left == 0 {
            break;
        }
        let batch =
            batch.map_err(|e| parquet_error("reading a laser member back to trim it", e))?;
        let batch = batch.slice(0, left.min(batch.num_rows()));
        left -= batch.num_rows();
        let ints = |name: &str| {
            batch
                .column_by_name(name)
                .and_then(|c| c.as_any().downcast_ref::<Int32Array>())
                .map(|a| a.values().to_vec())
        };
        let positions: [Option<Vec<i32>>; 6] = std::array::from_fn(|k| {
            if channels.has(k) {
                ints(layout::POSITIONS[k])
            } else {
                None
            }
        });
        let state = batch
            .column_by_name(layout::STATE)
            .and_then(|c| c.as_any().downcast_ref::<UInt8Array>())
            .map(|a| a.values().to_vec())
            .unwrap_or_default();
        let power = batch
            .column_by_name(layout::POWER)
            .and_then(|c| c.as_any().downcast_ref::<Float32Array>())
            .map(|a| a.values().to_vec())
            .unwrap_or_default();
        summary.add(
            &std::array::from_fn(|k| positions[k].as_deref()),
            &power,
            &state,
        );
        writer
            .write(&batch)
            .map_err(|e| parquet_error("writing a trimmed laser member", e))?;
    }
    let bytes = writer
        .into_inner()
        .map_err(|e| parquet_error("closing a trimmed laser member", e))?;
    Ok((bytes, summary))
}
