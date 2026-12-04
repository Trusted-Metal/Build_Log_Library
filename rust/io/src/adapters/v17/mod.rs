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

//! The V17 adapter (IP-13): **one adapter for every flavor of V17**, key `"17"`, the version that tauri writes.
//!
//! * **One folder, one reader.** The files of V17 come from different tauri releases (the current output of August to October 2026, and the March 2026
//!   output); they differ in how a value is stored and not in what it means, so one tolerant reader serves them all and no detector is needed (decision
//!   D13-2). The dispatcher sees one version.
//! * **[`layout`] holds every name** of the version, and no other file of this folder spells one (BL-ST-13); every path is relative to the mount.
//! * **The toolkit does what versions share** ([`crate::toolkit`], IP-12 phase 12A): it reads a value in whichever form V17 stored it, the build's context, each laser's channels and the source
//!   that the registry hands to a consumer. **This folder says what V17 holds** and passes it names and tables: **[`read`]** builds the Model's types, with **[`layers`]** for the layers and
//!   **[`lasers`]** for V17's lasers; **[`source`]** adds V17's events and images to the toolkit's source.
//! * **It reads what each phase of IP-13 has reached:** the build level (13B), the layers (13C), the lasers with their channels (13D), their parameters, outcomes, images and events
//!   (13H, 13J, 13F, 13K), **the samples of the lasers (13L, through [`columns`] and the column engine)** and **their correction grids (IP-24 phase 24B: `grids` says which group of the laser's train holds them, and the toolkit and the engine find and read them)**. The rest of what a file holds is kept in `extra` and never dropped. The writer and the patcher are declared unsupported until IP-08 and IP-11.
//! * **It never names another version's module** (BL-VA-05; `tests/adapter_isolation.rs`).

pub mod columns;
mod event_columns;
pub mod events;
mod grids;
mod image_regions;
pub mod images;
pub mod lasers;
pub mod layers;
pub mod layout;
pub mod parameters;
pub mod read;
pub mod source;
mod walk;

use build_log_model::{BuildSource, Capabilities, Direction, Error, Feature};
use hdf5::Group;

use super::{AdapterSet, MarkerPlace};
use source::V17Source;

/// The version this adapter reads.
pub const KEY: &str = "17";
/// The adapter's name in a version report.
pub const NAME: &str = "v17";

/// The registration unit of V17: the place of its marker, what it can do (the metadata, and the samples of the lasers), and its reader.
pub fn adapter_set() -> AdapterSet {
    AdapterSet::builder(KEY, NAME, MarkerPlace::new(layout::MOUNT, layout::MARKER))
        .capabilities(
            Capabilities::new()
                .with(Direction::Read, Feature::Outcomes)
                .with(Direction::Read, Feature::Images)
                .with(Direction::Read, Feature::Events)
                .with(Direction::Read, Feature::Samples)
                .with(Direction::Read, Feature::EventColumns)
                .with(Direction::Read, Feature::ImageRegions)
                .with(Direction::Read, Feature::CorrectionGrids),
        )
        .reader(reader)
        .without_writer("the V17 writer arrives with IP-08")
        .without_patcher("the V17 patcher arrives with IP-11")
        .build()
        .expect("the V17 adapter set is whole")
}

/// The reader: the build of the mount, as a source of metadata and of samples. **It reads the build's own level and lists the layers, and no layer** (IP-26 phase 26K,
/// decision D26-19): a layer is read when it is asked for, and the whole build when `build()` is first called. Faults in the build's own level or in the list of the layers
/// are reported here, when the file is opened.
fn reader(mount: &Group) -> Result<Box<dyn BuildSource>, Error> {
    Ok(Box::new(V17Source::open(mount)?))
}
