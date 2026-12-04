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

//! The lasers of a V18 build: what V18 says about where its lasers and their channels are. **The reader is the toolkit's** ([`crate::toolkit::lasers`]); this file passes it V18's
//! names and facts.
//!
//! * **A laser holds its layers**, the other way round from V17: `Lasers/Laser_N/Monitoring_Data/Layer_M` is the laser's stream in layer M, and its channels are datasets of that
//!   group itself. The toolkit's layout says so (`lasers_group`).
//! * **The window is the laser's first and last stored sample times**, microseconds UTC on ClearBox's computer clock (not the FPGA's). Every sample between the bookends is stored, so a
//!   sample's time is `Start_Laser_Time + index x Sample_Period`. A laser with no stored samples in a layer has no window attributes. The laser has no completeness flag: a layer that
//!   was not recorded is a layer with no group. (The fixture's window is the whole capture of the layer, idle time included: the older meaning, which V18 does not use.)
//! * **The sample period is an attribute of the build** (`Sample_Period`, seconds): the lasers of a build do not differ, so every laser has it.

use build_log_model::{Error, Quantity};
use hdf5::Group;

use super::layout;
use crate::toolkit::lasers::{LaserCollector, LaserLayout};
use crate::toolkit::values::optional_float;

/// The sample period of every laser, in seconds, or `None` if the file has none. It is the build's, so the laser's number does not matter.
fn read_period(mount: &Group, _number: u32) -> Result<Option<Quantity>, Error> {
    Ok(optional_float(mount, layout::SAMPLE_PERIOD)?
        .map(|seconds| Quantity::from_file(seconds, Some("s"))))
}

/// What V18 says about its lasers, for the toolkit's reader and its locator.
pub(super) fn laser_layout() -> LaserLayout {
    LaserLayout {
        label: "V18",
        layers_group: layout::MONITORING_DATA,
        layer_prefix: layout::LAYER_PREFIX,
        laser_prefix: layout::LASER_PREFIX,
        lasers_group: Some(layout::LASERS),
        channels: layout::channel_specs(),
        window: Some((layout::START_LASER_TIME, layout::END_LASER_TIME)),
        completeness: None,
        typed_attributes: &layout::TYPED_ON_A_LASER,
        period: read_period,
    }
}

/// The lasers of the build whose data is under `mount`, collected layer by layer.
pub fn collector(mount: &Group) -> LaserCollector {
    LaserCollector::new(mount, laser_layout())
}
