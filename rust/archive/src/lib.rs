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

//! The **archive layer**: the container of a Build Log from V18 on. An `.lbl` file is a ZIP archive whose members are **stored, never compressed**, so that every byte of every member is at a known place in the file
//! and can be read without reading anything else. The build is in members of its own (`docs/layouts/v18-members.md`), each appended whole when it is complete and never changed, so the file can be
//! read while it is written. The other members (the machine configuration, logs, images) are opaque to this library.
//!
//! * **Layer:** the container, between the Model and the IO layer: the IO layer opens an archive through it, and it knows nothing of HDF5, Parquet or any version's layout. It builds for `wasm32` without its file-system part.
//! * **May depend on:** `build-log-model`, for the library's errors, and nothing else of this workspace. **No HDF5.**
//! * **Who depends on it:** the IO layer (writing, following and opening archives), and through it the `build-log` facade.
//!
//! # The life of an archive
//!
//! 1. **Create.** [`GrowingArchive::create`] creates the file with `mimetype` first (its data at byte 38, so that a tool can tell the type of the file from its first bytes) and [`LblHeader`] (`lbl-header.json`)
//!    second, which says what the file is before it has a manifest or a central directory.
//! 2. **Append and sync.** [`GrowingArchive::append`] writes each member whole, header first, after the last one; at every moment the file is whole members, then perhaps the start of one being written.
//!    [`GrowingArchive::sync`] makes what was appended durable.
//! 3. **Finish.** [`GrowingArchive::finish`] appends the manifest ([`Manifest`], `lbl-manifest.json`), then the central directory and the end records. From then on any ZIP tool reads the file.
//! 4. **Recover.** A file whose writer was interrupted has no end records. [`GrowingArchive::recover`] keeps the prefix of whole members that the caller's format calls complete, cuts the rest, and continues from there.
//! 5. **Follow.** A reader of a growing (or interrupted) file opens it with [`LiveFile`], which lets the writer go on, and finds its members with a [`Walker`], which reads their local headers in order and continues from
//!    where it stopped; [`member_at`] checks an offset that the file records (in an index, or a layer record) against the local header before it, since an offset is only a hint. The walk builds for `wasm32`.
//! 6. **Open and read.** [`FileArchive::open_path`] (or [`Archive::open`] on any [`ReadAt`]) opens a finished archive: it reads the central directory, the `mimetype`, the header and the manifest, and nothing else.
//!    An archive must have its header: one without (container version 1) is `UnsupportedInVersion`. Members are read by range ([`Archive::read_member_at`]), and [`Archive::verify`] checks a member's CRC-32 when asked
//!    (it reads the whole member, so it is not done on every query).
//! 7. **Done.** The manifest holds the done state: whether the archive is final, and each expected member as present or skipped with a reason ([`ExpectedMember`]). [`Archive::check_done`] reads every member once and reports
//!    whether the archive is done ([`DoneReport`]).
//! 8. **Append after the end.** Images and logs are often known after the build ends. [`append_members`] adds members, replaces the manifest and writes a new central directory after the end of the file, **without touching any
//!    member already in it**. An append that was interrupted is made whole by [`recover_append`].
//! 9. **Final.** The last append (or the finish) says the archive is *final*: a final archive takes no more.
//!
//! **Modification while open.** A [`FileArchive`] keeps its file open in a [`GuardedFile`] so that nothing changes under it: on Windows it denies other writers (a writer that already has the file makes the open fail with a transient I/O error, and so does
//! an append while a reader has it), and on every system [`FileArchive::check`] says whether the path still names the same, unmodified file ([`FileState`]): `Unchanged`, `Superseded` (replaced by a new version; what is open stays consistent),
//! `Removed` or `Modified`.
//!
//! The format is documented in `docs/archive.md`.

#![forbid(unsafe_code)]

mod archive;
mod header;
mod manifest;
mod member;
mod read_at;
#[cfg(not(target_arch = "wasm32"))]
mod time;
mod walk;
mod zip;

#[cfg(not(target_arch = "wasm32"))]
mod append;
#[cfg(not(target_arch = "wasm32"))]
mod file;
#[cfg(not(target_arch = "wasm32"))]
mod growing;

#[cfg(not(target_arch = "wasm32"))]
pub use append::{
    append_members, recover_append, AppendOptions, AppendReport, MemberSource, Recovery, SealMember,
};
pub use archive::{Archive, DoneReport, Sniff, MACHINE_CONFIG_MEMBER, MIMETYPE, MIMETYPE_MEMBER};
#[cfg(not(target_arch = "wasm32"))]
pub use file::{FileArchive, FileState, GuardedFile, LiveFile};
#[cfg(not(target_arch = "wasm32"))]
pub use growing::{FinishReport, GrowingArchive, Recovered};
pub use header::{LblHeader, HEADER_MEMBER};
pub use manifest::{ExpectedMember, Manifest, CONTAINER_VERSION, MANIFEST_MEMBER};
pub use member::Member;
pub use read_at::ReadAt;
pub use walk::{member_at, Tail, Walker};
