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

//! The deep check of a build of per-layer members (section 9 of `docs/layouts/v18-members.md`): **every member's bytes against their SHA-256, every leaf of the content digest
//! recomputed from the decoded values, the root, and every derived part of the file against what it is derived from** (the index against the layer records, the consolidated sensor
//! member against the chunks). The layer records are the reference: they were written as each layer ended, and the rest is derived from them and from the members.
//!
//! * [`check_content`] checks a finished file, for the done check (F41): only a file whose content is what it declares may replace the local copy.
//! * [`check_layer`] checks the members of one layer, as the central service does when a layer's record arrives (protocol v2's `LayerVerified`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use arrow_array::{
    Array, Float32Array, Int32Array, RecordBatch, StringArray, UInt32Array, UInt64Array, UInt8Array,
};
use build_log_archive::{
    FileArchive, Member, ReadAt, HEADER_MEMBER, MANIFEST_MEMBER, MIMETYPE_MEMBER,
};
use build_log_model::{Error, ReadContext};
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use sha2::{Digest, Sha256};

use super::super::layout::{self, EndJson};
use super::contents::{
    by_name, read_checked, read_json, ChunkPart, Contents, LaserPart, Place, JSON_LIMIT,
};
use super::leaves::{self, ChannelHashes};
use super::pq::{corrupt, footer_of, parquet_error, sha256_hex};
use crate::digest::{self, ContentCheck, LayerCheck, Leaves, SetHash};

/// The bytes read at a time when a large member is hashed.
const BLOCK: usize = 8 << 20;

/// What a check has found so far.
#[derive(Default)]
struct Findings {
    /// The leaves computed from the content.
    leaves: Leaves,
    members: usize,
    mismatches: Vec<String>,
    /// Every record of every chunk checked.
    records: SetHash,
    /// The footer of every Parquet member read, by the member's name: what an index's cached footers are compared with.
    footers: BTreeMap<String, Vec<u8>>,
}

fn member_bytes(bytes: &dyn ReadAt, place: &Place) -> Result<Vec<u8>, Error> {
    let mut raw = vec![0u8; place.size as usize];
    bytes
        .read_exact_at(place.offset, &mut raw)
        .map_err(|e| parquet_error(&format!("reading `{}`", place.member), e))?;
    Ok(raw)
}

fn batches(raw: Vec<u8>, member: &str) -> Result<Vec<RecordBatch>, Error> {
    ParquetRecordBatchReaderBuilder::try_new(Bytes::from(raw))
        .and_then(|b| b.with_batch_size(1 << 16).build())
        .map_err(|e| parquet_error(&format!("reading `{member}`"), e))?
        .map(|b| b.map_err(|e| parquet_error(&format!("decoding `{member}`"), e)))
        .collect()
}

fn column<'b, T: 'static>(
    batch: &'b RecordBatch,
    name: &str,
    member: &str,
) -> Result<&'b T, Error> {
    batch
        .column_by_name(name)
        .and_then(|c| c.as_any().downcast_ref::<T>())
        .ok_or_else(|| {
            corrupt(format!(
                "`{member}` has no column `{name}` of the type it should be"
            ))
        })
}

/// The set of the records of a sensor member (a chunk, or the consolidated member).
fn records_of(raw: Vec<u8>, member: &str) -> Result<SetHash, Error> {
    let mut set = SetHash::default();
    for b in batches(raw, member)? {
        let names = column::<StringArray>(&b, layout::SENSOR_NAME, member)?;
        let ts = column::<UInt64Array>(&b, layout::SOURCE_TS, member)?;
        let texts = column::<StringArray>(&b, layout::VALUE, member)?;
        let labels = column::<UInt32Array>(&b, layout::LAYER, member)?;
        for i in 0..b.num_rows() {
            leaves::add_record(
                &mut set,
                names.value(i),
                ts.value(i),
                texts.value(i),
                labels.value(i),
            );
        }
    }
    Ok(set)
}

/// The SHA-256 of a member that may be large, read a block at a time.
fn stream_sha256(bytes: &dyn ReadAt, member: &Member) -> Result<String, Error> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; BLOCK.min(member.size as usize)];
    let mut at = 0u64;
    while at < member.size {
        let n = (member.size - at).min(BLOCK as u64) as usize;
        bytes
            .read_exact_at(member.data_offset + at, &mut buffer[..n])
            .map_err(|e| parquet_error(&format!("reading `{}`", member.name), e))?;
        hash.update(&buffer[..n]);
        at += n as u64;
    }
    Ok(digest::to_hex(&hash.finalize().into()))
}

/// The differences between the leaves recorded for a member and the ones computed from it.
fn compare_leaves(
    member: &str,
    recorded: &BTreeMap<String, String>,
    computed: &BTreeMap<String, String>,
    out: &mut Vec<String>,
) {
    for (channel, leaf) in computed {
        match recorded.get(channel) {
            Some(r) if r == leaf => {}
            Some(_) => out.push(format!("the values of `{channel}` in `{member}` are not the ones its leaf was recorded for")),
            None => out.push(format!("`{member}` holds `{channel}` and records no leaf for it")),
        }
    }
    for channel in recorded.keys().filter(|c| !computed.contains_key(*c)) {
        out.push(format!(
            "`{member}` records a leaf for `{channel}`, which it does not hold"
        ));
    }
}

/// The running hashes of a laser member's channels, and how many samples it holds.
fn decode_laser(raw: Vec<u8>, member: &str) -> Result<(ChannelHashes, u64), Error> {
    let mut hashes = ChannelHashes::default();
    let mut rows = 0u64;
    for b in batches(raw, member)? {
        let mut positions: [Option<&[i32]>; 6] = [None; 6];
        for (k, name) in layout::POSITIONS.iter().enumerate() {
            positions[k] = b
                .column_by_name(name)
                .and_then(|c| c.as_any().downcast_ref::<Int32Array>())
                .map(|a| a.values().as_ref());
        }
        let power = column::<Float32Array>(&b, layout::POWER, member)?;
        let state = column::<UInt8Array>(&b, layout::STATE, member)?;
        hashes.add(&positions, power.values(), state.values());
        rows += b.num_rows() as u64;
    }
    Ok((hashes, rows))
}

impl Findings {
    /// Keeps the footer of a member's bytes (a member that has none is reported when it is decoded).
    fn keep_footer(&mut self, member: &str, raw: &[u8]) {
        if let Ok(footer) = footer_of(raw) {
            self.footers.insert(member.to_string(), footer.to_vec());
        }
    }

    fn hashed(&mut self, place: &Place, raw: &[u8]) {
        self.members += 1;
        self.keep_footer(&place.member, raw);
        if place.sha256.is_empty() {
            self.mismatches
                .push(format!("`{}` has no recorded SHA-256", place.member));
        } else if sha256_hex(raw) != place.sha256 {
            self.mismatches.push(format!(
                "the bytes of `{}` do not match its SHA-256",
                place.member
            ));
        }
    }

    fn laser(
        &mut self,
        bytes: &dyn ReadAt,
        layer: u32,
        laser: u32,
        part: &LaserPart,
    ) -> Result<(), Error> {
        let member = part.place.member.as_str();
        let raw = member_bytes(bytes, &part.place)?;
        self.hashed(&part.place, &raw);
        // the bytes are in memory: what cannot be decoded is a finding about the member, not a failure of the check
        let (hashes, rows) = match decode_laser(raw, member) {
            Ok(decoded) => decoded,
            Err(e) => {
                self.mismatches
                    .push(format!("`{member}` cannot be decoded: {e}"));
                return Ok(());
            }
        };
        if rows != part.rows {
            self.mismatches.push(format!(
                "`{member}` holds {rows} samples and its record says {}",
                part.rows
            ));
        }
        let computed = hashes.finish();
        compare_leaves(member, &part.leaves, &computed, &mut self.mismatches);
        for (channel, hex) in computed {
            let leaf = digest::from_hex(&hex).expect("a computed leaf is a digest");
            self.leaves
                .insert(digest::sample_key(layer, laser, &channel), leaf);
        }
        Ok(())
    }

    fn chunk(&mut self, bytes: &dyn ReadAt, part: &ChunkPart) -> Result<(), Error> {
        let raw = member_bytes(bytes, &part.place)?;
        self.hashed(&part.place, &raw);
        let set = match records_of(raw, &part.place.member) {
            Ok(set) => set,
            Err(e) => {
                self.mismatches
                    .push(format!("`{}` cannot be decoded: {e}", part.place.member));
                return Ok(());
            }
        };
        if digest::to_hex(&set.leaf()) != part.leaf {
            self.mismatches.push(format!(
                "the records of `{}` are not the ones its leaf was recorded for",
                part.place.member
            ));
        }
        self.records.merge(&set);
        self.leaves
            .insert(digest::chunk_key(part.chunk), set.leaf());
        Ok(())
    }
}

/// One member a check reads.
enum Task<'a> {
    Laser(u32, u32, &'a LaserPart),
    Chunk(&'a ChunkPart),
    /// An attachment: its bytes are hashed.
    Attachment(&'a Member),
    /// The consolidated sensor member: its bytes are hashed and its records gathered.
    BySensor(&'a Place),
}

impl Task<'_> {
    fn size(&self) -> u64 {
        match self {
            Task::Laser(_, _, p) => p.place.size,
            Task::Chunk(c) => c.place.size,
            Task::Attachment(m) => m.size,
            Task::BySensor(p) => p.size,
        }
    }
}

/// What the workers of a check found.
#[derive(Default)]
struct Found {
    findings: Findings,
    /// Each attachment's SHA-256, by name.
    attachments: BTreeMap<String, String>,
    /// The consolidated member's SHA-256 and its records (or why they could not be read).
    by_sensor: Option<(String, Result<SetHash, String>)>,
}

impl Found {
    fn check(&mut self, bytes: &dyn ReadAt, task: &Task<'_>) -> Result<(), Error> {
        match task {
            Task::Laser(layer, laser, part) => self.findings.laser(bytes, *layer, *laser, part),
            Task::Chunk(part) => self.findings.chunk(bytes, part),
            Task::Attachment(m) => {
                self.findings.members += 1;
                self.attachments
                    .insert(m.name.clone(), stream_sha256(bytes, m)?);
                Ok(())
            }
            Task::BySensor(place) => {
                self.findings.members += 1;
                let raw = member_bytes(bytes, place)?;
                self.findings.keep_footer(&place.member, &raw);
                let sha = sha256_hex(&raw);
                self.by_sensor = Some((
                    sha,
                    records_of(raw, &place.member).map_err(|e| e.to_string()),
                ));
                Ok(())
            }
        }
    }

    fn merge(&mut self, other: Found) {
        self.findings.leaves.extend(other.findings.leaves);
        self.findings.members += other.findings.members;
        self.findings.mismatches.extend(other.findings.mismatches);
        self.findings.records.merge(&other.findings.records);
        self.findings.footers.extend(other.findings.footers);
        self.attachments.extend(other.attachments);
        if other.by_sensor.is_some() {
            self.by_sensor = other.by_sensor;
        }
    }
}

/// The most members read at once: each worker holds one member, decoded.
const WORKERS: usize = 4;

/// Reads and checks every member of `tasks`, on up to [`WORKERS`] threads, each taking the next member when it is done with one. `context`'s token is checked before each member,
/// and its progress hears the bytes read of all. What the workers find is merged and its findings sorted, so the result does not depend on the order they ran in.
fn run(bytes: &dyn ReadAt, tasks: &[Task<'_>], context: &ReadContext) -> Result<Found, Error> {
    let total: u64 = tasks.iter().map(Task::size).sum();
    let next = AtomicUsize::new(0);
    let done = AtomicU64::new(0);
    let failed = AtomicBool::new(false);
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(WORKERS)
        .min(tasks.len())
        .max(1);
    let work = || -> Result<Found, Error> {
        let mut found = Found::default();
        while !failed.load(Ordering::Relaxed) {
            context.check_cancelled()?;
            let Some(task) = tasks.get(next.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            if let Err(e) = found.check(bytes, task) {
                failed.store(true, Ordering::Relaxed);
                return Err(e);
            }
            let size = task.size();
            context.report(done.fetch_add(size, Ordering::Relaxed) + size, total);
        }
        Ok(found)
    };
    let results: Vec<Result<Found, Error>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers).map(|_| s.spawn(work)).collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("a checking thread does not panic"))
            .collect()
    });
    let mut all = Found::default();
    for r in results {
        all.merge(r?);
    }
    all.findings.mismatches.sort();
    Ok(all)
}

/// Checks the members of `layer` that `contents` lists: each laser member and each sensor chunk its record lists.
pub(crate) fn check_layer(
    bytes: &dyn ReadAt,
    contents: &Contents,
    layer: u32,
    context: &ReadContext,
) -> Result<LayerCheck, Error> {
    let mut tasks: Vec<Task<'_>> = contents
        .lasers
        .range((layer, 0)..=(layer, u32::MAX))
        .map(|((_, laser), part)| Task::Laser(layer, *laser, part))
        .collect();
    tasks.extend(
        contents
            .chunks
            .iter()
            .filter(|c| c.listed_by == layer)
            .map(Task::Chunk),
    );
    let f = run(bytes, &tasks, context)?.findings;
    Ok(LayerCheck {
        layer,
        leaves: f.leaves.len(),
        members: f.members,
        digest: digest::to_hex(&digest::combine(digest::Combine::Layer, &f.leaves)),
        mismatches: f.mismatches,
    })
}

/// Whether a member is an attachment: not the archive's own (`mimetype`, the header, the manifest), and not the build's data or structure.
fn is_attachment(name: &str) -> bool {
    ![
        MIMETYPE_MEMBER,
        HEADER_MEMBER,
        MANIFEST_MEMBER,
        layout::BUILD_MEMBER,
        layout::END_MEMBER,
        layout::INDEX_MEMBER,
        layout::BY_SENSOR_MEMBER,
    ]
    .contains(&name)
        && layout::layer_of_record(name).is_none()
        && layout::batch_of_attachment_record(name).is_none()
        && !layout::is_data_member(name)
}

fn chunks_of(c: &Contents) -> BTreeMap<u32, &ChunkPart> {
    c.chunks.iter().map(|p| (p.chunk, p)).collect()
}

/// The footers an index keeps against the members' own. A read decodes a member through the footer the index kept, which says which column is at which place; a footer that names the
/// columns differently (two of one type swapped) would answer for the wrong column and still pass its CRC-32, which is of bytes and not of names. So each kept footer must be byte for
/// byte the footer of its member (`actual`, from the members the check has read).
fn compare_footers(index: &Contents, actual: &BTreeMap<String, Vec<u8>>, out: &mut Vec<String>) {
    let places = index
        .lasers
        .values()
        .map(|p| &p.place)
        .chain(index.chunks.iter().map(|c| &c.place))
        .chain(index.by_sensor.iter());
    for place in places {
        let (Some(kept), Some(own)) = (&place.footer, actual.get(&place.member)) else {
            continue;
        };
        if own.as_slice() != kept.as_slice() {
            out.push(format!(
                "the footer the index keeps of `{}` is not the footer of the member",
                place.member
            ));
        }
    }
}

/// The differences between what the index says of the data members and what the layer records say.
fn compare_index(records: &Contents, index: &Contents, out: &mut Vec<String>) {
    let row = |member: &str, what: &str| {
        format!("the index's row of `{member}` is not what its layer record says ({what})")
    };
    for (key, r) in &records.lasers {
        let Some(i) = index.lasers.get(key) else {
            out.push(format!("the index has no row for `{}`", r.place.member));
            continue;
        };
        let m = r.place.member.as_str();
        for (same, what) in [
            (i.place.member == r.place.member, "the member"),
            (i.place.sha256 == r.place.sha256, "the SHA-256"),
            (i.place.crcs == r.place.crcs, "the CRCs"),
            (i.rows == r.rows, "the samples"),
            (
                (i.start_us, i.end_us) == (r.start_us, r.end_us),
                "the window",
            ),
            (i.leaves == r.leaves, "the leaves"),
        ] {
            if !same {
                out.push(row(m, what));
            }
        }
    }
    for key in index
        .lasers
        .keys()
        .filter(|k| !records.lasers.contains_key(*k))
    {
        out.push(format!(
            "the index has a row for laser {} in layer {}, which no layer record lists",
            key.1, key.0
        ));
    }
    let (rc, ic) = (chunks_of(records), chunks_of(index));
    for (n, r) in &rc {
        let Some(i) = ic.get(n) else {
            out.push(format!("the index has no row for `{}`", r.place.member));
            continue;
        };
        let m = r.place.member.as_str();
        for (same, what) in [
            (i.place.member == r.place.member, "the member"),
            (i.listed_by == r.listed_by, "the layer that lists it"),
            (i.place.sha256 == r.place.sha256, "the SHA-256"),
            (i.place.crcs == r.place.crcs, "the CRCs"),
            (i.places == r.places, "the places"),
            (i.leaf == r.leaf, "the leaf"),
        ] {
            if !same {
                out.push(row(m, what));
            }
        }
    }
    for n in ic.keys().filter(|n| !rc.contains_key(*n)) {
        out.push(format!(
            "the index has a row for sensor chunk {n}, which no record lists"
        ));
    }
    for (name, r) in &records.attachments {
        match index.attachments.get(name) {
            Some(i) if (i.size, &i.sha256) == (r.size, &r.sha256) => {}
            Some(_) => out.push(row(name, "the size or the SHA-256")),
            None => out.push(format!("the index has no row for `{name}`")),
        }
    }
    for name in index
        .attachments
        .keys()
        .filter(|n| !records.attachments.contains_key(*n))
    {
        out.push(format!(
            "the index has a row for `{name}`, which no attachment record lists"
        ));
    }
}

/// The deep check of a finished archive of per-layer members: every member is read on up to [`WORKERS`] threads, `context` cancels it between members and hears its progress in bytes.
pub(crate) fn check_content(
    archive: &Arc<FileArchive>,
    context: &ReadContext,
) -> Result<ContentCheck, Error> {
    let bytes: &dyn ReadAt = archive.reader();
    let members = archive.members();
    let names = by_name(members);
    let records = Contents::of_finished(bytes, members, None)?;
    let mut tasks: Vec<Task<'_>> = records
        .lasers
        .iter()
        .map(|((layer, laser), part)| Task::Laser(*layer, *laser, part))
        .collect();
    tasks.extend(records.chunks.iter().map(Task::Chunk));
    tasks.extend(records.by_sensor.iter().map(Task::BySensor));
    tasks.extend(
        members
            .iter()
            .filter(|m| is_attachment(&m.name))
            .map(Task::Attachment),
    );
    let found = run(bytes, &tasks, context)?;
    let mut f = found.findings;

    // the derived parts: the consolidated sensor member holds the chunks' records, and the index says what the layer records say
    let mut by_sensor_sha = None;
    if let (Some(place), Some((sha, set))) = (&records.by_sensor, found.by_sensor) {
        by_sensor_sha = Some(sha);
        let set = set.unwrap_or_else(|e| {
            f.mismatches
                .push(format!("`{}` cannot be decoded: {e}", place.member));
            SetHash::default()
        });
        if set != f.records {
            f.mismatches.push(format!(
                "`{}` holds {} records that are not the chunks' {}",
                place.member,
                set.count(),
                f.records.count()
            ));
        }
    } else if f.records.count() > 0 {
        f.mismatches.push(format!(
            "the file has sensor chunks and no `{}`",
            layout::BY_SENSOR_MEMBER
        ));
    }
    let index_name = archive
        .manifest()
        .index
        .clone()
        .unwrap_or_else(|| layout::INDEX_MEMBER.to_string());
    if names.contains_key(index_name.as_str()) {
        let index = Contents::of_finished(bytes, members, Some(&index_name))?;
        compare_index(&records, &index, &mut f.mismatches);
        compare_footers(&index, &f.footers, &mut f.mismatches);
        if let (Some(i), Some(sha)) = (&index.by_sensor, &by_sensor_sha) {
            if &i.sha256 != sha {
                f.mismatches.push(format!(
                    "the bytes of `{}` do not match the SHA-256 in the index",
                    i.member
                ));
            }
        }
    } else {
        f.mismatches
            .push(format!("the file has no index (`{index_name}`)"));
    }

    // the build level: the description, the end and its digest, the attachments
    let build = names
        .get(layout::BUILD_MEMBER)
        .ok_or_else(|| corrupt(format!("the archive has no `{}`", layout::BUILD_MEMBER)))?;
    let build_raw = read_checked(bytes, build, JSON_LIMIT)?.ok_or_else(|| {
        corrupt(format!(
            "`{}` does not match its CRC-32",
            layout::BUILD_MEMBER
        ))
    })?;
    let meta = digest::meta_leaf(&leaves::meta_of(&build_raw)?);
    f.leaves.insert(digest::META.to_string(), meta);
    let end: Option<EndJson> = match names.get(layout::END_MEMBER) {
        Some(m) => read_json(bytes, m)?,
        None => None,
    };
    let declared = end.as_ref().and_then(|e| e.digest.clone());
    match (&end, &declared) {
        (None, _) => f
            .mismatches
            .push("the build did not end: the file declares no root".to_string()),
        (Some(_), None) => f
            .mismatches
            .push(format!("`{}` holds no digest", layout::END_MEMBER)),
        (Some(_), Some(d)) => {
            if d.version != digest::VERSION {
                f.mismatches.push(format!(
                    "the digest is of version {}, and this library computes version {}",
                    d.version,
                    digest::VERSION
                ));
            }
            if d.meta != digest::to_hex(&meta) {
                f.mismatches.push(format!(
                    "the description in `{}` is not the one its leaf was recorded for",
                    layout::BUILD_MEMBER
                ));
            }
        }
    }
    let mut outside_root = Vec::new();
    let empty = BTreeMap::new();
    let declared_attachments = declared.as_ref().map_or(&empty, |d| &d.attachments);
    for m in members.iter().filter(|m| is_attachment(&m.name)) {
        let sha = found
            .attachments
            .get(&m.name)
            .cloned()
            .expect("every attachment was hashed");
        if records
            .attachments
            .get(&m.name)
            .is_some_and(|listed| listed.sha256 != sha)
        {
            f.mismatches.push(format!(
                "the bytes of `{}` are not the ones its attachment record lists",
                m.name
            ));
        }
        match declared_attachments.get(&m.name) {
            Some(hex) => {
                if *hex != sha {
                    f.mismatches.push(format!(
                        "the bytes of `{}` are not the ones its leaf was recorded for",
                        m.name
                    ));
                }
                f.leaves.insert(
                    digest::attachment_key(&m.name),
                    digest::from_hex(&sha).expect("a computed digest"),
                );
            }
            None => outside_root.push(m.name.clone()),
        }
    }
    for name in records
        .attachments
        .keys()
        .filter(|n| !names.contains_key(n.as_str()))
    {
        f.mismatches.push(format!(
            "`{name}` is in an attachment record and not in the file"
        ));
    }
    for name in declared_attachments
        .keys()
        .filter(|n| !names.contains_key(n.as_str()))
    {
        f.mismatches
            .push(format!("`{name}` is in the digest and not in the file"));
    }
    Ok(ContentCheck {
        declared_root: declared.map(|d| d.root),
        computed_root: digest::to_hex(&digest::root(&f.leaves)),
        leaves: f.leaves.len(),
        members: f.members,
        mismatches: f.mismatches,
        outside_root,
    })
}
