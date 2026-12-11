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

//! The V18 adapter: the version whose file is an **`.lbl` archive of per-layer members** (container version 2, `docs/layouts/v18-members.md`), key `"18"`.
//!
//! * **V18 is being established** (decision F15: there is no V19, V18 is amended in place). Its first form, a sealed archive whose build log was one HDF5 member
//!   (`docs/layouts/v18.md`, superseded), was replaced before release by per-layer Parquet members that can be read while the build is written (Phase 2 of the live data feed).
//! * **One folder, one reader.** [`layout`] holds every name of the version, and no other file of this folder spells one (BL-ST-13).
//! * **What it does:** writes a build as it is captured ([`write`]), reads a finished one (`members::MembersSource`, through the registry's archive reader), follows a growing one
//!   (`crate::dispatch::follow`), and checks its content (the content digest, `crate::digest`). An HDF5 file that carries V18's marker is not read: it is refused as unsupported.
//! * **It never names another version's module** (BL-VA-05; `tests/adapter_isolation.rs`).

pub mod input;
pub mod layout;
mod members;
pub mod write;

use build_log_model::{BuildSource, Capabilities, ContainerKind, Direction, Error, Feature};

use super::{AdapterSet, MarkerPlace};

/// The version this adapter reads.
pub const KEY: &str = "18";
/// The adapter's name in a version report.
pub const NAME: &str = "v18";

/// The registration unit of V18: that its file is an archive of members, what it can do, and its readers. The marker is declared because every version has one; an HDF5 file that
/// carries it is V18's first form, which this library no longer reads.
pub fn adapter_set() -> AdapterSet {
    AdapterSet::builder(KEY, NAME, MarkerPlace::new(layout::MOUNT, layout::MARKER))
        .container(ContainerKind::Archive)
        .capabilities(
            Capabilities::new()
                .with(Direction::Read, Feature::Outcomes)
                .with(Direction::Read, Feature::Events)
                .with(Direction::Read, Feature::Samples)
                .with(Direction::Read, Feature::EventColumns)
                .with(Direction::Read, Feature::Images)
                .with(Direction::Read, Feature::ImageRegions)
                .with(Direction::Read, Feature::CorrectionGrids)
                .with(Direction::Write, Feature::Outcomes)
                .with(Direction::Write, Feature::Events)
                .with(Direction::Write, Feature::Samples)
                .with(Direction::Write, Feature::Images)
                .with(Direction::Write, Feature::CorrectionGrids)
                .with(Direction::Write, Feature::Digests)
                .with(Direction::Write, Feature::OpaqueBlobs),
        )
        .without_reader(
            "V18 is read from archives of per-layer members; its first form, one HDF5 member in a sealed archive, was replaced before release",
        )
        .archive_reader(members_reader)
        .live_reader(members_follower)
        .content_check(members::check_content)
        .writer(members::create_writer)
        .without_patcher("the V18 patcher arrives with IP-11")
        .build()
        .expect("the V18 adapter set is whole")
}

/// The reader of an archive of per-layer members (container version 2): it loads the build level and the index, and reads no layer.
fn members_reader(
    archive: std::sync::Arc<crate::container::FileArchive>,
) -> Result<Box<dyn BuildSource>, Error> {
    Ok(Box::new(members::MembersSource::open(archive)?))
}

/// The follower of a growing archive of per-layer members: it reads the build level and every complete layer's record, and then what each refresh finds.
fn members_follower(
    file: std::sync::Arc<build_log_archive::LiveFile>,
) -> Result<Box<dyn crate::live::LiveSource>, Error> {
    Ok(Box::new(members::MembersSource::follow(file)?))
}
