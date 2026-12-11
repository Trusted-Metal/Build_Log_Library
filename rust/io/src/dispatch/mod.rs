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

//! The dispatch core (IP-04): peek at the version marker, choose the adapter registered for that version, hand over.
//!
//! * **Peek, then dispatch (BL-VA-02).** The dispatcher reads only the marker ([`marker`]), looks the version up in a registry ([`registry`]) and hands over.
//!   It holds no layout knowledge: **the place of the marker is data that each adapter set declares**, and no group or attribute name appears in this
//!   module (a guard test, `tests/primitives_layout_guard.rs`, scans it, decision D04-11).
//! * **The registry is data and is injectable (BL-VA-04).** Functions take `&Registry`; production uses [`registry::production`]; tests build their own.
//! * **Exact match (BL-VA-10).** A version is a string (decision G3) and is matched exactly: there is no ordering, no range and no "at least".
//! * **Internal:** hidden from the documentation. The facade's `open` is the contract of a consumer (phase 4F).
//!
//! # Where the parts will go (the phases of IP-04)
//!
//! | Module | What | Phase |
//! |---|---|---|
//! | [`marker`] | the marker reader and the version key | 4B |
//! | [`registry`] | the registry, the production list and exact-match resolution | 4C |
//! | [`open`] | `open_at` and `open`, the typed outcomes, the explicit probe | 4D |
//! | [`follow`] | `follow`: a growing archive, read as it grows | V18 Phase 2d |

pub mod follow;
pub mod marker;
pub mod open;
pub mod registry;

pub use follow::{follow, Following};
pub use marker::{peek_marker, VersionKey};
pub use open::{open, open_at, open_probing, Opened};
pub use registry::{create, production, resolve, resolve_for_create, Registry};
