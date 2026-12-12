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

//! The V18 writer of per-layer members (`docs/layouts/v18-members.md`), read back without the library's reader: the archive through `build-log-archive`, the members through the Parquet
//! crate. V18 is provisional (decision F15): these tests assert what the draft specification says.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use arrow_array::{
    Array, Float32Array, Int32Array, StringArray, UInt32Array, UInt64Array, UInt8Array,
};
use build_log_archive::{
    member_at, ExpectedMember, FileArchive, MemberSource, SealMember, Walker, CONTAINER_VERSION,
};
use build_log_io::adapters::v18::input::{
    Attr, AxisInfo, BuildInfo, Calibration, CorrectionSet, LaserBlock, LaserInfo, LaserWindow,
    PositionChannels, PowerCalibration, RecordValue, SensorRecord, SmoothingInfo, StreamInfo,
};
use build_log_io::adapters::v18::layout::{self, ChunkEntry, EndJson, LayerRecord};
use build_log_io::adapters::v18::write::{recover, BuildWriter, Finish, Options, Start};
use build_log_io::dispatch::{open, production};
use build_log_model::{Axis, CapturedEncoding, ErrorKind, GalvoProtocol, LaserKey};
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::file::reader::{FileReader, SerializedFileReader};
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------- helpers

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-v18-members-{}-{}-{label}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("a temporary folder");
        TempDir(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Laser 1 has X and Y and its corrections; laser 2 has X, Y and Z.
fn info() -> BuildInfo {
    let mut l1 = LaserInfo::new(1, PositionChannels::XY);
    l1.attributes = vec![
        ("Wavelength".into(), Attr::Float(1070.0)),
        ("Wavelength_units".into(), Attr::Text("nm".into())),
        (
            "Communication_Protocol".into(),
            Attr::Text("SL2-100".into()),
        ),
    ];
    // each stream has its own bit resolution, and the X axis is smoothed
    l1.axes[0].actual = Some(StreamInfo {
        bit_resolution: Some(18),
        encoding: Some(CapturedEncoding::TwosComplement),
    });
    l1.axes[0].commanded = Some(StreamInfo {
        bit_resolution: Some(16),
        encoding: None,
    });
    l1.axes[0].smoothing = Some(SmoothingInfo {
        kernel: Some("GAUSSIAN".into()),
        parameters: Some(60.0),
    });
    l1.corrections = Some(CorrectionSet {
        file: b"correction file bytes".to_vec(),
        file_attributes: vec![("Name".into(), Attr::Text("a.fc3".into()))],
        inverse: (0..12).map(f64::from).collect(),
        inverse_shape: [2, 3, 2],
        inverse_meaning: None,
        power: Some(PowerCalibration {
            attributes: vec![
                ("Units".into(), Attr::Text("W".into())),
                ("Algorithm_Type".into(), Attr::Text("LINEAR".into())),
            ],
            constants: vec![("a".into(), 1.5), ("b".into(), -0.25)],
        }),
    });
    BuildInfo {
        build_id: "build-42".into(),
        layer_thickness: 0.03,
        machine_serial: "M-1".into(),
        sample_period_s: 1e-5,
        software_name: "ClearBox Capture".into(),
        software_version: "1.1.0".into(),
        lasers: vec![l1, LaserInfo::new(2, PositionChannels::XYZ)],
        ..BuildInfo::default()
    }
}

fn start() -> Start {
    Start {
        machine_config: Some(SealMember {
            name: "machine_configuration/machine_config.h5".into(),
            source: MemberSource::Bytes(b"mcf".to_vec()),
        }),
        members: vec![SealMember {
            name: "machine_configuration/clearbox_runtime_config.json".into(),
            source: MemberSource::Bytes(b"{}".to_vec()),
        }],
        sensors: vec![(
            "Chamber_Oxygen".into(),
            Calibration {
                output_units: "ppm".into(),
            },
        )],
    }
}

/// The samples of one laser in one layer: six position channels (only those the laser has are given), power and state.
#[derive(Debug, Clone, PartialEq, Default)]
struct Samples {
    positions: [Vec<i32>; 8],
    power: Vec<f32>,
    state: Vec<u8>,
}

impl Samples {
    fn make(layer: u32, laser: u32, n: usize, channels: PositionChannels) -> Samples {
        let mut s = Samples::default();
        for (k, values) in s.positions.iter_mut().enumerate() {
            if channels.has(k) {
                *values = (0..n)
                    .map(|i| {
                        // the numbering of the six channels of the first form, so the values stay what they were
                        let k = k - usize::from(k >= 4);
                        (i as i32 * 7 + layer as i32 * 1000 + laser as i32 * 13 + k as i32)
                            .wrapping_mul(if k % 2 == 0 { 1 } else { -1 })
                    })
                    .collect();
            }
        }
        s.power = (0..n)
            .map(|i| (i % 97) as f32 * 0.5 + layer as f32)
            .collect();
        s.state = (0..n).map(|i| u8::from((i / 50) % 2 == 0)).collect();
        s
    }

    fn len(&self) -> usize {
        self.power.len()
    }

    fn prefix(&self, n: usize) -> Samples {
        Samples {
            positions: std::array::from_fn(|k| self.positions[k].iter().copied().take(n).collect()),
            power: self.power[..n].to_vec(),
            state: self.state[..n].to_vec(),
        }
    }

    /// Hands the samples to the writer in blocks of `block`.
    fn append(&self, w: &mut BuildWriter, laser: u32, channels: PositionChannels, block: usize) {
        let mut at = 0;
        while at < self.len() {
            let end = (at + block).min(self.len());
            let positions =
                std::array::from_fn(|k| channels.has(k).then(|| &self.positions[k][at..end]));
            w.append_laser(
                laser,
                &LaserBlock {
                    positions,
                    power: &self.power[at..end],
                    state: &self.state[at..end],
                },
            )
            .unwrap();
            at = end;
        }
    }
}

/// A record as it is expected in the file: sensor, source time, value as text, layer label.
type Rec = (String, u64, String, u32);

fn send(w: &mut BuildWriter, sensor: &str, ts: u64, value: f64, layer: u32, recs: &mut Vec<Rec>) {
    w.record(&SensorRecord {
        sensor,
        layer,
        source_ts_ns: ts,
        value: RecordValue::F64(value),
    })
    .unwrap();
    recs.push((sensor.to_string(), ts, value.to_string(), layer));
}

/// What a build wrote: its samples by (layer, laser), and its records.
struct Written {
    samples: BTreeMap<(u32, u32), Samples>,
    recs: Vec<Rec>,
}

fn small_options() -> Options {
    let mut o = Options::default();
    o.page_rows = 100;
    o.trim_holdback = 150;
    o.sync_each_layer = false;
    o
}

/// Writes `layers` layers: laser 1 in every layer, laser 2 in odd layers only; records before, during and after the layers, some out of order.
fn write_layers(w: &mut BuildWriter, layers: u32, first: u32) -> Written {
    let info = info();
    let mut written = Written {
        samples: BTreeMap::new(),
        recs: Vec::new(),
    };
    if first == 1 {
        send(w, "Chamber_Oxygen", 5, 20.5, 0, &mut written.recs);
    }
    for layer in first..first + layers {
        w.begin_layer(layer).unwrap();
        let mut windows = Vec::new();
        for l in &info.lasers {
            if l.number == 2 && layer % 2 == 0 {
                continue;
            }
            let s = Samples::make(layer, l.number, 700 + layer as usize * 37, l.channels());
            s.append(w, l.number, l.channels(), 123);
            windows.push(LaserWindow {
                laser: l.number,
                start_us: i64::from(layer) * 1_000_000,
                end_us: i64::from(layer) * 1_000_000 + s.len() as i64 * 10,
            });
            written.samples.insert((layer, l.number), s);
        }
        for k in 0..5u64 {
            let ts = u64::from(layer) * 1_000 + 100 - k * 10; // arrive newest first
            send(w, "Gas_Flow", ts, k as f64 * 1.25, layer, &mut written.recs);
            send(
                w,
                "Chamber_Oxygen",
                ts + 1,
                20.0 + k as f64,
                layer,
                &mut written.recs,
            );
        }
        w.end_layer_windows(layer, &windows).unwrap();
    }
    written
}

fn finished(dir: &TempDir, layers: u32) -> (PathBuf, Written) {
    let path = dir.path("build.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), small_options()).unwrap();
    let mut written = write_layers(&mut w, layers, 1);
    send(&mut w, "Gas_Flow", 99_999, 3.0, layers, &mut written.recs);
    w.finish(
        true,
        &Finish {
            final_archive: false,
            expected: vec![ExpectedMember::present("images/")],
        },
    )
    .unwrap();
    (path, written)
}

fn member_bytes(a: &FileArchive, name: &str) -> Vec<u8> {
    let m = a.find(name).unwrap_or_else(|| panic!("no member `{name}`"));
    a.read_member(m, 1 << 30).unwrap()
}

fn json<T: serde::de::DeserializeOwned>(a: &FileArchive, name: &str) -> T {
    serde_json::from_slice(&member_bytes(a, name)).unwrap()
}

fn records(a: &FileArchive) -> Vec<LayerRecord> {
    a.members()
        .iter()
        .filter(|m| m.name.starts_with(layout::LAYER_RECORD_FOLDER))
        .map(|m| serde_json::from_slice(&a.read_member(m, 1 << 20).unwrap()).unwrap())
        .collect()
}

/// A laser member's samples, read with the Parquet crate.
fn read_laser(bytes: Vec<u8>) -> Samples {
    let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes))
        .unwrap()
        .build()
        .unwrap();
    let mut s = Samples::default();
    for batch in reader {
        let batch = batch.unwrap();
        for (k, name) in layout::POSITIONS.iter().enumerate() {
            if let Some(c) = batch.column_by_name(name) {
                s.positions[k]
                    .extend_from_slice(c.as_any().downcast_ref::<Int32Array>().unwrap().values());
            }
        }
        let p = batch.column_by_name(layout::POWER).unwrap();
        s.power
            .extend_from_slice(p.as_any().downcast_ref::<Float32Array>().unwrap().values());
        let st = batch.column_by_name(layout::STATE).unwrap();
        s.state
            .extend_from_slice(st.as_any().downcast_ref::<UInt8Array>().unwrap().values());
    }
    s
}

/// The records of a sensor member, in its order.
fn read_records(bytes: Vec<u8>) -> Vec<Rec> {
    let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes))
        .unwrap()
        .build()
        .unwrap();
    let mut out = Vec::new();
    for batch in reader {
        let batch = batch.unwrap();
        let col = |n: &str| batch.column_by_name(n).unwrap().clone();
        let (names, ts, values, labels) = (
            col(layout::SENSOR_NAME),
            col(layout::SOURCE_TS),
            col(layout::VALUE),
            col(layout::LAYER),
        );
        let names = names.as_any().downcast_ref::<StringArray>().unwrap();
        let ts = ts.as_any().downcast_ref::<UInt64Array>().unwrap();
        let values = values.as_any().downcast_ref::<StringArray>().unwrap();
        let labels = labels.as_any().downcast_ref::<UInt32Array>().unwrap();
        for i in 0..batch.num_rows() {
            out.push((
                names.value(i).to_string(),
                ts.value(i),
                values.value(i).to_string(),
                labels.value(i),
            ));
        }
    }
    out
}

fn sorted(mut v: Vec<Rec>) -> Vec<Rec> {
    v.sort();
    v
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ---------------------------------------------------------------- the file

#[test]
fn a_finished_build_is_an_archive_whose_header_and_manifest_say_what_it_is() {
    let dir = TempDir::new("finished");
    let (path, _) = finished(&dir, 3);
    let a = FileArchive::open_path(&path).unwrap();
    let h = a.header().unwrap();
    assert_eq!(
        (h.container_version, h.file_version),
        (CONTAINER_VERSION, 18)
    );
    assert_eq!(h.build_id.as_deref(), Some("build-42"));
    assert_eq!(h.other[layout::HEADER_BUILD_MEMBER], layout::BUILD_MEMBER);
    assert_eq!(
        h.other[layout::HEADER_MACHINE_CONFIG_MEMBER],
        "machine_configuration/machine_config.h5"
    );
    let m = a.manifest();
    assert_eq!(m.index.as_deref(), Some(layout::INDEX_MEMBER));
    assert_eq!(
        m.machine_config.as_deref(),
        Some("machine_configuration/machine_config.h5")
    );
    assert_eq!(m.final_state, Some(false));
    assert_eq!(m.expected, vec![ExpectedMember::present("images/")]);
    let names: Vec<&str> = a.members().iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        &names[..5],
        [
            "mimetype",
            "lbl-header.json",
            "machine_configuration/machine_config.h5",
            "machine_configuration/clearbox_runtime_config.json",
            "build/lasers/laser_1/corrections/correction_file",
        ]
    );
    let done = a.check_done().unwrap();
    assert!(
        done.damaged.is_empty() && done.missing == vec!["images/".to_string()],
        "{done:?}"
    );
}

#[test]
fn build_json_holds_the_build_level_the_lasers_their_corrections_and_the_sensors() {
    let dir = TempDir::new("build-json");
    let (path, _) = finished(&dir, 1);
    let a = FileArchive::open_path(&path).unwrap();
    let b: layout::BuildJson = json(&a, layout::BUILD_MEMBER);
    assert_eq!(b.build_id, "build-42");
    assert_eq!(b.software, "ClearBox Capture v1.1.0");
    // the axes are the laser's channels, and the first form's list of names is not written
    assert!(b.lasers[0].channels.is_empty());
    assert_eq!(
        b.lasers[0].position_columns(),
        ["Actual_X", "Actual_Y", "Commanded_X", "Commanded_Y"]
    );
    assert_eq!(b.lasers[1].position_columns().len(), 6);
    let x = &b.lasers[0].axes[0];
    assert_eq!(x.axis, "X");
    assert_eq!(
        x.actual,
        Some(layout::StreamJson {
            bit_resolution: Some(18),
            encoding: Some("TwosComplement".into())
        })
    );
    assert_eq!(
        x.commanded,
        Some(layout::StreamJson {
            bit_resolution: Some(16),
            encoding: None
        })
    );
    assert_eq!(
        x.smoothing,
        Some(layout::SmoothingJson {
            kernel: Some("GAUSSIAN".into()),
            parameters: Some(60.0)
        })
    );
    assert_eq!(b.machine_serial, "M-1");
    assert_eq!(
        b.lasers[0].attributes["Wavelength"],
        layout::JsonAttr::Float(1070.0)
    );
    assert_eq!(
        b.lasers[0].attributes["Communication_Protocol"],
        layout::JsonAttr::Text("SL2-100".into())
    );
    let c = b.lasers[0].corrections.as_ref().unwrap();
    assert_eq!(
        member_bytes(&a, &c.correction_file.as_ref().unwrap().member),
        b"correction file bytes"
    );
    let inverse = c.inverse.as_ref().unwrap();
    assert_eq!(inverse.shape, [2, 3, 2]);
    let grid: Vec<f64> = member_bytes(&a, &inverse.member)
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| f64::from_le_bytes(*b))
        .collect();
    assert_eq!(grid, (0..12).map(f64::from).collect::<Vec<_>>());
    assert_eq!(
        c.power.as_ref().unwrap().constants,
        vec![("a".to_string(), 1.5), ("b".to_string(), -0.25)]
    );
    assert_eq!(b.sensors["Chamber_Oxygen"].output_units, "ppm");
    assert!(b.lasers[1].corrections.is_none());
}

// ---------------------------------------------------------------- the lasers

#[test]
fn every_laser_member_holds_exactly_the_samples_it_was_given_in_the_channels_its_laser_has() {
    let dir = TempDir::new("samples");
    let (path, written) = finished(&dir, 4);
    let a = FileArchive::open_path(&path).unwrap();
    for ((layer, laser), samples) in &written.samples {
        let bytes = member_bytes(&a, &layout::laser_member(*laser, *layer));
        assert_eq!(
            &read_laser(bytes.clone()),
            samples,
            "layer {layer} laser {laser}"
        );
        let file = SerializedFileReader::new(Bytes::from(bytes)).unwrap();
        let meta = file.metadata();
        assert_eq!(meta.num_row_groups(), 1, "one row group per member");
        let columns: Vec<String> = meta
            .file_metadata()
            .schema_descr()
            .columns()
            .iter()
            .map(|c| c.name().to_string())
            .collect();
        assert_eq!(columns.len(), if *laser == 1 { 6 } else { 8 });
        let keys: BTreeMap<String, String> = meta
            .file_metadata()
            .key_value_metadata()
            .unwrap()
            .iter()
            .filter(|kv| kv.key.starts_with("lbl."))
            .map(|kv| (kv.key.clone(), kv.value.clone().unwrap_or_default()))
            .collect();
        assert_eq!(keys[layout::FOOTER_LAYER], layer.to_string());
        assert_eq!(keys[layout::FOOTER_LASER], laser.to_string());
        assert_eq!(keys[layout::FOOTER_BUILD_ID], "build-42");
    }
}

#[test]
fn a_laser_that_stored_no_sample_in_a_layer_has_no_member() {
    let dir = TempDir::new("no-member");
    let (path, _) = finished(&dir, 2);
    let a = FileArchive::open_path(&path).unwrap();
    assert!(a.find(&layout::laser_member(2, 2)).is_none());
    assert!(a.find(&layout::laser_member(2, 1)).is_some());
    assert_eq!(
        records(&a)[1]
            .lasers
            .iter()
            .map(|l| l.laser)
            .collect::<Vec<_>>(),
        vec![1]
    );
}

#[test]
fn a_layer_record_lists_each_member_with_its_place_hash_crcs_window_and_summary() {
    let dir = TempDir::new("records");
    let (path, written) = finished(&dir, 3);
    let a = FileArchive::open_path(&path).unwrap();
    let raw = fs::read(&path).unwrap();
    let recs = records(&a);
    assert_eq!(recs.iter().map(|r| r.layer).collect::<Vec<_>>(), [1, 2, 3]);
    for r in &recs {
        for e in &r.lasers {
            let m = member_at(&raw, e.offset, &e.member)
                .unwrap()
                .expect("the offset names the member");
            assert_eq!(m.size, e.size);
            let bytes = &raw[e.offset as usize..(e.offset + e.size) as usize];
            assert_eq!(e.sha256, sha256(bytes));
            assert!(!e.crcs.is_empty());
            for c in &e.crcs {
                assert_eq!(
                    crc32fast::hash(&bytes[c.start as usize..(c.start + c.len) as usize]),
                    c.crc,
                    "{}",
                    c.column
                );
            }
            let s = &written.samples[&(r.layer, e.laser)];
            assert_eq!(e.rows, s.len() as u64);
            assert_eq!(e.start_laser_time, i64::from(r.layer) * 1_000_000);
            assert_eq!(
                e.on_rows,
                s.state.iter().filter(|v| **v != 0).count() as u64
            );
            let x = &s.positions[0];
            assert_eq!(
                e.bbox["Actual_X"],
                [*x.iter().min().unwrap(), *x.iter().max().unwrap()]
            );
        }
    }
}

#[test]
fn trimming_within_the_held_back_samples_stores_the_samples_before_them() {
    trim(120);
}

#[test]
fn trimming_further_back_than_the_held_back_samples_stores_the_samples_before_them() {
    trim(600);
}

fn trim(n: usize) {
    let dir = TempDir::new("trim");
    let path = dir.path("t.lbl");
    let mut w = BuildWriter::create(&path, &info(), &Start::default(), small_options()).unwrap();
    w.begin_layer(1).unwrap();
    let s = Samples::make(1, 1, 1000, PositionChannels::XY);
    s.append(&mut w, 1, PositionChannels::XY, 90);
    w.discard_trailing(1, n).unwrap();
    let error = w
        .append_laser(
            1,
            &LaserBlock {
                positions: [None; 8],
                power: &[],
                state: &[],
            },
        )
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::ValidationError { .. }));
    w.end_layer(1, 0, 10).unwrap();
    w.finish(true, &Finish::default()).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    let kept = s.prefix(1000 - n);
    assert_eq!(
        read_laser(member_bytes(&a, &layout::laser_member(1, 1))),
        kept
    );
    let e = &records(&a)[0].lasers[0];
    assert_eq!(e.rows, kept.len() as u64);
    assert_eq!(
        e.on_rows,
        kept.state.iter().filter(|v| **v != 0).count() as u64
    );
}

#[test]
fn a_laser_trimmed_to_nothing_has_no_member() {
    let dir = TempDir::new("trim-all");
    let path = dir.path("t.lbl");
    let mut w = BuildWriter::create(&path, &info(), &Start::default(), small_options()).unwrap();
    w.begin_layer(1).unwrap();
    Samples::make(1, 1, 400, PositionChannels::XY).append(&mut w, 1, PositionChannels::XY, 400);
    w.discard_trailing(1, 400).unwrap();
    w.end_layer_windows(1, &[]).unwrap();
    w.finish(true, &Finish::default()).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    assert!(a.find(&layout::laser_member(1, 1)).is_none());
    assert!(records(&a)[0].lasers.is_empty());
}

#[test]
fn a_mistake_is_refused_before_anything_is_written() {
    let dir = TempDir::new("mistakes");
    let path = dir.path("m.lbl");
    let mut w = BuildWriter::create(&path, &info(), &Start::default(), small_options()).unwrap();
    let refused = |e: build_log_model::Error| {
        assert!(matches!(e.kind(), ErrorKind::ValidationError { .. }), "{e}")
    };
    refused(w.begin_layer(0).unwrap_err());
    w.begin_layer(1).unwrap();
    refused(w.begin_layer(2).unwrap_err());
    let x = [1, 2];
    // a block that gives Z to a laser without it, and one whose channels differ in length
    refused(
        w.append_laser(
            1,
            &LaserBlock {
                positions: [
                    Some(&x),
                    Some(&x),
                    Some(&x),
                    None,
                    Some(&x),
                    Some(&x),
                    None,
                    None,
                ],
                power: &[0.0; 2],
                state: &[0; 2],
            },
        )
        .unwrap_err(),
    );
    refused(
        w.append_laser(
            1,
            &LaserBlock {
                positions: [
                    Some(&x),
                    Some(&x),
                    None,
                    None,
                    Some(&x),
                    Some(&x),
                    None,
                    None,
                ],
                power: &[0.0; 3],
                state: &[0; 2],
            },
        )
        .unwrap_err(),
    );
    refused(
        w.append_laser(
            9,
            &LaserBlock {
                positions: [None; 8],
                power: &[],
                state: &[],
            },
        )
        .unwrap_err(),
    );
    Samples::make(1, 1, 10, PositionChannels::XY).append(&mut w, 1, PositionChannels::XY, 10);
    let before = fs::metadata(&path).unwrap().len();
    // a laser that stored samples needs a window; a window for a laser the build lacks, or that ends before it starts, is refused
    refused(w.end_layer_windows(1, &[]).unwrap_err());
    refused(
        w.end_layer_windows(
            1,
            &[
                LaserWindow {
                    laser: 1,
                    start_us: 0,
                    end_us: 1,
                },
                LaserWindow {
                    laser: 7,
                    start_us: 0,
                    end_us: 1,
                },
            ],
        )
        .unwrap_err(),
    );
    refused(
        w.end_layer_windows(
            1,
            &[LaserWindow {
                laser: 1,
                start_us: 5,
                end_us: 1,
            }],
        )
        .unwrap_err(),
    );
    assert_eq!(fs::metadata(&path).unwrap().len(), before);
    refused(w.discard_trailing(1, 11).unwrap_err());
    w.end_layer(1, 0, 1).unwrap();
    refused(w.begin_layer(1).unwrap_err());
    refused(
        w.record(&SensorRecord {
            sensor: "a/b",
            layer: 1,
            source_ts_ns: 0,
            value: RecordValue::Null,
        })
        .unwrap_err(),
    );
    w.begin_layer(2).unwrap();
    refused(w.finish(true, &Finish::default()).unwrap_err());
}

// ---------------------------------------------------------------- the sensors

#[test]
fn every_sensor_record_is_in_exactly_one_chunk_as_its_text() {
    let dir = TempDir::new("chunks");
    let (path, written) = finished(&dir, 3);
    let a = FileArchive::open_path(&path).unwrap();
    let mut found = Vec::new();
    for m in a
        .members()
        .iter()
        .filter(|m| m.name.starts_with("build/sensors/chunk_"))
    {
        found.extend(read_records(a.read_member(m, 1 << 30).unwrap()));
    }
    assert_eq!(sorted(found), sorted(written.recs.clone()));
}

#[test]
fn a_chunk_holds_its_records_sorted_by_sensor_then_time_then_arrival() {
    let dir = TempDir::new("chunk-order");
    let (path, _) = finished(&dir, 2);
    let a = FileArchive::open_path(&path).unwrap();
    let chunk = &records(&a)[1].sensor_chunks[0];
    let recs = read_records(member_bytes(&a, &chunk.member));
    let keys: Vec<(String, u64)> = recs.iter().map(|r| (r.0.clone(), r.1)).collect();
    let mut want = keys.clone();
    want.sort();
    assert_eq!(keys, want);
    assert_eq!(chunk.rows, recs.len() as u64);
    assert_eq!(
        chunk.source_ts,
        [
            recs.iter().map(|r| r.1).min().unwrap(),
            recs.iter().map(|r| r.1).max().unwrap()
        ]
    );
    assert_eq!(chunk.layer_id, [2, 2]);
}

#[test]
fn a_chunk_is_closed_when_it_is_full_and_listed_by_the_next_layer_record() {
    let dir = TempDir::new("full-chunks");
    let path = dir.path("f.lbl");
    let mut options = small_options();
    options.sensor_chunk_records = 4;
    let mut w = BuildWriter::create(&path, &info(), &Start::default(), options).unwrap();
    let mut recs = Vec::new();
    for k in 0..10 {
        send(&mut w, "S", k, k as f64, 0, &mut recs);
    }
    // two full chunks are in the file before any layer ends
    let mut walker = Walker::new();
    walker.advance(&fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(
        walker
            .members()
            .iter()
            .filter(|m| m.name.starts_with("build/sensors/chunk_"))
            .count(),
        2
    );
    w.begin_layer(1).unwrap();
    w.end_layer_windows(1, &[]).unwrap();
    w.finish(true, &Finish::default()).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    let r = &records(&a)[0];
    assert_eq!(
        r.sensor_chunks
            .iter()
            .map(|c| (c.chunk, c.rows))
            .collect::<Vec<_>>(),
        [(1, 4), (2, 4), (3, 2)]
    );
}

#[test]
fn the_consolidated_member_holds_every_record_by_sensor_and_time_in_row_groups_of_one_sensor() {
    let dir = TempDir::new("by-sensor");
    let path = dir.path("b.lbl");
    let mut options = small_options();
    options.by_sensor_rows = 3;
    let mut w = BuildWriter::create(&path, &info(), &start(), options).unwrap();
    let mut written = write_layers(&mut w, 3, 1);
    send(&mut w, "Gas_Flow", 100, 7.0, 3, &mut written.recs); // late, and equal in time to an earlier one
    w.finish(true, &Finish::default()).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    let bytes = member_bytes(&a, layout::BY_SENSOR_MEMBER);
    let recs = read_records(bytes.clone());
    assert_eq!(sorted(recs.clone()), sorted(written.recs.clone()));
    let keys: Vec<(String, u64)> = recs.iter().map(|r| (r.0.clone(), r.1)).collect();
    let mut want = keys.clone();
    want.sort();
    assert_eq!(keys, want, "sorted by sensor, then time");
    let file = SerializedFileReader::new(Bytes::from(bytes)).unwrap();
    let mut at = 0usize;
    for g in file.metadata().row_groups() {
        let n = g.num_rows() as usize;
        assert!(n <= 3);
        assert!(
            recs[at..at + n].iter().all(|r| r.0 == recs[at].0),
            "a row group of one sensor"
        );
        at += n;
    }
    assert_eq!(at, recs.len());
}

// ---------------------------------------------------------------- the end

#[test]
fn end_json_says_how_the_build_ended_and_lists_the_chunks_after_the_last_layer() {
    let dir = TempDir::new("end");
    let (path, _) = finished(&dir, 2);
    let a = FileArchive::open_path(&path).unwrap();
    let end: EndJson = json(&a, layout::END_MEMBER);
    assert_eq!((end.layer_quantity, end.build_complete), (2, 1));
    assert_eq!(end.sensor_chunks.len(), 1);
    assert_eq!(
        read_records(member_bytes(&a, &end.sensor_chunks[0].member)),
        vec![("Gas_Flow".to_string(), 99_999, "3".to_string(), 2)]
    );
}

#[test]
fn the_index_has_a_row_for_every_data_member_with_its_footer_and_one_for_every_attachment() {
    let dir = TempDir::new("index");
    let (path, _) = finished(&dir, 3);
    let a = FileArchive::open_path(&path).unwrap();
    let index = member_bytes(&a, layout::INDEX_MEMBER);
    let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(index))
        .unwrap()
        .build()
        .unwrap();
    let mut names = Vec::new();
    let mut attachments = Vec::new();
    for batch in reader {
        let batch = batch.unwrap();
        let kind = batch.column_by_name(layout::INDEX_KIND).unwrap().clone();
        let kind = kind.as_any().downcast_ref::<UInt8Array>().unwrap();
        let n = batch.column_by_name(layout::INDEX_NAME).unwrap().clone();
        let n = n.as_any().downcast_ref::<StringArray>().unwrap();
        let off = batch.column_by_name(layout::INDEX_OFFSET).unwrap().clone();
        let off = off.as_any().downcast_ref::<UInt64Array>().unwrap();
        let footer = batch.column_by_name(layout::INDEX_FOOTER).unwrap().clone();
        let footer = footer
            .as_any()
            .downcast_ref::<arrow_array::BinaryArray>()
            .unwrap();
        for i in 0..batch.num_rows() {
            let m = a.find(n.value(i)).unwrap();
            assert_eq!(m.data_offset, off.value(i));
            let bytes = a.read_member(m, 1 << 30).unwrap();
            if kind.value(i) == layout::KIND_ATTACHMENT {
                assert!(footer.value(i).is_empty(), "an attachment is not Parquet");
                attachments.push(n.value(i).to_string());
                continue;
            }
            let len =
                u32::from_le_bytes(bytes[bytes.len() - 8..bytes.len() - 4].try_into().unwrap())
                    as usize;
            assert_eq!(
                footer.value(i),
                &bytes[bytes.len() - 8 - len..bytes.len() - 8],
                "{}",
                n.value(i)
            );
            names.push(n.value(i).to_string());
        }
    }
    let mut data: Vec<String> = a
        .members()
        .iter()
        .filter(|m| layout::is_data_member(&m.name) || m.name == layout::BY_SENSOR_MEMBER)
        .map(|m| m.name.clone())
        .collect();
    data.sort();
    names.sort();
    assert_eq!(names, data);
    attachments.sort();
    let mut expected = vec![
        "machine_configuration/machine_config.h5".to_string(),
        "machine_configuration/clearbox_runtime_config.json".to_string(),
        layout::correction_file_member(1),
        layout::inverse_correction_member(1),
    ];
    expected.sort();
    assert_eq!(attachments, expected);
}

// ---------------------------------------------------------------- crash and recovery

/// The file as a crash would leave it: `cut` bytes short of where it was when the writer was dropped.
fn crashed(dir: &TempDir, cut: u64) -> (PathBuf, Written) {
    let path = dir.path("c.lbl");
    let mut options = small_options();
    options.sensor_chunk_records = 4;
    let mut w = BuildWriter::create(&path, &info(), &start(), options).unwrap();
    let written = write_layers(&mut w, 3, 1);
    w.begin_layer(4).unwrap();
    Samples::make(4, 1, 500, PositionChannels::XY).append(&mut w, 1, PositionChannels::XY, 500);
    // a full chunk of layer 4 is appended after layer 3's record: the last member of the file
    let mut ignored = Vec::new();
    for k in 0..5 {
        send(&mut w, "Gas_Flow", 4_000 + k, 1.0, 4, &mut ignored);
    }
    w.flush().unwrap();
    drop(w);
    let len = fs::metadata(&path).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(len - cut)
        .unwrap();
    (path, written)
}

#[test]
fn recovery_keeps_the_complete_layers_and_ends_the_file_as_a_build_that_did_not_end() {
    let dir = TempDir::new("recover");
    let (path, written) = crashed(&dir, 0);
    assert!(
        FileArchive::open_path(&path).is_err(),
        "a crashed file has no directory"
    );
    let report = recover(&path, &small_options()).unwrap();
    assert_eq!((report.layers, report.ended), (3, false));
    let a = FileArchive::open_path(&path).unwrap();
    assert!(a.find(layout::END_MEMBER).is_none());
    assert_eq!(a.manifest().final_state, Some(false));
    assert_eq!(
        a.manifest().machine_config.as_deref(),
        Some("machine_configuration/machine_config.h5")
    );
    for ((layer, laser), samples) in &written.samples {
        assert_eq!(
            &read_laser(member_bytes(&a, &layout::laser_member(*laser, *layer))),
            samples
        );
    }
    assert!(
        a.find(&layout::laser_member(1, 4)).is_none(),
        "the layer in progress is cut"
    );
    // the records of the kept layers, and none of the layer in progress, in the chunks and in the consolidated member
    let kept: Vec<Rec> = written.recs.clone();
    assert_eq!(
        sorted(read_records(member_bytes(&a, layout::BY_SENSOR_MEMBER))),
        sorted(kept)
    );
    assert!(a.check_done().unwrap().damaged.is_empty());
}

#[test]
fn recovery_of_a_file_cut_inside_a_member_keeps_the_layers_before_it() {
    let dir = TempDir::new("recover-torn");
    let (path, _) = crashed(&dir, 7);
    assert_eq!(recover(&path, &small_options()).unwrap().layers, 3);
}

#[test]
fn recovery_after_a_finish_that_was_interrupted_past_end_json_keeps_the_build_ended() {
    let dir = TempDir::new("recover-end");
    let (path, written) = finished(&dir, 2);
    // cut the finished file back to the end of `end.json`, as an interruption just after it would leave it
    let raw = fs::read(&path).unwrap();
    let mut walker = Walker::new();
    walker.advance(&raw).unwrap();
    let end = walker
        .members()
        .iter()
        .find(|m| m.name == layout::END_MEMBER)
        .unwrap()
        .clone();
    fs::write(&path, &raw[..end.data_end() as usize]).unwrap();
    let report = recover(&path, &small_options()).unwrap();
    assert_eq!((report.layers, report.ended), (2, true));
    let a = FileArchive::open_path(&path).unwrap();
    let e: EndJson = json(&a, layout::END_MEMBER);
    assert_eq!(e.build_complete, 1);
    assert_eq!(
        sorted(read_records(member_bytes(&a, layout::BY_SENSOR_MEMBER))),
        sorted(written.recs)
    );
}

#[test]
fn recovery_of_a_build_that_never_ended_a_layer_keeps_its_start() {
    let dir = TempDir::new("recover-start");
    let path = dir.path("s.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), small_options()).unwrap();
    w.begin_layer(1).unwrap();
    Samples::make(1, 1, 300, PositionChannels::XY).append(&mut w, 1, PositionChannels::XY, 300);
    drop(w);
    let report = recover(&path, &small_options()).unwrap();
    assert_eq!(report.layers, 0);
    let a = FileArchive::open_path(&path).unwrap();
    assert!(a.find(layout::BUILD_MEMBER).is_some());
    assert!(a.find("machine_configuration/machine_config.h5").is_some());
    assert!(a.find(layout::BY_SENSOR_MEMBER).is_none());
}

#[test]
fn every_chunk_entry_points_at_its_member() {
    let dir = TempDir::new("chunk-offsets");
    let (path, _) = finished(&dir, 2);
    let a = FileArchive::open_path(&path).unwrap();
    let raw = fs::read(&path).unwrap();
    let mut chunks: Vec<ChunkEntry> = records(&a)
        .into_iter()
        .flat_map(|r| r.sensor_chunks)
        .collect();
    let end: EndJson = json(&a, layout::END_MEMBER);
    chunks.extend(end.sensor_chunks);
    for c in chunks {
        assert!(member_at(&raw, c.offset, &c.member).unwrap().is_some());
        assert_eq!(
            c.sha256,
            sha256(&raw[c.offset as usize..(c.offset + c.size) as usize])
        );
    }
}

#[test]
fn what_this_layout_cannot_store_is_refused_before_a_file_is_made() {
    let refused = |edit: &dyn Fn(&mut LaserInfo), why: &str| {
        let dir = TempDir::new("refused");
        let mut info = info();
        edit(&mut info.lasers[0]);
        let path = dir.path("x.lbl");
        let error = BuildWriter::create(&path, &info, &start(), small_options())
            .err()
            .unwrap_or_else(|| panic!("{why}: it was written"));
        assert!(
            matches!(error.kind(), ErrorKind::ValidationError { .. }),
            "{why}: {error}"
        );
        assert!(!path.exists(), "{why}: a file was made");
    };
    // an attribute that is not in the vocabulary (a unit of one that is, is)
    refused(
        &|l| l.attributes.push(("Head".into(), Attr::Text("A".into()))),
        "an attribute outside the vocabulary",
    );
    // a width that does not fit the int32 a position is stored as, or is no width at all
    for bits in [0u8, 33, 65] {
        refused(
            &|l| {
                l.axes[0].actual = Some(StreamInfo {
                    bit_resolution: Some(bits),
                    encoding: None,
                })
            },
            "a bit resolution outside 1 to 32",
        );
    }
    // a grid shape whose size does not fit a count is refused, and does not overflow
    refused(
        &|l| {
            let mut corrections = l.corrections.clone().unwrap_or_default();
            corrections.inverse = vec![0.0; 12];
            corrections.inverse_shape = [1 << 40, 1 << 40, 1 << 40];
            l.corrections = Some(corrections);
        },
        "a grid shape that overflows",
    );
    // an empty buffer does not excuse a shape that says there is a grid
    refused(
        &|l| {
            let mut corrections = l.corrections.clone().unwrap_or_default();
            corrections.inverse = Vec::new();
            corrections.inverse_shape = [2, 3, 2];
            l.corrections = Some(corrections);
        },
        "a shape without values",
    );
    // JSON has no NaN and no infinity: a number that is not finite is refused before the file is made, and the correction grid (binary) keeps its NaNs
    refused(
        &|l| {
            l.attributes
                .push(("Wavelength".into(), Attr::Float(f64::NAN)))
        },
        "a NaN attribute",
    );
    refused(
        &|l| {
            l.axes[0].smoothing = Some(SmoothingInfo {
                kernel: None,
                parameters: Some(f64::INFINITY),
            })
        },
        "an infinite smoothing parameter",
    );
    refused(
        &|l| {
            let mut corrections = l.corrections.clone().unwrap_or_default();
            corrections.power = Some(PowerCalibration {
                attributes: vec![],
                constants: vec![("a".into(), f64::NEG_INFINITY)],
            });
            l.corrections = Some(corrections);
        },
        "an infinite power constant",
    );
    // the first form's attributes are read, and never written
    refused(
        &|l| {
            l.attributes
                .push(("Rayleigh_Length".into(), Attr::Float(3.2)))
        },
        "a legacy attribute",
    );
    refused(&|l| l.axes.push(AxisInfo::both(Axis::X)), "an axis twice");
    refused(
        &|l| {
            l.axes.push(AxisInfo {
                axis: Axis::Z,
                actual: None,
                commanded: None,
                smoothing: None,
            })
        },
        "an axis with no stream",
    );
}

#[test]
fn what_a_laser_was_written_with_is_what_the_reader_gives_back() {
    let dir = TempDir::new("params-roundtrip");
    let (path, _) = finished(&dir, 2);
    let opened = open(production(), &path).unwrap();
    let build = opened.source().build().unwrap();
    assert_eq!(build.context.machine_serial.as_deref(), Some("M-1"));

    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    let p = laser.parameters.as_ref().expect("the laser's parameters");
    // the attributes, with the unit that went with them
    let wavelength = p.light_source.wavelength.as_ref().unwrap();
    assert_eq!(wavelength.value, 1070.0);
    assert_eq!(wavelength.unit.id.as_deref(), Some("nm"));
    // the axes: each stream has its own resolution, and the protocol is the laser's, shared by its axes
    assert_eq!(p.galvo_x.actual_bit_resolution, Some(18));
    assert_eq!(p.galvo_x.commanded_bit_resolution, Some(16));
    assert_eq!(p.galvo_x.smoothing_kernel.as_deref(), Some("GAUSSIAN"));
    assert_eq!(p.galvo_x.smoothing_parameters, Some(60.0));
    assert_eq!(p.galvo_x.protocol, Some(GalvoProtocol::Sl2100));
    assert_eq!(p.galvo_y.protocol, Some(GalvoProtocol::Sl2100));
    // laser 1 has no Z axis, and none is invented
    assert_eq!(p.galvo_z.actual_bit_resolution, None);
    assert_eq!(p.galvo_z.protocol, None);
    // the build's sample period, which every laser shares
    assert!(p.scanner_card.sample_period.is_some());

    // the captured width is on the channel, with the encoding the writer said (and none where it did not)
    let width = |name: &str| {
        laser
            .channels
            .iter()
            .find(|c| c.key.name() == Some(name))
            .and_then(|c| c.captured_width)
    };
    assert_eq!(
        width("Actual_X").map(|w| (w.bits, w.encoding)),
        Some((18, CapturedEncoding::TwosComplement))
    );
    assert_eq!(
        width("Commanded_X").map(|w| (w.bits, w.encoding)),
        Some((16, CapturedEncoding::Unknown))
    );
    assert_eq!(width("Actual_Y"), None);
}

/// A grayscale PNG of `columns` by `rows` whose pixel at (row, column) is `row * 16 + column`, at 8 or 16 bits.
fn png_frame(rows: u32, columns: u32, sixteen: bool) -> (Vec<u8>, Vec<u16>) {
    let values: Vec<u16> = (0..rows)
        .flat_map(|r| {
            (0..columns).map(move |c| (r * 16 + c) as u16 * if sixteen { 257 } else { 1 })
        })
        .collect();
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, columns, rows);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(if sixteen {
        png::BitDepth::Sixteen
    } else {
        png::BitDepth::Eight
    });
    let mut writer = encoder.write_header().unwrap();
    let raw: Vec<u8> = if sixteen {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    } else {
        values.iter().map(|v| *v as u8).collect()
    };
    writer.write_image_data(&raw).unwrap();
    writer.finish().unwrap();
    (bytes, values)
}

#[test]
fn camera_frames_grids_and_the_power_equation_are_read_back_as_they_were_written() {
    use build_log_model::{
        ChannelKey, ChannelKind, ColumnData, EquationKind, GridRequest, ImageFormat, ImageRegion,
        ImageRequest, LayerId, NumericType, ReadContext,
    };
    let dir = TempDir::new("frames");
    let path = dir.path("build.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), small_options()).unwrap();
    write_layers(&mut w, 2, 1);
    let (pre_1, pre_values) = png_frame(5, 6, false);
    let (post_1, _) = png_frame(5, 6, false);
    // a camera of 16-bit frames, and a frame of the first camera that is not the size of its others
    let (wide_1, _) = png_frame(5, 6, true);
    let (odd_2, _) = png_frame(6, 5, false);
    let member = |name: &str, bytes: &[u8]| SealMember {
        name: name.into(),
        source: MemberSource::Bytes(bytes.to_vec()),
    };
    w.attach(&[
        member("images/camera_1/layer_00001/pre.png", &pre_1),
        member("images/camera_1/layer_00001/post.png", &post_1),
        member("images/camera_2/layer_00001/post.png", &wide_1),
        member("images/camera_1/layer_00002/post.png", &odd_2),
    ])
    .unwrap();
    w.finish(
        true,
        &Finish {
            final_archive: false,
            expected: vec![],
        },
    )
    .unwrap();

    let opened = open(production(), &path).unwrap();
    let source = opened.source();
    let build = source.build().unwrap();

    // each camera and phase is a channel of the build, recorded in the layers that have a frame
    let channel = |phase: &str| {
        build
            .sensors
            .iter()
            .find(|c| c.key == ChannelKey::new(["camera_1", phase]))
            .unwrap_or_else(|| panic!("no channel for {phase}"))
    };
    let pre = channel("Pre_Exposure");
    assert_eq!(pre.kind, ChannelKind::Image);
    assert_eq!(
        pre.dtype,
        build_log_model::ChannelDType::Image(ImageFormat::new(5, 6, NumericType::U8))
    );
    assert!(pre.presence.get(LayerId(1)).is_some());
    assert!(pre.presence.get(LayerId(2)).is_none());
    assert!(channel("Post_Exposure").presence.get(LayerId(2)).is_some());
    assert!(build
        .sensors
        .iter()
        .any(|c| c.key == ChannelKey::new(["camera_2", "Post_Exposure"])));

    // a whole frame, and a region of it, as stored
    let context = ReadContext::new();
    let request = ImageRequest::new(LayerId(1), pre.key.clone());
    let whole = source.read_image(&request, &context).unwrap();
    let expected: Vec<u8> = pre_values.iter().map(|v| *v as u8).collect();
    assert_eq!(
        whole.pixels,
        ColumnData::U8(build_log_model::Shared::new(expected.clone()))
    );
    let region = ImageRegion::new(1..3, 2..5);
    let cut = source
        .read_image(&request.clone().with_region(region.clone()), &context)
        .unwrap();
    let wanted: Vec<u8> = (1..3usize)
        .flat_map(|r| {
            (2..5usize).map({
                let expected = &expected;
                move |c| expected[r * 6 + c]
            })
        })
        .collect();
    assert_eq!(cut.region, region);
    assert_eq!(
        cut.pixels,
        ColumnData::U8(build_log_model::Shared::new(wanted))
    );

    // a 16-bit frame keeps its 16 bits, and the metadata answers for a layer that has no frame
    let wide = source
        .read_image(
            &ImageRequest::new(LayerId(1), ChannelKey::new(["camera_2", "Post_Exposure"])),
            &context,
        )
        .unwrap();
    assert!(matches!(wide.pixels, ColumnData::U16(_)));
    assert!(matches!(
        source
            .read_image(&ImageRequest::new(LayerId(2), pre.key.clone()), &context)
            .unwrap_err()
            .kind(),
        ErrorKind::NotPresent { .. }
    ));
    // a frame that is not what its channel advertises is corrupt, and is not returned as if it were
    let odd = source
        .read_image(
            &ImageRequest::new(LayerId(2), channel("Post_Exposure").key.clone()),
            &context,
        )
        .unwrap_err();
    assert!(matches!(odd.kind(), ErrorKind::Corrupt { .. }), "{odd}");
    let outside = request.with_region(ImageRegion::new(0..9, 0..2));
    let error = source.read_image(&outside, &context).unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::InvalidIndex { what } if what.contains("5 rows by 6 columns")),
        "{error}"
    );

    // the grid: described in the laser's parameters, and read as it was written
    let laser = build.laser(&LaserKey::new("Laser_1", 1)).unwrap();
    let parameters = laser.parameters.as_ref().unwrap();
    assert_eq!(parameters.grids.len(), 1);
    assert_eq!(parameters.grids[0].name, "Inverse_Correction_Data");
    assert_eq!(parameters.grids[0].extents.as_slice(), [2, 3, 2]);
    let grid = source
        .read_grid(
            &GridRequest::new(laser.key.clone(), "Inverse_Correction_Data"),
            &context,
        )
        .unwrap();
    assert_eq!(grid.extents.as_slice(), [2, 3, 2]);
    assert_eq!(
        grid.values,
        ColumnData::F64(build_log_model::Shared::new(
            (0..12).map(f64::from).collect()
        ))
    );
    for asked in [
        GridRequest::new(laser.key.clone(), "Correction_Data"),
        GridRequest::new(LaserKey::new("Laser_2", 2), "Inverse_Correction_Data"),
    ] {
        assert!(matches!(
            source.read_grid(&asked, &context).unwrap_err().kind(),
            ErrorKind::NotPresent { .. }
        ));
    }

    // the power equation, by the names the file gave its constants, and where the correction file is
    let equation = parameters.light_source.volts_to_watts.as_ref().unwrap();
    assert_eq!(equation.kind, EquationKind::Linear);
    assert_eq!(equation.constant("a"), Some(1.5));
    assert_eq!(equation.constant("b"), Some(-0.25));
    assert!(parameters
        .extra
        .attribute("Correction_File/Member")
        .is_some());
    assert!(parameters.extra.attribute("Correction_File/Name").is_some());
}

#[test]
fn a_laser_with_a_focus_axis_stores_and_returns_its_streams() {
    use build_log_model::{ChannelKind, LayerId, ReadContext};
    let dir = TempDir::new("focus");
    let path = dir.path("build.lbl");
    let mut build = info();
    let mut laser = LaserInfo::new(1, PositionChannels::XYZ_FOCUS);
    laser.axes[3].actual = Some(StreamInfo {
        bit_resolution: Some(16),
        encoding: None,
    });
    build.lasers = vec![laser];
    let mut w = BuildWriter::create(&path, &build, &start(), small_options()).unwrap();
    w.begin_layer(1).unwrap();
    let focus: Vec<i32> = (0..300).map(|i| i * 5 - 700).collect();
    let other: Vec<i32> = (0..300).collect();
    let o = Some(other.as_slice());
    w.append_laser(
        1,
        &LaserBlock {
            positions: [o, o, o, Some(&focus), o, o, o, Some(&focus)],
            power: &[1.0; 300],
            state: &[1; 300],
        },
    )
    .unwrap();
    w.end_layer_windows(
        1,
        &[LaserWindow {
            laser: 1,
            start_us: 0,
            end_us: 3_000,
        }],
    )
    .unwrap();
    w.finish(
        true,
        &Finish {
            final_archive: true,
            expected: vec![],
        },
    )
    .unwrap();

    let opened = open(production(), &path).unwrap();
    let source = opened.source();
    let key = LaserKey::new("Laser_1", 1);
    let meta = source.build().unwrap();
    let kinds: Vec<_> = meta
        .laser(&key)
        .unwrap()
        .channels
        .iter()
        .map(|c| c.kind.clone())
        .collect();
    assert!(kinds.contains(&ChannelKind::ActualPosition { axis: Axis::Focus }));
    assert!(kinds.contains(&ChannelKind::CommandedPosition { axis: Axis::Focus }));
    let raw = source
        .read_raw_laser(LayerId(1), &key, &ReadContext::new())
        .unwrap();
    let axes: Vec<Axis> = raw.axes.iter().map(|a| a.axis).collect();
    assert_eq!(axes, [Axis::X, Axis::Y, Axis::Z, Axis::Focus]);
    let f = raw.axis(Axis::Focus).unwrap();
    assert_eq!(
        f.actual.as_ref().unwrap().values.as_slice(),
        focus.as_slice()
    );
    assert_eq!(f.actual.as_ref().unwrap().captured.unwrap().bits, 16);
    // the content digest covers the new channels
    assert!(open(production(), &path).unwrap().check_done().is_ok());
}

#[test]
fn a_layer_ends_when_the_caller_says_it_did_and_at_the_time_of_writing_when_it_does_not() {
    let dir = TempDir::new("ended");
    let path = dir.path("build.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), small_options()).unwrap();
    let window = |laser| LaserWindow {
        laser,
        start_us: 0,
        end_us: 10,
    };
    for (layer, ended) in [(1, Some(1_700_000_000_123_456)), (2, None)] {
        w.begin_layer(layer).unwrap();
        let x = [1, 2, 3, 4];
        let o = Some(x.as_slice());
        w.append_laser(
            1,
            &LaserBlock {
                positions: [o, o, None, None, o, o, None, None],
                power: &[1.0; 4],
                state: &[1; 4],
            },
        )
        .unwrap();
        w.end_layer_at(layer, &[window(1)], ended).unwrap();
    }
    w.finish(true, &Finish::default()).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    let recorded: Vec<i64> = records(&a).iter().map(|r| r.ended_utc).collect();
    assert_eq!(recorded[0], 1_700_000_000_123_456);
    // the second was stamped when it was written, which is after the first one's given time
    assert!(recorded[1] > 1_700_000_000_123_456);
}

#[test]
fn a_grid_meaning_is_spelled_in_words_and_words_this_version_does_not_know_read_as_unrecorded() {
    use build_log_model::{GridDecision, GridMeaning, GridNodes, GridValues};
    let guessed = GridMeaning::guess_like_vision(&[376_323.1], 600.0, 600.0, 20);
    let given = GridMeaning::new(GridNodes::FieldMm, GridValues::DisplacementMm);
    for meaning in [guessed, given] {
        let json = layout::GridMeaningJson::of(&meaning);
        let text = serde_json::to_string(&json).unwrap();
        let back: layout::GridMeaningJson = serde_json::from_str(&text).unwrap();
        assert_eq!(back.meaning(), Some(meaning), "{text}");
    }
    assert!(matches!(
        guessed.decided_by,
        GridDecision::VisionGuess { .. }
    ));
    // a later writer's words are not refused: the grid is read as unrecorded
    let mut later = layout::GridMeaningJson::of(&guessed);
    later.nodes = "galvo_codes_v2".into();
    assert_eq!(later.meaning(), None);
    let mut no_bits = layout::GridMeaningJson::of(&guessed);
    no_bits.bits = None;
    assert_eq!(no_bits.meaning(), None);
}
