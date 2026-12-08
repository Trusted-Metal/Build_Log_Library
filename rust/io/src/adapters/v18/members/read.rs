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

//! Reading the columns of a Parquet member of an archive: **each column chunk that is needed is read whole, in one request, checked against the CRC-32 the writer recorded, and
//! decoded from memory** (the benchmark of `tooling/member-bench` measured this at twice the speed of Parquet's own page-by-page reads, with the check costing nothing measurable).

use std::io::{Cursor, Read};
use std::sync::Arc;

use arrow_array::RecordBatch;
use build_log_archive::ReadAt;
use build_log_model::{Error, ReadContext, CANCEL_CHECK_INTERVAL};
use bytes::Bytes;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder,
};
use parquet::arrow::ProjectionMask;
use parquet::file::metadata::ParquetMetaDataReader;
use parquet::file::reader::{ChunkReader, Length};

use super::contents::{FileBytes, Place};
use super::pq::{corrupt, parquet_error, read_footer};

/// A member's bytes: the column chunks that were read and checked, in memory; anything else (a page header the reader asks for outside them) from the file.
#[derive(Clone)]
struct Fetched {
    bytes: FileBytes,
    offset: u64,
    size: u64,
    parts: Arc<Vec<(u64, Bytes)>>,
}

impl Fetched {
    fn read_file(&self, start: u64, len: usize) -> parquet::errors::Result<Bytes> {
        within(start, len as u64, self.size).map_err(|detail| {
            parquet::errors::ParquetError::General(format!("a read outside the member: {detail}"))
        })?;
        let mut buffer = vec![0u8; len];
        self.bytes
            .read_exact_at(self.offset + start, &mut buffer)
            .map_err(|e| parquet::errors::ParquetError::External(Box::new(e)))?;
        Ok(Bytes::from(buffer))
    }
}

impl Length for Fetched {
    fn len(&self) -> u64 {
        self.size
    }
}

impl ChunkReader for Fetched {
    type T = Box<dyn Read + Send>;

    fn get_read(&self, start: u64) -> parquet::errors::Result<Self::T> {
        for (at, bytes) in self.parts.iter() {
            if start >= *at && start < at + bytes.len() as u64 {
                return Ok(Box::new(Cursor::new(bytes.slice((start - at) as usize..))));
            }
        }
        let rest = (self.size.saturating_sub(start)) as usize;
        Ok(Box::new(Cursor::new(self.read_file(start, rest)?)))
    }

    fn get_bytes(&self, start: u64, length: usize) -> parquet::errors::Result<Bytes> {
        for (at, bytes) in self.parts.iter() {
            if start >= *at && start + length as u64 <= at + bytes.len() as u64 {
                return Ok(bytes.slice((start - at) as usize..(start - at) as usize + length));
            }
        }
        self.read_file(start, length)
    }
}

/// Whether `len` bytes at `start` lie inside a member of `size` bytes; checked before anything is allocated or read, because the place comes from the member's own footer.
fn within(start: u64, len: u64, size: u64) -> Result<(), String> {
    match start.checked_add(len) {
        Some(end) if end <= size => Ok(()),
        _ => Err(format!(
            "{len} bytes at {start} in a member of {size} bytes"
        )),
    }
}

/// The metadata of a member: from the footer the index kept, or read from the member.
fn metadata(bytes: &dyn ReadAt, place: &Place) -> Result<ArrowReaderMetadata, Error> {
    let footer = match &place.footer {
        Some(f) => Arc::clone(f),
        None => Arc::new(read_footer(bytes, place.offset, place.size)?),
    };
    let decoded = ParquetMetaDataReader::decode_metadata(&footer)
        .map_err(|e| parquet_error(&format!("reading the footer of `{}`", place.member), e))?;
    ArrowReaderMetadata::try_new(Arc::new(decoded), ArrowReaderOptions::new())
        .map_err(|e| parquet_error(&format!("reading the footer of `{}`", place.member), e))
}

/// How far a read has come, in rows decoded. One `Scan` follows a whole read, which can cover several members (a sensor read over many chunks), and reports to the context's sink after
/// every decoded batch (so at least every [`CANCEL_CHECK_INTERVAL`] rows) and once more when the read is complete; what it reports never goes backwards.
pub(crate) struct Scan {
    done: u64,
    total: Option<u64>,
}

impl Scan {
    /// A read of one member: its total is the rows of the row groups the read selects.
    pub(crate) fn new() -> Self {
        Scan {
            done: 0,
            total: None,
        }
    }

    /// A read of several members that hold `total` rows between them.
    pub(crate) fn of(total: u64) -> Self {
        Scan {
            done: 0,
            total: Some(total),
        }
    }

    /// Reports that the read is complete.
    pub(crate) fn finish(&self, context: &ReadContext) {
        let total = self.total.unwrap_or(0).max(self.done);
        context.report(total, total);
    }
}

/// Reads the column chunks of `columns` (by name) in the row groups `groups` (all of them if `None`), each whole and checked against its recorded CRC-32, and returns the decoded
/// batches, which hold those columns in the order of the member's schema. A column chunk is refused, not read unchecked, if no CRC-32 was recorded for it (an empty list included), if the
/// CRC-32 recorded at its place is of another column (an index whose footer names the columns differently from the member), or if its place in the footer lies outside the member.
/// The token is checked before each column chunk is fetched and after each batch of at most [`CANCEL_CHECK_INTERVAL`] rows, and `scan` hears each batch.
pub(crate) fn read_columns(
    bytes: &FileBytes,
    place: &Place,
    columns: &[&str],
    groups: Option<Vec<usize>>,
    context: &ReadContext,
    scan: &mut Scan,
) -> Result<Vec<RecordBatch>, Error> {
    context.check_cancelled()?;
    let meta = metadata(bytes.as_ref(), place)?;
    let schema = meta.metadata().file_metadata().schema_descr_ptr();
    let mut wanted = Vec::new();
    for name in columns {
        let at = (0..schema.num_columns())
            .find(|&i| schema.column(i).name() == *name)
            .ok_or_else(|| corrupt(format!("`{}` has no column `{name}`", place.member)))?;
        wanted.push(at);
    }
    let all_groups: Vec<usize> = (0..meta.metadata().num_row_groups()).collect();
    let groups = groups.unwrap_or(all_groups);
    let rows: u64 = groups
        .iter()
        .map(|&g| meta.metadata().row_group(g).num_rows().max(0) as u64)
        .sum();
    let total = *scan.total.get_or_insert(rows);
    let mut parts = Vec::new();
    for &g in &groups {
        let group = meta.metadata().row_group(g);
        for (&c, name) in wanted.iter().zip(columns) {
            context.check_cancelled()?;
            let (start, len) = group.column(c).byte_range();
            within(start, len, place.size).map_err(|detail| {
                corrupt(format!(
                    "the footer of `{}` places a column chunk outside the member ({detail})",
                    place.member
                ))
            })?;
            let Some(recorded) = place.crcs.iter().find(|c| c.start == start) else {
                return Err(corrupt(format!(
                    "`{}` has a column chunk at {start} for which no CRC-32 was recorded",
                    place.member
                )));
            };
            if recorded.column != *name {
                return Err(corrupt(format!(
                    "`{}` has `{name}` at {start} by its footer, and the CRC-32 recorded there is of the column `{}`",
                    place.member, recorded.column
                )));
            }
            if recorded.len != len {
                return Err(corrupt(format!(
                    "the column `{}` of `{}` has {len} bytes in its footer and {} in its CRC-32 record",
                    recorded.column, place.member, recorded.len
                )));
            }
            let mut chunk = vec![0u8; len as usize];
            bytes
                .read_exact_at(place.offset + start, &mut chunk)
                .map_err(|e| parquet_error(&format!("reading `{}`", place.member), e))?;
            if crc32fast::hash(&chunk) != recorded.crc {
                return Err(corrupt(format!(
                    "the column `{}` of `{}` does not match its CRC-32: the member is damaged",
                    recorded.column, place.member
                )));
            }
            parts.push((start, Bytes::from(chunk)));
        }
    }
    context.check_cancelled()?;
    let fetched = Fetched {
        bytes: Arc::clone(bytes),
        offset: place.offset,
        size: place.size,
        parts: Arc::new(parts),
    };
    let builder = ParquetRecordBatchReaderBuilder::new_with_metadata(fetched, meta);
    let mask = ProjectionMask::leaves(builder.parquet_schema(), wanted.iter().copied());
    let reader = builder
        .with_projection(mask)
        .with_row_groups(groups)
        .with_batch_size(CANCEL_CHECK_INTERVAL)
        .build()
        .map_err(|e| parquet_error(&format!("reading `{}`", place.member), e))?;
    let mut batches = Vec::new();
    for batch in reader {
        context.check_cancelled()?;
        let batch = batch.map_err(|e| parquet_error(&format!("decoding `{}`", place.member), e))?;
        scan.done += batch.num_rows() as u64;
        context.report(scan.done, total.max(scan.done));
        batches.push(batch);
    }
    Ok(batches)
}
