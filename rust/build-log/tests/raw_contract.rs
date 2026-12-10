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

//! The raw contract across versions (phase 1 of `docs/raw-contract-and-conversion.md`): every miniature gives its lasers in the same shape, found by kind and not by
//! the name a version spells.
//!
//! The miniatures are different builds, so their values differ; what is compared is the **shape**: the axes, the streams of each, their types and that every stream of
//! a laser has the same number of samples. Each stream is also compared with the column the same channel gives when read directly.

use build_log::testing::{miniature, miniature_path};
use build_log::{Axis, BuildSource, ChannelKind, ColumnData, ColumnRequest, ReadContext};

const ALL_BUT_THE_FIRST_FORM: [&str; 8] = [
    miniature::V16,
    miniature::V17_MARCH,
    miniature::V17_MOCK,
    miniature::V17_OCT15,
    miniature::V17_TRIGGERED_2026_10_19,
    miniature::V17_2026_08_18_IMAGES,
    miniature::V17_SPECIAL_LAYERS,
    miniature::V18,
];

/// The first laser that has samples in a layer of the build: its layer and key, and its raw laser.
fn first_recorded_laser(source: &dyn BuildSource, name: &str) -> Option<build_log::RawLaser> {
    let context = ReadContext::new();
    for layer in source.layers().unwrap() {
        for laser in source.lasers_in_layer(layer).unwrap() {
            let raw = source
                .read_raw_laser(layer, &laser, &context)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            if raw.axes.iter().any(|axis| axis.actual.is_some()) {
                return Some(raw);
            }
        }
    }
    None
}

#[test]
fn every_miniature_gives_a_laser_in_the_same_shape() {
    for name in ALL_BUT_THE_FIRST_FORM {
        let opened = build_log::open(miniature_path(name))
            .unwrap_or_else(|error| panic!("{name} does not open: {error}"));
        let raw = first_recorded_laser(opened.source(), name)
            .unwrap_or_else(|| panic!("{name}: no laser has samples"));

        // the axes are the ones the scanner recorded, in order, and each has an actual and a commanded stream
        let axes: Vec<Axis> = raw.axes.iter().map(|a| a.axis).collect();
        assert_eq!(axes, [Axis::X, Axis::Y, Axis::Z], "{name}");
        for entry in &raw.axes {
            let actual = entry.actual.as_ref().expect("an actual stream");
            let commanded = entry.commanded.as_ref().expect("a commanded stream");
            assert_eq!(
                actual.values.len(),
                commanded.values.len(),
                "{name} {:?}",
                entry.axis
            );
        }

        // every stream of the laser has the same number of samples: positions, power and state
        let samples = raw.axes[0].actual.as_ref().unwrap().values.len();
        assert!(samples > 0, "{name}");
        for entry in &raw.axes {
            assert_eq!(
                entry.actual.as_ref().unwrap().values.len(),
                samples,
                "{name}"
            );
        }
        assert_eq!(
            raw.power.as_ref().expect("power").values.len(),
            samples,
            "{name}"
        );
        assert_eq!(
            raw.state.as_ref().expect("state").values.len(),
            samples,
            "{name}"
        );
    }
}

#[test]
fn a_raw_stream_is_what_the_channel_gives_when_it_is_read_directly() {
    for name in ALL_BUT_THE_FIRST_FORM {
        let opened = build_log::open(miniature_path(name)).unwrap();
        let source = opened.source();
        let raw = first_recorded_laser(source, name).unwrap();
        let build = source.build().unwrap();
        let laser = build.laser(&raw.laser).unwrap();
        let context = ReadContext::new();

        for descriptor in &laser.channels {
            let ChannelKind::ActualPosition { axis } = &descriptor.kind else {
                continue;
            };
            let direct = source
                .read(
                    &ColumnRequest::new(raw.layer, Some(raw.laser.clone()), descriptor.key.clone()),
                    &context,
                )
                .unwrap();
            let through = raw.axis(*axis).unwrap().actual.as_ref().unwrap();
            let widened: Vec<i32> = match &direct {
                ColumnData::I32(values) => values.as_slice().to_vec(),
                ColumnData::I16(values) => {
                    values.as_slice().iter().map(|v| i32::from(*v)).collect()
                }
                other => panic!("{name}: a position stored as {other:?}"),
            };
            assert_eq!(through.values.as_slice(), widened, "{name} {axis:?}");
        }
    }
}

#[test]
fn the_width_a_stream_was_captured_in_is_there_where_the_version_records_it() {
    for name in ALL_BUT_THE_FIRST_FORM {
        let opened = build_log::open(miniature_path(name)).unwrap();
        let raw = first_recorded_laser(opened.source(), name).unwrap();
        for entry in &raw.axes {
            for stream in [entry.actual.as_ref(), entry.commanded.as_ref()]
                .into_iter()
                .flatten()
            {
                let bits = stream.captured.map(|width| width.bits);
                // V18 stores no parameters yet, so it has none to give: it is `None`, and not a guess (phase 1e adds them)
                if name == miniature::V18 {
                    assert_eq!(bits, None, "{name} {:?}", entry.axis);
                } else {
                    assert!(bits.is_some(), "{name} {:?}: no captured width", entry.axis);
                }
            }
        }
    }
}
