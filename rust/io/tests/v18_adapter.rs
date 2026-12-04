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

//! The V18 adapter, written and read back: a build written by the V18 writer into a working file, sealed into an `.lbl` archive and opened through the registry, with every
//! value compared to what was written. **The writer and the reader are both ours**, so this checks that they agree and that the laser data survives the delta coding, the sensors
//! survive the sort, and a record's label (not its time) decides which layer it belongs to. What the file holds is checked with a stock HDF5 open, so that the layout is the one
//! that the format notes describe and holds nothing else.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_io::adapters::v18::write::{
    Attr, BuildInfo, BuildWriter, Calibration, CorrectionSet, LaserBlock, LaserInfo, LaserWindow,
    Options, PositionChannels, PowerCalibration, RecordValue, SensorRecord,
};
use build_log_io::container::{append_members, seal, AppendOptions, MemberSource, SealOptions};
use build_log_io::dispatch::{open, production};
use build_log_model::{
    BuildSource, ChannelKey, ColumnRange, ColumnRequest, ErrorKind, EventKind, EventPlace,
    EventRequest, LaserKey, LayerId, Outcome, ReadContext, TimeValue,
};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-io-v18-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("a temporary folder");
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Laser 1 has three axes; laser 2 has an f-theta lens and so only X and Y.
fn channels_of(number: u32) -> PositionChannels {
    if number == 2 {
        PositionChannels::XY
    } else {
        PositionChannels::XYZ
    }
}

fn laser_info(number: u32) -> LaserInfo {
    LaserInfo {
        number,
        channels: channels_of(number),
        attributes: vec![
            ("Actual_Bit_Resolution".to_string(), Attr::Int(20)),
            ("Wavelength".to_string(), Attr::Float(1070.0)),
            ("Wavelength_units".to_string(), Attr::Text("nm".to_string())),
        ],
        corrections: Some(CorrectionSet {
            file: vec![1, 2, 3, 4, 5],
            file_attributes: vec![("document_name".to_string(), Attr::Text("a.fc3".to_string()))],
            inverse: vec![0.5; 3 * 3 * 2],
            inverse_shape: [3, 3, 2],
            power: Some(PowerCalibration {
                attributes: vec![(
                    "Algorithm_Type".to_string(),
                    Attr::Text("LINEAR".to_string()),
                )],
                constants: vec![("a".to_string(), 2.0), ("b".to_string(), 0.1)],
            }),
        }),
    }
}

fn info() -> BuildInfo {
    BuildInfo {
        build_id: "B-18".into(),
        date: "2026-05-01".into(),
        username: "tester".into(),
        alloy: "AlSi10Mg".into(),
        project_id: "P-1".into(),
        number_of_parts: 4,
        layer_thickness: 0.03,
        layer_thickness_units: "mm".into(),
        source_mcf_name: "machine.mcf".into(),
        source_mcf_hash: "abc123".into(),
        software_name: "ClearBox Capture".into(),
        software_version: "1.0.0".into(),
        sample_period_s: 1e-5,
        lasers: vec![laser_info(1), laser_info(2)],
    }
}

/// The samples of a laser in a layer: jumps as well as slopes, so that the delta coding is exercised.
fn positions(laser: u32, layer: u32, n: usize) -> [Vec<i32>; 6] {
    std::array::from_fn(|k| {
        (0..n)
            .map(|i| {
                let slope = (i as i32 * 37) % 1_000_000 - 500_000;
                let jump = if i % 997 == 0 { 400_000 } else { 0 };
                slope + jump + (laser as i32) * 1_000 + layer as i32 * 7 + k as i32 * 3
            })
            .collect()
    })
}

fn power(n: usize) -> Vec<f32> {
    (0..n).map(|i| (i % 100) as f32 * 0.5).collect()
}

fn state(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 3) as u8).collect()
}

const LAYER_SAMPLES: [(u32, usize); 3] = [(1, 25_000), (2, 10_000), (3, 7)];

fn record<'a>(sensor: &'a str, layer: u32, ts: u64, value: RecordValue<'a>) -> SensorRecord<'a> {
    SensorRecord {
        sensor,
        layer,
        source_ts_ns: ts,
        value,
    }
}

/// Writes the whole build and seals it; returns the archive.
fn write_build(dir: &Dir, options: Options, complete: bool) -> PathBuf {
    write_build_tampered(dir, options, complete, &|_| {})
}

/// [`write_build`], with `tamper` given the finished working file before it is sealed: a way to make the file another tool, or damage, could have made.
fn write_build_tampered(
    dir: &Dir,
    options: Options,
    complete: bool,
    tamper: &dyn Fn(&hdf5::File),
) -> PathBuf {
    let path = dir.0.join("build.lbl");
    let mut writer = BuildWriter::create(&path, &info(), options).expect("a writer");
    for (layer, n) in LAYER_SAMPLES {
        writer.begin_layer(layer).expect("a layer");
        for laser in [1, 2] {
            let p = positions(laser, layer, n);
            let (pw, st) = (power(n), state(n));
            // uneven blocks, so that the chunk buffer is exercised
            let mut at = 0;
            while at < n {
                let end = (at + 4_099).min(n);
                writer
                    .append_laser(
                        laser,
                        &LaserBlock {
                            positions: std::array::from_fn(|k| {
                                channels_of(laser).has(k).then(|| &p[k][at..end])
                            }),
                            power: &pw[at..end],
                            state: &st[at..end],
                        },
                    )
                    .expect("a block");
                at = end;
            }
        }
        writer
            .end_layer(
                layer,
                layer as i64 * 1_000_000,
                layer as i64 * 1_000_000 + 999,
            )
            .expect("the layer ends");
        writer.flush().expect("a flush");
    }
    writer
        .declare_sensor(
            "Chamber_Temp_OPCUA",
            Calibration {
                output_units: "C".into(),
            },
        )
        .unwrap();
    // arrival order: a record of before the build, a late record that is out of order, a null, and a record labelled 1 that arrives among those of layer 2
    for r in [
        record("Chamber_Temp_OPCUA", 0, 100, RecordValue::F64(20.5)),
        record("Chamber_Temp_OPCUA", 1, 1000, RecordValue::F64(1.0)),
        record("Chamber_Temp_OPCUA", 1, 1001, RecordValue::F64(1.5)),
        record("Chamber_Temp_OPCUA", 2, 2000, RecordValue::F64(2.0)),
        record("Chamber_Temp_OPCUA", 1, 1500, RecordValue::F64(9.0)),
        record("Chamber_Temp_OPCUA", 2, 2001, RecordValue::Null),
        record("Chamber_Temp_OPCUA", 1, 2500, RecordValue::F64(7.0)),
        record("Chamber_Temp_OPCUA", 3, 3000, RecordValue::F64(3.0)),
        record("Door_Open_OPCUA", 1, 1200, RecordValue::Bool(true)),
        record("Door_Open_OPCUA", 2, 2200, RecordValue::Bool(false)),
        record(
            "Recipe_Name_OPCUA",
            1,
            1100,
            RecordValue::Str("Ti-6Al-4V ß"),
        ),
        record("Counter_OPCUA", 1, 1300, RecordValue::I64(-42)),
    ] {
        writer.record(&r).expect("a record");
    }
    let working = writer.finish(complete).expect("the build ends");
    {
        let file = hdf5::File::open_rw(&working).expect("the working file opens for the test");
        tamper(&file);
    }
    seal(
        &working,
        &SealOptions::new()
            .with_machine_config_at(
                "machine_configuration/machine_config.h5",
                MemberSource::Bytes(b"machine".to_vec()),
            )
            .with_schema_version(18),
    )
    .expect("the archive seals");
    working
}

fn laser(number: u32) -> LaserKey {
    LaserKey::new(format!("Laser_{number}"), number)
}

fn read_events(
    source: &dyn BuildSource,
    name: &str,
    place: EventPlace,
    range: Option<ColumnRange>,
) -> Result<(Vec<u64>, Vec<String>), build_log_model::Error> {
    let mut request = EventRequest::new(EventKind::Sensor, vec![name.to_string()], place);
    if let Some(range) = range {
        request = request.with_range(range);
    }
    let columns = source.read_events(&request, &ReadContext::new())?;
    Ok((
        columns.timestamps.as_slice().to_vec(),
        columns
            .values
            .expect("a sensor has values")
            .as_slice()
            .to_vec(),
    ))
}

fn check_lasers(source: &dyn BuildSource) {
    let context = ReadContext::new();
    assert_eq!(
        source.layers().unwrap(),
        [LayerId(1), LayerId(2), LayerId(3)]
    );
    for (layer, n) in LAYER_SAMPLES {
        for number in [1, 2] {
            let expected = positions(number, layer, n);
            for (k, name) in [
                "Actual_X",
                "Actual_Y",
                "Actual_Z",
                "Commanded_X",
                "Commanded_Y",
                "Commanded_Z",
            ]
            .into_iter()
            .enumerate()
            {
                let request = ColumnRequest::new(
                    LayerId(layer),
                    Some(laser(number)),
                    ChannelKey::new([name]),
                );
                // a channel that the laser does not have is not present, and is not an empty column
                if !channels_of(number).has(k) {
                    let error = source
                        .read(&request, &context)
                        .expect_err("the laser has no such channel");
                    assert!(
                        matches!(error.kind(), ErrorKind::NotPresent { .. }),
                        "laser {number} {name}: {error:?}"
                    );
                    continue;
                }
                let data = source
                    .read(&request, &context)
                    .unwrap_or_else(|e| panic!("layer {layer} laser {number} {name}: {e}"));
                assert_eq!(
                    data.as_i32().expect("positions read as int32"),
                    expected[k],
                    "layer {layer} laser {number} {name}"
                );
                if n > 5 {
                    let ranged = source
                        .read(
                            &request
                                .clone()
                                .with_range(ColumnRange::Indices(3..n as u64 - 2)),
                            &context,
                        )
                        .expect("a range");
                    assert_eq!(ranged.as_i32().unwrap(), &expected[k][3..n - 2]);
                }
            }
            let request = ColumnRequest::new(
                LayerId(layer),
                Some(laser(number)),
                ChannelKey::new(["Power"]),
            );
            let data = source.read(&request, &context).expect("power");
            assert_eq!(data.as_f32().unwrap(), power(n));
        }
    }
}

fn check_sensors(source: &dyn BuildSource) {
    let one = |layer| EventPlace::Layer(LayerId(layer));
    let (ts, values) = read_events(source, "Chamber_Temp_OPCUA", one(1), None).unwrap();
    assert_eq!(ts, [1000, 1001, 1500, 2500]);
    assert_eq!(values, ["1", "1.5", "9", "7"]);
    // no value is the empty text, never zero
    let (ts, values) = read_events(source, "Chamber_Temp_OPCUA", one(2), None).unwrap();
    assert_eq!(ts, [2000, 2001]);
    assert_eq!(values, ["2", ""]);
    let (ts, values) =
        read_events(source, "Chamber_Temp_OPCUA", EventPlace::NoLayer, None).unwrap();
    assert_eq!((ts, values), (vec![100], vec!["20.5".to_string()]));
    // a range of records, and a range of times (both ends included)
    let (ts, _) = read_events(
        source,
        "Chamber_Temp_OPCUA",
        one(1),
        Some(ColumnRange::Indices(1..3)),
    )
    .unwrap();
    assert_eq!(ts, [1001, 1500]);
    let (ts, _) = read_events(
        source,
        "Chamber_Temp_OPCUA",
        one(1),
        Some(ColumnRange::Time {
            from: TimeValue::from_file(1001, Some("ns")),
            to: TimeValue::from_file(1500, Some("ns")),
        }),
    )
    .unwrap();
    assert_eq!(ts, [1001, 1500]);
    let (_, values) = read_events(source, "Door_Open_OPCUA", one(1), None).unwrap();
    assert_eq!(values, ["True"]);
    let (_, values) = read_events(source, "Recipe_Name_OPCUA", one(1), None).unwrap();
    assert_eq!(values, ["Ti-6Al-4V ß"]);
    let (_, values) = read_events(source, "Counter_OPCUA", one(1), None).unwrap();
    assert_eq!(values, ["-42"]);
    // what the file does not have is not present, and says so
    for (name, place) in [("No_Such", one(1)), ("Chamber_Temp_OPCUA", one(9))] {
        let error = read_events(source, name, place, None).expect_err("not in the file");
        assert!(
            matches!(error.kind(), ErrorKind::NotPresent { .. }),
            "{name}: {error:?}"
        );
    }
}

#[test]
fn a_written_build_reads_back_exactly_with_the_delta_coding() {
    let dir = Dir::new();
    let path = write_build(
        &dir,
        Options {
            sensor_chunk: 4,
            ..Options::default()
        },
        true,
    );
    let opened = open(production(), &path).expect("the archive opens");
    assert_eq!(opened.key().as_str(), "18");
    assert_eq!(opened.adapter(), "v18");
    assert_eq!(opened.container(), build_log_model::ContainerKind::Archive);
    let source = opened.source();
    check_lasers(source);
    check_sensors(source);
    let build = source.build().expect("the metadata");
    assert_eq!(build.quality.outcome, Outcome::Complete);
    assert_eq!(build.layers_declared, Some(3));
    assert_eq!(build.lasers().len(), 2);
    // a sensor is a flat name, with the layers it was recorded in
    let mut paths: Vec<Vec<String>> = build.events.iter().map(|e| e.path.clone()).collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            vec!["Chamber_Temp_OPCUA".to_string()],
            vec!["Counter_OPCUA".to_string()],
            vec!["Door_Open_OPCUA".to_string()],
            vec!["Recipe_Name_OPCUA".to_string()],
        ]
    );
    let temp = build
        .events
        .iter()
        .find(|e| e.path[0] == "Chamber_Temp_OPCUA")
        .unwrap();
    assert!(temp.no_layer.is_some() && temp.layers.len() == 3);
}

#[test]
fn a_build_written_without_the_coding_reads_the_same() {
    let dir = Dir::new();
    let path = write_build(
        &dir,
        Options {
            encode: false,
            sensor_chunk: 3,
            ..Options::default()
        },
        false,
    );
    let opened = open(production(), &path).expect("the archive opens");
    let source = opened.source();
    check_lasers(source);
    check_sensors(source);
    // a build that was not finished says so
    assert_eq!(source.build().unwrap().quality.outcome, Outcome::InProgress);
}

#[test]
fn the_file_holds_what_the_format_notes_say_and_nothing_else() {
    let dir = Dir::new();
    let path = write_build(&dir, Options::default(), true);
    let file = hdf5::File::open(&path).expect("a stock HDF5 open of the archive");
    let names = |g: &hdf5::Group| {
        let mut n = g.member_names().unwrap();
        n.sort();
        n
    };
    let build = file.group("Build").unwrap();
    // no clock readings, no image index, no loss table: only the lasers and the sensors
    assert_eq!(names(&build), ["Lasers", "Sensors"]);
    // the sample period is the build's, and the lasers do not have it
    assert_eq!(
        build
            .attr("Sample_Period")
            .unwrap()
            .read_scalar::<f64>()
            .unwrap(),
        1e-5
    );
    let laser = build.group("Lasers/Laser_1").unwrap();
    assert!(laser.attr("Sample_Period").is_err());
    // the layers hold exactly the channels that the laser has: an f-theta laser (2) has no Z dataset
    assert_eq!(
        names(&laser.group("Monitoring_Data/Layer_1").unwrap()),
        [
            "Actual_X",
            "Actual_Y",
            "Actual_Z",
            "Commanded_X",
            "Commanded_Y",
            "Commanded_Z",
            "Power",
            "State"
        ]
    );
    assert_eq!(
        names(
            &build
                .group("Lasers/Laser_2/Monitoring_Data/Layer_1")
                .unwrap()
        ),
        [
            "Actual_X",
            "Actual_Y",
            "Commanded_X",
            "Commanded_Y",
            "Power",
            "State"
        ]
    );
    assert_eq!(names(&laser), ["Corrections", "Monitoring_Data"]);
    let corrections = laser.group("Corrections").unwrap();
    assert_eq!(
        names(&corrections),
        [
            "Correction_File",
            "Inverse_Correction_Data",
            "Power_Calibration"
        ]
    );
    assert_eq!(
        corrections
            .dataset("Inverse_Correction_Data")
            .unwrap()
            .shape(),
        [3, 3, 2]
    );
    assert_eq!(
        names(&corrections.group("Power_Calibration").unwrap()),
        ["Derivation_Equation_Constants"]
    );
    // a sensor is the fixture's: Calibration_Data when it has one, and Monitoring_Data
    let temp = build.group("Sensors/Chamber_Temp_OPCUA").unwrap();
    assert_eq!(names(&temp), ["Calibration_Data", "Monitoring_Data"]);
    assert_eq!(
        names(&build.group("Sensors/Door_Open_OPCUA").unwrap()),
        ["Monitoring_Data"]
    );
    assert_eq!(
        names(&temp.group("Monitoring_Data").unwrap()),
        ["Layer_Id", "Layer_Index", "Source_Ts", "Ts_Index", "Value"]
    );
    assert_eq!(
        names(&temp.group("Monitoring_Data/Layer_Index").unwrap()),
        ["Count", "First_Row", "Label", "Last_Row"]
    );
}

/// The fixture's miniature is a bare file, so it is packed into an archive first. Its lasers read through the adapter exactly as the file stores them; its sensors are per-layer
/// groups, which this reader does not read yet, so none is listed and none is an error.
#[test]
fn the_fixture_miniature_reads_its_lasers_through_the_adapter() {
    let dir = Dir::new();
    let archive = dir.0.join("miniature.lbl");
    build_log_io::container::pack(
        &build_log_testkit::miniature_path(build_log_testkit::miniature::V18),
        &archive,
        &SealOptions::new().with_schema_version(18),
    )
    .expect("the miniature is packed");
    let opened = open(production(), &archive).expect("the packed miniature opens as V18");
    let source = opened.source();
    assert_eq!(source.layers().unwrap(), [LayerId(1), LayerId(2)]);
    let direct = hdf5::File::open(build_log_testkit::miniature_path(
        build_log_testkit::miniature::V18,
    ))
    .unwrap();
    for number in [1u32, 2] {
        for layer in [1u32, 2] {
            for name in ["Actual_X", "Commanded_Z", "Actual_Y"] {
                let stored: Vec<i32> = direct
                    .dataset(&format!(
                        "Build/Lasers/Laser_{number}/Monitoring_Data/Layer_{layer}/{name}"
                    ))
                    .unwrap()
                    .read_raw()
                    .unwrap();
                let read = source
                    .read(
                        &ColumnRequest::new(
                            LayerId(layer),
                            Some(laser(number)),
                            ChannelKey::new([name]),
                        ),
                        &ReadContext::new(),
                    )
                    .unwrap_or_else(|e| panic!("laser {number} layer {layer} {name}: {e}"));
                assert_eq!(read.as_i32().unwrap(), stored, "{name}");
            }
        }
    }
    assert!(source.build().unwrap().events.is_empty());
}

/// Writes `n` samples of a laser in the open layer, in uneven blocks.
fn put_samples(writer: &mut BuildWriter, laser: u32, layer: u32, n: usize) {
    let p = positions(laser, layer, n);
    let (pw, st) = (power(n), state(n));
    let channels = channels_of(laser);
    let mut at = 0;
    while at < n {
        let end = (at + 4_099).min(n);
        writer
            .append_laser(
                laser,
                &LaserBlock {
                    positions: std::array::from_fn(|k| channels.has(k).then(|| &p[k][at..end])),
                    power: &pw[at..end],
                    state: &st[at..end],
                },
            )
            .expect("a block");
        at = end;
    }
}

#[test]
fn each_laser_has_its_own_window_and_a_laser_with_no_samples_has_none() {
    let dir = Dir::new();
    let path = dir.0.join("windows.lbl");
    let mut writer = BuildWriter::create(&path, &info(), Options::default()).unwrap();
    writer.begin_layer(1).unwrap();
    put_samples(&mut writer, 1, 1, 3_000);
    put_samples(&mut writer, 2, 1, 2_000);

    // refused before anything is written, so the layer can still be ended afterwards
    let window = |laser, start_us, end_us| LaserWindow {
        laser,
        start_us,
        end_us,
    };
    assert!(
        writer.end_layer_windows(1, &[window(1, 10, 20)]).is_err(),
        "laser 2 stored samples and was given no window"
    );
    assert!(
        writer
            .end_layer_windows(
                1,
                &[window(1, 10, 20), window(2, 10, 20), window(9, 10, 20)]
            )
            .is_err(),
        "a laser the build does not have"
    );
    assert!(
        writer
            .end_layer_windows(
                1,
                &[window(1, 10, 20), window(1, 10, 20), window(2, 10, 20)]
            )
            .is_err(),
        "two windows for one laser"
    );
    assert!(
        writer
            .end_layer_windows(1, &[window(1, 20, 10), window(2, 10, 20)])
            .is_err(),
        "a window that ends before it starts"
    );
    writer
        .end_layer_windows(
            1,
            &[
                window(1, 1_000_000, 1_029_990),
                window(2, 5_000_000, 5_019_990),
            ],
        )
        .unwrap();

    // layer 2: laser 2 stores 500 samples and every one is dropped as trailing, so it stored none and has no window
    writer.begin_layer(2).unwrap();
    put_samples(&mut writer, 1, 2, 1_000);
    put_samples(&mut writer, 2, 2, 500);
    writer.discard_trailing(2, 500).unwrap();
    writer
        .end_layer_windows(2, &[window(1, 7_000_000, 7_009_990)])
        .unwrap();
    // `end_layer` is the same window for every laser that stored samples
    writer.begin_layer(3).unwrap();
    put_samples(&mut writer, 1, 3, 100);
    writer.end_layer(3, 8, 9).unwrap();
    let working = writer.finish(true).unwrap();
    seal(&working, &SealOptions::new().with_schema_version(18)).unwrap();

    let file = hdf5::File::open(&path).unwrap();
    let attribute = |laser: u32, layer: u32, name: &str| -> Option<i64> {
        file.group(&format!(
            "Build/Lasers/Laser_{laser}/Monitoring_Data/Layer_{layer}"
        ))
        .unwrap()
        .attr(name)
        .ok()
        .map(|a| a.read_scalar::<i64>().unwrap())
    };
    assert_eq!(attribute(1, 1, "Start_Laser_Time"), Some(1_000_000));
    assert_eq!(attribute(1, 1, "End_Laser_Time"), Some(1_029_990));
    assert_eq!(attribute(2, 1, "Start_Laser_Time"), Some(5_000_000));
    assert_eq!(attribute(2, 1, "End_Laser_Time"), Some(5_019_990));
    assert_eq!(attribute(1, 2, "Start_Laser_Time"), Some(7_000_000));
    assert_eq!(
        attribute(2, 2, "Start_Laser_Time"),
        None,
        "no samples, no window"
    );
    assert_eq!(attribute(2, 2, "End_Laser_Time"), None);
    assert_eq!(attribute(1, 3, "Start_Laser_Time"), Some(8));
    assert_eq!(attribute(1, 3, "End_Laser_Time"), Some(9));
    drop(file);

    // the build still reads, with the lasers' windows apart
    let opened = open(production(), &path).unwrap();
    assert_eq!(
        opened.source().layers().unwrap(),
        [LayerId(1), LayerId(2), LayerId(3)]
    );
}

#[test]
fn a_file_is_done_when_the_build_ended_and_the_archive_is_final_and_whole() {
    // a build that ended cleanly, sealed, expecting images: not done until they are there and the archive says it is final
    let dir = Dir::new();
    let path = dir.0.join("done.lbl");
    let mut writer = BuildWriter::create(&path, &info(), Options::default()).unwrap();
    writer.begin_layer(1).unwrap();
    put_samples(&mut writer, 1, 1, 1_000);
    put_samples(&mut writer, 2, 1, 1_000);
    writer.end_layer(1, 0, 1).unwrap();
    let working = writer.finish(true).unwrap();
    seal(
        &working,
        &SealOptions::new()
            .with_schema_version(18)
            .expect_member("images/"),
    )
    .unwrap();

    let done = open(production(), &path).unwrap().check_done().unwrap();
    assert_eq!(done.outcome, Outcome::Complete);
    assert_eq!(done.archive.as_ref().unwrap().missing, ["images/"]);
    assert!(!done.is_done());

    append_members(
        &path,
        &AppendOptions::new()
            .with_member(
                "images/camera_1/layer_00001/pre.png",
                MemberSource::Bytes(vec![0x89; 64]),
            )
            .with_final(true),
    )
    .unwrap();
    let opened = open(production(), &path).unwrap();
    // the build still reads after the append: the laser data and the layer list are where they were
    assert_eq!(opened.source().layers().unwrap(), [LayerId(1)]);
    let done = opened.check_done().unwrap();
    assert!(done.is_done(), "{done:?}");
    drop(opened);

    // a build that did not end cleanly is not done, however complete its archive is
    let path = dir.0.join("interrupted.lbl");
    let mut writer = BuildWriter::create(&path, &info(), Options::default()).unwrap();
    writer.begin_layer(1).unwrap();
    put_samples(&mut writer, 1, 1, 1_000);
    put_samples(&mut writer, 2, 1, 1_000);
    writer.end_layer(1, 0, 1).unwrap();
    let working = writer.finish(false).unwrap();
    seal(
        &working,
        &SealOptions::new().with_schema_version(18).with_final(true),
    )
    .unwrap();
    let done = open(production(), &path).unwrap().check_done().unwrap();
    assert_eq!(done.outcome, Outcome::InProgress);
    assert!(done.archive.as_ref().unwrap().is_done());
    assert!(!done.is_done());
}

#[test]
fn the_trailing_samples_of_a_laser_can_be_discarded() {
    for encode in [true, false] {
        let dir = Dir::new();
        let path = dir.0.join("trim.lbl");
        let mut writer = BuildWriter::create(
            &path,
            &info(),
            Options {
                encode,
                ..Options::default()
            },
        )
        .unwrap();
        // layer 1: 25,000 samples are 20,000 in the datasets (two chunks) and 5,000 waiting, so dropping 12,345 reaches into the datasets
        writer.begin_layer(1).unwrap();
        put_samples(&mut writer, 1, 1, 25_000);
        put_samples(&mut writer, 2, 1, 25_000);
        writer.discard_trailing(1, 12_345).unwrap();
        // a trimmed laser takes no more samples and is not trimmed twice; a laser cannot lose more than it holds
        assert!(writer.discard_trailing(1, 1).is_err());
        let more = [0i32; 1];
        let block = LaserBlock {
            positions: std::array::from_fn(|k| channels_of(1).has(k).then_some(&more[..])),
            power: &[0.0],
            state: &[0],
        };
        assert!(writer.append_laser(1, &block).is_err());
        assert!(writer.discard_trailing(2, 25_001).is_err());
        writer.end_layer(1, 0, 1).unwrap();
        // layer 2: dropping 3,000 stays inside what is waiting to be written
        writer.begin_layer(2).unwrap();
        put_samples(&mut writer, 1, 2, 25_000);
        put_samples(&mut writer, 2, 2, 25_000);
        writer.discard_trailing(1, 3_000).unwrap();
        writer.end_layer(2, 2, 3).unwrap();
        let working = writer.finish(true).unwrap();
        seal(&working, &SealOptions::new().with_schema_version(18)).unwrap();

        let opened = open(production(), &path).unwrap();
        let source = opened.source();
        for (layer, number, kept) in [
            (1, 1, 12_655),
            (1, 2, 25_000),
            (2, 1, 22_000),
            (2, 2, 25_000),
        ] {
            let expected = positions(number, layer, 25_000);
            let read = source
                .read(
                    &ColumnRequest::new(
                        LayerId(layer),
                        Some(laser(number)),
                        ChannelKey::new(["Actual_X"]),
                    ),
                    &ReadContext::new(),
                )
                .unwrap();
            assert_eq!(
                read.as_i32().unwrap(),
                &expected[0][..kept],
                "encode {encode} layer {layer} laser {number}"
            );
            let power_read = source
                .read(
                    &ColumnRequest::new(
                        LayerId(layer),
                        Some(laser(number)),
                        ChannelKey::new(["Power"]),
                    ),
                    &ReadContext::new(),
                )
                .unwrap();
            assert_eq!(power_read.as_f32().unwrap(), &power(25_000)[..kept]);
        }
    }
}

#[test]
fn a_block_must_match_the_channels_the_laser_has() {
    let dir = Dir::new();
    let mut writer = BuildWriter::create(dir.0.join("x.lbl"), &info(), Options::default()).unwrap();
    writer.begin_layer(1).unwrap();
    let (p, pw, st) = (positions(2, 1, 4), power(4), state(4));
    let block = |with: &dyn Fn(usize) -> bool| LaserBlock {
        positions: std::array::from_fn(|k| with(k).then(|| &p[k][..])),
        power: &pw,
        state: &st,
    };
    // laser 2 has no Z: samples for it are refused, and so is a missing X
    assert!(writer.append_laser(2, &block(&|_| true)).is_err());
    assert!(writer
        .append_laser(2, &block(&|k| k == 1 || k == 4))
        .is_err());
    writer
        .append_laser(2, &block(&|k| k != 2 && k != 5))
        .unwrap();
}

#[test]
fn a_sensor_name_with_a_slash_is_refused() {
    let dir = Dir::new();
    let mut writer = BuildWriter::create(dir.0.join("x.lbl"), &info(), Options::default()).unwrap();
    for bad in ["A/B", "/X", "", ".."] {
        assert!(
            writer
                .record(&record(bad, 1, 11, RecordValue::F64(1.0)))
                .is_err(),
            "{bad:?}"
        );
    }
    writer
        .record(&record("Fine_OPCUA", 1, 11, RecordValue::F64(1.0)))
        .unwrap();
}

#[test]
fn a_time_range_must_be_in_nanoseconds_and_end_at_or_after_its_start() {
    let dir = Dir::new();
    let path = write_build(&dir, Options::default(), true);
    let opened = open(production(), &path).expect("the archive opens");
    let source = opened.source();
    let place = EventPlace::Layer(LayerId(1));
    let read = |from: TimeValue, to: TimeValue| {
        read_events(
            source,
            "Chamber_Temp_OPCUA",
            place,
            Some(ColumnRange::Time { from, to }),
        )
    };
    // a bound in seconds is not read as nanoseconds (1 s is not 1 ns), and bounds in two units are not compared
    for (from, to) in [
        (
            TimeValue::from_file(1, Some("s")),
            TimeValue::from_file(3, Some("s")),
        ),
        (
            TimeValue::from_file(1000, Some("ns")),
            TimeValue::from_file(3, Some("s")),
        ),
        (
            TimeValue::from_file(1000, None),
            TimeValue::from_file(2000, None),
        ),
    ] {
        let error = read(from, to).expect_err("the unit is not the source clock's");
        assert!(
            matches!(error.kind(), ErrorKind::InvalidIndex { .. }),
            "{error:?}"
        );
    }
    // a range that ends before it starts is an error, not an empty answer
    let error = read(
        TimeValue::from_file(1500, Some("ns")),
        TimeValue::from_file(1001, Some("ns")),
    )
    .expect_err("reversed");
    assert!(
        matches!(error.kind(), ErrorKind::InvalidIndex { .. }),
        "{error:?}"
    );
    // a range of one instant, and an empty answer for a range that holds no record, are fine
    let (ts, _) = read(
        TimeValue::from_file(1500, Some("ns")),
        TimeValue::from_file(1500, Some("ns")),
    )
    .unwrap();
    assert_eq!(ts, [1500]);
    let (ts, _) = read(
        TimeValue::from_file(1600, Some("ns")),
        TimeValue::from_file(1700, Some("ns")),
    )
    .unwrap();
    assert!(ts.is_empty());
}

/// Replaces a sensor dataset with the same numbers stored as 64-bit floats: what a tool that writes floats everywhere would have made.
fn store_as_floats(file: &hdf5::File, path: &str) {
    let dataset = file.dataset(path).expect("the dataset");
    let values: Vec<f64> = dataset
        .read_raw::<u64>()
        .expect("read")
        .into_iter()
        .map(|v| v as f64 + 0.5)
        .collect();
    let (group, name) = path.rsplit_once('/').unwrap();
    let group = file.group(group).unwrap();
    group.unlink(name).expect("unlinked");
    group
        .new_dataset_builder()
        .with_data(&values)
        .create(name)
        .expect("recreated as floats");
}

#[test]
fn an_index_or_record_column_stored_as_floats_is_refused_and_never_converted() {
    // the layer index of a sensor: a float offset would be truncated, and the records of a layer would be other records
    for column in ["First_Row", "Last_Row", "Count"] {
        let dir = Dir::new();
        let path = write_build_tampered(&dir, Options::default(), true, &|file| {
            store_as_floats(
                file,
                &format!("Build/Sensors/Chamber_Temp_OPCUA/Monitoring_Data/Layer_Index/{column}"),
            )
        });
        let opened = open(production(), &path).expect("the archive opens");
        let source = opened.source();
        let error = read_events(
            source,
            "Chamber_Temp_OPCUA",
            EventPlace::Layer(LayerId(1)),
            None,
        )
        .expect_err(column);
        assert!(
            matches!(error.kind(), ErrorKind::Corrupt { detail } if detail.contains(column)),
            "{column}: {error:?}"
        );
        // the other sensors, and the lasers, are still read, and the build says it could not read this one
        let (_, values) = read_events(
            source,
            "Door_Open_OPCUA",
            EventPlace::Layer(LayerId(1)),
            None,
        )
        .unwrap();
        assert_eq!(values, ["True"]);
        let build = source.build().expect("the build still opens");
        assert!(build
            .events
            .iter()
            .all(|e| e.path[0] != "Chamber_Temp_OPCUA"));
    }
    // the per-record columns, read by the records of a layer
    for column in ["Layer_Id", "Source_Ts"] {
        let dir = Dir::new();
        let path = write_build_tampered(&dir, Options::default(), true, &|file| {
            store_as_floats(
                file,
                &format!("Build/Sensors/Chamber_Temp_OPCUA/Monitoring_Data/{column}"),
            )
        });
        let opened = open(production(), &path).expect("the archive opens");
        let error = read_events(
            opened.source(),
            "Chamber_Temp_OPCUA",
            EventPlace::Layer(LayerId(1)),
            None,
        )
        .expect_err(column);
        assert!(
            matches!(error.kind(), ErrorKind::Corrupt { detail } if detail.contains(column)),
            "{column}: {error:?}"
        );
    }
}

fn node_path(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

#[test]
fn what_the_reader_does_not_type_is_kept_in_extra_and_never_dropped() {
    let dir = Dir::new();
    let path = write_build_tampered(&dir, Options::default(), true, &|file| {
        // a node under `Lasers` that is not a laser, a laser the file declares that holds no layer, and an attribute of the group of the lasers
        let lasers = file.group("Build/Lasers").unwrap();
        lasers
            .new_dataset_builder()
            .with_data(&[1u8, 2, 3])
            .create("summary")
            .unwrap();
        lasers.create_group("Laser_9").unwrap();
        lasers
            .new_attr::<u8>()
            .create("Lasers_Note")
            .unwrap()
            .write_scalar(&7u8)
            .unwrap();
        // a sensor with something of its own: an attribute, a dataset beside its records, a column of its records that is not read, an attribute of a read column
        let sensor = file.group("Build/Sensors/Chamber_Temp_OPCUA").unwrap();
        sensor
            .new_attr::<u8>()
            .create("Sensor_Note")
            .unwrap()
            .write_scalar(&1u8)
            .unwrap();
        sensor
            .new_dataset_builder()
            .with_data(&[9u8])
            .create("Notes")
            .unwrap();
        let records = sensor.group("Monitoring_Data").unwrap();
        records
            .new_dataset_builder()
            .with_data(&[5u8])
            .create("Quality")
            .unwrap();
        records
            .dataset("Value")
            .unwrap()
            .new_attr::<u8>()
            .create("Value_Note")
            .unwrap()
            .write_scalar(&2u8)
            .unwrap();
        records
            .group("Layer_Index")
            .unwrap()
            .new_dataset_builder()
            .with_data(&[1u8])
            .create("Extra_Column")
            .unwrap();
        // a group of the sensors that is not a sensor (no records), and a dataset of the sensors
        let sensors = file.group("Build/Sensors").unwrap();
        sensors
            .new_attr::<u8>()
            .create("Sensors_Note")
            .unwrap()
            .write_scalar(&6u8)
            .unwrap();
        sensors.create_group("Not_A_Sensor").unwrap();
        sensors
            .new_dataset_builder()
            .with_data(&[4u8])
            .create("Loose")
            .unwrap();
        // an attribute of the mount that nobody typed
        file.group("Build")
            .unwrap()
            .new_attr::<u8>()
            .create("Vendor_Flag")
            .unwrap()
            .write_scalar(&3u8)
            .unwrap();
    });
    let opened = open(production(), &path).expect("the archive opens");
    let build = opened.source().build().expect("the build still opens");
    let extra = &build.extra;

    // the software that made the capture has no place in the Model, so it is kept as it was written
    for name in [
        "Capture_Software_Name",
        "Capture_Software_Version",
        "Capture_Software",
        "Vendor_Flag",
    ] {
        assert!(extra.attribute(name).is_some(), "{name} is kept");
    }
    // typed attributes are not kept twice
    assert!(extra.attribute("Sample_Period").is_none());
    assert!(extra.attribute("Build_ID").is_none());

    for parts in [
        &["Lasers", "summary"][..],
        &["Lasers"],
        &["Sensors"][..],
        &["Sensors", "Loose"],
        &["Sensors", "Not_A_Sensor"],
        &["Sensors", "Chamber_Temp_OPCUA"],
        &["Sensors", "Chamber_Temp_OPCUA", "Calibration_Data"],
        &[
            "Sensors",
            "Chamber_Temp_OPCUA",
            "Monitoring_Data",
            "Quality",
        ],
        &["Sensors", "Chamber_Temp_OPCUA", "Monitoring_Data", "Value"],
        &[
            "Sensors",
            "Chamber_Temp_OPCUA",
            "Monitoring_Data",
            "Layer_Index",
            "Extra_Column",
        ],
    ] {
        assert!(extra.node(&node_path(parts)).is_some(), "{parts:?} is kept");
    }
    assert!(extra
        .node(&node_path(&["Sensors", "Chamber_Temp_OPCUA", "Notes"]))
        .is_some());
    // what is read is not kept as a node
    for parts in [
        &[
            "Sensors",
            "Chamber_Temp_OPCUA",
            "Monitoring_Data",
            "Source_Ts",
        ][..],
        &[
            "Sensors",
            "Chamber_Temp_OPCUA",
            "Monitoring_Data",
            "Layer_Index",
        ],
    ] {
        assert!(
            extra.node(&node_path(parts)).is_none(),
            "{parts:?} is read, not kept"
        );
    }

    // a laser the file declares is a laser of the build even when it holds no layer, as it is in the overview
    assert!(build.laser(&LaserKey::new("Laser_9", 9)).is_some());
    assert_eq!(build.lasers().len(), 3);
}

#[cfg(unix)]
#[test]
fn a_file_that_was_replaced_or_deleted_after_it_was_opened_is_not_done() {
    let dir = Dir::new();
    let make = |name: &str| {
        let path = dir.0.join(name);
        let mut writer = BuildWriter::create(&path, &info(), Options::default()).unwrap();
        writer.begin_layer(1).unwrap();
        put_samples(&mut writer, 1, 1, 1_000);
        put_samples(&mut writer, 2, 1, 1_000);
        writer.end_layer(1, 0, 1).unwrap();
        let working = writer.finish(true).unwrap();
        seal(
            &working,
            &SealOptions::new().with_schema_version(18).with_final(true),
        )
        .unwrap();
        path
    };
    let path = make("build.lbl");
    // (on Windows HDF5 holds the file once it has read it, so the replacement comes before the first read, as in the container tests)
    let opened = open(production(), &path).unwrap();
    assert_eq!(
        opened.check_file(),
        Some(build_log_io::container::FileState::Unchanged)
    );

    // a new file takes its place: the one that was opened is intact, and is not the file a capture would delete
    let next = make("next.lbl");
    fs::rename(&next, &path).expect("a new version replaces the file");
    let done = opened.check_done().unwrap();
    assert!(
        done.archive.as_ref().unwrap().is_done(),
        "the opened file is intact"
    );
    assert_eq!(
        done.file,
        Some(build_log_io::container::FileState::Superseded)
    );
    assert!(!done.is_done(), "{done:?}");

    // a deleted file
    let opened = open(production(), &path).unwrap();
    fs::remove_file(&path).expect("the file is deleted, even while it is open");
    let done = opened.check_done().unwrap();
    assert_eq!(done.file, Some(build_log_io::container::FileState::Removed));
    assert!(!done.is_done(), "{done:?}");
}

/// On Windows an open V18 archive cannot be replaced at all (HDF5 holds the file), which is a stronger guard than the one that `Done::file` is: the replacement that the Unix test makes is
/// refused.
#[cfg(windows)]
#[test]
fn on_windows_an_open_v18_archive_cannot_be_replaced_so_it_cannot_be_verified_and_then_swapped() {
    let dir = Dir::new();
    let path = write_build(&dir, Options::default(), true);
    let opened = open(production(), &path).unwrap();
    let other = dir.0.join("other.lbl");
    fs::write(&other, b"not an archive").unwrap();
    assert!(
        fs::rename(&other, &path).is_err(),
        "a new version cannot take the place of an open archive"
    );
    drop(opened);
}

/// What an interrupted capture leaves: the records of every sensor in the order they arrived, which the build's end would have sorted, and no layer index, which the build's end
/// would have made.
fn leave_as_an_interrupted_capture_does(file: &hdf5::File) {
    use hdf5::types::VarLenUnicode;
    let sensors = file.group("Build/Sensors").unwrap();
    for name in sensors.member_names().unwrap() {
        let records = sensors
            .group(&name)
            .unwrap()
            .group("Monitoring_Data")
            .unwrap();
        let mut times = records
            .dataset("Source_Ts")
            .unwrap()
            .read_raw::<u64>()
            .unwrap();
        let mut labels = records
            .dataset("Layer_Id")
            .unwrap()
            .read_raw::<u32>()
            .unwrap();
        let mut values = records
            .dataset("Value")
            .unwrap()
            .read_raw::<VarLenUnicode>()
            .unwrap();
        times.reverse();
        labels.reverse();
        values.reverse();
        for column in ["Source_Ts", "Layer_Id", "Value"] {
            records.unlink(column).unwrap();
        }
        records
            .new_dataset_builder()
            .with_data(&times)
            .create("Source_Ts")
            .unwrap();
        records
            .new_dataset_builder()
            .with_data(&labels)
            .create("Layer_Id")
            .unwrap();
        records
            .new_dataset_builder()
            .with_data(&values)
            .create("Value")
            .unwrap();
        records.unlink("Layer_Index").unwrap();
    }
}

#[test]
fn the_sensors_of_an_interrupted_capture_read_as_they_do_in_a_build_that_ended() {
    let dir = Dir::new();
    let path = write_build_tampered(
        &dir,
        Options::default(),
        false,
        &leave_as_an_interrupted_capture_does,
    );
    let opened = open(production(), &path).expect("the archive opens");
    let source = opened.source();
    // every sensor is there, with the records of each place in time order, and the same answers as for the build that ended
    check_sensors(source);
    let build = source.build().expect("the build opens");
    let mut paths: Vec<Vec<String>> = build.events.iter().map(|e| e.path.clone()).collect();
    paths.sort();
    assert_eq!(paths.len(), 4, "no sensor is hidden for want of an index");
    let temp = build
        .events
        .iter()
        .find(|e| e.path[0] == "Chamber_Temp_OPCUA")
        .unwrap();
    assert!(temp.no_layer.is_some() && temp.layers.len() == 3);
    assert_eq!(temp.layers.get(LayerId(1)).unwrap().records, 4);
    assert_eq!(build.quality.outcome, Outcome::InProgress);
}

#[test]
fn a_sensor_whose_layer_index_lacks_a_column_is_left_out_and_the_build_still_opens() {
    for missing in ["Label", "First_Row", "Last_Row", "Count"] {
        let dir = Dir::new();
        let path = write_build_tampered(&dir, Options::default(), true, &|file| {
            file.group("Build/Sensors/Chamber_Temp_OPCUA/Monitoring_Data/Layer_Index")
                .unwrap()
                .unlink(missing)
                .unwrap();
        });
        let opened = open(production(), &path).expect("the archive opens");
        let source = opened.source();
        let build = source.build().expect("the build opens");
        assert!(
            build
                .events
                .iter()
                .all(|e| e.path[0] != "Chamber_Temp_OPCUA"),
            "{missing}: the damaged sensor is left out"
        );
        assert_eq!(build.events.len(), 3, "{missing}: the others are read");
        let error = read_events(
            source,
            "Chamber_Temp_OPCUA",
            EventPlace::Layer(LayerId(1)),
            None,
        )
        .expect_err(missing);
        assert!(
            matches!(error.kind(), ErrorKind::Corrupt { detail } if detail.contains(missing)),
            "{missing}: {error:?}"
        );
    }
}

#[test]
fn a_name_that_only_starts_like_a_laser_or_a_layer_is_kept_and_never_read_as_one() {
    let dir = Dir::new();
    let path = write_build_tampered(&dir, Options::default(), true, &|file| {
        let lasers = file.group("Build/Lasers").unwrap();
        lasers
            .new_dataset_builder()
            .with_data(&[1u8])
            .create("Laser_Summary")
            .unwrap();
        lasers.create_group("Laser_").unwrap();
        let layers = file.group("Build/Lasers/Laser_1/Monitoring_Data").unwrap();
        // the writer spells a layer's id without leading zeros; another tool's spelling is not a layer here
        let odd = layers.create_group("Layer_00009").unwrap();
        odd.new_dataset_builder()
            .with_data(&[1i32, 2, 3])
            .create("Actual_X")
            .unwrap();
        layers
            .new_dataset_builder()
            .with_data(&[5u8])
            .create("Vendor_Blob")
            .unwrap();
        layers
            .new_attr::<u8>()
            .create("Vendor_Note")
            .unwrap()
            .write_scalar(&4u8)
            .unwrap();
    });
    let opened = open(production(), &path).expect("the archive opens");
    let source = opened.source();
    // the layers are the writer's, and `Layer_00009` is not one (it would have been read as an empty layer 9, with its samples out of reach)
    assert_eq!(
        source.layers().unwrap(),
        [LayerId(1), LayerId(2), LayerId(3)]
    );
    let build = source.build().expect("the build opens");
    assert_eq!(build.lasers().len(), 2);
    let extra = &build.extra;
    let at = |parts: &[&str]| extra.node(&node_path(parts)).is_some();
    assert!(at(&["Lasers", "Laser_Summary"]));
    assert!(at(&["Lasers", "Laser_"]));
    assert!(at(&["Lasers", "Laser_1", "Monitoring_Data", "Layer_00009"]));
    assert!(at(&[
        "Lasers",
        "Laser_1",
        "Monitoring_Data",
        "Layer_00009",
        "Actual_X"
    ]));
    // what `Monitoring_Data` holds besides its layers: a dataset, and its own attribute
    assert!(at(&["Lasers", "Laser_1", "Monitoring_Data", "Vendor_Blob"]));
    let group = extra
        .node(&node_path(&["Lasers", "Laser_1", "Monitoring_Data"]))
        .expect("the group's own attribute is kept");
    assert!(group.attribute("Vendor_Note").is_some());
    // the real layers are read, not kept as nodes
    assert!(!at(&["Lasers", "Laser_1", "Monitoring_Data", "Layer_1"]));
}
