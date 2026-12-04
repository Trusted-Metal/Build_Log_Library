//! One layer of one laser as a member: Parquet (its own encodings, or our delta coding first) or a native chunk format (our
//! delta coding, byte shuffle and deflate per 10,000-sample chunk, exactly the bytes HDF5's filters would compress). Every
//! format is written **as the samples arrive**, one whole chunk at a time, and closed at the end of the layer.

use std::io::{Read, Write};
use std::sync::Arc;

use arrow_array::{
    Array, ArrayRef, Float32Array, Int32Array, RecordBatch, UInt32Array, UInt8Array,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use bytes::Bytes;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReaderBuilder,
};
use parquet::arrow::{ArrowWriter, ProjectionMask};
use parquet::basic::{Compression, Encoding, GzipLevel, ZstdLevel};
use parquet::file::metadata::ParquetMetaDataReader;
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
    /// Parquet with its own encodings: delta for the coordinates, byte-stream-split for power, dictionary for state.
    Pq { ourcodec: bool, comp: Comp },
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
    fn parquet(self) -> Res<Compression> {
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

fn pq_props(ourcodec: bool, comp: Comp, chunk: usize) -> Res<WriterProperties> {
    let mut b = WriterProperties::builder()
        .set_compression(comp.parquet()?)
        .set_dictionary_enabled(false)
        // one row group per member (the layer), pages of one chunk: the same random-access unit as the HDF5 chunk
        .set_max_row_group_row_count(None)
        .set_max_row_group_bytes(None)
        .set_data_page_row_count_limit(chunk)
        .set_data_page_size_limit(1 << 30)
        .set_write_batch_size(chunk)
        .set_statistics_enabled(EnabledStatistics::Chunk);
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

impl MemberWriter {
    pub fn new(kind: Kind, chunk: usize) -> Res<MemberWriter> {
        Ok(match kind {
            Kind::Pq { ourcodec, comp } => {
                let schema = pq_schema(ourcodec);
                let w = ArrowWriter::try_new(
                    Vec::with_capacity(8 << 20),
                    schema.clone(),
                    Some(pq_props(ourcodec, comp, chunk)?),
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
                for k in 0..6 {
                    if *ourcodec {
                        let mut z = Vec::with_capacity(b - a);
                        codec::encode(&d.pos[k][a..b], *chunk, &mut z)?;
                        cols.push(Arc::new(UInt32Array::from(z)));
                    } else {
                        cols.push(Arc::new(Int32Array::from(d.pos[k][a..b].to_vec())));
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

    /// Closes the member: its bytes, and the metadata that a consolidated index keeps for it (Parquet's footer, or the
    /// native chunk table).
    pub fn finish(self) -> Res<(Vec<u8>, Vec<u8>)> {
        match self {
            MemberWriter::Pq { w, .. } => {
                let bytes = w.into_inner()?;
                let n = bytes.len();
                let meta_len = u32::from_le_bytes(bytes[n - 8..n - 4].try_into().unwrap()) as usize;
                let meta = bytes[n - 8 - meta_len..n - 8].to_vec();
                Ok((bytes, meta))
            }
            MemberWriter::Native(n) => n.finish(),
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

/// A member of the archive as a byte range, for Parquet's reader: it asks for the footer and then for the column chunks it
/// needs, and only those bytes are read.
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

/// What is known of a member before reading it: from the consolidated index, its metadata; otherwise nothing.
#[derive(Clone)]
pub enum Known {
    Nothing,
    Pq(ArrowReaderMetadata),
    Native(Arc<Vec<u8>>),
}

pub fn known_from_index(kind: Kind, meta: Vec<u8>) -> Res<Known> {
    Ok(match kind {
        Kind::Pq { .. } => {
            let md = ParquetMetaDataReader::decode_metadata(&meta)?;
            Known::Pq(ArrowReaderMetadata::try_new(
                Arc::new(md),
                ArrowReaderOptions::new(),
            )?)
        }
        Kind::Native { .. } => Known::Native(Arc::new(meta)),
    })
}

/// Reads the channels `want` (indexes into [`COLS`]) of one member.
pub fn read_member(
    kind: Kind,
    s: &Slice,
    known: &Known,
    want: &[usize],
    chunk: usize,
) -> Res<Cols> {
    match kind {
        Kind::Pq { ourcodec, .. } => read_pq(s, known, want, ourcodec, chunk),
        Kind::Native { .. } => read_native(s, known, want),
    }
}

fn read_pq(s: &Slice, known: &Known, want: &[usize], ourcodec: bool, chunk: usize) -> Res<Cols> {
    let builder = match known {
        Known::Pq(m) => ParquetRecordBatchReaderBuilder::new_with_metadata(s.clone(), m.clone()),
        _ => ParquetRecordBatchReaderBuilder::try_new(s.clone())?,
    };
    let mask = ProjectionMask::roots(builder.parquet_schema(), want.iter().copied());
    let reader = builder
        .with_projection(mask)
        .with_batch_size(1 << 20)
        .build()?;
    let mut out = Cols::default();
    let mut zs: [Vec<u32>; 6] = Default::default();
    for batch in reader {
        let batch = batch?;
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
            let _ = col.len();
        }
    }
    if ourcodec {
        for &k in want.iter().filter(|k| **k < 6) {
            let mut v = Vec::with_capacity(zs[k].len());
            codec::decode(&zs[k], chunk, &mut v);
            out.pos[k] = Some(v);
        }
    }
    Ok(out)
}

fn read_native(s: &Slice, known: &Known, want: &[usize]) -> Res<Cols> {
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
        // the chunks of a channel are not contiguous (they interleave with the other channels'), so each is read on its own
        let mut raw_all: Vec<u8> = Vec::new();
        let mut vals: Vec<i32> = Vec::new();
        for &(off, len, rows, crc) in chunks {
            let mut stored = vec![0u8; len as usize];
            read_at(&s.file, s.base + off, &mut stored)?;
            if crc32fast::hash(&stored) != crc {
                return Err("a chunk does not match its CRC-32".into());
            }
            let width = match k {
                0..=6 => 4,
                _ => 1,
            };
            let raw = inflate(&stored, rows as usize * width)?;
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
        match k {
            0..=5 => out.pos[k] = Some(vals),
            6 => {
                out.power = Some(
                    raw_all
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                        .collect(),
                )
            }
            _ => out.state = Some(raw_all),
        }
    }
    Ok(out)
}
