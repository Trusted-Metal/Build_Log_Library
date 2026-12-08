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

//! Writing an archive of container version 2 as the build runs: members are appended whole and never changed, and the central directory is written once, at the end.
//!
//! 1. **Create.** [`GrowingArchive::create`] creates the file (it must not exist) with `mimetype` first, its data at byte 38, and `lbl-header.json` second, and syncs it.
//! 2. **Append.** [`GrowingArchive::append`] writes a member's local header and its bytes after the last member. At every moment the file is a valid prefix: whole members, then
//!    perhaps the start of one being written. A reader follows it with a [`Walker`](crate::Walker). [`GrowingArchive::sync`] makes what was appended durable (an fsync).
//! 3. **Finish.** [`GrowingArchive::finish`] appends the manifest, then the central directory and the end records, and syncs: from then on any ZIP tool reads the file, and
//!    [`Archive::open`](crate::Archive::open) opens it. Members are added after that with [`append_members`](crate::append_members).
//! 4. **Recover.** A file whose writer was interrupted has no end records. [`GrowingArchive::recover`] walks it, keeps the members the caller chooses (a prefix: everything up to
//!    the last point the caller's format calls complete), cuts the rest, and hands back a writer that continues from there, so the caller can append what it needs and finish.
//!
//! **Sharing.** The writer keeps other writers out (on Windows, by its sharing mode) and lets readers in; a reader that follows the file opens it in a mode that allows the writer.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use build_log_model::{Error, ErrorKind, Violation};

use crate::append::{append_interrupted, bad_name};
use crate::archive::{MIMETYPE, MIMETYPE_MEMBER};
use crate::header::{LblHeader, HEADER_LIMIT, HEADER_MEMBER};
use crate::manifest::{Manifest, CONTAINER_VERSION, MANIFEST_MEMBER};
use crate::member::Member;
use crate::read_at::ReadAt;
use crate::time::{dos, iso8601, now_unix};
use crate::walk::Walker;
use crate::zip::{central_entry, end_records, io_error, local_header, read_members, HeaderSpec};

/// The bytes read at a time when a member is copied in from a file.
const COPY_BUFFER: usize = 8 << 20;

fn validation(message: String) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(message)],
    })
}

/// An archive being written: the file, where it ends, and the members in it.
#[derive(Debug)]
pub struct GrowingArchive {
    file: File,
    path: PathBuf,
    pos: u64,
    members: Vec<Member>,
    names: HashSet<String>,
    header: LblHeader,
    stamp: (u16, u16),
}

/// What [`GrowingArchive::finish`] wrote.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FinishReport {
    /// How many members the archive holds, the manifest included.
    pub members: usize,
    /// The size of the archive file.
    pub archive_len: u64,
}

/// What [`GrowingArchive::recover`] found and kept.
// constructed-by: library
#[derive(Debug)]
#[non_exhaustive]
pub struct Recovered {
    /// A writer that continues after the members that were kept.
    pub archive: GrowingArchive,
    /// How many whole members the file held.
    pub found: usize,
    /// How many bytes were cut off: the members that were not kept, and a member that was not whole.
    pub cut_bytes: u64,
}

fn open_for_writing(options: &mut OpenOptions) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_DELETE: readers may follow the file, other writers may not
        options.share_mode(0x1 | 0x4);
    }
    #[cfg(not(windows))]
    let _ = options;
}

impl GrowingArchive {
    /// Creates the archive at `path`, which must not exist, with `mimetype` and `header`, and syncs it. The header's container version must be this crate's; a header with no `created_utc` gets the time now.
    pub fn create(path: impl AsRef<Path>, header: &LblHeader) -> Result<Self, Error> {
        let path = path.as_ref();
        if header.container_version != CONTAINER_VERSION {
            return Err(validation(format!(
                "a growing archive is of container version {CONTAINER_VERSION}, and the header says {}",
                header.container_version
            )));
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        open_for_writing(&mut options);
        let file = options
            .open(path)
            .map_err(|e| io_error(&format!("creating `{}`", path.display()), &e))?;
        let mut archive = GrowingArchive {
            file,
            path: path.to_path_buf(),
            pos: 0,
            members: Vec::new(),
            names: HashSet::new(),
            header: header.clone(),
            stamp: dos(now_unix()),
        };
        if archive.header.created_utc.is_none() {
            archive.header.created_utc = Some(iso8601(now_unix()));
        }
        let header_json = archive.header.to_json();
        archive.append(MIMETYPE_MEMBER, MIMETYPE.as_bytes())?;
        archive.append(HEADER_MEMBER, &header_json)?;
        archive.sync()?;
        Ok(archive)
    }

    fn check_name(&self, name: &str) -> Result<(), Error> {
        if bad_name(name) {
            return Err(validation(format!(
                "{name:?} is not a member's name: it needs text, with no leading slash, no backslash, no `..` and no trailing slash"
            )));
        }
        if self.names.contains(name) {
            return Err(validation(format!(
                "the archive already holds `{name}`: a member is never replaced"
            )));
        }
        Ok(())
    }

    fn header_for(&self, name: &str, size: u64, crc32: u32) -> (Vec<u8>, u64) {
        local_header(&HeaderSpec {
            name,
            offset: self.pos,
            size,
            crc32,
            force_zip64: false,
            dos_time: self.stamp.0,
            dos_date: self.stamp.1,
        })
    }

    fn record(&mut self, name: &str, data_offset: u64, size: u64, crc32: u32) -> Member {
        let member = Member {
            name: name.to_string(),
            header_offset: self.pos,
            data_offset,
            size,
            compressed_size: size,
            crc32,
            stored: true,
        };
        self.pos = data_offset + size;
        self.names.insert(member.name.clone());
        self.members.push(member.clone());
        member
    }

    /// Appends a member with `bytes`, header first, and returns where its data is. It is in the operating system's hands when this returns, and durable after [`Self::sync`].
    pub fn append(&mut self, name: &str, bytes: &[u8]) -> Result<Member, Error> {
        self.check_name(name)?;
        let crc32 = crc32fast::hash(bytes);
        let (header, data_offset) = self.header_for(name, bytes.len() as u64, crc32);
        let what = format!("appending `{name}` to `{}`", self.path.display());
        self.file
            .seek(SeekFrom::Start(self.pos))
            .and_then(|_| self.file.write_all(&header))
            .and_then(|()| self.file.write_all(bytes))
            .map_err(|e| io_error(&what, &e))?;
        Ok(self.record(name, data_offset, bytes.len() as u64, crc32))
    }

    /// Appends a member with the bytes of the file at `source`. The file is read twice (its CRC-32 goes in the header, before the data) and must not change in between.
    pub fn append_file(&mut self, name: &str, source: impl AsRef<Path>) -> Result<Member, Error> {
        self.check_name(name)?;
        let source = source.as_ref();
        let what_read = format!("reading `{}`", source.display());
        let copy = |sink: &mut dyn FnMut(&[u8]) -> Result<(), Error>| -> Result<u64, Error> {
            let mut input = File::open(source).map_err(|e| io_error(&what_read, &e))?;
            let mut buffer = vec![0u8; COPY_BUFFER];
            let mut total = 0u64;
            loop {
                let n = input
                    .read(&mut buffer)
                    .map_err(|e| io_error(&what_read, &e))?;
                if n == 0 {
                    return Ok(total);
                }
                total += n as u64;
                sink(&buffer[..n])?;
            }
        };
        let mut hasher = crc32fast::Hasher::new();
        let size = copy(&mut |b| {
            hasher.update(b);
            Ok(())
        })?;
        let crc32 = hasher.finalize();
        let (header, data_offset) = self.header_for(name, size, crc32);
        let what = format!("appending `{name}` to `{}`", self.path.display());
        self.file
            .seek(SeekFrom::Start(self.pos))
            .and_then(|_| self.file.write_all(&header))
            .map_err(|e| io_error(&what, &e))?;
        let mut check = crc32fast::Hasher::new();
        let file = &mut self.file;
        let copied = copy(&mut |b| {
            check.update(b);
            file.write_all(b).map_err(|e| io_error(&what, &e))
        })?;
        if copied != size || check.finalize() != crc32 {
            // the bytes written do not match their header: cut them off so the file stays a valid prefix
            self.file
                .set_len(self.pos)
                .map_err(|e| io_error(&what, &e))?;
            return Err(validation(format!(
                "`{}` changed while it was copied in",
                source.display()
            )));
        }
        Ok(self.record(name, data_offset, size, crc32))
    }

    /// Makes everything appended so far durable (an fsync of the file's data).
    pub fn sync(&mut self) -> Result<(), Error> {
        self.file
            .flush()
            .and_then(|()| self.file.sync_data())
            .map_err(|e| io_error(&format!("syncing `{}`", self.path.display()), &e))
    }

    /// The members appended so far, in order.
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// The header the file was created with.
    pub fn header(&self) -> &LblHeader {
        &self.header
    }

    /// The length of the file: where the next member will start.
    pub fn len(&self) -> u64 {
        self.pos
    }

    /// Whether nothing has been appended (never true: `mimetype` and the header are there from the start).
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// The path of the file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends `manifest`, then the central directory and the end records, and syncs the file. The manifest's container version must be this crate's.
    pub fn finish(mut self, manifest: &Manifest) -> Result<FinishReport, Error> {
        if manifest.container_version != CONTAINER_VERSION {
            return Err(validation(format!(
                "the manifest of a growing archive is of container version {CONTAINER_VERSION}, and says {}",
                manifest.container_version
            )));
        }
        self.append(MANIFEST_MEMBER, &manifest.to_json())?;
        let mut directory = Vec::new();
        for m in &self.members {
            directory.extend_from_slice(&central_entry(&HeaderSpec {
                name: &m.name,
                offset: m.header_offset,
                size: m.size,
                crc32: m.crc32,
                force_zip64: false,
                dos_time: self.stamp.0,
                dos_date: self.stamp.1,
            }));
        }
        let mut out = directory.clone();
        out.extend_from_slice(&end_records(
            self.pos,
            directory.len() as u64,
            self.members.len() as u64,
        ));
        let what = format!("writing the central directory of `{}`", self.path.display());
        self.file
            .seek(SeekFrom::Start(self.pos))
            .and_then(|_| self.file.write_all(&out))
            .and_then(|()| self.file.sync_all())
            .map_err(|e| io_error(&what, &e))?;
        Ok(FinishReport {
            members: self.members.len(),
            archive_len: self.pos + out.len() as u64,
        })
    }

    /// Continues the archive at `path` after an interruption: walks it, asks `keep` how many of its whole members to keep (at least `mimetype` and the header; at most all of them),
    /// cuts the file after them, syncs it, and returns a writer that appends after them. A finished archive (one with end records) is refused, and so is a file whose header is not whole.
    pub fn recover(
        path: impl AsRef<Path>,
        keep: impl FnOnce(&LblHeader, &[Member]) -> Result<usize, Error>,
    ) -> Result<Recovered, Error> {
        let path = path.as_ref();
        if append_interrupted(path) {
            return Err(validation(format!(
                "an append to `{}` was interrupted: call `recover_append` on it",
                path.display()
            )));
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        open_for_writing(&mut options);
        let file = options
            .open(path)
            .map_err(|e| io_error(&format!("opening `{}`", path.display()), &e))?;
        if read_members(&file)?.is_some() {
            return Err(validation(format!(
                "`{}` is a finished archive: there is nothing to recover",
                path.display()
            )));
        }
        let mut walker = Walker::new();
        walker.advance(&file)?;
        let found = walker.members().to_vec();
        let nothing = || {
            validation(format!(
                "`{}` has no whole `{MIMETYPE_MEMBER}` and `{HEADER_MEMBER}` at its start: it is not a growing archive, or nothing of it was written",
                path.display()
            ))
        };
        if found.len() < 2 || found[0].name != MIMETYPE_MEMBER || found[1].name != HEADER_MEMBER {
            return Err(nothing());
        }
        if found[1].size > HEADER_LIMIT {
            return Err(nothing());
        }
        let mut bytes = vec![0u8; found[1].size as usize];
        file.read_exact_at(found[1].data_offset, &mut bytes)
            .map_err(|e| io_error("reading the header", &e))?;
        let header = LblHeader::from_json(&bytes)?;
        let kept = keep(&header, &found)?;
        if kept < 2 || kept > found.len() {
            return Err(validation(format!(
                "recovery must keep between 2 and {} members, and was asked to keep {kept}",
                found.len()
            )));
        }
        let end = found[kept - 1].data_end();
        let len = file
            .metadata()
            .map_err(|e| io_error("reading the length of the file", &e))?
            .len();
        let what = format!("cutting `{}` back", path.display());
        file.set_len(end)
            .and_then(|()| file.sync_all())
            .map_err(|e| io_error(&what, &e))?;
        let members = found[..kept].to_vec();
        Ok(Recovered {
            archive: GrowingArchive {
                file,
                path: path.to_path_buf(),
                pos: end,
                names: members.iter().map(|m| m.name.clone()).collect(),
                members,
                header,
                stamp: dos(now_unix()),
            },
            found: found.len(),
            cut_bytes: len - end,
        })
    }
}
