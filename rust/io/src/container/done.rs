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

//! The **done** check of a file (decision F41): how the build ended, and whether the archive that holds it is final, intact and whole.

use build_log_archive::{DoneReport, FileState};
use build_log_model::Outcome;

use crate::digest::ContentCheck;

/// What `Opened::check_done` found.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Done {
    /// How the build ended, from the build's own record: complete, in progress, or not recorded.
    pub outcome: Outcome,
    /// The archive's part: `None` for a bare HDF5 file.
    pub archive: Option<DoneReport>,
    /// What the path names now, compared with the file that was verified (asked **after** the verification): `None` for a bare HDF5 file. Only `Unchanged` means that the file
    /// at the path is the one that was checked; a file that was replaced (`Superseded`) or deleted (`Removed`) after it was opened was verified, but it is not the one a capture would delete.
    pub file: Option<FileState>,
    /// The content's part, for a build whose version checks it (an archive of container version 2): every member's bytes, every leaf of the content digest recomputed from the
    /// decoded values, the root. `None` where there is nothing of the kind to check.
    pub content: Option<ContentCheck>,
}

impl Done {
    /// Whether the file is done: the build ended cleanly **and** the archive is final, intact, and holds every member it expected (or records why not), **and the path still names the
    /// file that was verified**. Only then may a capture delete its local copy.
    pub fn is_done(&self) -> bool {
        self.outcome == Outcome::Complete
            && self.archive.as_ref().is_some_and(DoneReport::is_done)
            && self.file == Some(FileState::Unchanged)
            && self.content.as_ref().is_none_or(ContentCheck::is_ok)
    }
}
