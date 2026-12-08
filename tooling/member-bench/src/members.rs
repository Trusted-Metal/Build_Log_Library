//! One layer of one laser as a member: Parquet (its own encodings, or our delta coding first) or a native chunk format (our
//! delta coding, byte shuffle and deflate per 10,000-sample chunk, exactly the bytes HDF5's filters would compress). Every
//! format is written **as the samples arrive**, one whole chunk at a time, and closed at the end of the layer. Sensor records
//! are Parquet chunks (section 5 of the draft spec).

use std::io::{Read, Write};
use std::ops::Range;
use std::sync::Arc;

use arrow_array::{
    Array, ArrayRef, Float32Array, Float64Array, Int32Array, RecordBatch, StringArray, UInt32Array,
    UInt64Array, UInt8Array,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use bytes::Bytes;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder, RowSelection,
};
use parquet::arrow::{ArrowWriter, ProjectionMask};
use parquet::basic::{Compression, Encoding, GzipLevel, ZstdLevel};
use parquet::file::metadata::{PageIndexPolicy, ParquetMetaDataReader};
use parquet::file::properties::{EnabledStatistics, WriterProperties};
use parquet::file::reader::{ChunkReader, Length};
use parquet::schema::types::ColumnPath;

use crate::codec;
use crate::gen::LaserLayer;
use crate::layout::Res;
use crate::zip64::read_at;

pub const COLS: [&str; 8] = ["ax", "ay", "az", "cx", "cy", "cz", "power", "state"];

/// The samples of one laser in one layer, for the channels that were asked for.
#[derive(Default, Debug, PartialEq)]
pub struct Cols {
    pub pos: [Option<Vec<i32>>; 6],
    pub power: Option<Vec<f32>>,
    pub state: Option<Vec<u8>>,
}

impl Cols {
    pub fn rows(&self) -> u64 {
        self.pos
            .iter()
            .flatten()
            .map(|v| v.len() as u64)
            .sum::<u64>()
            + self.power.as_ref().map_or(0, |v| v.len() as u64)
            + self.state.as_ref().map_or(0, |v| v.len() as u64)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    /// Parquet with its own encodings: delta for the coordinates, plain power, dictionary for state.
    Pq {
        ourcodec: bool,
        comp: Comp,
        page_stats: bool,
    },
    /// Our delta coding, byte shuffle and deflate, per chunk.
    Native { level: u32 },
}

#[derive(Clone, Copy, Debug)]
pub enum Comp {
    Zstd(i32),
    Gzip(u32),
}

impl Comp {
    pub fn parse(s: &str) -> Res<Comp> {
        if let Some(l) = s.strip_prefix("zstd") {
            return Ok(Comp::Zstd(l.parse()?));
        }
        if let Some(l) = s.strip_prefix("gzip") {
            return Ok(Comp::Gzip(l.parse()?));
        }
        Err(format!("unknown compression '{s}' (zstdN or gzipN)").into())
    }
    pub fn parquet(self) -> Res<Compression> {
        Ok(match self {
            Comp::Zstd(l) => Compression::ZSTD(ZstdLevel::try_new(l)?),
            Comp::Gzip(l) => Compression::GZIP(GzipLevel::try_new(l)?),
        })
    }
}

impl Kind {
    pub fn extension(&self) -> &'static str {
        match self {
            Kind::Pq { .. } => "parquet",
            Kind::Native { .. } => "lbln",
        }
    }
}

/// A column chunk's place in its member and the CRC-32 of its bytes (Parquet's Rust writer writes no page checksums).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ColCrc {
    pub col: usize,
    pub start: u64,
    pub len: u64,
    pub crc: u32,
}

// ---- Parquet --------------------------------------------------------------------------------------------------------------

fn pq_schema(ourcodec: bool) -> SchemaRef {
    let pos = if ourcodec {
        DataType::UInt32
    } else {
        DataType::Int32
    };
    let mut fields: Vec<Field> = COLS[..6]
        .iter()
        .map(|n| Field::new(*n, pos.clone(), false))
        .collect();
    fields.push(Field::new("power", DataType::Float32, false));
    fields.push(Field::new("state", DataType::UInt8, false));
    Arc::new(Schema::new(fields))
}

fn stats(page_stats: bool) -> EnabledStatistics {
    if page_stats {
        EnabledStatistics::Page
    } else {
        EnabledStatistics::Chunk
    }
}

fn pq_props(ourcodec: bool, comp: Comp, chunk: usize, page_stats: bool) -> Res<WriterProperties> {
    let mut b = WriterProperties::builder()
        .set_compression(comp.parquet()?)
        .set_dictionary_enabled(false)
        // one row group per member (the layer), pages of one chunk: the same random-access unit as the HDF5 chunk
        .set_max_row_group_row_count(None)
        .set_max_row_group_bytes(None)
        .set_data_page_row_count_limit(chunk)
        .set_data_page_size_limit(1 << 30)
        .set_write_batch_size(chunk)
        .set_statistics_enabled(stats(page_stats));
    for n in &COLS[..6] {
        b = b.set_column_encoding(
            ColumnPath::from(*n),
            if ourcodec {
                Encoding::BYTE_STREAM_SPLIT
            } else {
                Encoding::DELTA_BINARY_PACKED
            },
        );
    }
    // power is stored plain: a byte-stream split (Parquet's shuffle) nearly doubles real laser power, as F30 found for HDF5's shuffle
    b = b.set_column_encoding(ColumnPath::from("power"), Encoding::PLAIN);
    b = b.set_column_dictionary_enabled(ColumnPath::from("state"), true);
    Ok(b.build())
}

/// The footer's metadata bytes (the thrift `FileMetaData`) of a closed Parquet file, and the CRC-32 of each column chunk.
fn pq_close(bytes: &[u8]) -> Res<(Vec<u8>, Vec<ColCrc>)> {
    let n = bytes.len();
    let meta_len = u32::from_le_bytes(bytes[n - 8..n - 4].try_into()?) as usize;
    let meta = bytes[n - 8 - meta_len..n - 8].to_vec();
    let md = ParquetMetaDataReader::decode_metadata(&meta)?;
    let mut crcs = Vec::new();
    for rg in md.row_groups() {
        for (col, c) in rg.columns().iter().enumerate() {
            let (start, len) = c.byte_range();
            let crc = crc32fast::hash(&bytes[start as usize..(start + len) as usize]);
            crcs.push(ColCrc {
                col,
                start,
                len,
                crc,
            });
        }
    }
    Ok((meta, crcs))
}

/// One open member: the samples of one laser in the current layer, written chunk by chunk.
pub enum MemberWriter {
    Pq {
        w: ArrowWriter<Vec<u8>>,
        schema: SchemaRef,
        ourcodec: bool,
        chunk: usize,
    },
    Native(NativeWriter),
}

/// What a closed member is: its bytes, the metadata a consolidated index keeps for it, and its column chunks' CRCs.
pub struct Closed {
    pub bytes: Vec<u8>,
    pub meta: Vec<u8>,
    pub crcs: Vec<ColCrc>,
}

impl MemberWriter {
    pub fn new(kind: Kind, chunk: usize) -> Res<MemberWriter> {
        Ok(match kind {
            Kind::Pq {
                ourcodec,
                comp,
                page_stats,
            } => {
                let schema = pq_schema(ourcodec);
                let w = ArrowWriter::try_new(
                    Vec::with_capacity(8 << 20),
                    schema.clone(),
                    Some(pq_props(ourcodec, comp, chunk, page_stats)?),
                )?;
                MemberWriter::Pq {
                    w,
                    schema,
                    ourcodec,
                    chunk,
                }
            }
            Kind::Native { level } => MemberWriter::Native(NativeWriter::new(level, chunk)),
        })
    }

    /// Samples `a..b`, which start at a chunk boundary (whole chunks, or the last partial chunk of the layer).
    pub fn write(&mut self, d: &LaserLayer, a: usize, b: usize) -> Res<()> {
        match self {
            MemberWriter::Pq {
                w,
                schema,
                ourcodec,
                chunk,
            } => {
                let mut cols: Vec<ArrayRef> = Vec::with_capacity(8);
                for p in &d.pos {
                    if *ourcodec {
                        let mut z = Vec::with_capacity(b - a);
                        codec::encode(&p[a..b], *chunk, &mut z)?;
                        cols.push(Arc::new(UInt32Array::from(z)));
                    } else {
                        cols.push(Arc::new(Int32Array::from(p[a..b].to_vec())));
                    }
                }
                cols.push(Arc::new(Float32Array::from(d.power[a..b].to_vec())));
                cols.push(Arc::new(UInt8Array::from(d.state[a..b].to_vec())));
                w.write(&RecordBatch::try_new(schema.clone(), cols)?)?;
            }
            MemberWriter::Native(n) => n.write(d, a, b)?,
        }
        Ok(())
    }

    pub fn finish(self) -> Res<Closed> {
        match self {
            MemberWriter::Pq { w, .. } => {
                let bytes = w.into_inner()?;
                let (meta, crcs) = pq_close(&bytes)?;
                Ok(Closed { bytes, meta, crcs })
            }
            MemberWriter::Native(n) => {
                let (bytes, meta) = n.finish()?;
                Ok(Closed {
                    bytes,
                    meta,
                    crcs: Vec::new(),
                })
            }
        }
    }
}

// ---- native chunks --------------------------------------------------------------------------------------------------------

const NATIVE_MAGIC: &[u8; 8] = b"LBLNAT01";

/// `LBLNAT01`, the compressed chunks, then the chunk table and its length and `LBLN`. Each chunk: zlib of (coordinates: our
/// delta coding then a 4-byte shuffle; power: the f32 bytes; state: the bytes), with a CRC-32 of the stored chunk.
pub struct NativeWriter {
    buf: Vec<u8>,
    level: u32,
    chunk: usize,
    rows: u64,
    /// per channel: (offset, stored length, rows, crc32)
    table: [Vec<(u64, u32, u32, u32)>; 8],
}

fn shuffle4(src: &[u8]) -> Vec<u8> {
    let n = src.len() / 4;
    let mut out = vec![0u8; src.len()];
    for i in 0..n {
        for j in 0..4 {
            out[j * n + i] = src[i * 4 + j];
        }
    }
    out
}

fn unshuffle4(src: &[u8]) -> Vec<u8> {
    let n = src.len() / 4;
    let mut out = vec![0u8; src.len()];
    for i in 0..n {
        for j in 0..4 {
            out[i * 4 + j] = src[j * n + i];
        }
    }
    out
}

fn deflate(bytes: &[u8], level: u32) -> Res<Vec<u8>> {
    let mut e = flate2::write::ZlibEncoder::new(
        Vec::with_capacity(bytes.len() / 2),
        flate2::Compression::new(level),
    );
    e.write_all(bytes)?;
    Ok(e.finish()?)
}

fn inflate(bytes: &[u8], raw_len: usize) -> Res<Vec<u8>> {
    let mut out = Vec::with_capacity(raw_len);
    flate2::read::ZlibDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}

impl NativeWriter {
    fn new(level: u32, chunk: usize) -> NativeWriter {
        let mut buf = Vec::with_capacity(8 << 20);
        buf.extend_from_slice(NATIVE_MAGIC);
        NativeWriter {
            buf,
            level,
            chunk,
            rows: 0,
            table: Default::default(),
        }
    }

    fn push(&mut self, ch: usize, stored: Vec<u8>, rows: usize) {
        let crc = crc32fast::hash(&stored);
        self.table[ch].push((self.buf.len() as u64, stored.len() as u32, rows as u32, crc));
        self.buf.extend_from_slice(&stored);
    }

    fn write(&mut self, d: &LaserLayer, a: usize, b: usize) -> Res<()> {
        for lo in (a..b).step_by(self.chunk) {
            let hi = (lo + self.chunk).min(b);
            let rows = hi - lo;
            for k in 0..6 {
                let mut z = Vec::with_capacity(rows);
                codec::encode_chunk(&d.pos[k][lo..hi], &mut z)?;
                let raw: Vec<u8> = z.iter().flat_map(|v| v.to_le_bytes()).collect();
                let stored = deflate(&shuffle4(&raw), self.level)?;
                self.push(k, stored, rows);
            }
            let raw: Vec<u8> = d.power[lo..hi]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let stored = deflate(&raw, self.level)?;
            self.push(6, stored, rows);
            let stored = deflate(&d.state[lo..hi], self.level)?;
            self.push(7, stored, rows);
            self.rows += rows as u64;
        }
        Ok(())
    }

    fn finish(mut self) -> Res<(Vec<u8>, Vec<u8>)> {
        let mut t = Vec::new();
        t.extend(self.rows.to_le_bytes());
        t.extend((self.chunk as u32).to_le_bytes());
        for ch in &self.table {
            t.extend((ch.len() as u32).to_le_bytes());
            for (off, len, rows, crc) in ch {
                t.extend(off.to_le_bytes());
                t.extend(len.to_le_bytes());
                t.extend(rows.to_le_bytes());
                t.extend(crc.to_le_bytes());
            }
        }
        self.buf.extend_from_slice(&t);
        self.buf.extend((t.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(b"LBLN");
        Ok((self.buf, t))
    }
}

struct NativeTable {
    channels: Vec<Vec<(u64, u32, u32, u32)>>,
}

fn parse_native_table(t: &[u8]) -> Res<NativeTable> {
    let mut i = 12;
    let mut channels = Vec::with_capacity(8);
    for _ in 0..8 {
        let n = u32::from_le_bytes(t[i..i + 4].try_into()?) as usize;
        i += 4;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push((
                u64::from_le_bytes(t[i..i + 8].try_into()?),
                u32::from_le_bytes(t[i + 8..i + 12].try_into()?),
                u32::from_le_bytes(t[i + 12..i + 16].try_into()?),
                u32::from_le_bytes(t[i + 16..i + 20].try_into()?),
            ));
            i += 20;
        }
        channels.push(v);
    }
    Ok(NativeTable { channels })
}

// ---- reading a member in place --------------------------------------------------------------------------------------------

/// A member of the archive as a byte range, for Parquet's reader: it asks for the footer and then for the pages it needs, and
/// only those bytes are read.
#[derive(Clone)]
pub struct Slice {
    pub file: Arc<std::fs::File>,
    pub base: u64,
    pub len: u64,
}

pub struct SliceRead {
    file: Arc<std::fs::File>,
    pos: u64,
    end: u64,
}

impl Read for SliceRead {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (buf.len() as u64).min(self.end - self.pos) as usize;
        if n == 0 {
            return Ok(0);
        }
        read_at(&self.file, self.pos, &mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Length for Slice {
    fn len(&self) -> u64 {
        self.len
    }
}

impl ChunkReader for Slice {
    type T = SliceRead;
    fn get_read(&self, start: u64) -> parquet::errors::Result<SliceRead> {
        Ok(SliceRead {
            file: self.file.clone(),
            pos: self.base + start,
            end: self.base + self.len,
        })
    }
    fn get_bytes(&self, start: u64, length: usize) -> parquet::errors::Result<Bytes> {
        let mut v = vec![0u8; length];
        read_at(&self.file, self.base + start, &mut v)
            .map_err(|e| parquet::errors::ParquetError::External(Box::new(e)))?;
        Ok(Bytes::from(v))
    }
}

/// A member whose needed column chunks were read whole, checked against their CRC-32 and kept in memory; Parquet's reader
/// then takes its pages from memory, so the check costs no second read.
#[derive(Clone)]
struct Checked {
    base: Slice,
    parts: Arc<Vec<(u64, Bytes)>>,
}

impl Checked {
    fn part(&self, start: u64, len: u64) -> Option<Bytes> {
        self.parts.iter().find_map(|(s, b)| {
            (start >= *s && start + len <= s + b.len() as u64)
                .then(|| b.slice((start - s) as usize..(start - s + len) as usize))
        })
    }
}

pub enum CheckedRead {
    Mem(std::io::Cursor<Bytes>),
    File(SliceRead),
}

impl Read for CheckedRead {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            CheckedRead::Mem(c) => c.read(buf),
            CheckedRead::File(f) => f.read(buf),
        }
    }
}

impl Length for Checked {
    fn len(&self) -> u64 {
        self.base.len
    }
}

impl ChunkReader for Checked {
    type T = CheckedRead;
    fn get_read(&self, start: u64) -> parquet::errors::Result<CheckedRead> {
        for (s, b) in self.parts.iter() {
            if start >= *s && start < s + b.len() as u64 {
                return Ok(CheckedRead::Mem(std::io::Cursor::new(
                    b.slice((start - s) as usize..),
                )));
            }
        }
        Ok(CheckedRead::File(self.base.get_read(start)?))
    }
    fn get_bytes(&self, start: u64, length: usize) -> parquet::errors::Result<Bytes> {
        match self.part(start, length as u64) {
            Some(b) => Ok(b),
            None => self.base.get_bytes(start, length),
        }
    }
}

/// What is known of a member before reading it: from the consolidated index, its footer (decoded on first use) or its
/// native chunk table; otherwise nothing, and its footer is read from the member.
#[derive(Clone)]
pub enum Known {
    Nothing,
    PqBytes(Arc<Vec<u8>>),
    Pq(ArrowReaderMetadata),
    Native(Arc<Vec<u8>>),
}

pub fn known_from_index(kind: Kind, meta: Vec<u8>) -> Known {
    if meta.is_empty() {
        return Known::Nothing;
    }
    match kind {
        Kind::Pq { .. } => Known::PqBytes(Arc::new(meta)),
        Kind::Native { .. } => Known::Native(Arc::new(meta)),
    }
}

/// The footer of a Parquet member, from what is known or from the member itself. Decodes an index's footer bytes once and
/// keeps the result in `known`.
pub fn pq_metadata(s: &Slice, known: &mut Known, page_index: bool) -> Res<ArrowReaderMetadata> {
    let policy = if page_index {
        PageIndexPolicy::Required
    } else {
        PageIndexPolicy::Skip
    };
    if page_index {
        // the page index is not in the footer bytes an index keeps: it is read from the member
        let opts = ArrowReaderOptions::new().with_page_index_policy(policy);
        return Ok(ArrowReaderMetadata::load(s, opts)?);
    }
    match known {
        Known::Pq(m) => Ok(m.clone()),
        Known::PqBytes(b) => {
            let md = ParquetMetaDataReader::decode_metadata(b)?;
            let m = ArrowReaderMetadata::try_new(Arc::new(md), ArrowReaderOptions::new())?;
            *known = Known::Pq(m.clone());
            Ok(m)
        }
        _ => Ok(ArrowReaderMetadata::load(
            s,
            ArrowReaderOptions::new().with_page_index_policy(policy),
        )?),
    }
}

/// How a member is read.
#[derive(Default, Clone)]
pub struct ReadOpts<'a> {
    /// The column chunks' CRC-32s: each needed column chunk is read whole and checked before it is decoded.
    pub crcs: Option<&'a [ColCrc]>,
    /// Only these rows (sample indexes in the layer), through the page offset index.
    pub rows: Option<Range<usize>>,
    /// Each needed column chunk is read whole in one request (as with CRCs, without the check); otherwise Parquet's reader
    /// fetches page by page.
    pub prefetch: bool,
}

/// Reads the channels `want` (indexes into [`COLS`]) of one member.
pub fn read_member(
    kind: Kind,
    s: &Slice,
    known: &mut Known,
    want: &[usize],
    chunk: usize,
    opts: &ReadOpts,
) -> Res<Cols> {
    match kind {
        Kind::Pq { ourcodec, .. } => read_pq(s, known, want, ourcodec, chunk, opts),
        Kind::Native { .. } => read_native(s, known, want, opts.rows.clone()),
    }
}

fn read_pq(
    s: &Slice,
    known: &mut Known,
    want: &[usize],
    ourcodec: bool,
    chunk: usize,
    opts: &ReadOpts,
) -> Res<Cols> {
    let meta = pq_metadata(s, known, opts.rows.is_some())?;
    let total = meta.metadata().file_metadata().num_rows() as usize;
    // our delta coding restarts every `chunk` values, so a range is read from the restart point before it and the values
    // before the range are dropped after decoding
    let lead = match (&opts.rows, ourcodec) {
        (Some(r), true) => r.start % chunk,
        _ => 0,
    };
    let selection = opts.rows.clone().map(|r| {
        RowSelection::from_consecutive_ranges(std::iter::once(r.start - lead..r.end), total)
    });
    let mut out = Cols::default();
    let mut zs: [Vec<u32>; 6] = Default::default();
    let mut take = |batch: RecordBatch| -> Res<()> {
        for &k in want {
            let col = batch
                .column_by_name(COLS[k])
                .ok_or("a requested column is missing")?;
            match k {
                0..=5 if ourcodec => zs[k].extend_from_slice(
                    col.as_any()
                        .downcast_ref::<UInt32Array>()
                        .ok_or("type")?
                        .values(),
                ),
                0..=5 => out.pos[k].get_or_insert_with(Vec::new).extend_from_slice(
                    col.as_any()
                        .downcast_ref::<Int32Array>()
                        .ok_or("type")?
                        .values(),
                ),
                6 => out.power.get_or_insert_with(Vec::new).extend_from_slice(
                    col.as_any()
                        .downcast_ref::<Float32Array>()
                        .ok_or("type")?
                        .values(),
                ),
                _ => out.state.get_or_insert_with(Vec::new).extend_from_slice(
                    col.as_any()
                        .downcast_ref::<UInt8Array>()
                        .ok_or("type")?
                        .values(),
                ),
            }
        }
        Ok(())
    };
    match (opts.crcs, opts.prefetch && opts.rows.is_none()) {
        (Some(_), _) | (None, true) => {
            // each needed column chunk in one read (checked against its CRC-32 if there are CRCs), then decoded from memory;
            // a range read with CRCs reads its whole column chunks too, as a page cannot be checked on its own
            let rg = meta.metadata().row_group(0);
            let mut parts = Vec::new();
            for &k in want {
                let (start, len) = rg.column(k).byte_range();
                let bytes = s.get_bytes(start, len as usize)?;
                if let Some(crcs) = opts.crcs {
                    let c = crcs
                        .iter()
                        .find(|c| c.col == k)
                        .ok_or("no CRC for a column")?;
                    if (c.start, c.len) != (start, len) || crc32fast::hash(&bytes) != c.crc {
                        return Err(format!("column {} does not match its CRC-32", COLS[k]).into());
                    }
                }
                parts.push((start, bytes));
            }
            let checked = Checked {
                base: s.clone(),
                parts: Arc::new(parts),
            };
            let b = ParquetRecordBatchReaderBuilder::new_with_metadata(checked, meta);
            let mask = ProjectionMask::roots(b.parquet_schema(), want.iter().copied());
            let mut b = b.with_projection(mask).with_batch_size(1 << 20);
            if let Some(sel) = selection {
                b = b.with_row_selection(sel);
            }
            for batch in b.build()? {
                take(batch?)?;
            }
        }
        _ => {
            let b = ParquetRecordBatchReaderBuilder::new_with_metadata(s.clone(), meta);
            let mask = ProjectionMask::roots(b.parquet_schema(), want.iter().copied());
            let mut b = b.with_projection(mask).with_batch_size(1 << 20);
            if let Some(sel) = selection {
                b = b.with_row_selection(sel);
            }
            for batch in b.build()? {
                take(batch?)?;
            }
        }
    }
    if ourcodec {
        for &k in want.iter().filter(|k| **k < 6) {
            let mut v = Vec::with_capacity(zs[k].len());
            codec::decode(&zs[k], chunk, &mut v);
            out.pos[k] = Some(v);
        }
    }
    if lead > 0 {
        // power and state were read from the restart point too, so every column gets the same prefix dropped
        for v in out.pos.iter_mut().flatten() {
            v.drain(..lead);
        }
        if let Some(v) = out.power.as_mut() {
            v.drain(..lead);
        }
        if let Some(v) = out.state.as_mut() {
            v.drain(..lead);
        }
    }
    Ok(out)
}

fn read_native(s: &Slice, known: &Known, want: &[usize], rows: Option<Range<usize>>) -> Res<Cols> {
    let table_bytes: Arc<Vec<u8>> = match known {
        Known::Native(t) => t.clone(),
        _ => {
            let mut tail = [0u8; 8];
            read_at(&s.file, s.base + s.len - 8, &mut tail)?;
            let tlen = u32::from_le_bytes(tail[0..4].try_into()?) as u64;
            let mut t = vec![0u8; tlen as usize];
            read_at(&s.file, s.base + s.len - 8 - tlen, &mut t)?;
            Arc::new(t)
        }
    };
    let table = parse_native_table(&table_bytes)?;
    let mut out = Cols::default();
    for &k in want {
        let chunks = &table.channels[k];
        let mut raw_all: Vec<u8> = Vec::new();
        let mut vals: Vec<i32> = Vec::new();
        let mut first_row = 0usize;
        let mut skipped = 0usize;
        for &(off, len, nrows, crc) in chunks {
            let (lo, hi) = (first_row, first_row + nrows as usize);
            first_row = hi;
            if let Some(r) = &rows {
                if hi <= r.start || lo >= r.end {
                    if lo < r.start {
                        skipped = hi;
                    }
                    continue;
                }
            }
            let mut stored = vec![0u8; len as usize];
            read_at(&s.file, s.base + off, &mut stored)?;
            if crc32fast::hash(&stored) != crc {
                return Err("a chunk does not match its CRC-32".into());
            }
            let width = if k <= 6 { 4 } else { 1 };
            let raw = inflate(&stored, nrows as usize * width)?;
            if k < 6 {
                let raw = unshuffle4(&raw);
                let z: Vec<u32> = raw
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                    .collect();
                // each chunk restarts the delta, so it decodes on its own
                codec::decode(&z, z.len().max(1), &mut vals);
            } else {
                raw_all.extend_from_slice(&raw);
            }
        }
        // cut the decoded chunks to the rows asked for
        let cut = |n: usize| -> Range<usize> {
            match &rows {
                Some(r) => (r.start - skipped)..(r.end.min(skipped + n) - skipped),
                None => 0..n,
            }
        };
        match k {
            0..=5 => {
                let r = cut(vals.len());
                out.pos[k] = Some(vals[r].to_vec())
            }
            6 => {
                let v: Vec<f32> = raw_all
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect();
                let r = cut(v.len());
                out.power = Some(v[r].to_vec())
            }
            _ => {
                let r = cut(raw_all.len());
                out.state = Some(raw_all[r].to_vec())
            }
        }
    }
    Ok(out)
}

// ---- sensor chunks --------------------------------------------------------------------------------------------------------

/// One sensor record as the capture hands it over.
#[derive(Clone, Debug)]
pub struct SensorRec {
    pub sensor: u16,
    pub ts: u64,
    pub value: f64,
    pub layer: u32,
}

/// What a closed sensor chunk says about itself (in its footer, and in the layer record and the index).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct ChunkStats {
    pub rows: u64,
    pub min_ts: u64,
    pub max_ts: u64,
    pub min_layer: u32,
    pub max_layer: u32,
}

/// Writes one chunk of sensor records, sorted by sensor name, then source time, then arrival. `text`: values as text (the
/// spec), otherwise as float64.
pub fn write_sensor_chunk(
    recs: &[SensorRec],
    names: &[String],
    text: bool,
    comp: Comp,
) -> Res<(Closed, ChunkStats)> {
    let mut order: Vec<usize> = (0..recs.len()).collect();
    order.sort_by(|&a, &b| {
        names[recs[a].sensor as usize]
            .cmp(&names[recs[b].sensor as usize])
            .then(recs[a].ts.cmp(&recs[b].ts))
            .then(a.cmp(&b))
    });
    let schema = Arc::new(Schema::new(vec![
        Field::new("Sensor", DataType::Utf8, false),
        Field::new("Source_Ts", DataType::UInt64, false),
        Field::new(
            "Value",
            if text {
                DataType::Utf8
            } else {
                DataType::Float64
            },
            false,
        ),
        Field::new("Layer_Id", DataType::UInt32, false),
    ]));
    let props = WriterProperties::builder()
        .set_compression(comp.parquet()?)
        .set_dictionary_enabled(false)
        .set_column_dictionary_enabled(ColumnPath::from("Sensor"), true)
        .set_column_dictionary_enabled(ColumnPath::from("Layer_Id"), true)
        .set_column_encoding(ColumnPath::from("Source_Ts"), Encoding::DELTA_BINARY_PACKED)
        .set_statistics_enabled(EnabledStatistics::Chunk)
        .build();
    let sensor = StringArray::from_iter_values(
        order
            .iter()
            .map(|&i| names[recs[i].sensor as usize].as_str()),
    );
    let ts = UInt64Array::from_iter_values(order.iter().map(|&i| recs[i].ts));
    let value: ArrayRef = if text {
        Arc::new(StringArray::from_iter_values(
            order.iter().map(|&i| format!("{}", recs[i].value)),
        ))
    } else {
        Arc::new(Float64Array::from_iter_values(
            order.iter().map(|&i| recs[i].value),
        ))
    };
    let layer = UInt32Array::from_iter_values(order.iter().map(|&i| recs[i].layer));
    let mut w = ArrowWriter::try_new(Vec::new(), schema.clone(), Some(props))?;
    w.write(&RecordBatch::try_new(
        schema,
        vec![Arc::new(sensor), Arc::new(ts), value, Arc::new(layer)],
    )?)?;
    let bytes = w.into_inner()?;
    let (meta, crcs) = pq_close(&bytes)?;
    let st = ChunkStats {
        rows: recs.len() as u64,
        min_ts: recs.iter().map(|r| r.ts).min().unwrap_or(0),
        max_ts: recs.iter().map(|r| r.ts).max().unwrap_or(0),
        min_layer: recs.iter().map(|r| r.layer).min().unwrap_or(0),
        max_layer: recs.iter().map(|r| r.layer).max().unwrap_or(0),
    };
    Ok((Closed { bytes, meta, crcs }, st))
}

/// Which sensor records a query wants.
#[derive(Default, Clone)]
pub struct SensorFilter {
    pub sensor: Option<String>,
    pub ts: Option<(u64, u64)>,
    pub layer: Option<u32>,
}

impl SensorFilter {
    pub fn admits(&self, name: &str, ts: u64, layer: u32) -> bool {
        self.sensor.as_deref().is_none_or(|s| s == name)
            && self.ts.is_none_or(|(lo, hi)| ts >= lo && ts <= hi)
            && self.layer.is_none_or(|l| l == layer)
    }
}

/// A sensor record as read, its value as the text the file holds (a float64 file's value is written as text here).
#[derive(Clone, Debug, PartialEq, PartialOrd)]
pub struct SensorRow {
    pub sensor: String,
    pub ts: u64,
    pub value: String,
    pub layer: u32,
}

/// Reads every column chunk of the row groups `groups` (all of them if `None`) whole, checks each against its recorded CRC-32
/// and keeps it in memory for Parquet's reader. A column chunk with no recorded CRC-32 is an error, not a skipped check.
fn checked_member(
    s: &Slice,
    meta: &ArrowReaderMetadata,
    groups: Option<&[usize]>,
    crcs: &[ColCrc],
) -> Res<Checked> {
    let md = meta.metadata();
    let mut parts = Vec::new();
    for (i, rg) in md.row_groups().iter().enumerate() {
        if groups.is_some_and(|g| !g.contains(&i)) {
            continue;
        }
        for (k, c) in rg.columns().iter().enumerate() {
            let (start, len) = c.byte_range();
            let recorded = crcs
                .iter()
                .find(|r| (r.start, r.len) == (start, len))
                .ok_or_else(|| format!("no CRC-32 was recorded for column {k} of row group {i}"))?;
            let bytes = s.get_bytes(start, len as usize)?;
            if crc32fast::hash(&bytes) != recorded.crc {
                return Err(
                    format!("column {k} of row group {i} does not match its CRC-32").into(),
                );
            }
            parts.push((start, bytes));
        }
    }
    Ok(Checked {
        base: s.clone(),
        parts: Arc::new(parts),
    })
}

/// The records of one sensor chunk that pass `f`; with `crcs`, every column chunk is checked against its CRC-32 first.
pub fn read_sensor_chunk(
    s: &Slice,
    known: &mut Known,
    f: &SensorFilter,
    crcs: Option<&[ColCrc]>,
) -> Res<Vec<SensorRow>> {
    let meta = pq_metadata(s, known, false)?;
    let reader = match crcs {
        Some(crcs) => {
            let checked = checked_member(s, &meta, None, crcs)?;
            ParquetRecordBatchReaderBuilder::new_with_metadata(checked, meta)
                .with_batch_size(1 << 20)
                .build()?
        }
        None => ParquetRecordBatchReaderBuilder::new_with_metadata(s.clone(), meta)
            .with_batch_size(1 << 20)
            .build()?,
    };
    sensor_rows(reader, f)
}

/// The sensor records a reader yields that pass `f`.
fn sensor_rows(
    reader: parquet::arrow::arrow_reader::ParquetRecordBatchReader,
    f: &SensorFilter,
) -> Res<Vec<SensorRow>> {
    let mut out = Vec::new();
    for batch in reader {
        let batch = batch?;
        let sensor = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or("type")?;
        let ts = batch
            .column(1)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .ok_or("type")?;
        let layer = batch
            .column(3)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .ok_or("type")?;
        let val = batch.column(2);
        let text = val.as_any().downcast_ref::<StringArray>();
        let num = val.as_any().downcast_ref::<Float64Array>();
        for i in 0..batch.num_rows() {
            let (name, t, l) = (sensor.value(i), ts.value(i), layer.value(i));
            if !f.admits(name, t, l) {
                continue;
            }
            let value = match (text, num) {
                (Some(x), _) => x.value(i).to_string(),
                (_, Some(x)) => format!("{}", x.value(i)),
                _ => return Err("Value is neither text nor float64".into()),
            };
            out.push(SensorRow {
                sensor: name.to_string(),
                ts: t,
                value,
                layer: l,
            });
        }
    }
    Ok(out)
}

// ---- the consolidated sensor member --------------------------------------------------------------------------------------

pub const BY_SENSOR: &str = "build/sensors/by_sensor.parquet";

/// The sensor records of the whole build in one member, written at the end from its chunks: sorted by sensor, then source
/// time, then arrival, in row groups of at most `rg_rows` rows that never span two sensors. A reader (any Parquet reader)
/// skips row groups by their statistics to one sensor, a time window or a layer label. The chunks stay: they are what was
/// shipped live, and the consolidated member is derived from them.
pub fn write_sensor_consolidated(
    chunks: &mut [(Slice, Known)],
    names: &[String],
    comp: Comp,
    rg_rows: usize,
) -> Res<Closed> {
    let id: std::collections::HashMap<&str, u16> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i as u16))
        .collect();
    let mut rank = vec![0u16; names.len()];
    let mut by_name: Vec<usize> = (0..names.len()).collect();
    by_name.sort_by(|&a, &b| names[a].cmp(&names[b]));
    for (r, &i) in by_name.iter().enumerate() {
        rank[i] = r as u16;
    }
    let (mut sensor, mut ts, mut layer) = (Vec::<u16>::new(), Vec::<u64>::new(), Vec::<u32>::new());
    let (mut text, mut num) = (Vec::<String>::new(), Vec::<f64>::new());
    let mut is_text = None;
    for (s, known) in chunks.iter_mut() {
        let meta = pq_metadata(s, known, false)?;
        let reader = ParquetRecordBatchReaderBuilder::new_with_metadata(s.clone(), meta)
            .with_batch_size(1 << 20)
            .build()?;
        for batch in reader {
            let b = batch?;
            let sn = b
                .column(0)
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or("type")?;
            let t = b
                .column(1)
                .as_any()
                .downcast_ref::<UInt64Array>()
                .ok_or("type")?;
            let l = b
                .column(3)
                .as_any()
                .downcast_ref::<UInt32Array>()
                .ok_or("type")?;
            let vt = b.column(2).as_any().downcast_ref::<StringArray>();
            let vf = b.column(2).as_any().downcast_ref::<Float64Array>();
            is_text = Some(vt.is_some());
            for i in 0..b.num_rows() {
                sensor.push(
                    *id.get(sn.value(i))
                        .ok_or("a sensor the header does not name")?,
                );
                ts.push(t.value(i));
                layer.push(l.value(i));
                match (vt, vf) {
                    (Some(x), _) => text.push(x.value(i).to_string()),
                    (_, Some(x)) => num.push(x.value(i)),
                    _ => return Err("Value is neither text nor float64".into()),
                }
            }
        }
    }
    let is_text = is_text.unwrap_or(true);
    let mut order: Vec<u32> = (0..sensor.len() as u32).collect();
    order.sort_unstable_by_key(|&i| (rank[sensor[i as usize] as usize], ts[i as usize], i));

    let schema = Arc::new(Schema::new(vec![
        Field::new("Sensor", DataType::Utf8, false),
        Field::new("Source_Ts", DataType::UInt64, false),
        Field::new(
            "Value",
            if is_text {
                DataType::Utf8
            } else {
                DataType::Float64
            },
            false,
        ),
        Field::new("Layer_Id", DataType::UInt32, false),
    ]));
    let props = WriterProperties::builder()
        .set_compression(comp.parquet()?)
        .set_dictionary_enabled(false)
        .set_column_dictionary_enabled(ColumnPath::from("Sensor"), true)
        .set_column_dictionary_enabled(ColumnPath::from("Layer_Id"), true)
        .set_column_encoding(ColumnPath::from("Source_Ts"), Encoding::DELTA_BINARY_PACKED)
        .set_statistics_enabled(EnabledStatistics::Chunk)
        .set_max_row_group_row_count(None)
        .set_max_row_group_bytes(None)
        .build();
    let mut w = ArrowWriter::try_new(Vec::new(), schema.clone(), Some(props))?;
    let mut i = 0;
    while i < order.len() {
        let s = sensor[order[i] as usize];
        let mut j = i;
        while j < order.len() && sensor[order[j] as usize] == s && j - i < rg_rows {
            j += 1;
        }
        let rows = &order[i..j];
        let value: ArrayRef = if is_text {
            Arc::new(StringArray::from_iter_values(
                rows.iter().map(|&k| text[k as usize].as_str()),
            ))
        } else {
            Arc::new(Float64Array::from_iter_values(
                rows.iter().map(|&k| num[k as usize]),
            ))
        };
        w.write(&RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from_iter_values(
                    rows.iter().map(|_| names[s as usize].as_str()),
                )),
                Arc::new(UInt64Array::from_iter_values(
                    rows.iter().map(|&k| ts[k as usize]),
                )),
                value,
                Arc::new(UInt32Array::from_iter_values(
                    rows.iter().map(|&k| layer[k as usize]),
                )),
            ],
        )?)?;
        w.flush()?; // one row group
        i = j;
    }
    let bytes = w.into_inner()?;
    let (meta, crcs) = pq_close(&bytes)?;
    Ok(Closed { bytes, meta, crcs })
}

/// The records of the consolidated member that pass `f`, reading only the row groups whose statistics allow a match.
pub fn read_sensor_consolidated(
    s: &Slice,
    known: &mut Known,
    f: &SensorFilter,
    crcs: Option<&[ColCrc]>,
) -> Res<Vec<SensorRow>> {
    use parquet::file::statistics::Statistics;
    let meta = pq_metadata(s, known, false)?;
    let mut groups = Vec::new();
    for (i, rg) in meta.metadata().row_groups().iter().enumerate() {
        if let (Some(name), Some(Statistics::ByteArray(st))) =
            (&f.sensor, rg.column(0).statistics())
        {
            if st.min_opt().map(|m| m.data()) != Some(name.as_bytes()) {
                continue;
            }
        }
        if let (Some((lo, hi)), Some(Statistics::Int64(st))) = (f.ts, rg.column(1).statistics()) {
            if let (Some(&a), Some(&b)) = (st.min_opt(), st.max_opt()) {
                if (b as u64) < lo || (a as u64) > hi {
                    continue;
                }
            }
        }
        if let (Some(l), Some(Statistics::Int32(st))) = (f.layer, rg.column(3).statistics()) {
            if let (Some(&a), Some(&b)) = (st.min_opt(), st.max_opt()) {
                if l < a as u32 || l > b as u32 {
                    continue;
                }
            }
        }
        groups.push(i);
    }
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    // only the row groups the statistics let through are read, so only their column chunks are checked
    let reader = match crcs {
        Some(crcs) => {
            let checked = checked_member(s, &meta, Some(&groups), crcs)?;
            ParquetRecordBatchReaderBuilder::new_with_metadata(checked, meta)
                .with_row_groups(groups)
                .with_batch_size(1 << 20)
                .build()?
        }
        None => ParquetRecordBatchReaderBuilder::new_with_metadata(s.clone(), meta)
            .with_row_groups(groups)
            .with_batch_size(1 << 20)
            .build()?,
    };
    sensor_rows(reader, f)
}
