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
//! and can be read without reading anything else. One member is the HDF5 file with the build (`build.h5`); the others (the machine configuration, logs, images) are opaque to this library.
//!
//! * **Layer:** the container, between the Model and the IO layer: the IO layer opens an archive through it, and it knows nothing of HDF5 or of any version's layout. It builds for `wasm32` without its file-system part.
//! * **May depend on:** `build-log-model`, for the library's errors, and nothing else of this workspace. **No HDF5**: the HDF5 member is found, sized and sealed here as bytes.
//! * **Who depends on it:** the IO layer (opening and sealing archives), and through it the `build-log` facade.
//!
//! # Why this works without a custom reader of the HDF5 file
//!
//! HDF5 looks for its superblock at byte 0 and then at 512, 1024, 2048, 4096 and so on, and treats the bytes before it as a *userblock* that it ignores. The archive puts the HDF5 member's data at byte **4096** ([`USERBLOCK`]),
//! so a stock HDF5 library (1.10.8 to 2.x) opens the `.lbl` file itself, at its usual speed, and reads the build from the first member. The ZIP headers of the first two members live in those 4096 bytes.
//!
//! # The life of an archive
//!
//! 1. **Working file.** A writer creates the HDF5 file *at its final path* with a userblock of [`USERBLOCK`] bytes (the IO layer's `create_working_file`) and writes the build into it, growing it as the build runs. It is an HDF5 file and not yet an archive.
//!    [`open`](FileArchive::open) says so with `Unsealed`.
//! 2. **Seal.** [`seal`] reads the HDF5 member once (for its CRC-32), writes the ZIP headers into the userblock, and appends the other members, the manifest and the central directory. The directory is written **last**: a seal that is
//!    interrupted leaves a working file, never a damaged archive. A sealed archive's HDF5 member is immutable.
//! 3. **Read.** [`FileArchive::open`] reads the central directory only. Members are read by range ([`Archive::read_member_at`]), and [`Archive::verify`] checks a member's CRC-32 when asked (it reads the whole member, so it is not done on every query).
//! 4. **Append, and finish.** Images and logs are often known after the seal. [`append_members`] adds members, replaces the manifest and writes a new central directory **without touching the HDF5 member or any other member**; the last append says the archive is
//!    *final*. The manifest holds the done state: whether the archive is final, and each expected member as present or skipped with a reason. [`Archive::check_done`] reads every member once and reports whether the archive is done. An append that was
//!    interrupted is made whole by [`recover_append`]. A final archive takes no more.
//! 5. **Unseal and seal again**, to change the HDF5 member of a sealed archive: HDF5 writes at the end of its own data, which is where an archive keeps its other members, so [`unseal`] first saves them (in a side file, so that an
//!    interruption loses nothing) and cuts the file back to the HDF5 data, and [`seal`] puts them back.
//!
//! **Modification while open.** A [`FileArchive`] keeps its file open so that nothing changes under it: on Windows it denies other writers (a writer that already has the file makes the open fail with a transient I/O error, and so does a seal or an unseal while a
//! reader has it), and on every system [`FileArchive::check`] says whether the path still names the same, unmodified file: `Unchanged`, `Superseded` (replaced by a new version; what is open stays consistent), `Removed` or `Modified`.
//!
//! The format is documented in `docs/archive.md`.
//!
//! # Container version 2: an archive that grows as the build runs
//!
//! From container version 2 (`docs/layouts/v18-members.md`) the build is not one HDF5 member sealed in at the end but many members, each appended whole when it is complete and
//! never changed, so the file can be read while it is written:
//!
//! * **[`GrowingArchive`]** creates the file with `mimetype` (its data at byte 38) and [`LblHeader`] (`lbl-header.json`), appends members, syncs, and at the end writes the manifest
//!   and the central directory. After an interruption, [`GrowingArchive::recover`] keeps the prefix the caller's format calls complete and continues from there.
//! * **[`Walker`]** reads a growing (or interrupted) file by its local headers, as far as its members are whole, and continues from where it stopped; it builds for `wasm32`.
//! * **[`member_at`]** checks an offset that the file records (in an index, or a layer record) against the local header before it, since an offset is only a hint.
//! * A finished archive of version 2 opens with [`Archive::open`] like any other; it has a [`Archive::header`] and no HDF5 member. [`append_members`] adds members after the end
//!   (no alignment padding in version 2).
//!
//! Version 1 (the HDF5 member, the working file, seal and unseal) stays readable and writable until the HDF5-based V18 is removed.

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
mod file;
#[cfg(not(target_arch = "wasm32"))]
mod growing;
#[cfg(not(target_arch = "wasm32"))]
mod seal;

pub use archive::{
    Archive, DoneReport, Sniff, DEFAULT_PRIMARY, MACHINE_CONFIG_MEMBER, MIMETYPE, MIMETYPE_MEMBER,
    USERBLOCK,
};
#[cfg(not(target_arch = "wasm32"))]
pub use file::{FileArchive, FileState, GuardedFile, LiveFile};
#[cfg(not(target_arch = "wasm32"))]
pub use growing::{FinishReport, GrowingArchive, Recovered};
pub use header::{LblHeader, HEADER_MEMBER};
pub use manifest::{ExpectedMember, Manifest, CONTAINER_VERSION, MANIFEST_MEMBER};
pub use member::Member;
pub use read_at::ReadAt;
#[cfg(not(target_arch = "wasm32"))]
pub use seal::{
    append_members, pack, recover_append, seal, unseal, AppendOptions, AppendReport, Detached,
    MemberSource, Recovery, SealMember, SealOptions, SealReport,
};
pub use walk::{member_at, Tail, Walker};
