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

//! Appending members to a finished archive, after its end, and making the archive whole again when an append was interrupted.
//!
//! [`append_members`] writes the new members, a new manifest and a new central directory after the end of the file: nothing already written moves, and no member is read. The old
//! manifest and the old directory stay in the file as unused bytes. An append leaves a note, `<name>.append`, until it has finished; [`recover_append`] uses it to make the archive what
//! it was before the append, or to find that the append had finished.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use build_log_model::{Error, ErrorKind, Violation};

use crate::archive::{no_header, MIMETYPE_MEMBER};
use crate::header::HEADER_MEMBER;
use crate::manifest::{ExpectedMember, Manifest, CONTAINER_VERSION, MANIFEST_MEMBER};
use crate::read_at::ReadAt;
use crate::time::{dos, now_unix};
use crate::zip::{
    central_entry, corrupt, end_records, io_error, local_header, read_members, read_raw_directory,
    HeaderSpec,
};

const COPY_BUFFER: usize = 8 << 20;
/// The largest manifest that is believed.
const MANIFEST_LIMIT: u64 = 1 << 20;

/// Where the bytes of a member come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberSource {
    /// Bytes in memory.
    Bytes(Vec<u8>),
    /// A file, copied in as it is when the member is written.
    File(PathBuf),
}

/// A member to be written into an archive: by a writer when the build starts, or by [`append_members`] after the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealMember {
    /// Its name in the archive (`logs/capture.log`): no leading slash and no backslash.
    pub name: String,
    pub source: MemberSource,
}

/// A member that has been written: what the central directory needs.
struct Written {
    name: String,
    offset: u64,
    size: u64,
    crc32: u32,
    zip64: bool,
}

fn validation(message: String) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(message)],
    })
}

/// Whether `name` cannot be a member's name: it needs text, with no leading slash, no backslash, no `..` and no trailing slash.
pub(crate) fn bad_name(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains("..")
        || name.ends_with('/')
}

/// An expectation replaces an earlier one of the same name (a member that was skipped and arrived later, or the reverse).
fn merge_expected(list: &mut Vec<ExpectedMember>, item: ExpectedMember) {
    match list.iter_mut().find(|e| e.name == item.name) {
        Some(existing) => *existing = item,
        None => list.push(item),
    }
}

/// An expected name is a member's, or a folder's, which ends in one `/`; a skipped expectation says why, in text.
fn expected_violations(expected: &[ExpectedMember]) -> Vec<Violation> {
    let mut violations: Vec<Violation> = expected
        .iter()
        .filter(|e| {
            let stem = e.name.strip_suffix('/').unwrap_or(&e.name);
            bad_name(stem) || e.name.ends_with("//")
        })
        .map(|e| {
            Violation::new(format!(
                "{:?} is not a name that an archive can expect: a member's name, or a folder's with one `/` at the end",
                e.name
            ))
        })
        .collect();
    violations.extend(
        expected
            .iter()
            .filter(|e| e.skipped.as_deref().is_some_and(|r| r.trim().is_empty()))
            .map(|e| {
                Violation::new(format!(
                    "{:?} is skipped without a reason: a skipped attachment records why",
                    e.name
                ))
            }),
    );
    violations
}

/// The file that says an append to the archive at `path` is under way: `<name>.append`.
fn marker_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".append");
    PathBuf::from(name)
}

/// Whether an append to the archive at `path` was started and not finished or recovered.
pub(crate) fn append_interrupted(path: &Path) -> bool {
    marker_of(path).exists()
}

fn refuse_if_append_interrupted(path: &Path) -> Result<(), Error> {
    let marker = marker_of(path);
    if marker.exists() {
        return Err(validation(format!(
            "`{}` exists: an append to this archive was interrupted. Call `recover_append` to make the archive what it was, or to find that the append had finished",
            marker.display()
        )));
    }
    Ok(())
}

fn crc_of(bytes: &[u8]) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(bytes);
    hasher.finalize()
}

struct Progress<'a> {
    callback: Option<&'a (dyn Fn(u64, u64) + Send + Sync)>,
    done: u64,
    total: u64,
}

impl Progress<'_> {
    fn add(&mut self, bytes: u64) {
        self.done += bytes;
        if let Some(callback) = self.callback {
            callback(self.done, self.total);
        }
    }
}

fn spec<'a>(w: &'a Written, dos_time: u16, dos_date: u16) -> HeaderSpec<'a> {
    HeaderSpec {
        name: &w.name,
        offset: w.offset,
        size: w.size,
        crc32: w.crc32,
        force_zip64: w.zip64,
        dos_time,
        dos_date,
    }
}

/// Writes a member at `pos`, its data right after its header, and returns what the directory needs. `pos` is where the file ends; it is moved to where it ends after.
fn append_member(
    file: &mut File,
    pos: &mut u64,
    name: &str,
    source: &MemberSource,
    zip64: bool,
    stamp: (u16, u16),
    progress: &mut Progress<'_>,
) -> Result<Written, Error> {
    let what = format!("writing the member `{name}`");
    let (size, known_crc) = match source {
        MemberSource::Bytes(bytes) => (bytes.len() as u64, Some(crc_of(bytes))),
        MemberSource::File(path) => (
            fs::metadata(path)
                .map_err(|e| io_error(&format!("reading the size of `{}`", path.display()), &e))?
                .len(),
            None,
        ),
    };
    let offset = *pos;
    let (header, data_offset) = local_header(&HeaderSpec {
        name,
        offset,
        size,
        crc32: known_crc.unwrap_or(0),
        force_zip64: zip64,
        dos_time: stamp.0,
        dos_date: stamp.1,
    });
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| io_error(&what, &e))?;
    file.write_all(&header).map_err(|e| io_error(&what, &e))?;
    let crc32 = match source {
        MemberSource::Bytes(bytes) => {
            file.write_all(bytes).map_err(|e| io_error(&what, &e))?;
            progress.add(size);
            known_crc.unwrap_or(0)
        }
        MemberSource::File(path) => {
            use std::io::Read;
            let mut input = File::open(path)
                .map_err(|e| io_error(&format!("opening `{}`", path.display()), &e))?;
            let mut hasher = crc32fast::Hasher::new();
            let mut buffer = vec![0u8; COPY_BUFFER];
            let mut copied = 0u64;
            loop {
                let n = input
                    .read(&mut buffer)
                    .map_err(|e| io_error(&format!("reading `{}`", path.display()), &e))?;
                if n == 0 {
                    break;
                }
                copied += n as u64;
                if copied > size {
                    break;
                }
                hasher.update(&buffer[..n]);
                file.write_all(&buffer[..n])
                    .map_err(|e| io_error(&what, &e))?;
                progress.add(n as u64);
            }
            if copied != size {
                return Err(validation(format!("`{}` changed size while it was copied in: {size} bytes at the start and {copied} at the end", path.display())));
            }
            let crc = hasher.finalize();
            // the CRC is only known now: it is at byte 14 of the local header
            file.seek(SeekFrom::Start(offset + 14))
                .map_err(|e| io_error(&what, &e))?;
            file.write_all(&crc.to_le_bytes())
                .map_err(|e| io_error(&what, &e))?;
            crc
        }
    };
    *pos = data_offset + size;
    Ok(Written {
        name: name.to_string(),
        offset,
        size,
        crc32,
        zip64: zip64 || size >= 0xFFFF_FFFF,
    })
}

fn source_len(source: &MemberSource) -> Result<u64, Error> {
    match source {
        MemberSource::Bytes(b) => Ok(b.len() as u64),
        MemberSource::File(p) => fs::metadata(p)
            .map(|m| m.len())
            .map_err(|e| io_error(&format!("reading the size of `{}`", p.display()), &e)),
    }
}

/// What [`append_members`] adds to a finished archive.
#[derive(Clone, Default)]
pub struct AppendOptions {
    members: Vec<SealMember>,
    expected: Vec<ExpectedMember>,
    finalize: Option<bool>,
    zip64: bool,
    progress: Option<Arc<dyn Fn(u64, u64) + Send + Sync>>,
}

impl std::fmt::Debug for AppendOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppendOptions")
            .field(
                "members",
                &self.members.iter().map(|m| &m.name).collect::<Vec<_>>(),
            )
            .field("expected", &self.expected)
            .field("finalize", &self.finalize)
            .finish_non_exhaustive()
    }
}

impl AppendOptions {
    /// Options that add nothing and change nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Another member: a log, an image. Its name must not be in the archive already.
    pub fn with_member(mut self, name: impl Into<String>, source: MemberSource) -> Self {
        self.members.push(SealMember {
            name: name.into(),
            source,
        });
        self
    }

    /// Says that the archive is expected to hold `name` (a member, or a folder ending in `/`). Replaces what the manifest said of that name.
    pub fn expect_member(mut self, name: impl Into<String>) -> Self {
        merge_expected(&mut self.expected, ExpectedMember::present(name));
        self
    }

    /// Records that `name` was expected and is skipped, with the reason. Replaces what the manifest said of that name.
    pub fn skip_member(mut self, name: impl Into<String>, reason: impl Into<String>) -> Self {
        merge_expected(&mut self.expected, ExpectedMember::skipped(name, reason));
        self
    }

    /// Whether the archive is final after this append. `true` is the last append there will be: a final archive takes no more. Not called: the archive stays as it is (not final, if it said nothing).
    pub fn with_final(mut self, finalize: bool) -> Self {
        self.finalize = Some(finalize);
        self
    }

    /// Write the ZIP64 fields for every new member, as a member of 4 GiB or more needs. For testing that readers handle them with small files.
    pub fn with_zip64(mut self, always: bool) -> Self {
        self.zip64 = always;
        self
    }

    /// Called with `(bytes done, bytes in all)` while members are copied in.
    pub fn with_progress(mut self, progress: impl Fn(u64, u64) + Send + Sync + 'static) -> Self {
        self.progress = Some(Arc::new(progress));
        self
    }

    fn validate(&self) -> Result<(), Error> {
        let mut violations = Vec::new();
        let mut seen: Vec<&str> = vec![MIMETYPE_MEMBER, HEADER_MEMBER, MANIFEST_MEMBER];
        for member in &self.members {
            if bad_name(&member.name) {
                violations.push(Violation::new(format!("{:?} is not a name for a member: it needs text, with no leading slash, no backslash, no `..` and no trailing slash", member.name)));
            } else if seen.contains(&member.name.as_str()) {
                violations.push(Violation::new(format!(
                    "the member name {:?} is used twice, or is one that the archive reserves",
                    member.name
                )));
            }
            seen.push(&member.name);
        }
        violations.extend(expected_violations(&self.expected));
        if violations.is_empty() {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::ValidationError { violations }))
        }
    }
}

/// What an append did.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AppendReport {
    /// How many members were added (the manifest is replaced, and is not counted).
    pub members_added: usize,
    /// The size of the archive file now.
    pub archive_len: u64,
    /// Bytes of the old manifest and the old central directory that stay in the file, unused: a ZIP reader never sees them, and each append leaves the previous ones behind.
    pub dead_bytes: u64,
    /// Whether the archive is final now.
    pub is_final: bool,
}

/// Adds members to a finished archive, replaces its manifest, and writes a new central directory, **without touching any member already in it**: the new members, the new manifest and
/// the new directory go after the end of the file, so nothing already written moves and no member is read. Each new member's data starts right after its header.
///
/// Order, so that an interruption is recoverable: (1) a file `<name>.append` is written, which says how long the archive was; (2) the new members, the new manifest and the new directory and end records are written, **the end records last**: until they
/// are complete the old end records and directory are still the archive's; (3) the file is synced and `<name>.append` is removed. If the process dies in between, the file does not read as an archive (the end records of the old directory are
/// no longer at its end) and `<name>.append` says so: [`recover_append`] cuts the file back to what it was, or finds that the append had finished. `append_members` refuses a file with `<name>.append` until then.
///
/// The old manifest and the old directory stay in the file, as unused bytes ([`AppendReport::dead_bytes`]). A **final** archive (its manifest says so: [`Manifest::final_state`]) is refused, and so is a file that is not a finished archive with
/// `lbl-header.json`. It needs the file to itself: on Windows a reader that has it open makes it fail with a transient I/O error, and a reader that has it open on another system sees `Modified`.
pub fn append_members(path: &Path, options: &AppendOptions) -> Result<AppendReport, Error> {
    options.validate()?;
    refuse_if_append_interrupted(path)?;
    let what = format!("appending to `{}`", path.display());
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| io_error(&what, &e))?;
    let members = read_members(&file)?.ok_or_else(|| {
        validation(format!(
            "`{}` is not a finished archive: it has no central directory. Finish the growing archive, or recover it, first",
            path.display()
        ))
    })?;
    if !members.iter().any(|m| m.name == HEADER_MEMBER) {
        return Err(no_header());
    }
    let manifest_member = members
        .iter()
        .find(|m| m.name == MANIFEST_MEMBER)
        .ok_or_else(|| {
            validation(format!(
                "`{}` has no manifest: it was not written by this library",
                path.display()
            ))
        })?
        .clone();
    if manifest_member.size > MANIFEST_LIMIT {
        return Err(corrupt(format!(
            "the manifest claims {} bytes",
            manifest_member.size
        )));
    }
    let mut bytes = vec![0u8; manifest_member.size as usize];
    file.read_exact_at(manifest_member.data_offset, &mut bytes)
        .map_err(|e| io_error("reading the manifest", &e))?;
    let old = Manifest::from_json(&bytes)?;
    if old.container_version > CONTAINER_VERSION {
        return Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: format!("archive format {}", old.container_version),
            feature: format!("appending to an archive newer than the format {CONTAINER_VERSION} this library writes"),
        }));
    }
    if old.final_state == Some(true) {
        return Err(validation(format!(
            "`{}` is final: its manifest says that nothing more will be appended",
            path.display()
        )));
    }
    let taken: Vec<&str> = options
        .members
        .iter()
        .map(|m| m.name.as_str())
        .filter(|name| members.iter().any(|m| m.name == *name))
        .collect();
    if !taken.is_empty() {
        return Err(validation(format!(
            "the archive already holds {taken:?}: a member is never replaced"
        )));
    }

    let mut raw = read_raw_directory(&file)?.ok_or_else(|| {
        corrupt("the archive has no central directory (it was read a moment ago)")
    })?;
    raw.retain(|(name, _)| name != MANIFEST_MEMBER);
    let valid_len = file.metadata().map_err(|e| io_error(&what, &e))?.len();

    let marker = marker_of(path);
    {
        let mut m = File::create(&marker)
            .map_err(|e| io_error(&format!("creating `{}`", marker.display()), &e))?;
        m.write_all(format!("{{\"valid_len\": {valid_len}}}\n").as_bytes())
            .and_then(|()| m.sync_all())
            .map_err(|e| io_error(&format!("writing `{}`", marker.display()), &e))?;
    }

    let result = (|| -> Result<AppendReport, Error> {
        let extra: u64 = options
            .members
            .iter()
            .map(|m| source_len(&m.source))
            .sum::<Result<u64, Error>>()?;
        let mut progress = Progress {
            callback: options.progress.as_deref(),
            done: 0,
            total: extra,
        };
        let stamp = dos(now_unix());
        let mut pos = valid_len;
        let mut written = Vec::new();
        for member in &options.members {
            written.push(append_member(
                &mut file,
                &mut pos,
                &member.name,
                &member.source,
                options.zip64,
                stamp,
                &mut progress,
            )?);
        }
        let mut manifest = old.clone();
        manifest
            .attachments
            .extend(options.members.iter().map(|m| m.name.clone()));
        for item in &options.expected {
            merge_expected(&mut manifest.expected, item.clone());
        }
        let is_final = options.finalize.unwrap_or(false);
        manifest.final_state = Some(is_final);
        written.push(append_member(
            &mut file,
            &mut pos,
            MANIFEST_MEMBER,
            &MemberSource::Bytes(manifest.to_json()),
            options.zip64,
            stamp,
            &mut progress,
        )?);
        let mut directory: Vec<u8> = raw.iter().flat_map(|(_, entry)| entry.clone()).collect();
        for w in &written {
            directory.extend_from_slice(&central_entry(&spec(w, stamp.0, stamp.1)));
        }
        let mut out = directory.clone();
        out.extend_from_slice(&end_records(
            pos,
            directory.len() as u64,
            (raw.len() + written.len()) as u64,
        ));
        file.seek(SeekFrom::Start(pos))
            .and_then(|_| file.write_all(&out))
            .map_err(|e| io_error("writing the central directory", &e))?;
        file.sync_all().map_err(|e| io_error(&what, &e))?;
        let now = read_members(&file)?
            .ok_or_else(|| corrupt("the archive that was just appended to has no end records"))?;
        if options
            .members
            .iter()
            .any(|m| !now.iter().any(|n| n.name == m.name))
        {
            return Err(corrupt(
                "an appended member is not in the archive's directory",
            ));
        }
        Ok(AppendReport {
            members_added: options.members.len(),
            archive_len: file.metadata().map_err(|e| io_error(&what, &e))?.len(),
            dead_bytes: valid_len - manifest_member.header_offset,
            is_final,
        })
    })();
    match result {
        Ok(report) => {
            fs::remove_file(&marker)
                .map_err(|e| io_error(&format!("removing `{}`", marker.display()), &e))?;
            Ok(report)
        }
        Err(error) => {
            // the process is alive: put the file back at once, and only keep the marker if that fails too
            if file
                .set_len(valid_len)
                .and_then(|()| file.sync_all())
                .is_ok()
            {
                let _ = fs::remove_file(&marker);
            }
            Err(error)
        }
    }
}

/// What [`recover_append`] found.
// closed: the three things an interrupted append can have left
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// No append was under way.
    NothingToRecover,
    /// The append had written everything, and only the note that says so was left: the archive is as appended.
    Finished,
    /// The append had not finished: the file is cut back to what it was before, and can be appended to again.
    RolledBack,
}

/// Makes the archive at `path` whole after an [`append_members`] that was interrupted (the process died, or the machine lost power).
pub fn recover_append(path: &Path) -> Result<Recovery, Error> {
    let marker = marker_of(path);
    if !marker.exists() {
        return Ok(Recovery::NothingToRecover);
    }
    let what = format!("recovering `{}`", path.display());
    let text = fs::read_to_string(&marker)
        .map_err(|e| io_error(&format!("reading `{}`", marker.display()), &e))?;
    let valid_len = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("valid_len").and_then(serde_json::Value::as_u64))
        .ok_or_else(|| {
            corrupt(format!(
                "`{}` does not say how long the archive was",
                marker.display()
            ))
        })?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| io_error(&what, &e))?;
    let len = file.metadata().map_err(|e| io_error(&what, &e))?.len();
    let remove_marker = || {
        fs::remove_file(&marker)
            .map_err(|e| io_error(&format!("removing `{}`", marker.display()), &e))
    };
    if len == valid_len {
        remove_marker()?;
        return Ok(Recovery::NothingToRecover);
    }
    if len < valid_len {
        return Err(corrupt(format!(
            "the archive is {len} bytes and was {valid_len} before the append: it lost bytes that the append did not touch"
        )));
    }
    if matches!(read_members(&file), Ok(Some(_))) {
        remove_marker()?;
        return Ok(Recovery::Finished);
    }
    file.set_len(valid_len)
        .and_then(|()| file.sync_all())
        .map_err(|e| io_error(&what, &e))?;
    if read_members(&file)?.is_none() {
        return Err(corrupt(
            "the file does not read as an archive after it was cut back to its length before the append",
        ));
    }
    remove_marker()?;
    Ok(Recovery::RolledBack)
}
