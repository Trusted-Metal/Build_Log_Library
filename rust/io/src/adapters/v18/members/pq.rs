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

//! What every Parquet member of V18 shares: the writer's settings, closing a member (its footer and the CRC-32 of each column chunk), its SHA-256, and reading a footer back.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use build_log_archive::ReadAt;
use build_log_model::{Error, ErrorKind};
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::metadata::{KeyValue, ParquetMetaDataReader};
use parquet::file::properties::WriterPropertiesBuilder;
use sha2::{Digest, Sha256};

use super::super::layout::ColumnCrc;

/// The tail of a Parquet file: the length of its footer, then the magic.
const TAIL: u64 = 8;
const MAGIC: &[u8; 4] = b"PAR1";

pub(crate) fn corrupt(detail: impl Into<String>) -> Error {
    Error::new(ErrorKind::Corrupt {
        detail: detail.into(),
    })
}

/// A failure of the Parquet or Arrow code, as the library reports it.
pub(crate) fn parquet_error(what: &str, e: impl std::fmt::Display) -> Error {
    corrupt(format!("{what}: {e}"))
}

/// The settings every member shares: zstd at `level`, and the footer's keys that say what the member is.
pub(crate) fn base_properties(
    level: i32,
    keys: Vec<(&str, String)>,
) -> Result<WriterPropertiesBuilder, Error> {
    let zstd = ZstdLevel::try_new(level).map_err(|e| parquet_error("the zstd level", e))?;
    Ok(parquet::file::properties::WriterProperties::builder()
        .set_compression(Compression::ZSTD(zstd))
        .set_key_value_metadata(Some(
            keys.into_iter()
                .map(|(k, v)| KeyValue::new(k.to_string(), v))
                .collect(),
        )))
}

/// A Parquet member that is closed: its bytes and the CRC-32 of each of its column chunks.
pub(crate) struct Closed {
    pub bytes: Vec<u8>,
    pub crcs: Vec<ColumnCrc>,
}

/// The footer of a whole Parquet file in memory.
pub(crate) fn footer_of(bytes: &[u8]) -> Result<&[u8], Error> {
    let n = bytes.len();
    if (n as u64) < 2 * TAIL || &bytes[n - 4..] != MAGIC {
        return Err(corrupt("a Parquet member does not end with its magic"));
    }
    let len = u32::from_le_bytes(bytes[n - 8..n - 4].try_into().expect("four bytes")) as usize;
    if len + 8 > n {
        return Err(corrupt(
            "a Parquet member's footer is longer than the member",
        ));
    }
    Ok(&bytes[n - 8 - len..n - 8])
}

/// The CRC-32 of each column chunk of a Parquet file whose footer is `footer`, from its bytes as `read(start, len)` gives them.
fn column_crcs(
    footer: &[u8],
    mut read: impl FnMut(u64, u64) -> Result<Vec<u8>, Error>,
) -> Result<Vec<ColumnCrc>, Error> {
    let meta = ParquetMetaDataReader::decode_metadata(footer)
        .map_err(|e| parquet_error("reading a member's footer", e))?;
    let mut crcs = Vec::new();
    for group in meta.row_groups() {
        for column in group.columns() {
            let (start, len) = column.byte_range();
            crcs.push(ColumnCrc {
                column: column.column_path().string(),
                start,
                len,
                crc: crc32fast::hash(&read(start, len)?),
            });
        }
    }
    Ok(crcs)
}

/// A member that the writer has just finished, in memory.
pub(crate) fn close(bytes: Vec<u8>) -> Result<Closed, Error> {
    let crcs = column_crcs(footer_of(&bytes)?, |start, len| {
        bytes
            .get(start as usize..(start + len) as usize)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| corrupt("a column chunk runs past its member"))
    })?;
    Ok(Closed { bytes, crcs })
}

/// The SHA-256 of `bytes`, as lowercase hexadecimal.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A Parquet member written to a file of its own (the consolidated sensor member, which is not held in memory): its SHA-256 and the CRC-32s of its column chunks.
pub(crate) fn describe_file(path: &Path) -> Result<(String, Vec<ColumnCrc>), Error> {
    let what = format!("reading `{}`", path.display());
    let io = |e: std::io::Error| parquet_error(&what, e);
    let mut file = File::open(path).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 8 << 20];
    loop {
        let n = file.read(&mut buffer).map_err(io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let len = file.metadata().map_err(io)?.len();
    let footer = read_footer(&file, 0, len)?;
    let crcs = column_crcs(&footer, |start, n| {
        let mut b = vec![0u8; n as usize];
        file.read_exact_at(start, &mut b).map_err(io)?;
        Ok(b)
    })?;
    Ok((hex(&hasher.finalize()), crcs))
}

/// The footer of the Parquet member whose data is `size` bytes at `offset` of `reader`.
pub(crate) fn read_footer<R: ReadAt + ?Sized>(
    reader: &R,
    offset: u64,
    size: u64,
) -> Result<Vec<u8>, Error> {
    if size < 2 * TAIL {
        return Err(corrupt("a Parquet member is too short to have a footer"));
    }
    let mut tail = [0u8; TAIL as usize];
    reader
        .read_exact_at(offset + size - TAIL, &mut tail)
        .map_err(|e| parquet_error("reading a member's footer", e))?;
    if &tail[4..] != MAGIC {
        return Err(corrupt("a Parquet member does not end with its magic"));
    }
    let len = u64::from(u32::from_le_bytes(
        tail[..4].try_into().expect("four bytes"),
    ));
    if len + TAIL > size {
        return Err(corrupt(
            "a Parquet member's footer is longer than the member",
        ));
    }
    let mut footer = vec![0u8; len as usize];
    reader
        .read_exact_at(offset + size - TAIL - len, &mut footer)
        .map_err(|e| parquet_error("reading a member's footer", e))?;
    Ok(footer)
}
