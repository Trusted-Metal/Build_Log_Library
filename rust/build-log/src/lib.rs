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

//! `build-log`: the **public entry point** of the Build Log Library, the one crate that consumers depend on (by git tag; nothing is published).
//!
//! * **Layer:** the facade. It re-exports the Model at its root and the other layers behind features, and later orchestrates them.
//! * **May depend on:** `build-log-model`; `build-log-io` behind the `hdf5` feature; `build-log-processing` behind the `processing` feature. In tests only: `build-log-testkit`.
//! * **Nothing inside the workspace depends on this crate.** Only outside consumers do.
//!
//! # Features
//!
//! | Feature | What it adds |
//! |---|---|
//! | `archive` | the `.lbl` archive of V18 on, as the module `archive`: reading its members, sealing a working file into one, packing a bare file into one. No HDF5; builds for `wasm32` without its file part |
//! | `hdf5` (default) | opening a build: [`open`], [`open_at`], [`supported_versions`], [`library_versions`]; the HDF5 binding as `hdf5`; the module `io`; `testing`; implies `archive` |
//! | `processing` | the Processing layer, as the module `processing` |
//! | `jobs` | placeholder for the job layer (IP-15); implies `hdf5` |
//! | `specta` | placeholder for TypeScript type generation (IP-02) |
//! | `static-hdf5` | build libhdf5 from source instead of linking the system library; implies `hdf5` |
//!
//! **No feature changes the on-disk schema.** A feature adds or removes code, never what a file means or contains.
//! With `--no-default-features` the crate is the Model only.
//!
//! # Opening a build
//!
//! A consumer calls [`open`] with a path (or [`open_at`] with the group that holds the library's data) and gets an [`Opened`]: the build as the Model's own
//! types, the version of the file, the adapter that read it, what that version can do and [`Opened::report`], the three version numbers. The library chooses the
//! adapter from the file's own version marker, so **a consumer holds no code that depends on a version, and a new version needs no change in it**. Nothing here
//! reaches an adapter or a group name: the adapters are not part of this crate's surface, and a guard test checks that.
//!
//! # Following a build while it is written
//!
//! A V18 build is written as a growing archive: each layer is appended whole as it ends. [`follow`] opens such a file while its writer is still appending and gives back a
//! [`Following`], whose source is a [`LiveSource`]: a [`BuildSource`] that holds every layer complete at its last [`LiveSource::refresh`], answered exactly as [`open`] answers
//! for the finished file. Refresh when you want to see more (a [`Refresh`] says which layers were added, and whether the build ended or the file is finished); the source's
//! [`Revision`] changes when it grows. On Linux the file is read as it is written; on Windows it is opened in a mode that lets the writer go on.
//!
//! # Where a build lives
//!
//! A build of V17 or earlier is a bare HDF5 file (`.h5`, `.hdf5`); a build of V18 or later is an **`.lbl` archive** (see `docs/archive.md`). [`open`] takes either, tells which it is from the content, and refuses a file that is the wrong kind for its version
//! ([`ErrorKind::WrongContainer`]) or an archive that has not been sealed ([`ErrorKind::Unsealed`]). [`Opened::container`] says which it was, and for an archive [`Opened::archive`] gives its members (the machine configuration, logs, images, which this
//! library does not read) and [`Opened::check_file`] says whether the file is still the one that was opened. A writer of a version that lives in an archive starts with [`io::create_working_file`] and ends with [`archive::seal`].
//!
//! The production registry holds the versions that have an adapter: V17 (IP-13) and V16 (IP-12, read-only) so far, then V18. [`open`] on a file of another version answers
//! `UnsupportedVersion` and names the versions it can read. [`testing`] holds the mock version, so a consumer can be written and tried against a file of a
//! version that is not real. `examples/mock_consumer.rs` is the shape of an integration.

#![forbid(unsafe_code)]

pub use build_log_model::*;

/// The version of this package: the one an application depends on, and the third number of a [`VersionReport`].
pub const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The HDF5 binding the library is built on, so that a consumer names the very same types as [`open_at`] (a mount is a [`hdf5::Group`] of it).
#[cfg(feature = "hdf5")]
pub use build_log_io::binding as hdf5;

/// The `.lbl` archive of V18 on: reading its members by range, checking their CRC-32, sealing a working file into an archive, unsealing one to change its HDF5 member, and packing a bare HDF5 file into one. No HDF5 here: the HDF5 member is bytes.
/// `docs/archive.md` describes the format and the life of an archive.
#[cfg(feature = "archive")]
pub use build_log_archive as archive;

#[cfg(feature = "hdf5")]
mod open;
#[cfg(feature = "hdf5")]
pub mod testing;

#[cfg(feature = "hdf5")]
pub use build_log_io::container::Done;
/// The content digest of a build (version 0): its leaves, its root and the reports of its checks. A capture and the central service compute and compare the same digest
/// with it, and [`Done::content`] and [`LiveSource::verify_layer`] report it.
#[cfg(feature = "hdf5")]
pub use build_log_io::digest;
#[cfg(feature = "hdf5")]
pub use build_log_io::dispatch::{Registry, VersionKey};
#[cfg(feature = "hdf5")]
pub use build_log_io::live::{Attachment, LiveSource, Refresh};
#[cfg(feature = "hdf5")]
pub use open::{
    follow, follow_with, library_versions, open, open_at, open_at_with, open_with,
    supported_versions, Following, LibraryVersions, Opened,
};

/// The part of the IO layer that a consumer sees: which libhdf5 is linked and whether it is new enough, and the working file that a writer of a version that lives in an archive starts with. The adapters and the dispatch core are not here:
/// [`open`] is the way in.
#[cfg(feature = "hdf5")]
pub mod io {
    pub use build_log_io::container::{create_working_file, create_working_file_with_minimum};
    pub use build_log_io::{
        check_libhdf5, check_linked_libhdf5, libhdf5_version, Libhdf5Version,
        ParseLibhdf5VersionError, LIBHDF5_MINIMUM,
    };
}

/// The Processing layer (derived computation over Model data). Present with the `processing` feature.
#[cfg(feature = "processing")]
pub use build_log_processing as processing;
