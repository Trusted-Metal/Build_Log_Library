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

//! The V18 writer: a build written as it is captured, as an `.lbl` archive of per-layer members that grows a layer at a time (`docs/layouts/v18-members.md`, section 7).
//!
//! [`BuildWriter::create`] writes the start, [`BuildWriter::begin_layer`], [`BuildWriter::append_laser`], [`BuildWriter::record`] and [`BuildWriter::end_layer_windows`] write each layer,
//! [`BuildWriter::attach`] adds images and logs at any time, and [`BuildWriter::finish`] ends the file. A file whose writer was interrupted is ended by [`recover`]. What the writer is
//! handed is described by the types of [`super::input`], re-exported here.

pub use super::input::*;
pub use super::members::{
    recover, BuildWriter, Finish, FinishReport, Options, RecoveryReport, Start,
};
