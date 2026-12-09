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

//! The end of a file, shared by a clean finish and a recovery: `build/end.json` (when the build ended), the consolidated sensor member, the index, the manifest and the central
//! directory.
//!
//! `end.json` is written **first**, so that a finish that is interrupted after it is recovered as a build that ended: recovery keeps it, and writes the rest again.

use std::fs::File;
use std::path::Path;

use build_log_archive::{GrowingArchive, Manifest};
use build_log_model::Error;

use super::super::layout::{self, AttachmentEntry, ChunkEntry, EndJson, LayerRecord};
use super::chunk::{consolidate, remove_temps, temp_paths};
use super::index::{self, IndexRow};
use super::pq::{describe_file, parquet_error, read_footer};
use super::Options;

/// What becomes of `build/end.json`.
pub(crate) enum End {
    /// Write it: the build ended.
    Write(EndJson),
    /// It is in the file already (a finish that was interrupted after it).
    Written(EndJson),
    /// None: the build did not end (a recovery).
    Absent,
}

/// What the ending writes, and how.
pub(crate) struct Ending<'a> {
    pub records: &'a [LayerRecord],
    /// Every attachment that an attachment record lists.
    pub attachments: &'a [AttachmentEntry],
    pub end: End,
    pub manifest: Manifest,
    pub options: &'a Options,
    pub build_id: String,
}

/// How many members and bytes the finished file has.
pub(crate) struct Ended {
    pub members: usize,
    pub archive_len: u64,
}

fn keys(build_id: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            layout::FOOTER_FILE_VERSION,
            layout::FILE_VERSION_NUMBER.to_string(),
        ),
        (layout::FOOTER_BUILD_ID, build_id.to_string()),
    ]
}

/// Ends the file. The members of `records` and of `end` must be in the file.
pub(crate) fn finish(mut archive: GrowingArchive, ending: Ending<'_>) -> Result<Ended, Error> {
    let path = archive.path().to_path_buf();
    let trailing: &[ChunkEntry] = match &ending.end {
        End::Write(e) | End::Written(e) => &e.sensor_chunks,
        End::Absent => &[],
    };
    if let End::Write(end) = &ending.end {
        let json = serde_json::to_vec_pretty(end).expect("end.json always serializes");
        archive.append(layout::END_MEMBER, &json)?;
        archive.sync()?;
    }
    let reader = File::open(&path)
        .map_err(|e| parquet_error(&format!("reading `{}`", path.display()), e))?;
    let mut rows = index::rows_of(ending.records, trailing, |offset, size| {
        read_footer(&reader, offset, size)
    })?;
    let chunks: Vec<ChunkEntry> = ending
        .records
        .iter()
        .flat_map(|r| r.sensor_chunks.iter().cloned())
        .chain(trailing.iter().cloned())
        .collect();
    if !chunks.is_empty() {
        rows.push(by_sensor(&mut archive, &reader, &path, &chunks, &ending)?);
    }
    rows.extend(ending.attachments.iter().map(IndexRow::attachment));
    let index = index::write(&rows, ending.options.zstd_level)?;
    archive.append(layout::INDEX_MEMBER, &index)?;
    let mut manifest = ending.manifest;
    manifest.index = Some(layout::INDEX_MEMBER.to_string());
    let report = archive.finish(&manifest)?;
    Ok(Ended {
        members: report.members,
        archive_len: report.archive_len,
    })
}

/// Writes the consolidated sensor member beside the archive, appends it, and returns its row of the index.
fn by_sensor(
    archive: &mut GrowingArchive,
    reader: &File,
    path: &Path,
    chunks: &[ChunkEntry],
    ending: &Ending<'_>,
) -> Result<IndexRow, Error> {
    remove_temps(path);
    let (temp, spill) = temp_paths(path);
    let result = (|| {
        let rows = consolidate(
            reader,
            chunks,
            &temp,
            &spill,
            ending.options,
            keys(&ending.build_id),
        )?;
        let (sha256, crcs) = describe_file(&temp)?;
        let member = archive.append_file(layout::BY_SENSOR_MEMBER, &temp)?;
        let footer = read_footer(reader, member.data_offset, member.size)?;
        let lo = chunks.iter().map(|c| c.source_ts[0]).min().unwrap_or(0);
        let hi = chunks.iter().map(|c| c.source_ts[1]).max().unwrap_or(0);
        let first = chunks.iter().map(|c| c.layer_id[0]).min().unwrap_or(0);
        let last = chunks.iter().map(|c| c.layer_id[1]).max().unwrap_or(0);
        Ok(IndexRow {
            kind: layout::KIND_BY_SENSOR,
            layer: 0,
            laser: 0,
            chunk: 0,
            member: member.name,
            offset: member.data_offset,
            size: member.size,
            rows,
            sha256,
            crcs,
            start_us: 0,
            end_us: 0,
            source_ts: [lo, hi],
            layer_id: [first, last],
            footer,
            places: String::new(),
            leaves: String::new(),
        })
    })();
    remove_temps(path);
    result
}
