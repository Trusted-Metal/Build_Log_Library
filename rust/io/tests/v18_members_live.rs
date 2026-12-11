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

//! Following a V18 build of per-layer members while it is written (`docs/layouts/v18-members.md`, section 8): **a layer is visible once it is complete and never before, and what a
//! follower reads is what the finished file reads**. The writer and the follower are in one process here; they share nothing but the file, as two processes would.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_archive::{FileState, Walker};
use build_log_io::adapters::v18::input::{
    BuildInfo, LaserBlock, LaserInfo, LaserWindow, PositionChannels, RecordValue, SensorRecord,
};
use build_log_io::adapters::v18::write::{self as members, Finish, Start};
use build_log_io::dispatch::{follow, open, production, Following};
use build_log_model::{
    BuildSource, ChannelKey, ColumnRequest, ErrorKind, EventPlace, EventRequest, LaserKey, LayerId,
    Outcome, ReadContext,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-v18-live-{}-{}-{label}",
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

fn info() -> BuildInfo {
    BuildInfo {
        build_id: "live-1".into(),
        date: "2026-12-07".into(),
        username: "op".into(),
        alloy: "Ti64".into(),
        project_id: "P-9".into(),
        number_of_parts: 3,
        layer_thickness: 0.03,
        layer_thickness_units: "mm".into(),
        source_mcf_name: "machine.mcf".into(),
        source_mcf_hash: "abc".into(),
        software_name: "ClearBox Capture".into(),
        software_version: "1.1.0".into(),
        machine_serial: String::new(),
        sample_period_s: 1e-5,
        lasers: vec![
            LaserInfo::new(1, PositionChannels::XY),
            LaserInfo::new(2, PositionChannels::XYZ),
        ],
    }
}

fn options() -> members::Options {
    let mut o = members::Options::default();
    o.page_rows = 1000;
    o.trim_holdback = 2000;
    // a layer must be visible to a follower without an fsync: visibility is not durability
    o.sync_each_layer = false;
    o.sensor_chunk_records = 3;
    o.by_sensor_rows = 2;
    o
}

fn channels_of(laser: u32) -> PositionChannels {
    if laser == 1 {
        PositionChannels::XY
    } else {
        PositionChannels::XYZ
    }
}

/// `n` samples of one laser in one layer, handed over in blocks of 1,000.
fn append(w: &mut members::BuildWriter, laser: u32, layer: u32, n: usize) {
    let channels = channels_of(laser);
    let positions: [Vec<i32>; 8] = std::array::from_fn(|k| {
        (0..n)
            .map(|i| {
                ((i * 5 + (k - usize::from(k >= 4)) * 333) as i32 + (layer * 13 + laser) as i32)
                    % 60_000
            })
            .collect()
    });
    let power: Vec<f32> = (0..n).map(|i| ((i % 37) as f32) * 0.5).collect();
    let state: Vec<u8> = (0..n).map(|i| u8::from(i % 7 < 4)).collect();
    let mut at = 0;
    while at < n {
        let end = (at + 1000).min(n);
        w.append_laser(
            laser,
            &LaserBlock {
                positions: std::array::from_fn(|k| channels.has(k).then(|| &positions[k][at..end])),
                power: &power[at..end],
                state: &state[at..end],
            },
        )
        .unwrap();
        at = end;
    }
}

fn record(w: &mut members::BuildWriter, sensor: &'static str, layer: u32, ts: u64) {
    w.record(&SensorRecord {
        sensor,
        layer,
        source_ts_ns: ts,
        value: RecordValue::F64(ts as f64 / 3.0),
    })
    .unwrap();
}

/// Writes layer `layer` whole: laser 1 always, laser 2 in odd layers, and sensor records.
fn write_layer(w: &mut members::BuildWriter, layer: u32) {
    let windows = fill_layer(w, layer);
    w.end_layer_windows(layer, &windows).unwrap();
}

/// Begins layer `layer` and writes what it holds, without ending it; returns the lasers' windows.
fn fill_layer(w: &mut members::BuildWriter, layer: u32) -> Vec<LaserWindow> {
    w.begin_layer(layer).unwrap();
    let n1 = 4_000 + layer as usize * 1_111;
    append(w, 1, layer, n1);
    let mut windows = vec![LaserWindow {
        laser: 1,
        start_us: i64::from(layer) * 1_000_000,
        end_us: i64::from(layer) * 1_000_000 + n1 as i64 * 10,
    }];
    if layer % 2 == 1 {
        append(w, 2, layer, 2_500);
        windows.push(LaserWindow {
            laser: 2,
            start_us: i64::from(layer) * 1_000_000,
            end_us: i64::from(layer) * 1_000_000 + 25_000,
        });
    }
    for k in 0..4 {
        record(w, "Chamber_Oxygen", layer, u64::from(layer) * 10_000 + k);
    }
    record(w, "Gas_Flow", layer, u64::from(layer) * 10_000 + 7);
    windows
}

/// A whole build of `layers` layers, finished.
fn write_build(path: &Path, layers: u32) {
    let mut w = members::BuildWriter::create(path, &info(), &Start::default(), options()).unwrap();
    record(&mut w, "Gas_Flow", 0, 5);
    for layer in 1..=layers {
        write_layer(&mut w, layer);
    }
    record(&mut w, "Gas_Flow", layers, 999_999);
    w.finish(true, &Finish::default()).unwrap();
}

fn laser(n: u32) -> LaserKey {
    LaserKey::new(format!("Laser_{n}"), n)
}

const CHANNELS: [&str; 8] = [
    "Power",
    "State",
    "Actual_X",
    "Actual_Y",
    "Actual_Z",
    "Commanded_X",
    "Commanded_Y",
    "Commanded_Z",
];

/// Every column and every sensor place of `layers` read the same from `live` as from `whole`, and the layers' metadata is the same.
fn assert_reads_as(live: &dyn BuildSource, whole: &dyn BuildSource, layers: &[u32]) {
    let context = ReadContext::new();
    for &layer in layers {
        assert_eq!(
            live.layer_meta(LayerId(layer)).unwrap().lasers.len(),
            whole.layer_meta(LayerId(layer)).unwrap().lasers.len()
        );
        for l in [1, 2] {
            for channel in CHANNELS {
                let r =
                    ColumnRequest::new(LayerId(layer), Some(laser(l)), ChannelKey::new([channel]));
                match (live.read(&r, &context), whole.read(&r, &context)) {
                    (Ok(x), Ok(y)) => assert_eq!(x, y, "{layer} {l} {channel}"),
                    (Err(x), Err(y)) => assert_eq!(x.to_string(), y.to_string()),
                    (x, y) => panic!("{layer} {l} {channel}: {x:?} against {y:?}"),
                }
            }
        }
    }
    for sensor in ["Chamber_Oxygen", "Gas_Flow"] {
        let kind = whole.build().unwrap().events[0].kind.clone();
        for place in layers.iter().map(|&l| EventPlace::Layer(LayerId(l))) {
            let r = EventRequest::new(kind.clone(), vec![sensor.to_string()], place);
            match (
                live.read_events(&r, &context),
                whole.read_events(&r, &context),
            ) {
                (Ok(x), Ok(y)) => assert_eq!(x, y, "{sensor} {place:?}"),
                (Err(x), Err(y)) => assert_eq!(x.to_string(), y.to_string()),
                (x, y) => panic!("{sensor} {place:?}: {x:?} against {y:?}"),
            }
        }
    }
}

fn ids(v: &[u32]) -> Vec<LayerId> {
    v.iter().map(|&l| LayerId(l)).collect()
}

#[test]
fn a_layer_is_visible_once_its_writer_ends_it_and_reads_as_the_finished_file_does() {
    let dir = TempDir::new("follow");
    let (path, reference) = (dir.path("growing.lbl"), dir.path("whole.lbl"));
    write_build(&reference, 4);
    let whole = open(production(), &reference).unwrap();

    let mut w = members::BuildWriter::create(&path, &info(), &Start::default(), options()).unwrap();
    record(&mut w, "Gas_Flow", 0, 5);
    let followed: Following = follow(production(), &path).unwrap();
    assert_eq!(
        (followed.key().to_string().as_str(), followed.adapter()),
        ("18", "v18")
    );
    let live = followed.source();
    let start = live.revision().unwrap();
    assert!(live.layers().unwrap().is_empty());
    assert_eq!(
        live.overview().unwrap().quality.outcome,
        Outcome::InProgress
    );
    assert_eq!(
        live.overview().unwrap().identity,
        whole.source().overview().unwrap().identity
    );

    for layer in 1..=4 {
        // the layer is being written, and is not visible
        let windows = fill_layer(&mut w, layer);
        let before = followed.refresh().unwrap();
        assert!(before.layers_added.is_empty(), "{before:?}");
        assert_eq!(before.revision, live.revision().unwrap());
        assert_eq!(live.layers().unwrap().len(), layer as usize - 1);
        w.end_layer_windows(layer, &windows).unwrap();

        let after = followed.refresh().unwrap();
        assert_eq!(after.layers_added, ids(&[layer]));
        assert!(after.revision > before.revision);
        assert!(!after.ended && !after.finished && after.stalled.is_none());
        assert_eq!(
            live.layers().unwrap(),
            ids(&(1..=layer).collect::<Vec<_>>())
        );
        assert_eq!(live.build().unwrap().layers.ids().count(), layer as usize);
        // the last layer gets a record after it ends, which the follower sees at the end
        if layer < 4 {
            assert_reads_as(live, whole.source(), &[layer]);
        }
        // nothing new: the same revision
        assert_eq!(followed.refresh().unwrap().revision, after.revision);
    }
    let before_end = live.revision().unwrap();
    assert!(before_end > start);
    record(&mut w, "Gas_Flow", 4, 999_999);
    w.finish(true, &Finish::default()).unwrap();
    let end = followed.refresh().unwrap();
    assert!(
        end.ended && end.finished && end.layers_added.is_empty(),
        "{end:?}"
    );
    assert!(end.revision > before_end);
    assert_eq!(live.overview().unwrap().quality.outcome, Outcome::Complete);
    assert_eq!(live.overview().unwrap().layers_declared, Some(4));
    assert_reads_as(live, whole.source(), &[1, 2, 3, 4]);
    assert_eq!(
        live.build().unwrap().events,
        whole.source().build().unwrap().events
    );
    let after_finish = followed.refresh().unwrap();
    assert_eq!(after_finish.revision, end.revision);
    assert!(after_finish.finished);
    assert_eq!(followed.check_file(), FileState::Unchanged);
}

/// The members of a finished file, in the order of the file.
fn members_of(bytes: &[u8]) -> Vec<build_log_archive::Member> {
    let mut walker = Walker::new();
    walker.advance(bytes).unwrap();
    walker.members().to_vec()
}

#[test]
fn a_file_that_arrives_in_pieces_shows_each_layer_when_its_record_is_whole_and_never_before() {
    let dir = TempDir::new("pieces");
    let (path, reference) = (dir.path("growing.lbl"), dir.path("whole.lbl"));
    write_build(&reference, 5);
    let raw = fs::read(&reference).unwrap();
    let members = members_of(&raw);
    let record_end = |layer: u32| {
        members
            .iter()
            .find(|m| m.name == format!("build/layers/layer_{layer:05}.json"))
            .unwrap()
            .data_end() as usize
    };
    let build_end = members
        .iter()
        .find(|m| m.name == "build/build.json")
        .unwrap()
        .data_end() as usize;
    let mut file = fs::File::create(&path).unwrap();
    let mut followed: Option<Following> = None;
    let mut written = 0;
    // a prime step, so the cuts fall everywhere: in headers, in members, in records
    for step in (0..raw.len()).step_by(3_989).skip(1).chain([raw.len()]) {
        file.write_all(&raw[written..step]).unwrap();
        written = step;
        let Some(f) = &followed else {
            match follow(production(), &path) {
                Ok(f) => {
                    assert!(
                        written >= build_end,
                        "followed before the build level was whole"
                    );
                    followed = Some(f);
                }
                Err(e) => assert!(
                    matches!(e.kind(), ErrorKind::NotPresent { .. }) && written < build_end,
                    "{e}"
                ),
            }
            continue;
        };
        let refresh = f.refresh().unwrap();
        assert_eq!(refresh.stalled, None, "at {written}");
        let visible: Vec<u32> = f.source().layers().unwrap().iter().map(|l| l.0).collect();
        let whole: Vec<u32> = (1..=5).filter(|&l| record_end(l) <= written).collect();
        assert_eq!(visible, whole, "at {written} bytes");
    }
    let f = followed.unwrap();
    let last = f.refresh().unwrap();
    assert!(last.finished && last.ended);
    let opened = open(production(), &reference).unwrap();
    assert_reads_as(f.source(), opened.source(), &[1, 2, 3, 4, 5]);
}

#[test]
fn bytes_that_are_not_yet_what_was_written_stall_the_walk_until_they_are() {
    let dir = TempDir::new("stall");
    let (path, reference) = (dir.path("growing.lbl"), dir.path("whole.lbl"));
    write_build(&reference, 3);
    let raw = fs::read(&reference).unwrap();
    let members = members_of(&raw);
    let second = members
        .iter()
        .find(|m| m.name == "build/layers/layer_00002.json")
        .unwrap()
        .clone();
    // the file as a reader can see it on Windows while a write is in flight: its length is there and its bytes are not (zeros)
    let mut seen = raw[..second.data_end() as usize].to_vec();
    seen[second.data_offset as usize..].fill(0);
    fs::write(&path, &seen).unwrap();
    let f = follow(production(), &path).unwrap();
    assert_eq!(f.source().layers().unwrap(), ids(&[1]));
    let r = f.refresh().unwrap();
    assert!(
        r.stalled.as_deref().is_some_and(|s| s.contains("CRC-32")),
        "{r:?}"
    );
    // the record's bytes arrive
    fs::write(&path, &raw[..second.data_end() as usize]).unwrap();
    let r = f.refresh().unwrap();
    assert_eq!((r.layers_added, r.stalled), (ids(&[2]), None));

    // a local header that is not there yet (zeros where the next member starts) is no member and no damage
    let next = members
        .iter()
        .find(|m| m.header_offset == second.data_end())
        .unwrap();
    let mut seen = raw[..next.data_end() as usize].to_vec();
    seen[next.header_offset as usize..].fill(0);
    fs::write(&path, &seen).unwrap();
    let r = f.refresh().unwrap();
    assert!(r.stalled.is_some() && r.layers_added.is_empty(), "{r:?}");
    fs::write(&path, &raw).unwrap();
    let r = f.refresh().unwrap();
    assert_eq!(
        (r.layers_added, r.stalled, r.finished),
        (ids(&[3]), None, true)
    );
    assert_reads_as(
        f.source(),
        open(production(), &reference).unwrap().source(),
        &[1, 2, 3],
    );
}

#[test]
fn a_file_that_becomes_shorter_is_a_changed_file_and_is_not_read() {
    let dir = TempDir::new("shorter");
    let path = dir.path("growing.lbl");
    let mut w = members::BuildWriter::create(&path, &info(), &Start::default(), options()).unwrap();
    write_layer(&mut w, 1);
    write_layer(&mut w, 2);
    drop(w);
    let f = follow(production(), &path).unwrap();
    assert_eq!(f.source().layers().unwrap(), ids(&[1, 2]));
    let len = fs::metadata(&path).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(len - 10)
        .unwrap();
    assert_eq!(f.check_file(), FileState::Modified);
    let changed = |e: build_log_model::Error| matches!(e.kind(), ErrorKind::FileChanged { .. });
    assert!(changed(f.refresh().unwrap_err()));
    let r = ColumnRequest::new(LayerId(1), Some(laser(1)), ChannelKey::new(["Power"]));
    assert!(changed(
        f.source().read(&r, &ReadContext::new()).unwrap_err()
    ));
    // grown back past its old length (a recovery cut it and a writer appended again), it is still not the file that was read
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(&[0u8; 64])
        .unwrap();
    assert!(fs::metadata(&path).unwrap().len() > len);
    assert_eq!(f.check_file(), FileState::Modified);
    assert!(changed(f.refresh().unwrap_err()));
    assert!(changed(
        f.source().read(&r, &ReadContext::new()).unwrap_err()
    ));
}

#[test]
fn a_growing_archive_of_another_container_version_is_not_followed() {
    let dir = TempDir::new("container-version");
    let path = dir.path("growing.lbl");
    let mut w = members::BuildWriter::create(&path, &info(), &Start::default(), options()).unwrap();
    write_layer(&mut w, 1);
    drop(w);
    // the same file whose header says container version 3, its CRC-32 made to match
    let mut raw = fs::read(&path).unwrap();
    let header = members_of(&raw)
        .into_iter()
        .find(|m| m.name == "lbl-header.json")
        .unwrap();
    let (at, end) = (header.data_offset as usize, header.data_end() as usize);
    let text = String::from_utf8(raw[at..end].to_vec()).unwrap();
    let changed = text.replace(
        "\"lbl_container_version\": 2",
        "\"lbl_container_version\": 3",
    );
    assert_ne!(text, changed);
    raw[at..end].copy_from_slice(changed.as_bytes());
    let crc = crc32fast::hash(changed.as_bytes()).to_le_bytes();
    let field = header.header_offset as usize + 14;
    raw[field..field + 4].copy_from_slice(&crc);
    fs::write(&path, &raw).unwrap();
    let e = follow(production(), &path).unwrap_err();
    match e.kind() {
        ErrorKind::UnsupportedInVersion { version, .. } => {
            assert_eq!(version, "archive format 3")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_that_is_not_a_growing_archive_is_not_followed() {
    let dir = TempDir::new("not-growing");
    let path = dir.path("other.bin");
    fs::write(
        &path,
        b"\x89HDF\r\n\x1a\n and then some bytes that are no archive",
    )
    .unwrap();
    let e = follow(production(), &path).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::NotPresent { .. }), "{e}");
}

#[test]
fn a_file_its_writer_has_open_can_be_followed_and_on_windows_cannot_be_opened_as_finished() {
    let dir = TempDir::new("sharing");
    let path = dir.path("growing.lbl");
    let mut w = members::BuildWriter::create(&path, &info(), &Start::default(), options()).unwrap();
    write_layer(&mut w, 1);
    let f = follow(production(), &path).unwrap();
    assert_eq!(f.source().layers().unwrap(), ids(&[1]));
    if cfg!(windows) {
        // the finished reader keeps writers out, so it cannot share the file with one that has it
        assert!(build_log_archive::GuardedFile::open(&path).is_err());
    }
    // the follower does not keep the writer from writing
    write_layer(&mut w, 2);
    w.finish(false, &Finish::default()).unwrap();
    let r = f.refresh().unwrap();
    assert_eq!((r.layers_added, r.finished), (ids(&[2]), true));
    assert_eq!(
        f.source().overview().unwrap().quality.outcome,
        Outcome::InProgress
    );
}
