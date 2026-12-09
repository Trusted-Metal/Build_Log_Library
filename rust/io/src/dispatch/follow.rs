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

//! Following a build while it is written (V18 Phase 2d, `docs/layouts/v18-members.md` section 8): [`follow`] opens a **growing** archive (container version 2) that a writer is
//! still appending to, and gives back a source that grows when it is refreshed.
//!
//! * **The same source.** A [`LiveSource`] is a [`BuildSource`](build_log_model::BuildSource): its metadata, columns and sensor records are the Model's own types, answered as for a finished file, so a
//!   consumer's code does not change when the build ends. It holds the layers that were **complete** at the last [`LiveSource::refresh`]; a layer being written is not visible.
//! * **Refresh, then read.** A refresh reads only what is new (the local headers after the last one it checked, and the new layer records) and changes the source's
//!   [`Revision`](build_log_model::Revision) when it finds something. A query that is running keeps the snapshot it started with. Refreshing is the caller's choice of when: a refresh that finds nothing costs
//!   two `stat` calls and a read of each local header written since the last layer record, so polling every few hundred milliseconds is cheap.
//! * **The version is in the header** (`lbl-header.json`), as [`super::open`] reads it for a finished archive of container version 2; there is no HDF5 file and no marker.
//! * **Sharing.** The file is opened as a [`LiveFile`]: on Windows in a mode that lets the writer keep writing; on Linux there are no sharing modes. A file that becomes shorter
//!   (cut by a recovery, or written over) makes every later call fail with `FileChanged`: follow it again.

use std::path::Path;
use std::sync::Arc;

use build_log_archive::{LblHeader, LiveFile, ReadAt, Walker, HEADER_MEMBER, MIMETYPE_MEMBER};
use build_log_model::{Capabilities, ContainerKind, Error, ErrorKind};

use super::marker::VersionKey;
use super::registry::{resolve, Registry};
use crate::container::FileState;
use crate::live::{LiveSource, Refresh};

/// The largest header that is believed.
const HEADER_LIMIT: u64 = 1 << 20;

/// A build that is followed through the registry: the source, which version it is, and the adapter that reads it.
pub struct Following {
    source: Box<dyn LiveSource>,
    key: VersionKey,
    adapter: String,
    capabilities: Capabilities,
    file: Arc<LiveFile>,
}

impl Following {
    /// The build as of the last refresh.
    pub fn source(&self) -> &dyn LiveSource {
        self.source.as_ref()
    }

    /// The same, handed over.
    pub fn into_source(self) -> Box<dyn LiveSource> {
        self.source
    }

    /// Reads what is new: see [`LiveSource::refresh`].
    pub fn refresh(&self) -> Result<Refresh, Error> {
        self.source.refresh()
    }

    /// The version of the file: the key of the adapter that reads it.
    pub fn key(&self) -> &VersionKey {
        &self.key
    }

    /// The adapter in use, by name.
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// What this version can read and write.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// The kind of file followed: always an archive.
    pub fn container(&self) -> ContainerKind {
        ContainerKind::Archive
    }

    /// Whether the file is still the one that was opened: `Modified` if it became shorter, otherwise whether the path still names it.
    pub fn check_file(&self) -> FileState {
        self.file.check()
    }
}

impl std::fmt::Debug for Following {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Following")
            .field("key", &self.key)
            .field("adapter", &self.adapter)
            .field("path", &self.file.path())
            .finish_non_exhaustive()
    }
}

fn not_growing(path: &Path) -> Error {
    Error::new(ErrorKind::NotPresent {
        what: format!(
            "the header of a growing archive in `{}` (`{HEADER_MEMBER}`, its second member): only an archive of container version 2 can be followed, and this file is not one, \
             or its writer has not written its header yet",
            path.display()
        ),
    })
}

/// Follows the build at `path` while its writer appends to it, with the adapter of the version its header names. The source holds every layer that is complete now.
///
/// `NotPresent` if the file is not a growing archive (a bare HDF5 file, or an archive whose second member is not `lbl-header.json`) or does not hold its header and build level yet; `UnsupportedVersion`
/// if no adapter reads the version; `UnsupportedInVersion` if the version's adapter cannot follow a file. A finished archive can be followed too: the
/// first refresh finds it finished.
pub fn follow(registry: &Registry, path: impl AsRef<Path>) -> Result<Following, Error> {
    let path = path.as_ref();
    if registry.is_empty() {
        return Err(Error::new(ErrorKind::ValidationError {
            violations: vec![build_log_model::Violation::new(
                "the registry holds no version: nothing can be followed",
            )],
        }));
    }
    let file = Arc::new(LiveFile::open(path)?);
    let mut walker = Walker::new();
    // a file that is not an archive is not walked far: its first bytes are not a local header
    let _ = walker.advance(file.as_ref());
    let first = walker.members();
    if first.len() < 2 || first[0].name != MIMETYPE_MEMBER || first[1].name != HEADER_MEMBER {
        return Err(not_growing(path));
    }
    let header_member = &first[1];
    if header_member.size > HEADER_LIMIT || !header_member.stored {
        return Err(not_growing(path));
    }
    let mut raw = vec![0u8; header_member.size as usize];
    file.read_exact_at(header_member.data_offset, &mut raw)
        .map_err(|e| {
            Error::new(ErrorKind::IoError {
                os_code: e.raw_os_error(),
                detail: format!("reading the header of `{}`: {e}", path.display()),
                transient: false,
            })
        })?;
    if crc32fast::hash(&raw) != header_member.crc32 {
        return Err(not_growing(path));
    }
    let header = LblHeader::from_json(&raw)?;
    // the walking rules are container version 2's: a file of another container version is not followed by them, whatever its build's version
    if header.container_version != build_log_archive::CONTAINER_VERSION {
        return Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: format!("archive format {}", header.container_version),
            feature: format!(
                "following an archive of a container version other than {}",
                build_log_archive::CONTAINER_VERSION
            ),
        }));
    }
    let key = VersionKey::new(&header.file_version.to_string()).map_err(|e| {
        Error::new(ErrorKind::Corrupt {
            detail: format!(
                "the archive's header names the version {}, which is not a version: {e}",
                header.file_version
            ),
        })
    })?;
    let set = resolve(registry, &key)?;
    let Some(reader) = set.live_reader() else {
        return Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: key.to_string(),
            feature: "following a growing archive (the version's adapter has no follower)"
                .to_string(),
        }));
    };
    let source = reader(Arc::clone(&file))?;
    Ok(Following {
        source,
        key,
        adapter: set.name().to_string(),
        capabilities: set.capabilities().clone(),
        file,
    })
}
