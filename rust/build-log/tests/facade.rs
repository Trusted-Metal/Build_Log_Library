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

//! The facade is the surface of a consumer, and nothing else is needed (IP-04 phase 4F, tasks T04.11 to T04.13; requirements BL-AR-03, BL-AR-08, BL-VA-06,
//! BL-VA-12 and BL-TV-02).
//!
//! These tests use the facade and the Model, as a consumer does. The mock version stands in for a real file until the first adapter lands.

#![cfg(feature = "hdf5")]

use std::fs;
use std::path::{Path, PathBuf};

use build_log::testing::{mock_registry, mount_for, write_mock_file, write_mock_group};
use build_log::{
    hdf5, library_versions, open, open_at, open_at_with, open_with, supported_versions,
    Availability, Capabilities, ChannelDType, ChannelKind, ColumnData, ColumnRange, ColumnRequest,
    Direction, ErrorKind, EventDataType, EventKind, EventPlace, EventRequest, Feature, FindingCode,
    GridInterpretation, GridRequest, GridRole, ImageRegion, ImageRequest, Item, ItemKind, LayerId,
    NumericType, Precision, ReadContext, TypedValues, CDM_VERSION, PACKAGE_VERSION,
};
use build_log_testkit::scan::code_of;
use build_log_testkit::{miniature, miniature_path};

// The consumer example is a module of this test, so that it runs here for the mock version and for a second one: it is written against the facade only.
#[allow(dead_code)]
#[path = "../examples/mock_consumer.rs"]
mod mock_consumer;

/// A temporary file, removed when the value is dropped. The label must be different in each test, because tests run side by side.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temp(label: &str) -> Temp {
    Temp(std::env::temp_dir().join(format!(
        "build-log-facade-{}-{label}.h5",
        std::process::id()
    )))
}

#[test]
fn the_facade_opens_the_mock_version_through_an_injected_registry() {
    let file = temp("opens");
    write_mock_file(&file.0, "9001", "a build", 4).expect("a mock file");
    let registry = mock_registry(&["9001"]).expect("the mock registers");

    let opened = open_with(&registry, &file.0).expect("the mock version opens");
    assert_eq!(opened.key().as_str(), "9001");
    assert_eq!(opened.adapter(), "mock");
    assert_eq!(*opened.capabilities(), Capabilities::new());
    let build = opened.source().build().expect("the metadata");
    assert_eq!(build.identity.build_id.as_deref(), Some("a build"));
    assert_eq!(build.layers_declared, Some(4));
    assert_eq!(opened.source().layers().expect("the layers").len(), 4);
    assert_eq!(opened.into_source().build().expect("the metadata"), build);

    // the same build from a group of a file the caller holds, at the root of it or nested at any depth
    let held = hdf5::File::open(&file.0).expect("the file opens");
    let mount = held.group(&mount_for("9001")).expect("the mount");
    let by_group = open_at_with(&registry, &mount).expect("a mount opens");
    assert_eq!(by_group.source().build().expect("the metadata"), build);
    let nested = temp("opens-nested");
    {
        let file = hdf5::File::create(&nested.0).expect("a new file");
        let deep = file
            .create_group("one")
            .and_then(|g| g.create_group("two"))
            .expect("nested groups");
        write_mock_group(&deep, "9001", "a build", 4).expect("a mock build");
    }
    let held = hdf5::File::open(&nested.0).expect("the file opens");
    let deep = held.group("one/two").expect("the nested mount");
    let by_depth = open_at_with(&registry, &deep).expect("a nested mount opens");
    assert_eq!(by_depth.source().build().expect("the metadata"), build);

    // the production registry holds the real versions only (V16 and V17 so far), and the mock is never in it
    assert_eq!(supported_versions(), ["16", "17"]);
    // `open` looks where the real versions keep their marker, and the mock keeps it elsewhere: the file is unversioned for the production registry
    match open(&file.0)
        .expect_err("no real version reads a mock file")
        .kind()
    {
        ErrorKind::Unversioned { .. } => {}
        other => panic!("expected Unversioned, got {other:?}"),
    }
    // `open_at` is handed the mock's own group, whose marker says 9001: a version that no real adapter reads, and the answer names what is supported
    match open_at(&mount)
        .expect_err("the version 9001 is not registered")
        .kind()
    {
        ErrorKind::UnsupportedVersion { found, supported } => {
            assert_eq!(found, "9001");
            assert_eq!(supported, &["16".to_string(), "17".to_string()]);
        }
        other => panic!("expected UnsupportedVersion, got {other:?}"),
    }
}

#[test]
fn the_facade_opens_the_gate_file_and_reports_schema_17() {
    // the first real file: tauri's current output, opened with nothing but the facade (IP-13 phase 13D)
    let opened =
        open(miniature_path(miniature::V17_TRIGGERED_2026_10_19)).expect("the gate file opens");
    let report = opened.report();
    assert_eq!(report.schema_version, "17");
    assert_eq!(report.adapter, "v17");
    assert_eq!(report.cdm_version, CDM_VERSION);
    assert_eq!(report.package_version, PACKAGE_VERSION);
    assert_eq!(opened.key().as_str(), "17");
    // what the library says V17 can do is what its reader returns so far: the metadata, the outcomes (13J), the images (13F), the events (13K), the samples of the lasers (13L), the columns of the events (6F), the regions of the frames (6G) and the correction grids (24B), and no feature beyond them
    assert_eq!(
        *opened.capabilities(),
        Capabilities::new()
            .with(Direction::Read, Feature::Outcomes)
            .with(Direction::Read, Feature::Images)
            .with(Direction::Read, Feature::Events)
            .with(Direction::Read, Feature::Samples)
            .with(Direction::Read, Feature::EventColumns)
            .with(Direction::Read, Feature::ImageRegions)
            .with(Direction::Read, Feature::CorrectionGrids)
    );

    // the build, as the Model's own types: its layers, its lasers in each layer, and the channels of each laser
    let source = opened.source();
    assert_eq!(
        source.build().expect("the metadata").layers_declared,
        Some(1)
    );
    assert_eq!(source.layers().expect("the layers"), [LayerId(1)]);
    let lasers = source
        .lasers_in_layer(LayerId(1))
        .expect("the lasers of the layer");
    assert_eq!(lasers.len(), 2);
    for laser in &lasers {
        assert_eq!(source.channels(laser).expect("the channels").len(), 8);
    }

    // a file of a version that has no adapter names what the library can read, and does not guess. The miniature of V16 said so until IP-12 phase 12C gave V16 its adapter, and V18 keeps its
    // marker on another mount, which no adapter looks at yet, so the file is one that has a marker of a version that nobody reads
    let unread = temp("no-adapter");
    {
        let file = hdf5::File::create(&unread.0).expect("a new file");
        let mount = file.create_group("Built_Part").expect("the mount");
        mount
            .new_attr::<i32>()
            .create("File_Version")
            .expect("the marker")
            .write_scalar(&19i32)
            .expect("the marker is written");
    }
    let other = open(&unread.0).expect_err("no adapter reads version 19");
    match other.kind() {
        ErrorKind::UnsupportedVersion { found, supported } => {
            assert_eq!(found, "19");
            assert_eq!(supported, &supported_versions());
        }
        kind => panic!("expected UnsupportedVersion, got {kind:?}"),
    }
}

#[test]
fn the_facade_opens_the_v16_miniature_and_reports_schema_16() {
    // the second real version (IP-12 phase 12C), opened with nothing but the facade
    let opened = open(miniature_path(miniature::V16)).expect("the V16 miniature opens");
    let report = opened.report();
    assert_eq!(report.schema_version, "16");
    assert_eq!(report.adapter, "v16");
    assert_eq!(opened.key().as_str(), "16");
    // what the library says V16 can do is what its reader returns: the metadata, the samples of the lasers and their correction grids, and no outcomes, events or images (decisions D12-9 and D24-11)
    assert_eq!(
        *opened.capabilities(),
        Capabilities::new()
            .with(Direction::Read, Feature::Samples)
            .with(Direction::Read, Feature::CorrectionGrids)
    );
    // the build level and the layers (the lasers are read in phase 12D)
    let source = opened.source();
    let build = source.build().expect("the metadata");
    assert_eq!(build.layers_declared, Some(2));
    assert_eq!(
        source.layers().expect("the layers"),
        [LayerId(1), LayerId(2)]
    );
}

#[test]
fn the_correction_grids_of_v17_and_v16_read_through_the_facade_alone() {
    // IP-24 phase 24B: a laser's grids are described in its parameters and their values are bulk behind `read_grid`, for both versions, with the facade's own types and no adapter. V17 keeps its grid and
    // its inverse in the optical train of the laser's number, `float64` of 257 by 257 by 2; V16 keeps one grid in the laser's own calibration, `int32` of 2 by 257 by 257. The model holds an element type
    // and a list of extents, and neither shape is its own.
    for (file, version, expected) in [
        (
            miniature::V17_TRIGGERED_2026_10_19,
            "17",
            vec![
                (
                    Some(GridRole::Forward),
                    NumericType::F64,
                    vec![257u64, 257, 2],
                ),
                (Some(GridRole::Inverse), NumericType::F64, vec![257, 257, 2]),
            ],
        ),
        (
            miniature::V16,
            "16",
            vec![(None, NumericType::I32, vec![2u64, 257, 257])],
        ),
    ] {
        let opened = open(miniature_path(file)).expect("the file opens");
        assert_eq!(opened.report().schema_version, version);
        assert!(
            opened
                .capabilities()
                .supports(Direction::Read, Feature::CorrectionGrids),
            "V{version} declares its grids"
        );
        let source = opened.source();
        let build = source.build().expect("the metadata");
        assert_eq!(build.lasers().len(), 2);
        for laser in build.lasers() {
            let parameters = laser.parameters.as_ref().expect("a snapshot");
            // the descriptors are in the metadata: the name the file spells, which grid the name says it is, the type and the extents, and that nothing is recorded of the meaning
            let described: Vec<_> = parameters
                .grids
                .iter()
                .map(|g| (g.role, g.stored_as, g.extents.as_slice().to_vec()))
                .collect();
            assert_eq!(described, expected, "V{version} {}", laser.key);
            for grid in &parameters.grids {
                assert_eq!(grid.interpretation, GridInterpretation::Unrecorded);
                // and the values come through the accessor: as many as the extents hold, in the type that the descriptor says
                let got = source
                    .read_grid(
                        &GridRequest::new(laser.key.clone(), grid.name.clone()),
                        &ReadContext::new(),
                    )
                    .expect("the grid");
                assert_eq!(got.extents, grid.extents);
                assert_eq!(got.len() as u64, grid.len());
                match (grid.stored_as, &got.values) {
                    (NumericType::F64, ColumnData::F64(_))
                    | (NumericType::I32, ColumnData::I32(_)) => {}
                    (stored, other) => {
                        panic!("V{version}: stored as {stored:?}, read as {other:?}")
                    }
                }
            }
            // a grid that the laser does not list is not there, and the error says which request it was
            let error = source
                .read_grid(
                    &GridRequest::new(laser.key.clone(), "Not_A_Grid"),
                    &ReadContext::new(),
                )
                .expect_err("not listed");
            assert!(
                matches!(error.kind(), ErrorKind::NotPresent { .. }),
                "{error}"
            );
        }
    }
}

#[test]
fn an_event_place_of_the_gate_file_reads_through_the_facade_alone() {
    // the events of the first real file (IP-06 phase 6F), asked for with the facade's own types: discovery says which series there are, and one request reads a place of one
    let opened =
        open(miniature_path(miniature::V17_TRIGGERED_2026_10_19)).expect("the gate file opens");
    assert!(opened
        .capabilities()
        .supports(Direction::Read, Feature::EventColumns));
    let source = opened.source();
    let build = source.build().expect("the metadata");
    let series = build
        .events
        .iter()
        .find(|s| s.kind == EventKind::Sensor && s.data_type == Some(EventDataType::Double))
        .expect("a series of numbers");
    let place = series.no_layer.as_ref().expect("recorded in the bucket");
    let asked = EventRequest::new(
        series.kind.clone(),
        series.path.clone(),
        EventPlace::NoLayer,
    );
    let columns = source
        .read_events(&asked, &ReadContext::new())
        .expect("the place");
    // the times and the text as stored, with as many of each as the metadata said, and the numbers beside the text
    assert_eq!(columns.len() as u64, place.records);
    assert!(columns.is_aligned());
    assert_eq!(
        columns.values.as_ref().expect("values").len(),
        columns.len()
    );
    let Some(TypedValues::Doubles { valid, .. }) = &columns.typed else {
        panic!(
            "a series that declares Double has numbers: {:?}",
            columns.typed
        );
    };
    assert!(valid.as_slice().iter().all(|v| *v));
    // a range of the records is the same records, and a place that was not recorded is `NotPresent`
    let part = source
        .read_events(
            &asked.clone().with_range(ColumnRange::Indices(2..5)),
            &ReadContext::new(),
        )
        .expect("a range");
    assert_eq!(part, columns.range(2..5).expect("a slice"));
    let missing = source
        .read_events(
            &EventRequest::new(
                series.kind.clone(),
                series.path.clone(),
                EventPlace::Layer(LayerId(7)),
            ),
            &ReadContext::new(),
        )
        .expect_err("no such place");
    assert!(matches!(missing.kind(), ErrorKind::NotPresent { .. }));
}

#[test]
fn availability_and_findings_through_the_facade_alone() {
    // the two reports of IP-07 (phases 7C and 7D), asked for with the facade's own types and no sample read: what a consumer sees of the special-layer file, which holds seven of the layers
    // it declares and has an idle laser in two of them
    let opened =
        open(miniature_path(miniature::V17_SPECIAL_LAYERS)).expect("the special-layer file opens");
    let source = opened.source();
    let build = source.build().expect("the metadata");
    // the findings: one note, and the counts say so
    let findings = source.validate().expect("the findings");
    assert_eq!(findings.findings.len(), 1);
    assert_eq!(findings.findings[0].code, FindingCode::LayerCountDiffers);
    assert_eq!(
        (
            findings.counts.notes,
            findings.counts.warnings,
            findings.counts.faults
        ),
        (1, 0, 0)
    );
    // the availability: every layer is present, every laser is recorded in every layer (an idle laser is recorded and empty), and the counts are of every item
    let availability = source.availability().expect("the availability");
    let layers = build.layers.len() as u64;
    assert_eq!(availability.counts_for(ItemKind::Layer).present, layers);
    assert_eq!(
        availability.counts_for(ItemKind::Laser).total(),
        layers * build.lasers().len() as u64
    );
    assert!(availability.exceptions().is_empty());
    // any item can be asked about: a laser in a layer is present, and a layer the file does not hold is not recorded
    let laser = build.lasers().first().expect("a laser").key.clone();
    let layer = build.layers.ids().next().expect("a layer");
    assert!(matches!(
        availability.status(&Item::Laser { layer, laser }),
        Availability::Present
    ));
    assert!(matches!(
        availability.status(&Item::Layer(LayerId(999_999))),
        Availability::NotRecorded
    ));
    // the capabilities and the availability say the same thing: the version reads samples, and nothing is unsupported
    assert!(opened
        .capabilities()
        .supports(Direction::Read, Feature::Samples));
    assert_eq!(availability.counts().unsupported, 0);
    // asked again, it is the same report and not another one made
    assert!(std::sync::Arc::ptr_eq(
        &availability,
        &source.availability().expect("again")
    ));
}

#[test]
fn build_context_through_the_facade_alone() {
    // the machine, the starting height and the build plate of tauri's current output (IP-02 phase 2V), asked for with the facade's own types: the plate in three dimensions with their units, the
    // thickness and weight that the file wrote as 0 and that are not recorded, and the build's origins that say so
    let opened = open(miniature_path(miniature::V17_MOCK)).expect("the mock capture opens");
    let build = opened.source().build().expect("the metadata");
    let plate = &build.context.plate;
    assert_eq!(plate.x.as_ref().map(|q| q.value), Some(250.0));
    assert_eq!(
        plate.x.as_ref().map(|q| q.unit.spelling.as_deref()),
        Some(Some("mm"))
    );
    assert!(plate.dimension.is_none() && plate.thickness.is_none() && plate.weight.is_none());
    assert_eq!(build.context.recoat_direction.as_deref(), Some("X+"));
    assert_eq!(
        build
            .origins
            .get(&build_log::BuildContext::origin_name("plate")),
        Some(&build_log::Origin::Other(
            build_log::PLATE_AS_AXES.to_string()
        ))
    );
    assert_eq!(
        build
            .origins
            .get(&build_log::BuildContext::origin_name("plate.thickness")),
        Some(&build_log::Origin::PlaceholderDropped { raw: "0.0".into() })
    );
    // every value by its name, as a consumer lists them, without knowing what a file calls any of them
    let names: Vec<String> = build.context.values().into_iter().map(|(n, _)| n).collect();
    assert!(
        names.contains(&"machine_serial".to_string()) && names.contains(&"plate.x".to_string())
    );
    // a file of the other vocabulary says its own, and has none of the first's values
    let older = open(miniature_path(miniature::V17_OCT15)).expect("the 2026-10-15 file opens");
    let older = older.source().build().expect("the metadata");
    assert_eq!(
        older.context.plate.dimension.as_ref().map(|q| q.value),
        Some(280.0)
    );
    assert!(older.context.plate.x.is_none());
}

#[test]
fn a_frame_region_of_the_images_file_reads_through_the_facade_alone() {
    // the camera frames of a real file (IP-06 phase 6G), asked for with the facade's own types: discovery says which image channel there is, its format and its layers, and one request reads a rectangle
    let opened =
        open(miniature_path(miniature::V17_2026_08_18_IMAGES)).expect("the images file opens");
    assert!(opened
        .capabilities()
        .supports(Direction::Read, Feature::ImageRegions));
    let source = opened.source();
    let build = source.build().expect("the metadata");
    let channel = build
        .sensors
        .iter()
        .find(|c| c.kind == ChannelKind::Image)
        .expect("an image channel");
    let ChannelDType::Image(format) = &channel.dtype else {
        panic!("an image channel has a frame format: {:?}", channel.dtype);
    };
    let layer = channel.presence.ids().next().expect("a layer with a frame");
    let asked = ImageRequest::new(layer, channel.key.clone());
    let whole = source
        .read_image(&asked, &ReadContext::new())
        .expect("the whole frame");
    // the frame is as big as the format says, and a region is the same rectangle of it
    assert_eq!(
        whole.region,
        ImageRegion::whole(format.rows, format.columns)
    );
    assert_eq!(whole.pixels.len() as u64, format.rows * format.columns);
    let wanted = ImageRegion::new(
        format.rows / 4..format.rows / 2,
        format.columns / 8..format.columns / 2,
    );
    let part = source
        .read_image(
            &asked.clone().with_region(wanted.clone()),
            &ReadContext::new(),
        )
        .expect("a region");
    assert_eq!(part, whole.crop(&wanted).expect("a crop"));
    // a region past the frame says its dimensions, and a layer that has no frame is `NotPresent`
    let past = source
        .read_image(
            &asked.with_region(ImageRegion::new(0..format.rows + 1, 0..1)),
            &ReadContext::new(),
        )
        .expect_err("outside the frame");
    assert!(matches!(past.kind(), ErrorKind::InvalidIndex { .. }));
    assert!(
        past.to_string().contains(&format!(
            "{} rows by {} columns",
            format.rows, format.columns
        )),
        "{past}"
    );
    let missing = source
        .read_image(
            &ImageRequest::new(LayerId(99), channel.key.clone()),
            &ReadContext::new(),
        )
        .expect_err("no such layer");
    assert!(matches!(missing.kind(), ErrorKind::NotPresent { .. }));
}

#[test]
fn a_column_of_the_gate_file_reads_through_the_facade_alone() {
    // the samples of the first real file (IP-13 phase 13L), asked for with the facade's own types: discovery says which channel, and one request reads it
    let opened =
        open(miniature_path(miniature::V17_TRIGGERED_2026_10_19)).expect("the gate file opens");
    let source = opened.source();
    let laser = source
        .lasers_in_layer(LayerId(1))
        .expect("the lasers of the layer")
        .remove(0);
    let channels = source.channels(&laser).expect("the channels");
    let power = channels
        .iter()
        .find(|channel| channel.kind == ChannelKind::LaserPower)
        .expect("the laser has a power channel");
    let asked = ColumnRequest::new(LayerId(1), Some(laser), power.key.clone());
    let context = ReadContext::new();

    // the whole column, as stored: the power is a `float32`
    let whole = source.read(&asked, &context).expect("the whole column");
    assert!(matches!(whole, ColumnData::F32(_)));
    assert_eq!(whole.len(), 25_000);
    // a range is the same values, and shares the buffer's type; at another precision it is converted
    let range = ColumnRange::Indices(9_990..10_010);
    let part = source
        .read(&asked.clone().with_range(range.clone()), &context)
        .expect("a range");
    assert_eq!(part, whole.slice(9_990..10_010).expect("a slice"));
    let doubles = source
        .read(
            &asked.with_range(range).with_precision(Precision::F64),
            &context,
        )
        .expect("a range as f64");
    assert!(matches!(doubles, ColumnData::F64(_)) && doubles.len() == 20);
}

#[test]
fn one_call_reports_the_three_versions_and_the_adapter() {
    let file = temp("reports");
    write_mock_file(&file.0, "9001", "a build", 1).expect("a mock file");
    let registry = mock_registry(&["9001"]).expect("the mock registers");
    let report = open_with(&registry, &file.0).expect("opens").report();
    assert_eq!(report.schema_version, "9001");
    assert_eq!(report.cdm_version, CDM_VERSION);
    assert_eq!(report.package_version, PACKAGE_VERSION);
    assert_eq!(report.adapter, "mock");
    let text = report.to_string();
    for part in ["9001", CDM_VERSION, PACKAGE_VERSION, "mock"] {
        assert!(text.contains(part), "the report {text:?} lacks {part:?}");
    }
    // the package version is this package's, as the workspace sets it
    assert_eq!(PACKAGE_VERSION, env!("CARGO_PKG_VERSION"));

    // and without a file: the library's own two numbers and what it can open
    let library = library_versions();
    assert_eq!(library.cdm_version, CDM_VERSION);
    assert_eq!(library.package_version, PACKAGE_VERSION);
    assert_eq!(library.supported_versions, supported_versions());
}

// ---------------------------------------------------------------- the facade is the only surface

/// What in a consumer's code reaches past the facade: a path through the IO crate, an adapter, the dispatch core or an adapter's own types. Comments and
/// strings are not code.
fn internals_touched(file: &str, text: &str) -> Vec<String> {
    const INTERNALS: [&str; 5] = [
        "build_log_io",
        "adapters",
        "dispatch",
        "AdapterSet",
        "MarkerPlace",
    ];
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (n, line) in code_of(text, false).lines().enumerate() {
        for name in INTERNALS {
            let touched = line.match_indices(name).any(|(at, _)| {
                !line[..at].chars().next_back().is_some_and(is_ident)
                    && !line[at + name.len()..].chars().next().is_some_and(is_ident)
            });
            if touched {
                found.push(format!("{file}:{}: reaches `{name}`", n + 1));
            }
        }
    }
    found
}

/// What in the facade's own source re-exports more than the contract: an adapter, a whole crate of the IO layer, or more of the dispatch core than the two
/// types that a consumer names.
fn reexports_too_much(file: &str, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for statement in code_of(text, false).split(';') {
        if !statement.contains("pub use") {
            continue;
        }
        let statement = statement.split_whitespace().collect::<Vec<_>>().join(" ");
        if statement.contains("adapters") {
            found.push(format!("{file}: re-exports an adapter: `{statement}`"));
        }
        if statement.contains("build_log_io as") || statement.contains("build_log_io::*") {
            found.push(format!(
                "{file}: re-exports the whole IO crate: `{statement}`"
            ));
        }
        if let Some((_, after)) = statement.split_once("dispatch::") {
            let names: Vec<&str> = after
                .split(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | ','))
                .filter(|n| !n.is_empty())
                .collect();
            if names
                .iter()
                .any(|n| !["Registry", "VersionKey"].contains(n))
            {
                found.push(format!(
                    "{file}: re-exports more of the dispatch core than Registry and VersionKey: `{statement}`"
                ));
            }
        }
    }
    found
}

fn sources_in(dir: &Path) -> Vec<(String, String)> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{} is not readable: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            (name, fs::read_to_string(&p).expect("a readable source"))
        })
        .collect()
}

#[test]
fn public_api_never_touches_adapter_internals() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // the code of a consumer: the example, and the tests that stand in for one
    let mut consumer = sources_in(&root.join("examples"));
    consumer.push((
        "tests/facade.rs".to_string(),
        fs::read_to_string(root.join("tests").join("facade.rs")).expect("this file"),
    ));
    assert!(
        consumer.iter().any(|(name, _)| name == "mock_consumer.rs"),
        "the guard did not find the consumer example"
    );
    let mut found = Vec::new();
    for (name, text) in &consumer {
        found.extend(internals_touched(name, text));
    }
    // and the facade's own source re-exports nothing of the adapters
    let own = sources_in(&root.join("src"));
    for expected in ["lib.rs", "open.rs", "testing.rs"] {
        assert!(
            own.iter().any(|(n, _)| n == expected),
            "the guard did not find src/{expected}"
        );
    }
    for (name, text) in &own {
        found.extend(reexports_too_much(name, text));
    }
    assert!(
        found.is_empty(),
        "the facade is not the only surface:\n{}",
        found.join("\n")
    );

    // the guards fail on code made to break them
    let breaking = [
        "use build_log_io::dispatch::open;",
        "let set = build_log::io::adapters::mock::adapter_set();",
        "fn f(set: AdapterSet) {}",
        "let place = MarkerPlace::new(\"a\", \"b\");",
    ];
    for source in breaking {
        assert!(
            !internals_touched("made_to_break.rs", source).is_empty(),
            "not rejected: {source:?}"
        );
    }
    let clean = [
        "// a consumer does not use build_log_io::dispatch or adapters\nfn f() {}",
        "let name = \"adapters\"; let dispatched = 1; let my_adapters = 2;",
    ];
    for source in clean {
        assert_eq!(
            internals_touched("clean.rs", source),
            Vec::<String>::new(),
            "rejected: {source:?}"
        );
    }
    let breaking = [
        "pub use build_log_io::adapters::mock;",
        "pub use build_log_io::adapters::{mock, AdapterSet};",
        "pub use build_log_io as io;",
        "pub use build_log_io::dispatch::{open, Registry};",
        "pub use build_log_io::dispatch::*;",
    ];
    for source in breaking {
        assert!(
            !reexports_too_much("made_to_break.rs", source).is_empty(),
            "not rejected: {source:?}"
        );
    }
    let clean = [
        "pub use build_log_io::dispatch::{Registry, VersionKey};",
        "pub use build_log_io::binding as hdf5;",
        "pub use build_log_model::*;",
        "pub mod io {\n    pub use build_log_io::{check_libhdf5, LIBHDF5_MINIMUM};\n}",
        "use build_log_io::adapters::mock;",
    ];
    for source in clean {
        assert_eq!(
            reexports_too_much("clean.rs", source),
            Vec::<String>::new(),
            "rejected: {source:?}"
        );
    }
}

#[test]
fn a_consumer_needs_no_change_for_a_new_version() {
    // the same two functions of the example, for a version that exists and for one that does not exist until the test injects it
    let registry = mock_registry(&["9001", "9002"]).expect("two mock versions register");
    let mut described = Vec::new();
    for key in ["9001", "9002"] {
        let file = temp(&format!("consumer-{key}"));
        write_mock_file(&file.0, key, "a build", 3).expect("a mock file");
        described.push(mock_consumer::run(&registry, &file.0).expect("the consumer describes it"));
    }
    assert!(
        described[0].contains("schema 9001") && described[0].contains("adapter mock"),
        "{}",
        described[0]
    );
    assert!(
        described[1].contains("schema 9002") && described[1].contains("adapter mock-9002"),
        "{}",
        described[1]
    );
    for text in &described {
        assert!(text.contains("build a build with 3 layers"), "{text}");
    }

    // and nothing in the consumer's code before `main` names a version: the version is data in the report
    let example = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join("mock_consumer.rs"),
    )
    .expect("the example");
    let consumer = example
        .split("fn main")
        .next()
        .expect("the part before main");
    let code = code_of(consumer, true);
    assert!(
        !code.contains("9001") && !code.contains("9002"),
        "the consumer's code names a version:\n{code}"
    );

    // a version the registry does not know is refused, whatever the consumer is
    let file = temp("consumer-unknown");
    write_mock_file(&file.0, "9003", "a build", 1).expect("a mock file");
    let error = mock_consumer::run(&registry, &file.0).expect_err("9003 is not registered");
    assert!(
        matches!(
            error.kind(),
            ErrorKind::Unversioned { .. } | ErrorKind::UnsupportedVersion { .. }
        ),
        "{error:?}"
    );
}

// ---------------------------------------------------------------- the exit checklist (plan IP-04, section 7)

/// Each criterion of the exit checklist, with the tests that show it and where they are (from the `rust` folder). A test that was deleted or renamed makes the
/// checklist fail here, so a criterion cannot go unproven without anyone noticing. Whether they pass is the workspace's `cargo test` (criterion 1, with clippy,
/// the format check and the `wasm32` build of the Model, which CI runs).
const CHECKLIST: [(&str, &str, &[&str]); 8] = [
    (
        "2: the marker reads as a scalar and as an array of one, and one that cannot be a version is corrupt",
        "io/tests/marker.rs",
        &["a_marker_stored_as_a_scalar_or_an_array_of_one_gives_the_same_key", "a_marker_that_cannot_be_a_version_is_corrupt"],
    ),
    (
        "3: the registry rejects, dispatches, lists, refuses a duplicate and requires every surface",
        "io/tests/registry.rs",
        &[
            "open_registry_rejects_unregistered_version",
            "supported_versions_reflects_production_registry",
            "a_duplicate_key_is_refused",
            "every_registered_version_supplies_every_surface_or_declares_it_unsupported",
            "a_surface_cannot_be_left_undeclared",
        ],
    ),
    (
        "3: it dispatches through an injected adapter",
        "io/tests/dispatch.rs",
        &["open_registry_dispatches_via_injected_test_file"],
    ),
    (
        "4: no marker is Unversioned, a version without a writer refuses create, open preserves the version, two markers are refused",
        "io/tests/dispatch.rs",
        &["unversioned_file_returns_typed_outcome", "open_preserves_the_on_disk_version", "two_markers_on_two_mounts_are_refused"],
    ),
    (
        "4: a version without a writer answers create with UnsupportedInVersion",
        "io/tests/registry.rs",
        &["a_version_without_a_writer_answers_create_with_unsupported_in_version"],
    ),
    (
        "5: a mount nested at any depth gives the same build as a standalone file",
        "io/tests/dispatch.rs",
        &["group_attached_mode_matches_standalone_file_mode"],
    ),
    (
        "6: the isolation guards, and a second fake version touches nothing but its own code",
        "io/tests/adapter_isolation.rs",
        &[
            "adapter_does_not_reference_other_versions",
            "the_guard_rejects_an_adapter_made_to_break_it",
            "every_adapter_folder_is_registered_exactly_once",
        ],
    ),
    (
        "6: adding a version, and the dispatcher knows no layout name",
        "io/tests/adding_a_version.rs",
        &["adding_a_version_touches_only_its_own_adapter"],
    ),
];

#[test]
fn ip04_exit_checklist_holds() {
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the rust folder");
    let mut missing = Vec::new();
    for (criterion, file, tests) in CHECKLIST {
        let text = fs::read_to_string(rust.join(file))
            .unwrap_or_else(|e| panic!("{file} is not readable: {e}"));
        for test in tests {
            if !text.contains(&format!("fn {test}()")) {
                missing.push(format!("criterion {criterion}: `{test}` is not in {file}"));
            }
        }
    }
    // the dispatcher's layout-name guard lives with the primitives' (one file, two guards)
    let guard = fs::read_to_string(rust.join("io/tests/primitives_layout_guard.rs"))
        .expect("the layout guard");
    if !guard.contains("fn the_dispatcher_holds_no_layout_names()") {
        missing.push("criterion 6: `the_dispatcher_holds_no_layout_names` is not in io/tests/primitives_layout_guard.rs".to_string());
    }
    // criterion 7 is the tests of this file; criterion 8 is a fact that can be read off the facade: no real version yet, and no mock in production
    for test in [
        "the_facade_opens_the_mock_version_through_an_injected_registry",
        "one_call_reports_the_three_versions_and_the_adapter",
        "public_api_never_touches_adapter_internals",
        "a_consumer_needs_no_change_for_a_new_version",
    ] {
        let this = fs::read_to_string(rust.join("build-log/tests/facade.rs")).expect("this file");
        if !this.contains(&format!("fn {test}()")) {
            missing.push(format!(
                "criterion 7: `{test}` is not in build-log/tests/facade.rs"
            ));
        }
    }
    assert!(
        missing.is_empty(),
        "the exit checklist of IP-04 does not hold:\n{}",
        missing.join("\n")
    );

    // 8: the production registry holds only real versions (V17 so far) and the mock is registered only by injection
    assert!(
        supported_versions().iter().all(|v| !v.starts_with("90")),
        "the mock is in the production registry: {:?}",
        supported_versions()
    );
    let registry = mock_registry(&["9001"]).expect("the mock registers by injection");
    assert_eq!(registry.supported_versions(), ["9001"]);
}
