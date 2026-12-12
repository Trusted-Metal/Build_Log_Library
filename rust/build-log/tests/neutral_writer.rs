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
fn a_grid_meaning_decided_from_the_forward_grid_is_recorded_read_back_and_used_by_the_query() {
    use build_log_processing::{LayerQuery, NormalizedReader, Profile};

    let source_path = miniature_path(miniature::V17_MARCH);
    let mut before = read(miniature::V17_MARCH, 2);
    // what a conversion does (decision Q9): Vision's rule on the forward grid, which V18 does not keep, while it is still at hand
    let opened = open(&source_path).unwrap();
    let mut decided = Vec::new();
    for laser in &mut before.spec.lasers {
        let p = &laser.parameters;
        let Some(forward) = p
            .grids
            .iter()
            .find(|g| g.role == Some(build_log::GridRole::Forward))
        else {
            continue;
        };
        let values = opened
            .source()
            .read_grid(
                &build_log::GridRequest::new(laser.key.clone(), forward.name.clone()),
                &ReadContext::new(),
            )
            .unwrap();
        let field = |q: &Option<build_log::Quantity>| q.as_ref().map_or(400.0, |q| q.value);
        let bits = p
            .galvo_x
            .actual_bit_resolution
            .and_then(|b| u32::try_from(b).ok())
            .unwrap_or(20);
        let meaning = build_log::GridMeaning::guess_like_vision(
            values.values.as_f64().unwrap(),
            field(&p.scanner.field_size_x),
            field(&p.scanner.field_size_y),
            bits,
        );
        laser.corrections.as_mut().unwrap().inverse_meaning = Some(meaning);
        decided.push((laser.key.clone(), meaning));
    }
    assert!(
        !decided.is_empty(),
        "the miniature's lasers have forward grids"
    );
    // the period as the profile reads V17's (a bare 10 is microseconds), so that only the grid's meaning differs between the two files
    let first = before.layers[0].0;
    before.spec.sample_period_s = NormalizedReader::new(opened.source(), Profile::vision())
        .layer(
            build_log::LayerId(first),
            &LayerQuery::new(),
            &ReadContext::new(),
        )
        .unwrap()
        .lasers[0]
        .period_s;
    let dir = TempDir::new("grid-meaning");
    let path = dir.0.join("converted.lbl");
    write(&path, "18", &before);

    // the V18 reader gives the meaning back, as it was decided
    let v18 = open(&path).unwrap();
    for (key, meaning) in &decided {
        assert!(
            matches!(meaning.nodes, build_log::GridNodes::GalvoCodes { .. }),
            "the miniature is in the bits convention"
        );
        let p = v18.source().laser_parameters(key).unwrap().unwrap();
        let inverse = p
            .grids
            .iter()
            .find(|g| g.role == Some(build_log::GridRole::Inverse))
            .unwrap();
        assert_eq!(
            inverse.interpretation,
            build_log::GridInterpretation::Recorded(*meaning)
        );
    }

    // the query takes the recorded meaning, and the positions are those of the V17 original, which it guessed from the forward grid
    let context = ReadContext::new();
    let from_v18 = NormalizedReader::new(v18.source(), Profile::vision());
    let from_v17 = NormalizedReader::new(opened.source(), Profile::vision());
    for (layer, _) in &before.layers {
        let a = from_v18
            .layer(build_log::LayerId(*layer), &LayerQuery::new(), &context)
            .unwrap();
        let b = from_v17
            .layer(build_log::LayerId(*layer), &LayerQuery::new(), &context)
            .unwrap();
        assert_eq!(a.lasers.len(), b.lasers.len());
        for (x, y) in a.lasers.iter().zip(&b.lasers) {
            assert!(
                x.provenance
                    .notes
                    .iter()
                    .any(|n| n.contains("as the file records it")),
                "{:?}",
                x.provenance.notes
            );
            assert!(!y
                .provenance
                .notes
                .iter()
                .any(|n| n.contains("as the file records it")));
            let bits = |xy: &Option<build_log_processing::PlateXy>| {
                xy.as_ref().map(|xy| {
                    let b = |v: &build_log::Shared<f32>| {
                        v.as_slice().iter().map(|f| f.to_bits()).collect::<Vec<_>>()
                    };
                    (b(&xy.x_mm), b(&xy.y_mm), xy.shift_s.to_bits())
                })
            };
            assert_eq!(
                bits(&x.commanded),
                bits(&y.commanded),
                "layer {layer} laser {}",
                x.laser.number
            );
            assert_eq!(
                bits(&x.actual),
                bits(&y.actual),
                "layer {layer} laser {}",
                x.laser.number
            );
        }
    }
}

#[test]
fn a_grid_recorded_in_the_millimetre_convention_is_not_served_and_the_query_says_why() {
    use build_log_processing::{CorrectionKind, LayerQuery, NormalizedReader, Profile};

    let mut before = read(miniature::V17_MARCH, 1);
    let given = build_log::GridMeaning::new(
        build_log::GridNodes::FieldMm,
        build_log::GridValues::DisplacementMm,
    );
    for laser in &mut before.spec.lasers {
        if let Some(c) = laser.corrections.as_mut() {
            c.inverse_meaning = Some(given);
        }
    }
    let dir = TempDir::new("grid-meaning-mm");
    let path = dir.0.join("mm.lbl");
    write(&path, "18", &before);
    let v18 = open(&path).unwrap();
    let layer = build_log::LayerId(before.layers[0].0);
    let artifact = NormalizedReader::new(v18.source(), Profile::vision())
        .layer(layer, &LayerQuery::new(), &ReadContext::new())
        .unwrap();
    assert!(!artifact.lasers.is_empty());
    for l in &artifact.lasers {
        assert_eq!(l.provenance.correction, Some(CorrectionKind::Identity));
        assert!(
            l.provenance
                .notes
                .iter()
                .any(|n| n.contains("records the grid in the millimetre convention")),
            "{:?}",
            l.provenance.notes
        );
    }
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

    // the overview carries the same calibration as the whole build: processing reads a laser's parameters from it, and a V18 overview without them would leave every V18 build uncalibrated
    let overview = after.overview().unwrap();
    for laser in &before.spec.lasers {
        let in_overview = overview
            .lasers
            .iter()
            .find(|l| l.key == laser.key)
            .and_then(|l| l.parameters.as_ref())
            .expect("the overview names the laser's parameters");
        let in_build = build
            .laser(&laser.key)
            .unwrap()
            .parameters
            .as_ref()
            .unwrap();
        assert_eq!(in_overview, in_build);
        assert!(in_overview.scanner.offset_x.is_some());
    }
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

#[test]
fn what_cannot_be_written_as_it_was_given_is_refused_and_not_changed() {
    let before = read(miniature::V17_MARCH, 1);
    let dir = TempDir::new("given");
    let refused = |spec: &BuildSpec, why: &str| {
        let path = dir.0.join(format!("{}.lbl", why.replace(' ', "_")));
        let error = create("18", &path, spec, &WriteOptions::default())
            .err()
            .unwrap_or_else(|| panic!("{why}: it was written"));
        assert!(
            matches!(error.kind(), ErrorKind::ValidationError { .. }),
            "{why}: {error}"
        );
        assert!(!path.exists(), "{why}: a file was made");
    };
    // a part count that does not fit is not written as 0
    let mut spec = before.spec.clone();
    spec.identity.part_count = Some(i64::from(i32::MAX) + 1);
    refused(&spec, "a part count outside i32");
    // a width that stands in for one the spec does not give must be a width
    for bits in [-1i64, 0, 33, 256] {
        let mut spec = before.spec.clone();
        spec.lasers[0].axes[0].actual = Some(StreamSpec::new(None));
        spec.lasers[0].parameters.galvo_x.actual_bit_resolution = Some(bits);
        refused(&spec, &format!("a fallback bit resolution of {bits}"));
    }
    // a sample period or a thickness that JSON cannot hold
    let mut spec = before.spec.clone();
    spec.sample_period_s = f64::NAN;
    refused(&spec, "a NaN sample period");
}

#[test]
fn a_block_that_repeats_an_axis_is_refused_even_when_one_of_its_entries_has_no_samples() {
    let before = read(miniature::V17_MARCH, 1);
    let dir = TempDir::new("repeat");
    // the first laser records only the actual stream of X
    let mut spec = before.spec.clone();
    spec.lasers.truncate(1);
    spec.lasers[0].axes = vec![{
        let mut x = AxisSpec::new(build_log::Axis::X);
        x.actual = Some(StreamSpec::default());
        x
    }];
    let laser = spec.lasers[0].key.clone();
    let mut w = create("18", dir.0.join("r.lbl"), &spec, &WriteOptions::default()).unwrap();
    w.begin_layer(build_log::LayerId(1)).unwrap();
    let samples = [1, 2, 3];
    // commanded samples the laser does not record, then the actual ones: the second entry must not erase the first before it is checked
    let blocks = [
        AxisBlock::new(build_log::Axis::X, None, Some(&samples)),
        AxisBlock::new(build_log::Axis::X, Some(&samples), None),
    ];
    let error = w
        .append(&RawBlock::new(&laser, &blocks, &[0.0; 3], &[1; 3]))
        .unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::ValidationError { .. }),
        "{error}"
    );
}

/// A source that counts how often the whole build's metadata is asked for, and answers everything else from the source it wraps.
struct Counting<'a> {
    inner: &'a dyn build_log::BuildSource,
    builds: std::sync::atomic::AtomicUsize,
}

impl build_log::ColumnSource for Counting<'_> {
    fn read(
        &self,
        request: &build_log::ColumnRequest,
        context: &ReadContext,
    ) -> Result<build_log::ColumnData, build_log::Error> {
        self.inner.read(request, context)
    }
}

impl build_log::BuildSource for Counting<'_> {
    fn build(&self) -> Result<std::sync::Arc<build_log::BuildMeta>, build_log::Error> {
        self.builds
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.build()
    }

    fn revision(&self) -> Result<build_log::Revision, build_log::Error> {
        self.inner.revision()
    }

    fn layer_meta(
        &self,
        layer: build_log::LayerId,
    ) -> Result<std::sync::Arc<build_log::LayerDetail>, build_log::Error> {
        self.inner.layer_meta(layer)
    }

    fn laser_parameters(
        &self,
        laser: &build_log::LaserKey,
    ) -> Result<Option<build_log::LaserParameters>, build_log::Error> {
        self.inner.laser_parameters(laser)
    }
}

#[test]
fn reading_one_laser_of_a_v18_file_does_not_walk_the_whole_build() {
    let before = read(miniature::V17_MARCH, 2);
    let dir = TempDir::new("walk");
    let path = dir.0.join("w.lbl");
    write(&path, "18", &before);
    let opened = open(&path).unwrap();
    let counting = Counting {
        inner: opened.source(),
        builds: Default::default(),
    };
    let (layer, lasers) = &before.layers[1];
    let key = &lasers[0].laser;
    let context = ReadContext::new();
    let raw =
        build_log::read_raw_laser(&counting, build_log::LayerId(*layer), key, &context).unwrap();
    assert_eq!(
        counting.builds.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a raw read asked for the whole build's metadata"
    );
    // and it is the same raw laser as the source's own method gives
    let direct = opened
        .source()
        .read_raw_laser(build_log::LayerId(*layer), key, &context)
        .unwrap();
    assert_eq!(raw, direct);
    assert!(raw.axes.iter().all(|a| a.actual.is_some()));
    // the calibration came with it: the width each stream was captured in
    assert!(raw.axes[0].actual.as_ref().unwrap().captured.is_some());
}
