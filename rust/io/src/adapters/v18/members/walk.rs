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

//! The metadata of a build of per-layer members, for the toolkit's lazy source ([`crate::toolkit::meta::Walk`]): **the same model that V18 as HDF5 gives for the same capture**, built
//! from `build/build.json`, `build/end.json` and the members the index lists, so a consumer sees no difference between the two (a test holds them to each other).
//!
//! * **The build level** is `build.json`'s, with `Layer_Quantity` and `Build_Complete` from `end.json`. A build without `end.json` did not end: its outcome is in progress, and it
//!   declares no layer count, as an interrupted V18 HDF5 file does.
//! * **The layers** are those that have a layer record. In each, every laser of the build is recorded: one that stored samples has its member, its window and its samples; one
//!   that stored none is recorded and empty, with every channel it has (the HDF5 writer made every laser's datasets for every layer).
//! * **The channels** are those of the laser in `build.json`, typed as they are stored (positions `int32`, power `float32`, state an enum of unknown labels), with the units the layout
//!   declares, in the layout's order.
//! * **The sensors** are series whose places and counts come from the chunks' `places`: no record is read.

use std::collections::BTreeMap;
use std::sync::Arc;

use build_log_model::{
    Accuracy, AttrValue, BuildIdentity, BuildMeta, BuildOverview, ChannelDType, ChannelDescriptor,
    ChannelKey, ChannelKind, ClockClass, EnumLabels, Error, ErrorKind, EventKind, EventPart,
    EventSeries, ExtraAttribute, LaserInLayer, LaserKey, LaserLayerMeta, LaserMeta, LayerDetail,
    LayerId, LayerMeta, NumericType, Origin, Outcome, Presence, Quantity, StoredAs, TextCharset,
    TimeAxis, TimeValue, TimeWindow, Unit, UnitSource,
};

use super::super::layout::{self, LaserJson};
use super::contents::{Contents, FileBytes};
use super::images;
use super::parameters::{captured_width, parameters_of};
use crate::toolkit::lasers::ChannelSpec;
use crate::toolkit::meta::Walk;

/// How a channel is stored in a laser member.
fn dtype_of(spec: &ChannelSpec) -> ChannelDType {
    if spec.dataset == layout::STATE {
        ChannelDType::Enum {
            labels: EnumLabels::Unknown,
        }
    } else if spec.dataset == layout::POWER {
        ChannelDType::Numeric(NumericType::F32)
    } else {
        ChannelDType::Numeric(NumericType::I32)
    }
}

/// A channel's descriptor, as the toolkit makes it for a dataset of the same name and type.
fn descriptor(spec: &ChannelSpec) -> ChannelDescriptor {
    let key = ChannelKey::new([spec.dataset]);
    let d = match dtype_of(spec) {
        ChannelDType::Enum { labels } => ChannelDescriptor::laser_state(key, labels),
        other => {
            ChannelDescriptor::new(key, spec.kind.clone(), ClockClass::LaserSynchronous, other)
        }
    };
    match spec.unit {
        Some(id) => d.with_unit(
            Unit {
                id: Some(id.to_string()),
                spelling: None,
            },
            UnitSource::DeclaredByAdapter,
        ),
        None => d,
    }
}

/// The channels a laser has, in the layout's order: power, state, and the positions it has.
pub(crate) fn specs_of(laser: &LaserJson) -> Vec<ChannelSpec> {
    let positions = laser.position_columns();
    layout::channel_specs()
        .into_iter()
        .filter(|s| {
            s.dataset == layout::POWER
                || s.dataset == layout::STATE
                || positions.iter().any(|c| c == s.dataset)
        })
        .collect()
}

fn laser_key(number: u32) -> LaserKey {
    LaserKey::new(format!("{}{number}", layout::LASER_PREFIX), number)
}

/// The metadata of a build of members.
pub(crate) struct MembersWalk {
    contents: Arc<Contents>,
    /// The file's bytes, for what the metadata describes from the file itself (the header of a camera frame).
    bytes: FileBytes,
}

impl MembersWalk {
    pub fn new(contents: Arc<Contents>, bytes: FileBytes) -> Self {
        MembersWalk { contents, bytes }
    }

    fn period(&self) -> Quantity {
        Quantity::from_file(self.contents.build.sample_period_s, Some("s"))
    }

    /// The build's own level, with its lasers and no layer.
    fn level(&self) -> BuildMeta {
        let b = &self.contents.build;
        let identity = BuildIdentity {
            build_id: Some(b.build_id.clone()),
            date: Some(b.date.clone()),
            username: Some(b.username.clone()),
            alloy: Some(b.alloy.clone()),
            part_count: Some(i64::from(b.number_of_parts)),
            project_id: Some(b.project_id.clone()),
            source_mcf_name: Some(b.source_mcf_name.clone()),
            source_mcf_hash: Some(b.source_mcf_hash.clone()),
        };
        let mut build = BuildMeta::new(identity);
        build.context.machine_serial =
            (!b.machine_serial.is_empty()).then(|| b.machine_serial.clone());
        build.layer_thickness = Some(Quantity::from_file(
            f64::from(b.layer_thickness),
            Some(&b.layer_thickness_units),
        ));
        let (declared, outcome) = match &self.contents.end {
            Some(end) => (
                Some(i64::from(end.layer_quantity)),
                match end.build_complete {
                    1 => Outcome::Complete,
                    0 => Outcome::InProgress,
                    other => Outcome::Other(other.to_string()),
                },
            ),
            None => (None, Outcome::InProgress),
        };
        build.layers_declared = declared;
        build.quality.outcome = outcome;
        // what V18 as HDF5 keeps of the build level untyped: the software that made the capture
        for (name, value) in [
            (layout::CAPTURE_SOFTWARE_NAME, &b.software_name),
            (layout::CAPTURE_SOFTWARE_VERSION, &b.software_version),
            (layout::CAPTURE_SOFTWARE, &b.software),
        ] {
            let _ = build.extra.set_attribute(
                name,
                ExtraAttribute::new(
                    AttrValue::Text(vec![value.clone()]),
                    StoredAs::variable_text(Some(TextCharset::Utf8)),
                ),
            );
        }
        // the overview is made from this level, and processing reads a laser's calibration from the overview: the parameters are here, as they are in the whole build
        for laser in &b.lasers {
            build.add_laser(self.laser_meta(laser));
        }
        build
    }

    /// A laser of the build with its calibration, and no layer.
    fn laser_meta(&self, laser: &LaserJson) -> LaserMeta {
        let mut meta = LaserMeta::new(laser_key(laser.number));
        meta.parameters = Some(parameters_of(laser, Some(self.period())));
        meta
    }

    /// One laser in one layer: its entry and its channels, each with its presence in this layer.
    fn laser_in_layer(
        &self,
        layer: u32,
        laser: &LaserJson,
    ) -> (LaserLayerMeta, Vec<ChannelDescriptor>) {
        let part = self.contents.lasers.get(&(layer, laser.number));
        let rows = part.map_or(0, |p| p.rows);
        let mut axis = TimeAxis::new()
            .with_accuracy(Accuracy::Nominal)
            .with_stored_samples(rows)
            .with_period(self.period());
        if let Some(p) = part {
            axis = axis.with_window(TimeWindow {
                start: TimeValue::from_file(p.start_us, None),
                end: TimeValue::from_file(p.end_us, None),
            });
        }
        let entry = LaserLayerMeta::new(Presence::from_count(rows)).with_time_axis(axis);
        let channels = specs_of(laser)
            .iter()
            .map(|spec| {
                let mut d = descriptor(spec);
                let width = match &spec.kind {
                    ChannelKind::ActualPosition { axis } => captured_width(laser, *axis, true),
                    ChannelKind::CommandedPosition { axis } => captured_width(laser, *axis, false),
                    _ => None,
                };
                d.captured_width = width;
                d.presence
                    .insert(LayerId(layer), Presence::from_count(rows));
                d
            })
            .collect();
        (entry, channels)
    }

    /// The series of the sensors, with the count of each place, from the chunks' places.
    fn events(&self) -> Vec<EventSeries> {
        let mut counts: BTreeMap<&str, BTreeMap<u32, u64>> = BTreeMap::new();
        for chunk in &self.contents.chunks {
            for (sensor, labels) in &chunk.places {
                let of = counts.entry(sensor.as_str()).or_default();
                for (label, n) in labels {
                    *of.entry(*label).or_default() += n;
                }
            }
        }
        counts
            .into_iter()
            .map(|(name, labels)| {
                let mut series = EventSeries::new(EventKind::Sensor, vec![name.to_string()]);
                for (label, n) in labels {
                    if label == layout::NO_LAYER {
                        series.no_layer = Some(EventPart::new(n));
                    } else {
                        series.layers.insert(LayerId(label), EventPart::new(n));
                    }
                }
                series
            })
            .collect()
    }
}

impl Walk for MembersWalk {
    fn overview(&self) -> Result<BuildOverview, Error> {
        let ids = self.contents.layers.iter().map(|l| LayerId(*l)).collect();
        Ok(BuildOverview::from_level(&self.level(), ids))
    }

    fn layer(&self, id: LayerId) -> Result<LayerDetail, Error> {
        if !self.contents.layers.contains(&id.0) {
            return Err(Error::new(ErrorKind::InvalidIndex {
                what: "a layer that the build does not hold".to_string(),
            }));
        }
        let lasers = self
            .contents
            .build
            .lasers
            .iter()
            .map(|laser| {
                let (entry, channels) = self.laser_in_layer(id.0, laser);
                LaserInLayer::new(laser_key(laser.number), entry, channels)
            })
            .collect();
        Ok(LayerDetail::new(LayerMeta::new(id), lasers))
    }

    fn full(&self) -> Result<BuildMeta, Error> {
        let mut build = self.level();
        for &layer in &self.contents.layers {
            build
                .layers
                .insert(LayerId(layer), LayerMeta::new(LayerId(layer)));
        }
        for laser in &self.contents.build.lasers {
            let mut meta = self.laser_meta(laser);
            for &layer in &self.contents.layers {
                let (entry, channels) = self.laser_in_layer(layer, laser);
                meta.layers.insert(LayerId(layer), entry);
                for c in channels {
                    match meta.channels.iter_mut().find(|m| m.key == c.key) {
                        Some(m) => {
                            if let Some(p) = c.presence.get(LayerId(layer)) {
                                m.presence.insert(LayerId(layer), *p);
                            }
                        }
                        None => meta.channels.push(c),
                    }
                }
            }
            build.add_laser(meta);
        }
        build.events = self.events();
        let (frames, failed) = images::channels(&self.contents, &self.bytes);
        build.sensors.extend(frames);
        for (key, error) in failed {
            build
                .origins
                .record(format!("image {key}"), Origin::not_read(&error));
        }
        Ok(build)
    }
}
