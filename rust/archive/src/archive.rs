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

//! An archive opened for reading: its members, its manifest, and range reads of a stored member.

use std::io;

use build_log_model::{Error, ErrorKind};

use crate::header::{LblHeader, HEADER_LIMIT, HEADER_MEMBER};
use crate::manifest::{Manifest, CONTAINER_VERSION, MANIFEST_MEMBER};
use crate::member::Member;
use crate::read_at::ReadAt;
use crate::zip::{corrupt, io_error, read_members, SIG_LOCAL};

/// The name that the machine configuration member is given.
pub const MACHINE_CONFIG_MEMBER: &str = "machine_config.h5";

/// The content of the `mimetype` member: the first member of an archive, so that a tool can tell the type of the file from its first bytes.
pub const MIMETYPE: &str = "application/vnd.lbl+zip";
/// The name of the `mimetype` member.
pub const MIMETYPE_MEMBER: &str = "mimetype";

/// The signature of an HDF5 file.
const HDF5_SIGNATURE: [u8; 8] = [0x89, b'H', b'D', b'F', b'\r', b'\n', 0x1a, b'\n'];

/// The largest manifest that is believed.
const MANIFEST_LIMIT: u64 = 1 << 20;

/// What a file is, from its first bytes.
// closed: the two kinds of file this library reads, and what is left over
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff {
    /// An HDF5 file: its signature is at byte 0.
    Hdf5,
    /// A ZIP file: an archive, finished or still being written (opening it tells which).
    Archive,
    /// Neither.
    Unknown,
}

impl Sniff {
    /// Looks at the first bytes of `reader`.
    pub fn of<R: ReadAt + ?Sized>(reader: &R) -> io::Result<Sniff> {
        let mut head = [0u8; 8];
        let n = reader.read_at(0, &mut head)?;
        if n >= 8 && head == HDF5_SIGNATURE {
            return Ok(Sniff::Hdf5);
        }
        if n >= 4 && head[..4] == SIG_LOCAL.to_le_bytes() {
            return Ok(Sniff::Archive);
        }
        Ok(Sniff::Unknown)
    }
}

/// What an archive without `lbl-header.json` is: one of container version 1, whose build was one HDF5 member, which this library no longer reads.
pub(crate) fn no_header() -> Error {
    Error::new(ErrorKind::UnsupportedInVersion {
        version: "archive format 1".to_string(),
        feature: format!(
            "reading an archive with no `{HEADER_MEMBER}`: it is of container version 1 (the build as one HDF5 member), which this library no longer reads. It reads container version {CONTAINER_VERSION}"
        ),
    })
}

/// A finished archive: the directory of its members, and the reader that reads their bytes. Opening reads the central directory, the `mimetype`, the header and the manifest, and nothing else, so it costs the same for an archive of a megabyte and of a terabyte.
pub struct Archive<R: ReadAt> {
    reader: R,
    members: Vec<Member>,
    manifest: Manifest,
    header: LblHeader,
}

impl<R: ReadAt> std::fmt::Debug for Archive<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Archive")
            .field("members", &self.members.len())
            .field("file_version", &self.header.file_version)
            .finish_non_exhaustive()
    }
}

impl<R: ReadAt> Archive<R> {
    /// Opens a finished archive. `Unsealed` if the file is an archive that is still being written, or whose writing was interrupted (it has no end records yet); `Corrupt` if it is damaged, is a ZIP file that is not an `.lbl`, or has no
    /// manifest; `UnsupportedInVersion` for an archive of a newer format, and for one with no `lbl-header.json` (container version 1, which this library no longer reads).
    pub fn open(reader: R) -> Result<Self, Error> {
        let Some(members) = read_members(&reader)? else {
            return Err(match Sniff::of(&reader).map_err(|e| io_error("reading the start of the file", &e))? {
                Sniff::Archive if crate::walk::is_growing(&reader) => Error::new(ErrorKind::Unsealed {
                    detail: "the file is an archive that is still being written, or whose writing was interrupted: it has no end records yet. Follow it as a growing file, or recover it".to_string(),
                }),
                Sniff::Archive => Error::new(ErrorKind::Unsealed {
                    detail: "the file starts like an archive and has no end records: it is still being created, or it was cut short".to_string(),
                }),
                Sniff::Hdf5 => corrupt("the file is an HDF5 file, not an archive"),
                Sniff::Unknown => corrupt("the file is not an archive: it has no ZIP end records"),
            });
        };
        let find = |name: &str| members.iter().find(|m| m.name == name).cloned();
        let read = |member: &Member, limit: u64| read_stored(&reader, member, limit);
        if let Some(mime) = find(MIMETYPE_MEMBER) {
            if read(&mime, 256)? != MIMETYPE.as_bytes() {
                return Err(corrupt(
                    "the file is a ZIP archive but not an .lbl archive: its `mimetype` is another",
                ));
            }
        }
        let manifest = match find(MANIFEST_MEMBER) {
            Some(entry) => Some(Manifest::from_json(&read(&entry, MANIFEST_LIMIT)?)?),
            None => None,
        };
        if let Some(manifest) = manifest
            .as_ref()
            .filter(|m| m.container_version > CONTAINER_VERSION)
        {
            return Err(Error::new(ErrorKind::UnsupportedInVersion {
                version: format!("archive format {}", manifest.container_version),
                feature: format!("reading an archive newer than the format {CONTAINER_VERSION} this library reads"),
            }));
        }
        let entry = find(HEADER_MEMBER).ok_or_else(no_header)?;
        let header = LblHeader::from_json(&read(&entry, HEADER_LIMIT)?)?;
        if header.container_version > CONTAINER_VERSION {
            return Err(Error::new(ErrorKind::UnsupportedInVersion {
                version: format!("archive format {}", header.container_version),
                feature: format!("reading an archive newer than the format {CONTAINER_VERSION} this library reads"),
            }));
        }
        let manifest = manifest.ok_or_else(|| {
            corrupt(format!(
                "the archive has `{HEADER_MEMBER}` and no `{MANIFEST_MEMBER}`: a finished archive ends with its manifest"
            ))
        })?;
        if header.container_version != manifest.container_version {
            return Err(corrupt(format!(
                "the header says container version {} and the manifest {}",
                header.container_version, manifest.container_version
            )));
        }
        Ok(Archive {
            reader,
            members,
            manifest,
            header,
        })
    }

    /// The reader the archive reads through.
    pub fn reader(&self) -> &R {
        &self.reader
    }

    /// The members, in the order of the directory (`mimetype` and `lbl-header.json` first, in an archive this library wrote).
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// A member by its name.
    pub fn find(&self, name: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.name == name)
    }

    /// What the manifest says.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// What the file says it is (`lbl-header.json`). Every archive that opens has one, so this is always `Some`.
    pub fn header(&self) -> Option<&LblHeader> {
        Some(&self.header)
    }

    /// The machine configuration file's member, if the archive has one: the manifest's `machine_config`, or else a member named `machine_config.h5`. This library never reads it; it is for the machine configuration library.
    pub fn machine_config(&self) -> Option<&Member> {
        match &self.manifest.machine_config {
            Some(name) => self.find(name),
            None => self.find(MACHINE_CONFIG_MEMBER),
        }
    }

    /// Reads up to `buf.len()` bytes of `member` from `offset` within it; fewer only at its end (zero at the end, an `InvalidIndex` past it). Only a stored member can be read this way.
    pub fn read_member_at(
        &self,
        member: &Member,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, Error> {
        read_stored_at(&self.reader, member, offset, buf)
    }

    /// The whole member, if it is no larger than `limit` bytes (`BudgetExceeded` otherwise, so that a caller never reads a terabyte into memory by mistake).
    pub fn read_member(&self, member: &Member, limit: u64) -> Result<Vec<u8>, Error> {
        read_stored(&self.reader, member, limit)
    }

    /// Checks a member's bytes against the CRC-32 that the archive records. It **reads the whole member**: it is for ingest and archival, not for every query.
    pub fn verify(&self, member: &Member) -> Result<(), Error> {
        let mut hasher = crc32fast::Hasher::new();
        let mut buffer = vec![0u8; 8 << 20];
        let mut done = 0u64;
        while done < member.size {
            let n = self.read_member_at(member, done, &mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            done += n as u64;
        }
        let found = hasher.finalize();
        if found != member.crc32 {
            return Err(corrupt(format!(
                "`{}` does not match its CRC-32: the archive records {:08x} and the bytes give {found:08x}",
                member.name, member.crc32
            )));
        }
        Ok(())
    }

    /// The archive's part of the **done** check (decision F41): reads every member once and checks it against its CRC-32, and compares what the manifest expects with what the archive holds. **It reads the whole archive**, so it is
    /// for the final verification before a capture deletes its local copy, and not for every query. A damaged member is reported in [`DoneReport::damaged`] and does not stop the check; only a failure to read is an error.
    ///
    /// **It is about the bytes that were opened.** If the file changed in place before or while it was read, what was read mixes two versions, and the answer is `FileChanged`, never a report that
    /// could be taken as the file being whole. (A file that was *replaced* is a different question: the path no longer names what was verified, which [`FileArchive::check`] says.)
    pub fn check_done(&self) -> Result<DoneReport, Error> {
        let changed = || {
            Error::new(ErrorKind::FileChanged {
                detail: "the archive was modified in place while it was verified; open it again and verify again"
                    .to_string(),
            })
        };
        if self.reader.is_modified() {
            return Err(changed());
        }
        let mut damaged = Vec::new();
        for member in &self.members {
            match self.verify(member) {
                Ok(()) => {}
                Err(e) if matches!(e.kind(), ErrorKind::Corrupt { .. }) => {
                    damaged.push(member.name.clone())
                }
                Err(e) => return Err(e),
            }
        }
        // a change while the members were read makes every verdict above unreliable, the damaged ones included
        if self.reader.is_modified() {
            return Err(changed());
        }
        let mut missing = Vec::new();
        let mut skipped = Vec::new();
        for expected in &self.manifest.expected {
            match &expected.skipped {
                Some(reason) => skipped.push((expected.name.clone(), reason.clone())),
                None => {
                    if !self.members.iter().any(|m| expected.covers(&m.name)) {
                        missing.push(expected.name.clone());
                    }
                }
            }
        }
        Ok(DoneReport {
            final_state: self.manifest.final_state,
            members_checked: self.members.len(),
            damaged,
            missing,
            skipped,
        })
    }
}

/// What [`Archive::check_done`] found.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DoneReport {
    /// What the manifest says of the archive being final: `None` if it does not say.
    pub final_state: Option<bool>,
    /// How many members were read and checked.
    pub members_checked: usize,
    /// The members whose bytes do not match their CRC-32.
    pub damaged: Vec<String>,
    /// The expected members (or folders) that are not in the archive and were not skipped.
    pub missing: Vec<String>,
    /// The expected members that were skipped, with the reason. Skipping is recorded and does not stop an archive from being done.
    pub skipped: Vec<(String, String)>,
}

impl DoneReport {
    /// Whether the archive is done: final, every member intact, and every expected member present or recorded as skipped.
    pub fn is_done(&self) -> bool {
        self.final_state == Some(true) && self.damaged.is_empty() && self.missing.is_empty()
    }
}

/// Reads up to `buf.len()` bytes of `member` from `offset` within it; fewer only at its end. Only a stored member can be read this way.
fn read_stored_at<R: ReadAt + ?Sized>(
    reader: &R,
    member: &Member,
    offset: u64,
    buf: &mut [u8],
) -> Result<usize, Error> {
    if !member.stored {
        return Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: "archive".to_string(),
            feature: format!(
                "reading `{}` by range: it is compressed or encrypted",
                member.name
            ),
        }));
    }
    if offset > member.size {
        return Err(Error::new(ErrorKind::InvalidIndex {
            what: format!(
                "byte {offset} of `{}`, which has {} bytes",
                member.name, member.size
            ),
        }));
    }
    let n = (buf.len() as u64).min(member.size - offset) as usize;
    reader
        .read_exact_at(member.data_offset + offset, &mut buf[..n])
        .map_err(|e| io_error(&format!("reading `{}`", member.name), &e))?;
    Ok(n)
}

/// The whole member, if it is no larger than `limit` bytes.
fn read_stored<R: ReadAt + ?Sized>(
    reader: &R,
    member: &Member,
    limit: u64,
) -> Result<Vec<u8>, Error> {
    if member.size > limit {
        return Err(Error::new(ErrorKind::BudgetExceeded {
            limit_bytes: limit,
            needed_bytes: member.size,
        }));
    }
    let mut bytes = vec![0u8; member.size as usize];
    let n = read_stored_at(reader, member, 0, &mut bytes)?;
    bytes.truncate(n);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_told_from_its_first_bytes() {
        let mut hdf5 = HDF5_SIGNATURE.to_vec();
        hdf5.extend_from_slice(&[0; 32]);
        assert_eq!(Sniff::of(&hdf5).unwrap(), Sniff::Hdf5);
        let mut zip = SIG_LOCAL.to_le_bytes().to_vec();
        zip.extend_from_slice(&[0; 32]);
        assert_eq!(Sniff::of(&zip).unwrap(), Sniff::Archive);
        assert_eq!(Sniff::of(&b"hello"[..]).unwrap(), Sniff::Unknown);
        assert_eq!(Sniff::of(&Vec::<u8>::new()).unwrap(), Sniff::Unknown);
    }
}
