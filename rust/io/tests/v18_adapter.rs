//! The V18 adapter, written and read back: a build written by the V18 writer into a working file, sealed into an `.lbl` archive and opened through the registry, with every
//! value compared to what was written. **The writer and the reader are both ours**, so this checks that they agree and that the laser data survives the delta coding, the sensors
//! survive the sort, and a record's label (not its time) decides which layer it belongs to.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_io::adapters::v18::write::{
    BuildInfo, BuildWriter, ImageEntry, LaserBlock, LaserInfo, LossEntry, Options, SensorRecord,
    Value, ValueType,
};
use build_log_io::container::{seal, MemberSource, SealOptions};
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

fn info() -> BuildInfo {
    BuildInfo {
        build_id: "B-18".into(),
        date: "2026-05-01".into(),
        username: "tester".into(),
        alloy: "AlSi10Mg".into(),
        project_id: "P-1".into(),
        number_of_parts: 4,
        layer_thickness: 30.0,
        layer_thickness_units: "um".into(),
        source_mcf_name: "machine.mcf".into(),
        source_mcf_hash: "abc123".into(),
        software_name: "ClearBox Capture".into(),
        software_version: "1.0.0".into(),
        lasers: vec![
            LaserInfo {
                number: 1,
                sample_period_s: 1e-5,
            },
            LaserInfo {
                number: 2,
                sample_period_s: 1e-5,
            },
        ],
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

fn record<'a>(sensor: &'a str, layer: u32, ts: u64, value: Value<'a>) -> SensorRecord<'a> {
    SensorRecord {
        sensor,
        layer,
        source_ts_ns: ts,
        server_ts_ns: ts + 5,
        quality: 0,
        value,
    }
}

/// Writes the whole build and seals it; returns the archive.
fn write_build(dir: &Dir, options: Options, complete: bool) -> PathBuf {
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
                            positions: std::array::from_fn(|k| &p[k][at..end]),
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
        writer.clock_sample(
            layer,
            layer as u64 * 1_000_000_000,
            layer as u64 * 1_000_000_000 + 42,
        );
        writer.flush().expect("a flush");
    }
    // arrival order: a record of before the build, a late record that is out of order, a null, and a record labelled 1 that arrives among those of layer 2
    writer
        .declare_sensor("Chamber/Temp", ValueType::F64)
        .unwrap();
    for r in [
        record("Chamber/Temp", 0, 100, Value::F64(20.5)),
        record("Chamber/Temp", 1, 1000, Value::F64(1.0)),
        record("Chamber/Temp", 1, 1001, Value::F64(1.5)),
        record("Chamber/Temp", 2, 2000, Value::F64(2.0)),
        record("Chamber/Temp", 1, 1500, Value::F64(9.0)),
        record("Chamber/Temp", 2, 2001, Value::Null),
        record("Chamber/Temp", 1, 2500, Value::F64(7.0)),
        record("Chamber/Temp", 3, 3000, Value::F64(3.0)),
        record("Door/Open", 1, 1200, Value::Bool(true)),
        record("Door/Open", 2, 2200, Value::Bool(false)),
        record("Recipe/Name", 1, 1100, Value::Str("Ti-6Al-4V ß")),
    ] {
        writer.record(&r).expect("a record");
    }
    writer.add_loss(LossEntry {
        layer: 2,
        laser: 1,
        from_index: 10,
        to_index: 20,
        ts_ns: 2_100,
        source: "fpga".into(),
        detail: "overrun".into(),
    });
    writer.add_image(ImageEntry {
        layer: 1,
        phase: 0,
        camera: "cam0".into(),
        member: "images/cam0/layer_00001/pre.png".into(),
        width: 4,
        height: 4,
        bytes: 100,
        crc32: 7,
        source_ts_ns: 900,
    });
    let working = writer.finish(complete).expect("the build ends");
    seal(
        &working,
        &SealOptions::new()
            .with_machine_config(MemberSource::Bytes(b"machine".to_vec()))
            .with_schema_version(18),
    )
    .expect("the archive seals");
    working
}

fn laser(number: u32) -> LaserKey {
    LaserKey::new(format!("Laser_{number}"), number)
}

fn sensor(name: &str) -> Vec<String> {
    vec![name.to_string()]
}

fn read_events(
    source: &dyn BuildSource,
    name: &str,
    place: EventPlace,
    range: Option<ColumnRange>,
) -> Result<(Vec<u64>, Vec<String>), build_log_model::Error> {
    let mut request = EventRequest::new(EventKind::Sensor, sensor(name), place);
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
    let (ts, values) = read_events(source, "Chamber/Temp", one(1), None).unwrap();
    assert_eq!(ts, [1000, 1001, 1500, 2500]);
    assert_eq!(values, ["1", "1.5", "9", "7"]);
    // a null is the empty text, never zero
    let (ts, values) = read_events(source, "Chamber/Temp", one(2), None).unwrap();
    assert_eq!(ts, [2000, 2001]);
    assert_eq!(values, ["2", ""]);
    let (ts, values) = read_events(source, "Chamber/Temp", EventPlace::NoLayer, None).unwrap();
    assert_eq!((ts, values), (vec![100], vec!["20.5".to_string()]));
    // a range of records, and a range of times (both ends included)
    let (ts, _) = read_events(
        source,
        "Chamber/Temp",
        one(1),
        Some(ColumnRange::Indices(1..3)),
    )
    .unwrap();
    assert_eq!(ts, [1001, 1500]);
    let (ts, _) = read_events(
        source,
        "Chamber/Temp",
        one(1),
        Some(ColumnRange::Time {
            from: TimeValue::from_file(1001, Some("ns")),
            to: TimeValue::from_file(1500, Some("ns")),
        }),
    )
    .unwrap();
    assert_eq!(ts, [1001, 1500]);
    let (_, values) = read_events(source, "Door/Open", one(1), None).unwrap();
    assert_eq!(values, ["True"]);
    let (_, values) = read_events(source, "Recipe/Name", one(1), None).unwrap();
    assert_eq!(values, ["Ti-6Al-4V ß"]);
    // what the file does not have is not present, and says so
    for (name, place) in [("No/Such", one(1)), ("Chamber/Temp", one(9))] {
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
    // a sensor named `Chamber/Temp` is found at depth, with its path, and so are the sensors that share a folder with none
    let mut paths: Vec<Vec<String>> = build.events.iter().map(|e| e.path.clone()).collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            vec!["Chamber".to_string(), "Temp".to_string()],
            vec!["Door".to_string(), "Open".to_string()],
            vec!["Recipe".to_string(), "Name".to_string()],
        ]
    );
    let temp = build
        .events
        .iter()
        .find(|e| e.path[0] == "Chamber")
        .unwrap();
    assert!(temp.no_layer.is_some() && temp.layers.len() == 3);
}

#[test]
fn a_sensor_inside_another_is_refused() {
    let dir = Dir::new();
    let mut writer = BuildWriter::create(dir.0.join("x.lbl"), &info(), Options::default()).unwrap();
    writer
        .record(&record("A/B", 1, 10, Value::F64(1.0)))
        .unwrap();
    for bad in ["A", "A/B/C", "/X", "X//Y", "X/../Y"] {
        assert!(
            writer.record(&record(bad, 1, 11, Value::F64(1.0))).is_err(),
            "{bad}"
        );
    }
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
