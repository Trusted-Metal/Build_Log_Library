//! A build that grows while it is read (V18 Phase 2d): the [`LiveSource`] that [`crate::dispatch::follow`] gives back, and what each [`LiveSource::refresh`] found. A live
//! source is a [`BuildSource`], answered as for a finished file, so a consumer's code does not change when the build ends.

use build_log_model::{BuildSource, Error, ErrorKind, LayerId, Revision};

use crate::digest::LayerCheck;

/// What a refresh found.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refresh {
    /// The source's revision now: the same as before if nothing was found.
    pub revision: Revision,
    /// The layers that became visible, in order.
    pub layers_added: Vec<LayerId>,
    /// Whether the build has ended (its writer wrote the end): no layer is added after this.
    pub ended: bool,
    /// Whether the writer has finished the file (its central directory is written): nothing more is followed. The file can now also be opened with `open`, which sees members
    /// appended after this (images).
    pub finished: bool,
    /// Why the walk stopped before the end of what the file holds, if it did: bytes that are not (yet) what they should be. A file being written can show this for a moment
    /// (on Windows a reader can see the length of a write before its bytes); if it lasts while the file grows, the file is damaged there.
    pub stalled: Option<String>,
}

/// A build that grows: a [`BuildSource`] that can be refreshed.
pub trait LiveSource: BuildSource {
    /// Reads what the file holds now that was not there at the last refresh, and makes every layer that became complete visible.
    fn refresh(&self) -> Result<Refresh, Error>;

    /// Checks the members of a visible layer: each one's bytes against its SHA-256, and each leaf of the content digest recomputed from the decoded values against the one its
    /// layer record declares (what the central service confirms as each layer arrives). It reads the whole layer. A version that cannot answers `UnsupportedInVersion`.
    fn verify_layer(&self, layer: LayerId) -> Result<LayerCheck, Error> {
        let _ = layer;
        Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: "this version".to_string(),
            feature: "checking a layer's content".to_string(),
        }))
    }
}
