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

//! The registration unit of one version (IP-04 phase 4C, tasks T04.3, decisions D04-3 to D04-5).
//!
//! An [`AdapterSet`] is everything the registry needs to know about a version, **in one value, so that the surfaces cannot drift apart** (BL-VA-03): the
//! key, the place of the marker, the capabilities, and the reader, the writer and the patcher, each of which is **provided or declared unsupported with a
//! reason**. Its builder refuses to build while a surface is left undeclared.
//!
//! **The container is declared too** (V18 on): the kind of file the version lives in, a bare HDF5 file or an `.lbl` archive. It is the adapter's data, as the place of the marker is, so that the dispatcher holds no list of versions and a new version says
//! where it lives with one line; a file of the other kind is refused with `WrongContainer`. A set that does not say lives in a bare HDF5 file, which is what every version before V18 does.
//!
//! The reader and the writer can be provided: the writer is a `WriterFn` that makes a version's `BuildWrite` (IP-08). The patcher is typed `Surface<Infallible>` for now, which has
//! no provided value, so a version can only declare it unsupported until IP-11 gives it a constructor type. A version that never has a writer (V16) declares it unsupported for good.

use std::convert::Infallible;
use std::sync::Arc;

use build_log_archive::FileArchive;
use build_log_model::{
    BuildSource, Capabilities, ContainerKind, Error, ErrorKind, Violation, WriterFn,
};
use hdf5::Group;

use crate::dispatch::VersionKey;

/// A reader: given the mount of a file (the group that holds the library's data), the build as a source of metadata and columns. The mount is a group, so
/// that the adapter can open the groups and datasets below it: **every path it reads is relative to the mount** (decision D04-9).
pub type ReaderFn = fn(&Group) -> Result<Box<dyn BuildSource>, Error>;

/// A reader of an archive whose build is in members of its own (container version 2, `docs/layouts/v18-members.md`): given the open archive, the build. Such a file holds no HDF5 file to
/// mount: the dispatcher finds its version in the archive's header (`lbl-header.json`), not in a marker.
pub type ArchiveReaderFn = fn(Arc<FileArchive>) -> Result<Box<dyn BuildSource>, Error>;

/// A follower of a growing archive (container version 2) whose writer is still appending: given the file, the build as of now, which grows with each refresh. The dispatcher finds
/// the version in the archive's header, as for [`ArchiveReaderFn`].
pub type LiveReaderFn =
    fn(Arc<build_log_archive::LiveFile>) -> Result<Box<dyn crate::live::LiveSource>, Error>;

/// The deep check of the content of an archive whose build is in members of its own (container version 2): every member's bytes, every leaf of the content digest recomputed,
/// the root. Part of the done check.
/// It reads every member: `ReadContext` cancels it between members and hears its progress.
pub type ContentCheckFn = fn(
    &Arc<FileArchive>,
    &build_log_model::ReadContext,
) -> Result<crate::digest::ContentCheck, Error>;

/// A probe: does the structure under a mount look like this version? It runs only when the caller asks for it (decision D04-8), for a file that has no
/// marker.
pub type ProbeFn = fn(&Group) -> bool;

/// Where the version marker is: the group that is the mount, and the attribute on it. This is layout knowledge, and so it is the adapter's data and not the
/// dispatcher's code (decision D04-3).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MarkerPlace {
    /// The name of the mount, a child of the file's root.
    pub mount: String,
    /// The name of the attribute on the mount.
    pub attribute: String,
}

impl MarkerPlace {
    pub fn new(mount: impl Into<String>, attribute: impl Into<String>) -> Self {
        MarkerPlace {
            mount: mount.into(),
            attribute: attribute.into(),
        }
    }
}

/// One surface of a version: provided, or declared unsupported with the reason.
#[derive(Debug, Clone)]
pub enum Surface<T> {
    Provided(T),
    Unsupported { reason: String },
}

impl<T> Surface<T> {
    pub fn is_provided(&self) -> bool {
        matches!(self, Surface::Provided(_))
    }

    /// The reason it is unsupported; `None` if it is provided.
    pub fn unsupported_reason(&self) -> Option<&str> {
        match self {
            Surface::Provided(_) => None,
            Surface::Unsupported { reason } => Some(reason),
        }
    }
}

/// Everything the registry needs to know about one version.
#[derive(Debug, Clone)]
pub struct AdapterSet {
    key: VersionKey,
    name: String,
    marker: MarkerPlace,
    container: ContainerKind,
    capabilities: Capabilities,
    reader: Surface<ReaderFn>,
    archive_reader: Option<ArchiveReaderFn>,
    live_reader: Option<LiveReaderFn>,
    content_check: Option<ContentCheckFn>,
    writer: Surface<WriterFn>,
    patcher: Surface<Infallible>,
    probe: Option<ProbeFn>,
}

impl AdapterSet {
    /// Starts a set for the version `key`, named `name` in reports, whose marker is at `marker`.
    pub fn builder(
        key: impl Into<String>,
        name: impl Into<String>,
        marker: MarkerPlace,
    ) -> AdapterSetBuilder {
        AdapterSetBuilder {
            key: key.into(),
            name: name.into(),
            marker,
            container: ContainerKind::BareHdf5,
            capabilities: Capabilities::new(),
            reader: None,
            archive_reader: None,
            live_reader: None,
            content_check: None,
            writer: None,
            patcher: None,
            probe: None,
        }
    }

    pub fn key(&self) -> &VersionKey {
        &self.key
    }

    /// The adapter's name, as a version report gives it.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn marker(&self) -> &MarkerPlace {
        &self.marker
    }

    /// The kind of file this version lives in. A file of the other kind is not a build of this version.
    pub fn container(&self) -> ContainerKind {
        self.container
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    pub fn reader(&self) -> &Surface<ReaderFn> {
        &self.reader
    }

    /// The reader of an archive whose build is in members of its own (container version 2), if the version has one.
    pub fn archive_reader(&self) -> Option<ArchiveReaderFn> {
        self.archive_reader
    }

    /// The follower of a growing archive (container version 2), if the version has one.
    pub fn live_reader(&self) -> Option<LiveReaderFn> {
        self.live_reader
    }

    /// The deep check of the content of an archive of container version 2, if the version has one.
    pub fn content_check(&self) -> Option<ContentCheckFn> {
        self.content_check
    }

    pub fn writer(&self) -> &Surface<WriterFn> {
        &self.writer
    }

    pub fn patcher(&self) -> &Surface<Infallible> {
        &self.patcher
    }

    pub fn probe(&self) -> Option<ProbeFn> {
        self.probe
    }
}

/// Builds an [`AdapterSet`]. `build` refuses while any of the reader, the writer and the patcher is neither provided nor declared unsupported.
#[derive(Debug, Clone)]
pub struct AdapterSetBuilder {
    key: String,
    name: String,
    marker: MarkerPlace,
    container: ContainerKind,
    capabilities: Capabilities,
    reader: Option<Surface<ReaderFn>>,
    archive_reader: Option<ArchiveReaderFn>,
    live_reader: Option<LiveReaderFn>,
    content_check: Option<ContentCheckFn>,
    writer: Option<Surface<WriterFn>>,
    patcher: Option<Surface<Infallible>>,
    probe: Option<ProbeFn>,
}

impl AdapterSetBuilder {
    /// The kind of file the version lives in (default: a bare HDF5 file). V18 and later say `ContainerKind::Archive`.
    pub fn container(mut self, container: ContainerKind) -> Self {
        self.container = container;
        self
    }

    pub fn capabilities(mut self, capabilities: Capabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// The version has a reader, this one.
    pub fn reader(mut self, reader: ReaderFn) -> Self {
        self.reader = Some(Surface::Provided(reader));
        self
    }

    /// The version also reads archives whose build is in members of its own (container version 2), with this reader. It needs ContainerKind::Archive.
    pub fn archive_reader(mut self, reader: ArchiveReaderFn) -> Self {
        self.archive_reader = Some(reader);
        self
    }

    /// The version also follows growing archives (container version 2) while their writer appends, with this follower. It needs ContainerKind::Archive.
    pub fn live_reader(mut self, reader: LiveReaderFn) -> Self {
        self.live_reader = Some(reader);
        self
    }

    /// The version checks the content of its archives of container version 2 with this, in the done check. It needs ContainerKind::Archive.
    pub fn content_check(mut self, check: ContentCheckFn) -> Self {
        self.content_check = Some(check);
        self
    }

    pub fn without_reader(mut self, reason: impl Into<String>) -> Self {
        self.reader = Some(Surface::Unsupported {
            reason: reason.into(),
        });
        self
    }

    /// The version has a writer, this one.
    pub fn writer(mut self, writer: WriterFn) -> Self {
        self.writer = Some(Surface::Provided(writer));
        self
    }

    /// The version has no writer, for this reason.
    pub fn without_writer(mut self, reason: impl Into<String>) -> Self {
        self.writer = Some(Surface::Unsupported {
            reason: reason.into(),
        });
        self
    }

    /// The version has no patcher, for this reason. (A patcher can be provided from IP-11 on.)
    pub fn without_patcher(mut self, reason: impl Into<String>) -> Self {
        self.patcher = Some(Surface::Unsupported {
            reason: reason.into(),
        });
        self
    }

    /// A probe for files of this version that have no marker (the legacy family registers one).
    pub fn probe(mut self, probe: ProbeFn) -> Self {
        self.probe = Some(probe);
        self
    }

    /// The set, or a `ValidationError` listing **every** problem: an invalid key, an empty name or marker place, a surface left undeclared, a reason that
    /// says nothing.
    pub fn build(self) -> Result<AdapterSet, Error> {
        let mut violations = Vec::new();
        let key = match VersionKey::new(&self.key) {
            Ok(key) => Some(key),
            Err(e) => {
                violations.push(Violation::new(format!(
                    "the key {:?} is not a version: {e}",
                    self.key
                )));
                None
            }
        };
        if self.name.trim().is_empty() {
            violations.push(Violation::new("the adapter has no name"));
        }
        if self.marker.mount.trim().is_empty() || self.marker.attribute.trim().is_empty() {
            violations.push(Violation::new(
                "the place of the marker is not complete: it needs a mount and an attribute",
            ));
        }
        fn declared<T>(surface: &Option<Surface<T>>, what: &str, violations: &mut Vec<Violation>) {
            match surface {
                None => violations.push(Violation::new(format!(
                    "the {what} is not declared: provide it, or declare it unsupported with a reason"
                ))),
                Some(Surface::Unsupported { reason }) if reason.trim().is_empty() => {
                    violations.push(Violation::new(format!(
                        "the {what} is declared unsupported without a reason"
                    )))
                }
                Some(_) => {}
            }
        }
        if self.archive_reader.is_some() && self.container != ContainerKind::Archive {
            violations.push(Violation::new(
                "a reader of archives is given to a version that does not live in an archive",
            ));
        }
        if self.content_check.is_some() && self.container != ContainerKind::Archive {
            violations.push(Violation::new(
                "a check of archives' content is given to a version that does not live in an archive",
            ));
        }
        if self.live_reader.is_some() && self.container != ContainerKind::Archive {
            violations.push(Violation::new(
                "a follower of growing archives is given to a version that does not live in an archive",
            ));
        }
        declared(&self.reader, "reader", &mut violations);
        declared(&self.writer, "writer", &mut violations);
        declared(&self.patcher, "patcher", &mut violations);
        match (key, self.reader, self.writer, self.patcher) {
            (Some(key), Some(reader), Some(writer), Some(patcher)) if violations.is_empty() => {
                Ok(AdapterSet {
                    key,
                    name: self.name,
                    marker: self.marker,
                    container: self.container,
                    capabilities: self.capabilities,
                    reader,
                    archive_reader: self.archive_reader,
                    live_reader: self.live_reader,
                    content_check: self.content_check,
                    writer,
                    patcher,
                    probe: self.probe,
                })
            }
            _ => Err(Error::new(ErrorKind::ValidationError { violations })),
        }
    }
}
