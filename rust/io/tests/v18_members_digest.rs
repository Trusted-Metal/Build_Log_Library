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

//! The content digest of a V18 build of per-layer members (section 9 of `docs/layouts/v18-members.md`): **the writer records a leaf for every channel of every laser member, every
//! sensor chunk, the description and every attachment, and the root in `build/end.json`; the deep check recomputes every leaf from the decoded values and finds what was changed**.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use build_log_archive::{
    append_members, AppendOptions, FileArchive, GrowingArchive, MemberSource, SealMember,
    MANIFEST_MEMBER,
};
use build_log_io::adapters::v18::input::{
    Attr, BuildInfo, Calibration, CorrectionSet, LaserBlock, LaserInfo, LaserWindow,
    PositionChannels, RecordValue, SensorRecord,
};
use build_log_io::adapters::v18::layout::{self, EndJson, LayerRecord};
use build_log_io::adapters::v18::write::{self as members, recover, BuildWriter, Finish, Start};
use build_log_io::digest::{self, Combine, Leaves};
use build_log_io::dispatch::{follow, open, production};
use build_log_model::{CancelToken, ErrorKind, LayerId, ReadContext};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-v18-digest-{}-{}-{label}",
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

const MACHINE_CONFIG: &str = "machine_configuration/machine_config.h5";
const RUNTIME_CONFIG: &str = "machine_configuration/clearbox_runtime_config.json";

fn info() -> BuildInfo {
    let mut l1 = LaserInfo::new(1, PositionChannels::XY);
    l1.attributes = vec![("Wavelength".into(), Attr::Float(1070.0))];
    l1.corrections = Some(CorrectionSet {
        file: b"correction file bytes".to_vec(),
        file_attributes: vec![("Name".into(), Attr::Text("a.fc3".into()))],
        inverse: (0..12).map(f64::from).collect(),
        inverse_shape: [2, 3, 2],
        inverse_meaning: None,
        power: None,
    });
    BuildInfo {
        build_id: "digest-1".into(),
        layer_thickness: 0.03,
        machine_serial: String::new(),
        sample_period_s: 1e-5,
        software_name: "ClearBox Capture".into(),
        software_version: "1.1.0".into(),
        lasers: vec![l1, LaserInfo::new(2, PositionChannels::XYZ)],
        ..BuildInfo::default()
    }
}

/// The start, with the runtime configuration read from a file (so its leaf is the hash of a file, not of bytes in memory).
fn start(dir: &TempDir) -> Start {
    let runtime = dir.path("runtime.json");
    fs::write(&runtime, br#"{"capture": "runtime"}"#).unwrap();
    Start {
        machine_config: Some(SealMember {
            name: MACHINE_CONFIG.into(),
            source: MemberSource::Bytes(b"machine configuration bytes".to_vec()),
        }),
        members: vec![SealMember {
            name: RUNTIME_CONFIG.into(),
            source: MemberSource::File(runtime),
        }],
        sensors: vec![(
            "Chamber_Oxygen".into(),
            Calibration {
                output_units: "ppm".into(),
            },
        )],
    }
}

fn options() -> members::Options {
    let mut o = members::Options::default();
    o.page_rows = 1000;
    o.trim_holdback = 2000;
    o.sync_each_layer = false;
    o.sensor_chunk_records = 3;
    o.by_sensor_rows = 2;
    o
}

/// One laser's samples in one layer, by channel: six position channels (only those of the laser), power and state.
struct Samples {
    positions: [Vec<i32>; 8],
    power: Vec<f32>,
    state: Vec<u8>,
}

impl Samples {
    fn make(layer: u32, laser: u32, n: usize, channels: PositionChannels) -> Samples {
        Samples {
            positions: std::array::from_fn(|k| {
                if channels.has(k) {
                    (0..n)
                        .map(|i| {
                            (i as i32 * 7
                                + (k - usize::from(k >= 4)) as i32 * 101
                                + (layer * 3 + laser) as i32)
                                % 40_000
                                - 20_000
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }),
            power: (0..n)
                .map(|i| (i % 29) as f32 * 0.75 + layer as f32)
                .collect(),
            state: (0..n).map(|i| u8::from(i % 5 < 3)).collect(),
        }
    }

    fn append(&self, w: &mut BuildWriter, laser: u32, channels: PositionChannels) {
        let n = self.power.len();
        for at in (0..n).step_by(1500) {
            let end = (at + 1500).min(n);
            w.append_laser(
                laser,
                &LaserBlock {
                    positions: std::array::from_fn(|k| {
                        channels.has(k).then(|| &self.positions[k][at..end])
                    }),
                    power: &self.power[at..end],
                    state: &self.state[at..end],
                },
            )
            .unwrap();
        }
    }

    /// The leaf of each channel of the first `kept` samples, hashed here from the values as they were given.
    fn leaves(
        &self,
        kept: usize,
        channels: PositionChannels,
    ) -> std::collections::BTreeMap<String, String> {
        let hex = |bytes: Vec<u8>| digest::to_hex(&digest::sha256(&bytes));
        let mut out = std::collections::BTreeMap::new();
        for (k, name) in [
            "Actual_X",
            "Actual_Y",
            "Actual_Z",
            "Actual_Focus",
            "Commanded_X",
            "Commanded_Y",
            "Commanded_Z",
            "Commanded_Focus",
        ]
        .iter()
        .enumerate()
        {
            if channels.has(k) {
                out.insert(
                    name.to_string(),
                    hex(self.positions[k][..kept]
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect()),
                );
            }
        }
        out.insert(
            "Power".into(),
            hex(self.power[..kept]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect()),
        );
        out.insert("State".into(), hex(self.state[..kept].to_vec()));
        out
    }
}

fn record(w: &mut BuildWriter, sensor: &'static str, layer: u32, ts: u64, value: RecordValue<'_>) {
    w.record(&SensorRecord {
        sensor,
        layer,
        source_ts_ns: ts,
        value,
    })
    .unwrap();
}

/// What each laser kept in each layer, by (layer, laser): the samples given and how many were kept.
type Kept = Vec<((u32, u32), Samples, usize, PositionChannels)>;

/// Writes layers 1 to `layers`: laser 1 in every layer (trimmed a little in layer 1, past its hold-back in layer 2), laser 2 in odd layers; records of every kind of value.
fn write_layers(w: &mut BuildWriter, layers: u32) -> Kept {
    let mut kept = Kept::new();
    record(w, "Gas_Flow", 0, 1, RecordValue::F64(1.25));
    for layer in 1..=layers {
        w.begin_layer(layer).unwrap();
        let n = 6_000 + layer as usize * 333;
        let s1 = Samples::make(layer, 1, n, PositionChannels::XY);
        s1.append(w, 1, PositionChannels::XY);
        let trim = match layer {
            1 => 40,
            2 => 4_500,
            _ => 0,
        };
        if trim > 0 {
            w.discard_trailing(1, trim).unwrap();
        }
        let mut windows = vec![LaserWindow {
            laser: 1,
            start_us: 0,
            end_us: 10,
        }];
        if layer % 2 == 1 {
            let s2 = Samples::make(layer, 2, 2_222, PositionChannels::XYZ);
            s2.append(w, 2, PositionChannels::XYZ);
            windows.push(LaserWindow {
                laser: 2,
                start_us: 0,
                end_us: 10,
            });
            kept.push(((layer, 2), s2, 2_222, PositionChannels::XYZ));
        }
        kept.push(((layer, 1), s1, n - trim, PositionChannels::XY));
        let base = u64::from(layer) * 1_000;
        record(w, "Chamber_Oxygen", layer, base + 2, RecordValue::F64(20.5));
        record(w, "Chamber_Oxygen", layer, base + 1, RecordValue::I64(-7));
        record(w, "Door", layer, base + 3, RecordValue::Bool(true));
        record(w, "Label", layer, base + 4, RecordValue::Str("héllo"));
        record(w, "Blob", layer, base + 5, RecordValue::Bytes(&[0, 255, 1]));
        record(w, "Empty", layer, base + 6, RecordValue::Null);
        w.end_layer_windows(layer, &windows).unwrap();
    }
    record(w, "Gas_Flow", layers, 999_999, RecordValue::F64(9.5));
    kept
}

fn finished(dir: &TempDir, name: &str, layers: u32, final_archive: bool) -> (PathBuf, Kept) {
    let path = dir.path(name);
    let mut w = BuildWriter::create(&path, &info(), &start(dir), options()).unwrap();
    let kept = write_layers(&mut w, layers);
    w.finish(
        true,
        &Finish {
            final_archive,
            ..Finish::default()
        },
    )
    .unwrap();
    (path, kept)
}

fn json<T: serde::de::DeserializeOwned>(a: &FileArchive, name: &str) -> T {
    serde_json::from_slice(&a.read_member(a.find(name).unwrap(), u64::MAX).unwrap()).unwrap()
}

fn records_of(a: &FileArchive) -> Vec<LayerRecord> {
    a.members()
        .iter()
        .filter(|m| m.name.starts_with("build/layers/"))
        .map(|m| json(a, &m.name))
        .collect()
}

/// A copy of the finished archive at `from`, member by member in the same order, with `change` applied to each member's bytes; finished with the same manifest.
fn copy_with(from: &Path, to: &Path, change: impl Fn(&str, Vec<u8>) -> Vec<u8>) {
    let a = FileArchive::open_path(from).unwrap();
    let mut out = GrowingArchive::create(to, a.header().unwrap()).unwrap();
    for m in a
        .members()
        .iter()
        .skip(2)
        .filter(|m| m.name != MANIFEST_MEMBER)
    {
        let bytes = a.read_member(m, u64::MAX).unwrap();
        out.append(&m.name, &change(&m.name, bytes)).unwrap();
    }
    out.finish(a.manifest()).unwrap();
}

/// A change to a member's bytes, by its name.
type Change = Box<dyn Fn(&str, Vec<u8>) -> Vec<u8>>;

fn content(path: &Path) -> digest::ContentCheck {
    open(production(), path)
        .unwrap()
        .check_done()
        .unwrap()
        .content
        .expect("a content check")
}

// ---------------------------------------------------------------- the writer

#[test]
fn the_leaves_a_writer_records_are_the_hashes_of_the_samples_it_kept_trims_included() {
    let dir = TempDir::new("leaves");
    let (path, kept) = finished(&dir, "b.lbl", 3, true);
    let a = FileArchive::open_path(&path).unwrap();
    let records = records_of(&a);
    for ((layer, laser), samples, n, channels) in &kept {
        let entry = records
            .iter()
            .find(|r| r.layer == *layer)
            .and_then(|r| r.lasers.iter().find(|e| e.laser == *laser))
            .unwrap();
        assert_eq!(entry.rows, *n as u64);
        assert_eq!(
            entry.leaves,
            samples.leaves(*n, *channels),
            "layer {layer} laser {laser}"
        );
    }
    // every chunk has a leaf, and the end the build-level leaves and the root
    assert!(records
        .iter()
        .flat_map(|r| &r.sensor_chunks)
        .all(|c| digest::from_hex(&c.leaf).is_some()));
    let end: EndJson = json(&a, "build/end.json");
    let d = end.digest.expect("a digest");
    assert_eq!(d.version, 0);
    let mut attachments = vec![
        layout::correction_file_member(1),
        layout::inverse_correction_member(1),
        MACHINE_CONFIG.to_string(),
        RUNTIME_CONFIG.to_string(),
    ];
    attachments.sort();
    assert_eq!(
        d.attachments.keys().cloned().collect::<Vec<_>>(),
        attachments,
        "every attachment of the start, and nothing else"
    );
    assert_eq!(
        d.attachments[RUNTIME_CONFIG],
        digest::to_hex(&digest::sha256(br#"{"capture": "runtime"}"#))
    );
    // the root is the combination of every leaf the file declares
    let mut leaves = Leaves::new();
    for r in &records {
        for e in &r.lasers {
            for (c, h) in &e.leaves {
                leaves.insert(
                    digest::sample_key(r.layer, e.laser, c),
                    digest::from_hex(h).unwrap(),
                );
            }
        }
        for c in &r.sensor_chunks {
            leaves.insert(
                digest::chunk_key(c.chunk),
                digest::from_hex(&c.leaf).unwrap(),
            );
        }
    }
    for c in &end.sensor_chunks {
        leaves.insert(
            digest::chunk_key(c.chunk),
            digest::from_hex(&c.leaf).unwrap(),
        );
    }
    leaves.insert(digest::META.into(), digest::from_hex(&d.meta).unwrap());
    for (name, h) in &d.attachments {
        leaves.insert(digest::attachment_key(name), digest::from_hex(h).unwrap());
    }
    assert_eq!(digest::to_hex(&digest::root(&leaves)), d.root);
}

// ---------------------------------------------------------------- the deep check

#[test]
fn a_finished_final_build_is_done_and_its_content_is_what_it_declares() {
    let dir = TempDir::new("done");
    let (path, _) = finished(&dir, "b.lbl", 3, true);
    let done = open(production(), &path).unwrap().check_done().unwrap();
    let c = done.content.clone().expect("a content check");
    assert!(c.is_ok(), "{c:?}");
    assert!(done.is_done(), "{done:?}");
    assert_eq!(c.declared_root.as_deref(), Some(c.computed_root.as_str()));
    assert!(c.outside_root.is_empty());
    // laser 1 has 6 channels (4 positions, power, state) in 3 layers, laser 2 has 8 in 2 layers; the chunks, the description and 4 attachments
    let a = FileArchive::open_path(&path).unwrap();
    let chunks = records_of(&a)
        .iter()
        .map(|r| r.sensor_chunks.len())
        .sum::<usize>()
        + json::<EndJson>(&a, "build/end.json").sensor_chunks.len();
    assert_eq!(c.leaves, 6 * 3 + 8 * 2 + chunks + 1 + 4);
}

#[test]
fn a_change_to_any_part_of_the_content_is_found_and_named() {
    let dir = TempDir::new("tampered");
    let (path, _) = finished(&dir, "b.lbl", 3, true);
    let flip_hex = |text: &str, at: &str| -> String {
        // one hex digit of the first leaf after `at`, changed, so the member keeps its length
        let i = text.find(at).unwrap() + at.len();
        let j = i + text[i..].find(|c: char| c.is_ascii_hexdigit()).unwrap();
        let mut b = text.as_bytes().to_vec();
        b[j] = if b[j] == b'0' { b'1' } else { b'0' };
        String::from_utf8(b).unwrap()
    };
    let first_chunk = {
        let a = FileArchive::open_path(&path).unwrap();
        a.read_member(
            a.find("build/sensors/chunk_000001.parquet").unwrap(),
            u64::MAX,
        )
        .unwrap()
    };
    let cases: Vec<(&str, Change, &str)> = vec![
        (
            "a leaf in a layer record",
            Box::new(move |name, bytes| {
                if name == "build/layers/layer_00002.json" {
                    flip_hex(&String::from_utf8(bytes).unwrap(), "\"Power\":\"").into_bytes()
                } else {
                    bytes
                }
            }),
            "the values of `Power` in `build/lasers/laser_1/layer_00002.parquet`",
        ),
        (
            "an attachment's bytes",
            Box::new(|name, mut bytes| {
                if name == MACHINE_CONFIG {
                    bytes[0] ^= 1;
                }
                bytes
            }),
            "the bytes of `machine_configuration/machine_config.h5`",
        ),
        (
            "a laser member's bytes",
            Box::new(|name, mut bytes| {
                if name == "build/lasers/laser_2/layer_00003.parquet" {
                    let at = bytes.len() / 3;
                    bytes[at] ^= 0x40;
                }
                bytes
            }),
            "the bytes of `build/lasers/laser_2/layer_00003.parquet` do not match its SHA-256",
        ),
        (
            "the consolidated sensor member",
            Box::new(move |name, bytes| {
                // a valid sensor member, with other records: the first chunk's
                if name == "build/sensors/by_sensor.parquet" {
                    first_chunk.clone()
                } else {
                    bytes
                }
            }),
            "that are not the chunks'",
        ),
    ];
    for (what, change, expected) in cases {
        let changed = dir.path("changed.lbl");
        let _ = fs::remove_file(&changed);
        copy_with(&path, &changed, change);
        let c = content(&changed);
        assert!(!c.is_ok(), "{what}: {c:?}");
        assert!(
            c.mismatches.iter().any(|m| m.contains(expected)),
            "{what}: {:#?}",
            c.mismatches
        );
    }
    // the root alone: everything matches, and the root does not
    let changed = dir.path("root.lbl");
    copy_with(&path, &changed, |name, bytes| {
        if name == "build/end.json" {
            flip_hex(&String::from_utf8(bytes).unwrap(), "\"root\": \"").into_bytes()
        } else {
            bytes
        }
    });
    let c = content(&changed);
    assert!(c.mismatches.is_empty(), "{:?}", c.mismatches);
    assert_ne!(c.declared_root.as_deref(), Some(c.computed_root.as_str()));
    assert!(!c.is_ok());
    // an unchanged copy (other offsets, the same content) is what it declares
    let copy = dir.path("copy.lbl");
    copy_with(&path, &copy, |_, bytes| bytes);
    assert!(content(&copy).is_ok());
}

/// The index with the Parquet footers of two of its members swapped: a valid index, and one that every other field of every row agrees with.
fn index_with_swapped_footers(bytes: Vec<u8>) -> Vec<u8> {
    use arrow_array::{Array, ArrayRef, BinaryArray, RecordBatch};
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use parquet::arrow::ArrowWriter;
    let batches: Vec<RecordBatch> =
        ParquetRecordBatchReaderBuilder::try_new(bytes::Bytes::from(bytes))
            .unwrap()
            .build()
            .unwrap()
            .map(|b| b.unwrap())
            .collect();
    assert_eq!(batches.len(), 1, "a small index is one batch");
    let batch = &batches[0];
    let at = batch.schema().index_of(layout::INDEX_FOOTER).unwrap();
    let footers = batch
        .column(at)
        .as_any()
        .downcast_ref::<BinaryArray>()
        .unwrap();
    let mut kept: Vec<Vec<u8>> = (0..footers.len())
        .map(|i| footers.value(i).to_vec())
        .collect();
    let rows: Vec<usize> = (0..kept.len()).filter(|&i| !kept[i].is_empty()).collect();
    assert!(rows.len() >= 2 && kept[rows[0]] != kept[rows[1]]);
    kept.swap(rows[0], rows[1]);
    let swapped: ArrayRef = Arc::new(BinaryArray::from_iter_values(kept));
    let mut columns = batch.columns().to_vec();
    columns[at] = swapped;
    let batch = RecordBatch::try_new(batch.schema(), columns).unwrap();
    let mut out = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut out, batch.schema(), None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    out
}

#[test]
fn an_index_whose_footers_are_not_the_members_own_is_not_accepted_as_done() {
    let dir = TempDir::new("footers");
    let (path, _) = finished(&dir, "b.lbl", 3, true);
    assert!(content(&path).is_ok());
    let changed = dir.path("swapped.lbl");
    copy_with(&path, &changed, |name, bytes| {
        if name == "build/index.parquet" {
            index_with_swapped_footers(bytes)
        } else {
            bytes
        }
    });
    let c = content(&changed);
    assert!(!c.is_ok(), "{c:?}");
    assert!(
        c.mismatches
            .iter()
            .any(|m| m.contains("the footer the index keeps of")),
        "{:#?}",
        c.mismatches
    );
    assert!(!open(production(), &changed)
        .unwrap()
        .check_done()
        .unwrap()
        .is_done());
}
#[test]
fn a_member_appended_after_the_end_is_outside_the_root_and_does_not_undo_the_check() {
    let dir = TempDir::new("late");
    let (path, _) = finished(&dir, "b.lbl", 2, false);
    append_members(
        &path,
        &AppendOptions::new()
            .with_member("logs/capture.log", MemberSource::Bytes(b"a log".to_vec()))
            .with_final(true),
    )
    .unwrap();
    let done = open(production(), &path).unwrap().check_done().unwrap();
    let c = done.content.clone().unwrap();
    assert!(c.is_ok(), "{c:?}");
    assert_eq!(c.outside_root, vec!["logs/capture.log".to_string()]);
    assert!(done.is_done(), "{done:?}");
}

#[test]
fn a_recovered_build_declares_no_root_and_is_not_done() {
    let dir = TempDir::new("recovered");
    let path = dir.path("b.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(&dir), options()).unwrap();
    write_layers(&mut w, 2);
    drop(w);
    recover(&path, &options()).unwrap();
    let done = open(production(), &path).unwrap().check_done().unwrap();
    let c = done.content.clone().unwrap();
    assert_eq!(c.declared_root, None);
    assert!(
        c.mismatches.iter().any(|m| m.contains("did not end")),
        "{c:?}"
    );
    assert_eq!(c.mismatches.len(), 1, "{c:?}");
    assert!(!done.is_done());
}

#[test]
fn the_done_check_can_be_cancelled_and_reports_the_bytes_it_has_read() {
    let dir = TempDir::new("progress");
    let (path, _) = finished(&dir, "b.lbl", 3, true);
    let opened = open(production(), &path).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let e = opened
        .check_done_with(&ReadContext::new().with_cancel(cancel))
        .unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Cancelled), "{e}");
    let seen: Arc<Mutex<Vec<(u64, u64)>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let context = ReadContext::new().with_progress(Arc::new(move |done: u64, total: u64| {
        sink.lock().unwrap().push((done, total));
    }));
    let done = opened.check_done_with(&context).unwrap();
    assert!(done.is_done(), "{done:?}");
    let seen = seen.lock().unwrap();
    let total = seen[0].1;
    assert!(seen.iter().all(|&(d, t)| t == total && d <= total));
    assert_eq!(seen.iter().map(|s| s.0).max(), Some(total));
    assert_eq!(
        seen.len(),
        done.content.unwrap().members,
        "one report a member"
    );
}
// ---------------------------------------------------------------- a layer as it arrives

#[test]
fn each_layer_of_a_growing_build_checks_as_it_arrives_and_a_damaged_one_is_named() {
    let dir = TempDir::new("layers");
    let path = dir.path("growing.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(&dir), options()).unwrap();
    record(&mut w, "Gas_Flow", 0, 1, RecordValue::F64(1.25));
    let f = follow(production(), &path).unwrap();
    for layer in 1..=3 {
        w.begin_layer(layer).unwrap();
        Samples::make(layer, 1, 5_000, PositionChannels::XY).append(
            &mut w,
            1,
            PositionChannels::XY,
        );
        record(
            &mut w,
            "Chamber_Oxygen",
            layer,
            u64::from(layer),
            RecordValue::F64(20.0),
        );
        w.end_layer_windows(
            layer,
            &[LaserWindow {
                laser: 1,
                start_us: 0,
                end_us: 1,
            }],
        )
        .unwrap();
        assert_eq!(f.refresh().unwrap().layers_added, vec![LayerId(layer)]);
        let check = f.source().verify_layer(LayerId(layer)).unwrap();
        assert!(check.is_ok(), "{check:?}");
        assert_eq!(check.members, 2, "a laser member and a chunk");
        // the layer's digest: its samples' leaves and its chunks', as its record declares them
        let a_record: LayerRecord = {
            let raw = fs::read(&path).unwrap();
            let mut walker = build_log_archive::Walker::new();
            walker.advance(&raw).unwrap();
            let m = walker
                .members()
                .iter()
                .find(|m| m.name == format!("build/layers/layer_{layer:05}.json"))
                .unwrap()
                .clone();
            serde_json::from_slice(&raw[m.data_offset as usize..m.data_end() as usize]).unwrap()
        };
        let mut leaves = Leaves::new();
        for e in &a_record.lasers {
            for (c, h) in &e.leaves {
                leaves.insert(
                    digest::sample_key(layer, e.laser, c),
                    digest::from_hex(h).unwrap(),
                );
            }
        }
        for c in &a_record.sensor_chunks {
            leaves.insert(
                digest::chunk_key(c.chunk),
                digest::from_hex(&c.leaf).unwrap(),
            );
        }
        assert_eq!(
            check.digest,
            digest::to_hex(&digest::combine(Combine::Layer, &leaves))
        );
    }
    assert!(f.source().verify_layer(LayerId(9)).is_err());
    w.finish(true, &Finish::default()).unwrap();

    // the same file with one byte of layer 2's laser member changed: layer 2 is named, the others check
    let raw = fs::read(&path).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    let m = a.find("build/lasers/laser_1/layer_00002.parquet").unwrap();
    let mut damaged = raw.clone();
    damaged[(m.data_offset + m.size / 2) as usize] ^= 0x10;
    let copy = dir.path("damaged.lbl");
    fs::write(&copy, &damaged).unwrap();
    let f = follow(production(), &copy).unwrap();
    assert!(f.source().verify_layer(LayerId(1)).unwrap().is_ok());
    assert!(f.source().verify_layer(LayerId(3)).unwrap().is_ok());
    let bad = f.source().verify_layer(LayerId(2)).unwrap();
    assert!(
        bad.mismatches
            .iter()
            .any(|x| x.contains("layer_00002.parquet")),
        "{bad:?}"
    );
}
