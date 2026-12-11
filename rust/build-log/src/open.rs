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

//! Opening a build (IP-04 phase 4F, tasks T04.11 and T04.12; requirements BL-AR-03, BL-AR-08 and BL-VA-12).
//!
//! The facade's `open` is the contract of a consumer: it reads the marker of the file, chooses the adapter registered for that version and gives back the build
//! as the Model's own types. **There is no logic here**: every function is a call to the dispatch core with the production registry, or with one that the caller
//! injects (`*_with`, for a consumer's own tests, see [`crate::testing`]). A new version needs no change in a consumer, because nothing here or there names one.

use std::path::Path;

use build_log_io::binding::Group;
use build_log_io::container::Done;
use build_log_io::dispatch;
use build_log_io::live::{LiveSource, Refresh};
use build_log_model::{
    BuildSource, BuildSpec, BuildWrite, Capabilities, ContainerKind, Error, ReadContext,
    VersionReport, WriteOptions, CDM_VERSION,
};

use crate::{Registry, VersionKey, PACKAGE_VERSION};

/// A build that was opened: the source of its metadata and columns, which version the file is, the adapter that reads it and what that version can do.
#[derive(Debug)]
pub struct Opened {
    inner: dispatch::Opened,
}

impl Opened {
    /// The build, as the Model's own source of metadata and columns.
    pub fn source(&self) -> &dyn BuildSource {
        self.inner.source()
    }

    /// The same, handed over.
    pub fn into_source(self) -> Box<dyn BuildSource> {
        self.inner.into_source()
    }

    /// The version of the file: the key of the adapter that reads it. The file is never upgraded or downgraded.
    pub fn key(&self) -> &VersionKey {
        self.inner.key()
    }

    /// The adapter in use, by name.
    pub fn adapter(&self) -> &str {
        self.inner.adapter()
    }

    /// What this version can read and write.
    pub fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    /// The three version numbers and the adapter in use (BL-AR-08): the version of the file, of the Common Data Model and of this package.
    pub fn report(&self) -> VersionReport {
        self.inner.report(PACKAGE_VERSION)
    }

    /// The kind of file the build was read from: a bare HDF5 file (V17 and earlier) or an `.lbl` archive (V18 and later). For a build opened with [`open_at`] it is the kind the version declares, since the caller's file is not looked at.
    pub fn container(&self) -> ContainerKind {
        self.inner.container()
    }

    /// The archive the build was read from, with its members and its manifest: the machine configuration, logs and images that travel with the build, which this library keeps and does not read. `None` for a bare HDF5 file.
    pub fn archive(&self) -> Option<&crate::archive::FileArchive> {
        self.inner.archive()
    }

    /// Whether the archive is still the file that was opened: `Unchanged`, `Superseded` (a new version was put in its place; this build still reads the consistent file it opened), `Removed`, or `Modified` (changed in place: the source answers
    /// [`crate::ErrorKind::FileChanged`], and the file must be opened again). `None` for a bare HDF5 file, which is not watched. On Windows an open archive keeps writers out, so `Modified` cannot happen there.
    pub fn check_file(&self) -> Option<crate::archive::FileState> {
        self.inner.check_file()
    }

    /// The **done** check (decision F41): how the build ended, as its file says, and the archive's part (final, every member intact, every expected member present or recorded as skipped). **It reads the whole archive**, the HDF5 member too: it
    /// is the final verification before a capture deletes its local copy, and not for every query. A bare HDF5 file has no archive, so it is never done in this sense.
    pub fn check_done(&self) -> Result<Done, Error> {
        self.inner.check_done()
    }

    /// The done check with a context: its token cancels the check of the content between members (`Cancelled`), and its progress hears the bytes read of all. For a build of
    /// a terabyte, give it both.
    pub fn check_done_with(&self, context: &ReadContext) -> Result<Done, Error> {
        self.inner.check_done_with(context)
    }
}

/// A build that is followed while its writer appends to it: the source as of the last refresh, which version the file is, the adapter that reads it and what that
/// version can do.
#[derive(Debug)]
pub struct Following {
    inner: dispatch::Following,
}

impl Following {
    /// The build as of the last refresh, as the Model's own source of metadata and columns; it answers as the finished file will.
    pub fn source(&self) -> &dyn LiveSource {
        self.inner.source()
    }

    /// The same, handed over.
    pub fn into_source(self) -> Box<dyn LiveSource> {
        self.inner.into_source()
    }

    /// Reads what the file holds now that was not there at the last refresh: the layers that became complete, and whether the build ended or the file is finished.
    pub fn refresh(&self) -> Result<Refresh, Error> {
        self.inner.refresh()
    }

    /// The version of the file: the key of the adapter that reads it.
    pub fn key(&self) -> &VersionKey {
        self.inner.key()
    }

    /// The adapter in use, by name.
    pub fn adapter(&self) -> &str {
        self.inner.adapter()
    }

    /// What this version can read and write.
    pub fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    /// The three version numbers and the adapter in use (BL-AR-08).
    pub fn report(&self) -> VersionReport {
        VersionReport::new(self.key().to_string(), self.adapter(), PACKAGE_VERSION)
    }

    /// Whether the file is still the one that was opened: `Modified` if it became shorter than it was (the source then answers [`crate::ErrorKind::FileChanged`]),
    /// otherwise whether the path still names it.
    pub fn check_file(&self) -> crate::archive::FileState {
        self.inner.check_file()
    }
}

/// What the library is, without a file: the version of the Common Data Model, the version of this package and the versions of a file that it can open.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LibraryVersions {
    /// The version of the Common Data Model.
    pub cdm_version: String,
    /// The version of this package, which is what an application depends on.
    pub package_version: String,
    /// The versions of a file that can be opened, in the order of the versions.
    pub supported_versions: Vec<String>,
}

/// Opens the file at `path`, read-only, and reads it with the adapter of the version it says it is. `Unversioned` if it says nothing, `UnsupportedVersion` if
/// no adapter reads that version.
///
/// **The open reads the build's own level and lists the layers, and no layer** (IP-26 phase 26K, decision D26-19): a layer's metadata is read when it is asked for
/// ([`BuildSource::layer_meta`]), and the whole build the first time [`BuildSource::build`] (or `validate` or `availability`) is called. A fault inside a layer is
/// therefore reported when that layer, or the whole build, is read, and not here. **A build file must not be modified while a source of it is open**: the source does
/// not check, and what it has read stays as it was.
pub fn open(path: impl AsRef<Path>) -> Result<Opened, Error> {
    open_with(dispatch::production(), path)
}

/// Opens the build whose data is under `mount`, a group of a file the caller holds open. The mount can be anywhere in the file and can be called anything: it is
/// the group that holds the library's data, and the build read from it is the same as from a standalone file.
pub fn open_at(mount: &Group) -> Result<Opened, Error> {
    open_at_with(dispatch::production(), mount)
}

/// [`open`] with a registry of the caller's choosing, which is how a consumer's test opens the mock version ([`crate::testing::mock_registry`]).
pub fn open_with(registry: &Registry, path: impl AsRef<Path>) -> Result<Opened, Error> {
    dispatch::open(registry, path).map(|inner| Opened { inner })
}

/// [`open_at`] with a registry of the caller's choosing.
pub fn open_at_with(registry: &Registry, mount: &Group) -> Result<Opened, Error> {
    dispatch::open_at(registry, mount).map(|inner| Opened { inner })
}

/// Follows the build at `path` while its writer appends to it (a growing `.lbl` archive, V18 on), with the adapter of the version its header names. The source holds every
/// layer that is complete now, and more after each [`Following::refresh`](crate::Following::refresh). `NotPresent` if the file is not a growing archive or its writer has not
/// written its start yet; `UnsupportedVersion` if no adapter reads its version.
pub fn follow(path: impl AsRef<Path>) -> Result<Following, Error> {
    follow_with(dispatch::production(), path)
}

/// [`follow`] with a registry of the caller's choosing.
pub fn follow_with(registry: &Registry, path: impl AsRef<Path>) -> Result<Following, Error> {
    dispatch::follow(registry, path).map(|inner| Following { inner })
}

/// Creates a build log of the version `version` at `path` (which must not exist) and writes its start: the writer that the registry holds for that version, as the neutral [`BuildWrite`].
/// What is written is the raw contract: the build's description, then layers of [`RawBlock`](crate::RawBlock)s, sensor records and attachments. The caller names the version by its key
/// (`"18"`) and nothing else of it. `UnsupportedVersion` for a version that is not registered, `UnsupportedInVersion` for one that has no writer.
pub fn create(
    version: &str,
    path: impl AsRef<Path>,
    spec: &BuildSpec,
    options: &WriteOptions,
) -> Result<Box<dyn BuildWrite>, Error> {
    create_with(dispatch::production(), version, path, spec, options)
}

/// [`create`] with a registry of the caller's choosing.
pub fn create_with(
    registry: &Registry,
    version: &str,
    path: impl AsRef<Path>,
    spec: &BuildSpec,
    options: &WriteOptions,
) -> Result<Box<dyn BuildWrite>, Error> {
    let key = VersionKey::new(version)?;
    dispatch::create(registry, &key, path.as_ref(), spec, options)
}

/// The versions of a file that this library can open, in the order of the versions.
pub fn supported_versions() -> Vec<String> {
    dispatch::production().supported_versions()
}

/// The library's own versions and what it can open, without a file.
pub fn library_versions() -> LibraryVersions {
    LibraryVersions {
        cdm_version: CDM_VERSION.to_string(),
        package_version: PACKAGE_VERSION.to_string(),
        supported_versions: supported_versions(),
    }
}
