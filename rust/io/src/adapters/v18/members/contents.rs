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

//! What an archive of per-layer members holds: `build/build.json`, `build/end.json` if the build ended, and every data member's place, its CRCs and (from the index) its footer.
//! **The archive's own list of members is the authority on where a member is** (the central directory of a finished file, the local headers of a growing one): an offset that
//! the index or a layer record holds is a hint, and is not used.
//!
//! * A finished file is loaded at once, from its index ([`Contents::of_finished`]); one without an index (a recovery that was itself interrupted) from its layer records.
//! * A growing file is loaded as it grows ([`Contents::started`], then [`Contents::add_record`] for every layer record and [`Contents::add_end`]); see `super::live`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use arrow_array::{
    Array, BinaryArray, Int64Array, StringArray, UInt32Array, UInt64Array, UInt8Array,
};
use build_log_archive::{Member, ReadAt};
use build_log_model::Error;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use super::super::layout::{
    self, AttachmentRecord, BuildJson, ChunkEntry, ColumnCrc, EndJson, LayerRecord,
};
use super::pq::{corrupt, parquet_error};

/// The largest JSON member that is believed (the build level, a layer record, the end).
pub(crate) const JSON_LIMIT: u64 = 64 << 20;
/// The largest index that is believed.
const INDEX_LIMIT: u64 = 1 << 32;

/// The bytes of the file a build is read from: a finished archive or a growing one.
pub(crate) type FileBytes = Arc<dyn ReadAt>;

/// The members of the file, by name.
pub(crate) type ByName<'a> = HashMap<&'a str, &'a Member>;

pub(crate) fn by_name(members: &[Member]) -> ByName<'_> {
    members.iter().map(|m| (m.name.as_str(), m)).collect()
}

/// Finds a member of the file by name.
pub(crate) trait Find {
    fn find(&self, name: &str) -> Option<&Member>;
}

impl Find for ByName<'_> {
    fn find(&self, name: &str) -> Option<&Member> {
        self.get(name).copied()
    }
}

/// A Parquet member: where its data is, its column chunks' CRCs, and its footer if the index kept it.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub member: String,
    pub offset: u64,
    pub size: u64,
    pub crcs: Vec<ColumnCrc>,
    pub footer: Option<Arc<Vec<u8>>>,
    /// The SHA-256 of its bytes that was recorded, in hex (empty if none was).
    pub sha256: String,
}

/// One laser's member in one layer.
#[derive(Debug, Clone)]
pub(crate) struct LaserPart {
    pub place: Place,
    pub rows: u64,
    pub start_us: i64,
    pub end_us: i64,
    /// The content digest's leaf of each channel that was recorded, by name, in hex.
    pub leaves: BTreeMap<String, String>,
}

/// One sensor chunk.
#[derive(Debug, Clone)]
pub(crate) struct ChunkPart {
    pub chunk: u32,
    /// The layer whose record lists it; 0 for a chunk that `build/end.json` lists.
    pub listed_by: u32,
    pub place: Place,
    /// The records it holds.
    pub rows: u64,
    pub places: BTreeMap<String, BTreeMap<u32, u64>>,
    /// The content digest's leaf of its records that was recorded, in hex.
    pub leaf: String,
}

/// What the archive holds.
#[derive(Debug, Clone)]
pub(crate) struct Contents {
    pub build: BuildJson,
    pub end: Option<EndJson>,
    /// Every layer that has a record, in order.
    pub layers: BTreeSet<u32>,
    pub lasers: BTreeMap<(u32, u32), LaserPart>,
    /// The sensor chunks, in the order they were written (the order the records arrived in).
    pub chunks: Vec<ChunkPart>,
    pub by_sensor: Option<Place>,
    /// The attachments that an attachment record lists (with the SHA-256 it records), by name.
    pub attachments: BTreeMap<String, Place>,
}

/// The bytes of a stored member, if they are the bytes its local header's CRC-32 says (`None` if not). `limit` bounds what is believed.
pub(crate) fn read_checked(
    bytes: &dyn ReadAt,
    member: &Member,
    limit: u64,
) -> Result<Option<Vec<u8>>, Error> {
    if !member.stored || member.size != member.compressed_size {
        return Err(corrupt(format!(
            "`{}` is not stored uncompressed",
            member.name
        )));
    }
    if member.size > limit {
        return Err(corrupt(format!(
            "`{}` holds {} bytes, more than the {limit} it may",
            member.name, member.size
        )));
    }
    let mut buffer = vec![0u8; member.size as usize];
    bytes
        .read_exact_at(member.data_offset, &mut buffer)
        .map_err(|e| parquet_error(&format!("reading `{}`", member.name), e))?;
    Ok((crc32fast::hash(&buffer) == member.crc32).then_some(buffer))
}

/// A JSON member, checked against its CRC-32: `Ok(None)` if its bytes are not (or not yet) the ones that were written.
pub(crate) fn read_json<T: serde::de::DeserializeOwned>(
    bytes: &dyn ReadAt,
    member: &Member,
) -> Result<Option<T>, Error> {
    let Some(raw) = read_checked(bytes, member, JSON_LIMIT)? else {
        return Ok(None);
    };
    serde_json::from_slice(&raw)
        .map(Some)
        .map_err(|e| corrupt(format!("`{}` is not what it should hold: {e}", member.name)))
}

/// A JSON member of a finished file, which must match its CRC-32.
fn read_json_finished<T: serde::de::DeserializeOwned>(
    bytes: &dyn ReadAt,
    member: &Member,
) -> Result<T, Error> {
    read_json(bytes, member)?.ok_or_else(|| {
        corrupt(format!(
            "`{}` does not match its CRC-32: the member is damaged",
            member.name
        ))
    })
}

impl Contents {
    /// A build that has started: its build level, and nothing else yet.
    pub fn started(build: BuildJson) -> Contents {
        Contents {
            build,
            end: None,
            layers: BTreeSet::new(),
            lasers: BTreeMap::new(),
            chunks: Vec::new(),
            by_sensor: None,
            attachments: BTreeMap::new(),
        }
    }

    /// Adds the attachments an attachment record lists. Every one must be in `by_name`.
    pub fn add_attachment_record(
        &mut self,
        record: AttachmentRecord,
        by_name: &dyn Find,
    ) -> Result<(), Error> {
        for e in record.members {
            let place = Self::place(by_name, &e.member, Vec::new(), None, &e.sha256)?;
            self.attachments.insert(e.member, place);
        }
        Ok(())
    }

    /// Loads what a finished archive holds, whose members are `members` (its central directory), from its index called `index_name` if it has one, and otherwise (or for `None`) from its layer records.
    pub fn of_finished(
        bytes: &dyn ReadAt,
        members: &[Member],
        index_name: Option<&str>,
    ) -> Result<Contents, Error> {
        let by_name = by_name(members);
        let build_member = by_name
            .get(layout::BUILD_MEMBER)
            .ok_or_else(|| corrupt(format!("the archive has no `{}`", layout::BUILD_MEMBER)))?;
        let mut contents = Contents::started(read_json_finished(bytes, build_member)?);
        if let Some(m) = by_name.get(layout::END_MEMBER) {
            contents.end = Some(read_json_finished(bytes, m)?);
        }
        contents.layers = members
            .iter()
            .filter_map(|m| layout::layer_of_record(&m.name))
            .collect();
        match index_name.and_then(|n| by_name.get(n)) {
            Some(index) => contents.load_index(bytes, index, &by_name)?,
            None => contents.load_records(bytes, members, &by_name)?,
        }
        Ok(contents)
    }

    /// A member's place: the archive's offset and size, with the CRCs and the footer that were recorded for it.
    fn place(
        by_name: &dyn Find,
        name: &str,
        crcs: Vec<ColumnCrc>,
        footer: Option<Arc<Vec<u8>>>,
        sha256: &str,
    ) -> Result<Place, Error> {
        let m = by_name
            .find(name)
            .ok_or_else(|| corrupt(format!("`{name}` is listed and is not in the archive")))?;
        Ok(Place {
            member: name.to_string(),
            offset: m.data_offset,
            size: m.size,
            crcs,
            footer,
            sha256: sha256.to_string(),
        })
    }

    /// Adds a layer and what its record lists. Every member it lists must be in `by_name`.
    pub fn add_record(&mut self, record: LayerRecord, by_name: &dyn Find) -> Result<(), Error> {
        self.layers.insert(record.layer);
        for e in record.lasers {
            let place = Self::place(by_name, &e.member, e.crcs, None, &e.sha256)?;
            self.lasers.insert(
                (record.layer, e.laser),
                LaserPart {
                    place,
                    rows: e.rows,
                    start_us: e.start_laser_time,
                    end_us: e.end_laser_time,
                    leaves: e.leaves,
                },
            );
        }
        for c in record.sensor_chunks {
            self.add_chunk(c, record.layer, by_name)?;
        }
        Ok(())
    }

    /// Adds the end of the build, and the sensor chunks that were closed after its last layer. Every member it lists must be in `by_name`.
    pub fn add_end(&mut self, end: EndJson, by_name: &dyn Find) -> Result<(), Error> {
        self.add_end_chunks(&end, by_name)?;
        self.end = Some(end);
        Ok(())
    }

    fn add_end_chunks(&mut self, end: &EndJson, by_name: &dyn Find) -> Result<(), Error> {
        for c in end.sensor_chunks.clone() {
            self.add_chunk(c, 0, by_name)?;
        }
        Ok(())
    }

    fn add_chunk(
        &mut self,
        c: ChunkEntry,
        listed_by: u32,
        by_name: &dyn Find,
    ) -> Result<(), Error> {
        let place = Self::place(by_name, &c.member, c.crcs, None, &c.sha256)?;
        self.chunks.push(ChunkPart {
            chunk: c.chunk,
            listed_by,
            place,
            rows: c.rows,
            places: c.places,
            leaf: c.leaf,
        });
        Ok(())
    }

    /// Adds the consolidated sensor member, which a growing file has once its writer has finished it.
    pub fn add_by_sensor(&mut self, member: &Member) {
        self.by_sensor = Some(Place {
            member: member.name.clone(),
            offset: member.data_offset,
            size: member.size,
            crcs: Vec::new(),
            footer: None,
            sha256: String::new(),
        });
    }
    fn load_index(
        &mut self,
        bytes: &dyn ReadAt,
        index: &Member,
        by_name: &ByName<'_>,
    ) -> Result<(), Error> {
        let raw = read_checked(bytes, index, INDEX_LIMIT)?.ok_or_else(|| {
            corrupt(format!(
                "`{}` does not match its CRC-32: the member is damaged",
                index.name
            ))
        })?;
        let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(raw))
            .and_then(|b| b.with_batch_size(1 << 16).build())
            .map_err(|e| parquet_error("reading the index", e))?;
        for batch in reader {
            let batch = batch.map_err(|e| parquet_error("reading the index", e))?;
            macro_rules! column {
                ($name:expr, $t:ty) => {
                    batch
                        .column_by_name($name)
                        .and_then(|c| c.as_any().downcast_ref::<$t>())
                        .ok_or_else(|| {
                            corrupt(format!(
                                "the index has no column `{}` of the type it should be",
                                $name
                            ))
                        })?
                };
            }
            let kind = column!(layout::INDEX_KIND, UInt8Array);
            let layer = column!(layout::INDEX_LAYER, UInt32Array);
            let laser = column!(layout::INDEX_LASER, UInt32Array);
            let name = column!(layout::INDEX_NAME, StringArray);
            let rows = column!(layout::INDEX_ROWS, UInt64Array);
            let crcs = column!(layout::INDEX_CRCS, StringArray);
            let start = column!(layout::INDEX_START, Int64Array);
            let end = column!(layout::INDEX_END, Int64Array);
            let footer = column!(layout::INDEX_FOOTER, BinaryArray);
            let places = column!(layout::INDEX_PLACES, StringArray);
            let sha = column!(layout::INDEX_SHA256, StringArray);
            let chunk = column!(layout::INDEX_CHUNK, UInt32Array);
            let leaves = column!(layout::INDEX_LEAVES, StringArray);
            for i in 0..batch.num_rows() {
                let crc_list: Vec<ColumnCrc> =
                    serde_json::from_str(crcs.value(i)).map_err(|e| {
                        corrupt(format!("the index's CRCs of `{}`: {e}", name.value(i)))
                    })?;
                let kept = footer.value(i);
                let kept = (!kept.is_empty()).then(|| Arc::new(kept.to_vec()));
                let place = Self::place(by_name, name.value(i), crc_list, kept, sha.value(i))?;
                let declared = |what: &str| {
                    corrupt(format!("the index's leaves of `{}`: {what}", name.value(i)))
                };
                match kind.value(i) {
                    layout::KIND_LASER => {
                        self.lasers.insert(
                            (layer.value(i), laser.value(i)),
                            LaserPart {
                                place,
                                rows: rows.value(i),
                                start_us: start.value(i),
                                end_us: end.value(i),
                                leaves: serde_json::from_str(leaves.value(i))
                                    .map_err(|e| declared(&e.to_string()))?,
                            },
                        );
                    }
                    layout::KIND_CHUNK => {
                        let places = serde_json::from_str(places.value(i)).map_err(|e| {
                            corrupt(format!("the index's places of `{}`: {e}", name.value(i)))
                        })?;
                        self.chunks.push(ChunkPart {
                            chunk: chunk.value(i),
                            listed_by: layer.value(i),
                            place,
                            rows: rows.value(i),
                            places,
                            leaf: serde_json::from_str(leaves.value(i))
                                .map_err(|e| declared(&e.to_string()))?,
                        });
                    }
                    layout::KIND_BY_SENSOR => self.by_sensor = Some(place),
                    layout::KIND_ATTACHMENT => {
                        self.attachments.insert(place.member.clone(), place);
                    }
                    other => {
                        return Err(corrupt(format!(
                            "the index has a row of kind {other}, which this reader does not know"
                        )))
                    }
                }
            }
        }
        Ok(())
    }

    fn load_records(
        &mut self,
        bytes: &dyn ReadAt,
        members: &[Member],
        by_name: &ByName<'_>,
    ) -> Result<(), Error> {
        for m in members {
            if layout::batch_of_attachment_record(&m.name).is_some() {
                let record: AttachmentRecord = read_json_finished(bytes, m)?;
                self.add_attachment_record(record, by_name)?;
                continue;
            }
            if layout::layer_of_record(&m.name).is_none() {
                continue;
            }
            let record: LayerRecord = read_json_finished(bytes, m)?;
            self.add_record(record, by_name)?;
        }
        if let Some(end) = self.end.clone() {
            self.add_end_chunks(&end, by_name)?;
        }
        if let Some(m) = by_name.get(layout::BY_SENSOR_MEMBER) {
            self.add_by_sensor(m);
        }
        Ok(())
    }
}
