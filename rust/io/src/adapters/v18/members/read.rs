//! Reading the columns of a Parquet member of an archive: **each column chunk that is needed is read whole, in one request, checked against the CRC-32 the writer recorded, and
//! decoded from memory** (the benchmark of `tooling/member-bench` measured this at twice the speed of Parquet's own page-by-page reads, with the check costing nothing measurable).

use std::io::{Cursor, Read};
use std::sync::Arc;

use arrow_array::RecordBatch;
use build_log_archive::{FileArchive, ReadAt};
use build_log_model::{Error, ReadContext};
use bytes::Bytes;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder,
};
use parquet::arrow::ProjectionMask;
use parquet::file::metadata::ParquetMetaDataReader;
use parquet::file::reader::{ChunkReader, Length};

use super::contents::Place;
use super::pq::{corrupt, parquet_error, read_footer};

/// A member's bytes: the column chunks that were read and checked, in memory; anything else (a page header the reader asks for outside them) from the file.
#[derive(Clone)]
struct Fetched {
    archive: Arc<FileArchive>,
    offset: u64,
    size: u64,
    parts: Arc<Vec<(u64, Bytes)>>,
}

impl Fetched {
    fn read_file(&self, start: u64, len: usize) -> parquet::errors::Result<Bytes> {
        let mut buffer = vec![0u8; len];
        self.archive
            .reader()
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

/// The metadata of a member: from the footer the index kept, or read from the member.
fn metadata(archive: &FileArchive, place: &Place) -> Result<ArrowReaderMetadata, Error> {
    let footer = match &place.footer {
        Some(f) => Arc::clone(f),
        None => Arc::new(read_footer(archive.reader(), place.offset, place.size)?),
    };
    let decoded = ParquetMetaDataReader::decode_metadata(&footer)
        .map_err(|e| parquet_error(&format!("reading the footer of `{}`", place.member), e))?;
    ArrowReaderMetadata::try_new(Arc::new(decoded), ArrowReaderOptions::new())
        .map_err(|e| parquet_error(&format!("reading the footer of `{}`", place.member), e))
}

/// Reads the column chunks of `columns` (by name) in the row groups `groups` (all of them if `None`), each whole and checked against its recorded CRC-32 (a member whose CRCs were not
/// recorded is read unchecked), and returns the decoded batches, which hold those columns in the order of the member's schema.
pub(crate) fn read_columns(
    archive: &Arc<FileArchive>,
    place: &Place,
    columns: &[&str],
    groups: Option<Vec<usize>>,
    context: &ReadContext,
) -> Result<Vec<RecordBatch>, Error> {
    context.check_cancelled()?;
    let meta = metadata(archive, place)?;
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
    let mut parts = Vec::new();
    for &g in &groups {
        let group = meta.metadata().row_group(g);
        for &c in &wanted {
            let (start, len) = group.column(c).byte_range();
            let mut bytes = vec![0u8; len as usize];
            archive
                .reader()
                .read_exact_at(place.offset + start, &mut bytes)
                .map_err(|e| parquet_error(&format!("reading `{}`", place.member), e))?;
            if let Some(recorded) = place.crcs.iter().find(|c| c.start == start) {
                if recorded.len != len || crc32fast::hash(&bytes) != recorded.crc {
                    return Err(corrupt(format!(
                        "the column `{}` of `{}` does not match its CRC-32: the member is damaged",
                        recorded.column, place.member
                    )));
                }
            } else if !place.crcs.is_empty() {
                return Err(corrupt(format!(
                    "`{}` has a column chunk at {start} for which no CRC-32 was recorded",
                    place.member
                )));
            }
            parts.push((start, Bytes::from(bytes)));
        }
    }
    context.check_cancelled()?;
    let fetched = Fetched {
        archive: Arc::clone(archive),
        offset: place.offset,
        size: place.size,
        parts: Arc::new(parts),
    };
    let builder = ParquetRecordBatchReaderBuilder::new_with_metadata(fetched, meta);
    let mask = ProjectionMask::leaves(builder.parquet_schema(), wanted.iter().copied());
    let reader = builder
        .with_projection(mask)
        .with_row_groups(groups)
        .with_batch_size(1 << 16)
        .build()
        .map_err(|e| parquet_error(&format!("reading `{}`", place.member), e))?;
    let mut batches = Vec::new();
    for batch in reader {
        context.check_cancelled()?;
        batches.push(batch.map_err(|e| parquet_error(&format!("decoding `{}`", place.member), e))?);
    }
    Ok(batches)
}
