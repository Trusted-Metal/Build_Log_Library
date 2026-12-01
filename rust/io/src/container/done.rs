//! The **done** check of a file (decision F41): how the build ended, and whether the archive that holds it is final, intact and whole.

use build_log_archive::DoneReport;
use build_log_model::Outcome;

/// What `Opened::check_done` found.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Done {
    /// How the build ended, from the build's own record: complete, in progress, or not recorded.
    pub outcome: Outcome,
    /// The archive's part: `None` for a bare HDF5 file.
    pub archive: Option<DoneReport>,
}

impl Done {
    /// Whether the file is done: the build ended cleanly **and** the archive is final, intact, and holds every member it expected (or records why not). Only then may a capture delete its local copy.
    pub fn is_done(&self) -> bool {
        self.outcome == Outcome::Complete && self.archive.as_ref().is_some_and(DoneReport::is_done)
    }
}
