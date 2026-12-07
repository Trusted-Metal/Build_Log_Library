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

//! The V18 adapter (IP-05): the version whose file is an **`.lbl` archive** with the build log as its HDF5 member, key `"18"`.
//!
//! * **V18 is being established** (decision F15: there is no V19, V18 is amended in place). This adapter reads the layout that [`layout`] describes, which follows the fixture and the
//!   decisions of the V18 format notes: the lasers hold their layers, the coordinates may be in the delta coding, and **every sensor is one set of columns for the whole build**, sorted
//!   by time (decision F29), with a per-layer label that is kept as recorded.
//! * **One folder, one reader.** [`layout`] holds every name of the version, and no other file of this folder spells one (BL-ST-13); every path is relative to the mount.
//! * **The toolkit does what versions share** ([`crate::toolkit`]): the lasers and their channels (here the other way round from V17, which the toolkit's layout says), the
//!   source that the registry hands to a consumer, and the column engine, which decodes a coded column. **This folder says what V18 holds**: [`read`] builds the build level, [`layers`] the
//!   layers, [`events`] the sensors as series, and [`event_columns`] reads their records, by layer or by time.
//! * **What it reads:** the build level, the layers, the lasers with their channels and **the samples** (through [`columns`] and the engine), and the sensors' records. **What it does not,
//!   yet:** the correction grids and the power calibration under a laser's `Corrections`, and a sensor's `Calibration_Data` (all kept in `extra`, never dropped, as is anything else that the
//!   reader does not read). The images are archive
//!   members and are not in the HDF5 file at all.
//!   The writer is [`write`]'s, and is not registered: the registry's writer is declared unsupported until IP-08.
//! * **It never names another version's module** (BL-VA-05; `tests/adapter_isolation.rs`).

pub mod columns;
mod event_columns;
mod events;
pub mod input;
pub mod lasers;
pub mod layers;
pub mod layout;
pub mod members;
pub mod read;
pub mod source;
mod walk;
pub mod write;

use build_log_model::{BuildSource, Capabilities, ContainerKind, Direction, Error, Feature};
use hdf5::Group;

use super::{AdapterSet, MarkerPlace};
use source::V18Source;

/// The version this adapter reads.
pub const KEY: &str = "18";
/// The adapter's name in a version report.
pub const NAME: &str = "v18";

/// The registration unit of V18: the place of its marker, that its file is an archive, what it can do, and its reader.
pub fn adapter_set() -> AdapterSet {
    AdapterSet::builder(KEY, NAME, MarkerPlace::new(layout::MOUNT, layout::MARKER))
        .container(ContainerKind::Archive)
        .capabilities(
            Capabilities::new()
                .with(Direction::Read, Feature::Outcomes)
                .with(Direction::Read, Feature::Events)
                .with(Direction::Read, Feature::Samples)
                .with(Direction::Read, Feature::EventColumns),
        )
        .reader(reader)
        .archive_reader(members_reader)
        .live_reader(members_follower)
        .content_check(members::check_content)
        .without_writer("the V18 writer arrives with IP-08")
        .without_patcher("the V18 patcher arrives with IP-11")
        .build()
        .expect("the V18 adapter set is whole")
}

/// The reader: the build of the mount, as a source of metadata, samples and sensor records. **It reads the build's own level and lists the layers, and no layer**: a layer is read
/// when it is asked for, and the whole build when `build()` is first called.
fn reader(mount: &Group) -> Result<Box<dyn BuildSource>, Error> {
    Ok(Box::new(V18Source::open(mount)?))
}

/// The reader of an archive of per-layer members (container version 2, [`members`]): it loads the build level and the index, and reads no layer.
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
