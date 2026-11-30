//! The lasers of a V18 build: what V18 says about where its lasers and their channels are. **The reader is the toolkit's** ([`crate::toolkit::lasers`]); this file passes it V18's
//! names and facts.
//!
//! * **A laser holds its layers**, the other way round from V17: `Lasers/Laser_N/Monitoring_Data/Layer_M` is the laser's stream in layer M, and its channels are datasets of that
//!   group itself. The toolkit's layout says so (`lasers_group`).
//! * **The window is the laser's own start and end times as written**, microseconds on the laser's clock, and the laser has no completeness flag: a layer that was not recorded
//!   is a layer with no group.
//! * **The sample period is an attribute of the laser's own group**, in seconds.

use build_log_model::{Error, ErrorKind, Quantity};
use hdf5::Group;

use super::layout;
use crate::hdf5::from_binding;
use crate::toolkit::lasers::{LaserCollector, LaserLayout};
use crate::toolkit::values::optional_float;

/// The sample period of laser `number`, in seconds, or `None` if the file has none.
fn read_period(mount: &Group, number: u32) -> Result<Option<Quantity>, Error> {
    let name = format!("{}{number}", layout::LASER_PREFIX);
    if !mount.link_exists(layout::LASERS) {
        return Ok(None);
    }
    let lasers = mount.group(layout::LASERS).map_err(|e| {
        Error::new(ErrorKind::Corrupt {
            detail: format!("`{}` is not a group: {e}", layout::LASERS),
        })
    })?;
    if !lasers.link_exists(&name) {
        return Ok(None);
    }
    let laser = lasers
        .group(&name)
        .map_err(|e| from_binding("opening a laser", e))?;
    Ok(optional_float(&laser, layout::SAMPLE_PERIOD)?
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
