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

//! The version-neutral writer through the facade (phase 2 of `docs/raw-contract-and-conversion.md`): a build read from one version is written as another, with nothing of either named but
//! its key, and what is read back is what was read.

use std::fs;
use std::path::PathBuf;

use build_log::testing::{miniature, miniature_path};
use build_log::{
    create, open, AxisBlock, AxisSpec, BuildSpec, CorrectionSpec, ErrorKind, FinishSpec, LaserSpec,
    LayerEnd, LayerWindow, RawBlock, RawLaser, ReadContext, StreamSpec, WriteMember, WriteOptions,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("build-log-neutral-{}-{label}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What a version holds of a build, as a conversion would read it: the description, and the raw laser of each layer that has samples.
struct Read {
    spec: BuildSpec,
    layers: Vec<(u32, Vec<RawLaser>)>,
}

fn read(name: &str, layers: usize) -> Read {
    let opened = open(miniature_path(name)).unwrap();
    let source = opened.source();
    let build = source.build().unwrap();
    let context = ReadContext::new();
    let mut spec = BuildSpec::new(build.identity.clone(), 1e-5);
    spec.software_name = "ClearBox Capture".into();
    spec.software_version = "1.0.0".into();
    let mut kept = Vec::new();
    for layer in source.layers().unwrap().into_iter().take(layers) {
        let mut lasers = Vec::new();
        for laser in source.lasers_in_layer(layer).unwrap() {
            let raw = source.read_raw_laser(layer, &laser, &context).unwrap();
            if !raw.axes.is_empty() {
                lasers.push(raw);
            }
        }
        kept.push((layer.0, lasers));
    }
    // the first layer's raw laser says which axes a laser has, and how each stream was captured
    for laser in build.lasers() {
        let Some(first) = kept
            .iter()
            .flat_map(|(_, l)| l)
            .find(|raw| raw.laser == laser.key)
        else {
            continue;
        };
        let axes = first
            .axes
            .iter()
            .map(|a| {
                let mut axis = AxisSpec::new(a.axis);
                axis.actual = a.actual.as_ref().map(|s| StreamSpec::new(s.captured));
                axis.commanded = a.commanded.as_ref().map(|s| StreamSpec::new(s.captured));
                axis.smoothing = a.smoothing.clone();
                axis
            })
            .collect();
        let mut spec_laser = LaserSpec::new(laser.key.clone(), axes);
        spec_laser.parameters = laser.parameters.clone().unwrap_or_default();
        // the inverse correction grid, as the reader gives it
        if let Some(grid) = spec_laser
            .parameters
            .grids
            .iter()
            .find(|g| g.role == Some(build_log::GridRole::Inverse))
        {
            let data = source
                .read_grid(
                    &build_log::GridRequest::new(laser.key.clone(), grid.name.clone()),
                    &context,
                )
                .unwrap();
            let mut corrections = CorrectionSpec::default();
            corrections.inverse = Some(data);
            spec_laser.corrections = Some(corrections);
        }
        spec.lasers.push(spec_laser);
    }
    Read { spec, layers: kept }
}

fn write(path: &std::path::Path, version: &str, read: &Read) -> build_log::WriteReport {
    let mut w = create(version, path, &read.spec, &WriteOptions::default()).unwrap();
    for (layer, lasers) in &read.layers {
        w.begin_layer(build_log::LayerId(*layer)).unwrap();
        let mut windows = Vec::new();
        for raw in lasers {
            let blocks = raw.blocks();
            let power = raw.power.as_ref().unwrap().values.as_slice();
            let state = raw.state.as_ref().unwrap().values.as_slice();
            w.append(&RawBlock::new(&raw.laser, &blocks, power, state))
                .unwrap();
            windows.push(LayerWindow::new(
                raw.laser.clone(),
                i64::from(*layer) * 1_000_000,
                i64::from(*layer) * 1_000_000 + power.len() as i64 * 10,
            ));
        }
        w.end_layer(
            &LayerEnd::new(build_log::LayerId(*layer), windows)
                .with_ended_utc(1_700_000_000_000_000),
        )
        .unwrap();
    }
    w.finish(true, &FinishSpec::default()).unwrap()
}

#[test]
fn a_v17_build_written_as_v18_reads_back_as_it_was_read() {
    let before = read(miniature::V17_MARCH, 2);
    assert!(before.layers.iter().any(|(_, l)| !l.is_empty()));
    let dir = TempDir::new("v17-to-v18");
    let path = dir.0.join("converted.lbl");
    let report = write(&path, "18", &before);
    assert_eq!(report.layers, 2);
    assert!(report.complete);
    // what V18 has no place for is named, with the laser, and not dropped silently
    assert!(
        report.not_written.iter().all(|n| n.starts_with("laser ")),
        "{:?}",
        report.not_written
    );
    assert!(
        !report
            .not_written
            .iter()
            .any(|n| n.contains("scanner.offset_x") || n.contains("optics.waist_major")),
        "a value that V18 stores was reported as not written: {:?}",
        report.not_written
    );

    let converted = open(&path).unwrap();
    let after = converted.source();
    let context = ReadContext::new();
    for (layer, lasers) in &before.layers {
        for raw in lasers {
            let back = after
                .read_raw_laser(build_log::LayerId(*layer), &raw.laser, &context)
                .unwrap();
            // the same axes, the same samples, the same width each stream was captured in, the same smoothing
            assert_eq!(back.axes.len(), raw.axes.len());
            for (a, b) in back.axes.iter().zip(&raw.axes) {
                assert_eq!(a.axis, b.axis);
                assert_eq!(a.actual, b.actual, "layer {layer} {:?} actual", a.axis);
                assert_eq!(
                    a.commanded, b.commanded,
                    "layer {layer} {:?} commanded",
                    a.axis
                );
                assert_eq!(a.smoothing, b.smoothing);
            }
            assert_eq!(back.power, raw.power);
            assert_eq!(back.state, raw.state);
        }
    }

    // the parameters V18 stores are the ones that were read
    let was = before.spec.lasers[0].parameters.clone();
    let build = after.build().unwrap();
    let now = build
        .laser(&before.spec.lasers[0].key)
        .unwrap()
        .parameters
        .clone()
        .unwrap();
    assert_eq!(now.scanner.offset_x, was.scanner.offset_x);
    assert_eq!(now.scanner.offset_z, was.scanner.offset_z);
    assert_eq!(now.optics.waist_major, was.optics.waist_major);
    assert_eq!(
        now.optics.rayleigh_length_major,
        was.optics.rayleigh_length_major
    );
    assert_eq!(
        now.optics.rayleigh_length_minor,
        was.optics.rayleigh_length_minor
    );
    assert_eq!(now.light_source.wavelength, was.light_source.wavelength);
    assert_eq!(
        now.scanner_card.actual_position_timing_offset,
        was.scanner_card.actual_position_timing_offset
    );
    assert_eq!(now.galvo_x.protocol, was.galvo_x.protocol);
    assert_eq!(
        now.galvo_x.actual_bit_resolution,
        was.galvo_x.actual_bit_resolution
    );
    assert_eq!(now.galvo_x.smoothing_kernel, was.galvo_x.smoothing_kernel);
    assert_eq!(
        now.galvo_x.smoothing_parameters,
        was.galvo_x.smoothing_parameters
    );
    assert_eq!(
        now.light_source.volts_to_watts,
        was.light_source.volts_to_watts
    );

    // the inverse grid is the same bits, NaNs included
    for laser in &before.spec.lasers {
        let Some(grid) = laser.corrections.as_ref().and_then(|c| c.inverse.as_ref()) else {
            continue;
        };
        let back = after
            .read_grid(
                &build_log::GridRequest::new(laser.key.clone(), "Inverse_Correction_Data"),
                &context,
            )
            .unwrap();
        let bits = |data: &build_log::GridData| match &data.values {
            build_log::ColumnData::F64(v) => {
                v.as_slice().iter().map(|x| x.to_bits()).collect::<Vec<_>>()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(back.extents, grid.extents);
        assert_eq!(bits(&back), bits(grid));
    }

    // the finished archive passes the done check: every member, the index and the content digest
    assert!(converted.check_done().is_ok());
}

#[test]
fn what_the_neutral_writer_cannot_do_is_refused_and_says_why() {
    let before = read(miniature::V17_MARCH, 1);
    let dir = TempDir::new("refusals");

    // a version with no writer, and one that is not registered
    for (version, kind) in [
        ("17", "unsupported in version"),
        ("99", "unsupported version"),
    ] {
        let error = create(
            version,
            dir.0.join("x.lbl"),
            &before.spec,
            &WriteOptions::default(),
        )
        .err()
        .unwrap_or_else(|| panic!("{version} made a writer"));
        let matched = match error.kind() {
            ErrorKind::UnsupportedInVersion { .. } => "unsupported in version",
            ErrorKind::UnsupportedVersion { .. } => "unsupported version",
            other => panic!("{other:?}"),
        };
        assert_eq!(matched, kind, "{version}");
    }

    // a block that does not match what the laser was described with
    let (layer, lasers) = &before.layers[0];
    let raw = &lasers[0];
    let mut w = create(
        "18",
        dir.0.join("y.lbl"),
        &before.spec,
        &WriteOptions::default(),
    )
    .unwrap();
    w.begin_layer(build_log::LayerId(*layer)).unwrap();
    let power = raw.power.as_ref().unwrap().values.as_slice();
    let state = raw.state.as_ref().unwrap().values.as_slice();
    let mut blocks = raw.blocks();
    let dropped = blocks.pop().unwrap();
    let error = w
        .append(&RawBlock::new(&raw.laser, &blocks, power, state))
        .unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::ValidationError { .. }),
        "{error}"
    );
    // and an axis given twice
    blocks.push(dropped);
    blocks.push(AxisBlock::new(
        blocks[0].axis,
        blocks[0].actual,
        blocks[0].commanded,
    ));
    let error = w
        .append(&RawBlock::new(&raw.laser, &blocks, power, state))
        .unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::ValidationError { .. }),
        "{error}"
    );

    // a name the archive keeps for itself cannot be attached
    let error = w
        .attach(&[WriteMember::bytes("build/build.json", b"{}".to_vec())])
        .unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::ValidationError { .. }),
        "{error}"
    );
}

#[test]
fn a_value_of_an_axis_that_is_not_written_is_reported_and_conflicting_protocols_are_refused() {
    use build_log::{Axis, GalvoProtocol};
    let before = read(miniature::V17_MARCH, 1);
    let dir = TempDir::new("axes");

    // an XY laser whose parameters still hold Z values: nothing is written for Z, and the values are named
    let mut spec = before.spec.clone();
    spec.lasers.truncate(1);
    spec.lasers[0].axes.retain(|a| a.axis != Axis::Z);
    spec.lasers[0].parameters.galvo_z.actual_bit_resolution = Some(20);
    spec.lasers[0].parameters.galvo_z.smoothing_parameters = Some(60.0);
    let w = create("18", dir.0.join("xy.lbl"), &spec, &WriteOptions::default()).unwrap();
    let named = |name: &str| {
        w.not_written()
            .iter()
            .any(|n| n == &format!("laser 1: {name}"))
    };
    assert!(
        named("galvo_z.actual_bit_resolution"),
        "{:?}",
        w.not_written()
    );
    assert!(named("galvo_z.smoothing_parameters"));
    // and what is written is not reported
    assert!(!named("galvo_x.actual_bit_resolution"));

    // two axes that name different protocols cannot be stored as one
    let mut spec = before.spec.clone();
    spec.lasers.truncate(1);
    spec.lasers[0].parameters.galvo_x.protocol = Some(GalvoProtocol::Sl2100);
    spec.lasers[0].parameters.galvo_y.protocol = Some(GalvoProtocol::Xy2100);
    let error = create("18", dir.0.join("p.lbl"), &spec, &WriteOptions::default())
        .err()
        .expect("conflicting protocols were written");
    assert!(
        matches!(error.kind(), ErrorKind::ValidationError { .. }),
        "{error}"
    );
    assert!(!dir.0.join("p.lbl").exists());
}
