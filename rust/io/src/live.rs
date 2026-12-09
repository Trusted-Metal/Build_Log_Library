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
    /// The attachments (images, logs) that became visible, in the order they were written.
    pub attachments_added: Vec<String>,
    /// Whether the build has ended (its writer wrote the end): no layer is added after this.
    pub ended: bool,
    /// Whether the writer has finished the file (its central directory is written): nothing more is followed. The file can now also be opened with `open`, which sees members
    /// appended after this (images).
    pub finished: bool,
    /// Why the walk stopped before the end of what the file holds, if it did: bytes that are not (yet) what they should be. A file being written can show this for a moment
    /// (on Windows a reader can see the length of a write before its bytes); if it lasts while the file grows, the file is damaged there.
    pub stalled: Option<String>,
}

/// An attachment of a build (an image, a log, the machine configuration): a member of the file that is not the build's data, listed with its SHA-256 when it was written.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Attachment {
    pub name: String,
    pub size: u64,
    /// The SHA-256 of its bytes that the writer recorded, in hex.
    pub sha256: String,
}

fn unsupported(feature: &str) -> Error {
    Error::new(ErrorKind::UnsupportedInVersion {
        version: "this version".to_string(),
        feature: feature.to_string(),
    })
}

/// A build that grows: a [`BuildSource`] that can be refreshed.
pub trait LiveSource: BuildSource {
    /// Reads what the file holds now that was not there at the last refresh, and makes every layer that became complete visible.
    fn refresh(&self) -> Result<Refresh, Error>;

    /// Checks the members of a visible layer: each one's bytes against its SHA-256, and each leaf of the content digest recomputed from the decoded values against the one its
    /// layer record declares (what the central service confirms as each layer arrives). It reads the whole layer. A version that cannot answers `UnsupportedInVersion`.
    fn verify_layer(&self, layer: LayerId) -> Result<LayerCheck, Error> {
        let _ = layer;
        Err(unsupported("checking a layer's content"))
    }

    /// The attachments visible as of the last refresh, by name. A version that has none answers `UnsupportedInVersion`.
    fn attachments(&self) -> Result<Vec<Attachment>, Error> {
        Err(unsupported("attachments"))
    }

    /// The bytes of a visible attachment, checked against the SHA-256 that was recorded for it (`Corrupt` if they differ). `NotPresent` for a name that is not a visible
    /// attachment.
    fn read_attachment(&self, name: &str) -> Result<Vec<u8>, Error> {
        let _ = name;
        Err(unsupported("attachments"))
    }
}
