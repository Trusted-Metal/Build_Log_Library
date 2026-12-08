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

//! The container of a build log file (V18 on): what kind of file it is, and the guard that keeps an archive from changing under an open source.
//!
//! * **[`detect`]** looks at a file's first bytes and its extension and says which kind it is: **a bare HDF5 file** (`.h5`, `.hdf5`; V17 and earlier) or **an `.lbl` archive** (V18 and later). An extension that says one and a content that
//!   is the other is `WrongContainer`; an extension that says neither (a download in progress, a temporary name) lets the content decide. The *version's* container is checked later, when the marker or the archive's header has named the
//!   version: that is data of the version's adapter (`AdapterSet::container`), not code here.
//! * **[`GuardedSource`]** wraps the source of a build that was read from an archive. Before every call it asks the open archive whether the file changed in place, and a changed file is `FileChanged` from then on.
//!
//! An archive is written by the version's writer (V18: `adapters::v18::write`), which grows it with the archive layer's `GrowingArchive`; images and logs that come after the end are added with [`append_members`].

mod detect;
mod done;
mod guarded;

pub use detect::{detect, extension_kind, Detected};
pub use done::Done;
pub use guarded::GuardedSource;

pub use build_log_archive::{
    append_members, recover_append, AppendOptions, AppendReport, DoneReport, ExpectedMember,
    FileArchive, FileState, Manifest, Member, MemberSource, Recovery, SealMember, Sniff,
    MACHINE_CONFIG_MEMBER,
};
