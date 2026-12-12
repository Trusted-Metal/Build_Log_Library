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

//! The V18 reader of per-layer members (`docs/layouts/v18-members.md`), held to V18 as HDF5: **the capture reads as V18's first form (one HDF5 member) read it**: the metadata,
//! every sample of every channel, every sensor record, and the errors, as the golden snapshot `tests/data/v18-parity-golden.json` recorded them from that reader before it was
//! removed (Phase 2f, commit e6e3ab4, where `record_the_golden_snapshot_from_v18_as_hdf5` wrote it). V18 is provisional (decision F15).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use build_log_archive::{FileArchive, GrowingArchive, MANIFEST_MEMBER};
use build_log_io::adapters::v18::input::{
    BuildInfo, LaserBlock, LaserInfo, LaserWindow, PositionChannels, RecordValue, SensorRecord,
};
use build_log_io::adapters::v18::write::{self as members, Finish, Start};
use build_log_io::digest;
use build_log_io::dispatch::{open, production};
use build_log_model::{
    BuildSource, CancelToken, ChannelKey, ColumnData, ColumnRange, ColumnRequest, ContainerKind,
    Error, ErrorKind, EventColumns, EventKind, EventPlace, EventRequest, LaserKey, LayerId,
    Precision, ReadContext, TimeValue, CANCEL_CHECK_INTERVAL,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-v18-read-{}-{}-{label}",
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

// ---------------------------------------------------------------- one capture, two writers

fn info() -> BuildInfo {
    BuildInfo {
        build_id: "parity-1".into(),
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

/// What the capture does, as calls that either writer takes.
enum Call {
    Begin(u32),
    Samples(u32, u32, usize),
    Trim(u32, usize),
    End(u32, Vec<LaserWindow>),
    Record(&'static str, u32, u64, f64),
}

/// A capture: layer 1 both lasers (laser 1 trimmed a little, laser 2 a lot), layer 2 laser 1 only, layer 3 nothing at all, layer 4 both; sensor records before the build, in every
/// layer (some out of order, some at the same time), and after the last layer.
fn capture() -> Vec<Call> {
    let w = |laser: u32, start: i64, n: usize| LaserWindow {
        laser,
        start_us: start,
        end_us: start + n as i64 * 10,
    };
    let mut calls = vec![Call::Record("Gas_Flow", 0, 50, 1.5)];
    calls.extend([
        Call::Begin(1),
        Call::Samples(1, 1, 25_000),
        Call::Samples(2, 1, 31_000),
        Call::Record("Chamber_Oxygen", 1, 1_000, 20.5),
        Call::Record("Chamber_Oxygen", 1, 900, 20.25),
        Call::Record("Chamber_Oxygen", 1, 1_000, 20.75),
        Call::Record("Gas_Flow", 1, 1_010, 2.0),
        Call::Trim(1, 37),
        Call::Trim(2, 30_500),
        Call::End(1, vec![w(1, 1_000_000, 24_963), w(2, 1_000_000, 500)]),
        Call::Begin(2),
        Call::Samples(1, 2, 12_345),
        Call::Record("Gas_Flow", 2, 2_000, 2.5),
        Call::End(2, vec![w(1, 2_000_000, 12_345)]),
        Call::Begin(3),
        Call::Record("Gas_Flow", 3, 3_000, 3.5),
        Call::End(3, vec![]),
        Call::Begin(4),
        Call::Samples(1, 4, 777),
        Call::Samples(2, 4, 20_001),
        Call::Record("Chamber_Oxygen", 4, 4_000, 21.0),
        Call::End(4, vec![w(1, 4_000_000, 777), w(2, 4_000_000, 20_001)]),
        Call::Record("Gas_Flow", 4, 9_999, 9.0),
    ]);
    calls
}

/// The samples of one laser in one layer, of `n` samples, handed over in blocks of 1,000.
fn blocks(
    laser: u32,
    layer: u32,
    n: usize,
    channels: PositionChannels,
    mut give: impl FnMut(&LaserBlock<'_>),
) {
    let positions: [Vec<i32>; 8] = std::array::from_fn(|k| {
        (0..n)
            .map(|i| {
                ((i * 3 + (k - usize::from(k >= 4)) * 1000) as i32 - 5_000
                    + (layer * 7 + laser) as i32 * 11)
                    % 70_000
            })
            .collect()
    });
    let power: Vec<f32> = (0..n).map(|i| ((i % 41) as f32) * 0.25).collect();
    let state: Vec<u8> = (0..n).map(|i| u8::from(i % 9 < 6)).collect();
    let mut at = 0;
    while at < n {
        let end = (at + 1000).min(n);
        give(&LaserBlock {
            positions: std::array::from_fn(|k| channels.has(k).then(|| &positions[k][at..end])),
            power: &power[at..end],
            state: &state[at..end],
        });
        at = end;
    }
}

fn channels_of(laser: u32) -> PositionChannels {
    if laser == 1 {
        PositionChannels::XY
    } else {
        PositionChannels::XYZ
    }
}

fn record(sensor: &'static str, layer: u32, ts: u64, value: f64) -> SensorRecord<'static> {
    SensorRecord {
        sensor,
        layer,
        source_ts_ns: ts,
        value: RecordValue::F64(value),
    }
}

/// The capture as per-layer members; `options` lets a test make chunks small.
fn write_members(path: &Path, options: members::Options) {
    let mut w = members::BuildWriter::create(path, &info(), &Start::default(), options).unwrap();
    for call in capture() {
        match call {
            Call::Begin(l) => w.begin_layer(l).unwrap(),
            Call::Samples(laser, layer, n) => blocks(laser, layer, n, channels_of(laser), |b| {
                w.append_laser(laser, b).unwrap()
            }),
            Call::Trim(laser, n) => w.discard_trailing(laser, n).unwrap(),
            Call::End(l, windows) => w.end_layer_windows(l, &windows).unwrap(),
            Call::Record(s, l, ts, v) => w.record(&record(s, l, ts, v)).unwrap(),
        }
    }
    w.finish(true, &Finish::default()).unwrap();
}

fn small_options() -> members::Options {
    let mut o = members::Options::default();
    o.page_rows = 1000;
    o.trim_holdback = 2000;
    o.sync_each_layer = false;
    o.sensor_chunk_records = 2;
    o.by_sensor_rows = 2;
    o
}

fn laser(n: u32) -> LaserKey {
    LaserKey::new(format!("Laser_{n}"), n)
}

fn request(layer: u32, l: u32, channel: &str) -> ColumnRequest {
    ColumnRequest::new(LayerId(layer), Some(laser(l)), ChannelKey::new([channel]))
}

fn kind(e: Error) -> String {
    format!("{:?}", std::mem::discriminant(e.kind())) + &format!("{}", e)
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

// ---------------------------------------------------------------- the claims

#[test]
fn an_archive_of_members_opens_as_v18_from_its_header() {
    let dir = TempDir::new("open");
    let path = dir.path("m.lbl");
    write_members(&path, small_options());
    let opened = open(production(), &path).unwrap();
    assert_eq!(opened.key().to_string(), "18");
    assert_eq!(opened.adapter(), "v18");
    assert_eq!(opened.container(), ContainerKind::Archive);
    assert!(opened.archive().unwrap().header().is_some());
    let done = opened.check_done().unwrap();
    assert_eq!(done.outcome, build_log_model::Outcome::Complete);
}

// ---------------------------------------------------------------- the golden snapshot of V18 as HDF5

/// Where the answers of V18 as HDF5 for [`capture`] are kept: recorded from its reader before that reader was removed (Phase 2f), so the reader of members is still held to them.
fn golden_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("v18-parity-golden.json")
}

fn golden() -> BTreeMap<String, String> {
    serde_json::from_str(&fs::read_to_string(golden_path()).expect("the golden snapshot"))
        .expect("JSON")
}

/// A long answer, kept as its length and hash.
fn hashed(text: String) -> String {
    format!(
        "{} chars, sha256 {}",
        text.len(),
        digest::to_hex(&digest::sha256(text.as_bytes()))
    )
}

/// The values a column holds (its slice, not the buffer it shares), with its type.
fn column_text(c: &ColumnData) -> String {
    match c {
        ColumnData::I8(s) => format!("I8 {:?}", s.as_slice()),
        ColumnData::I16(s) => format!("I16 {:?}", s.as_slice()),
        ColumnData::I32(s) => format!("I32 {:?}", s.as_slice()),
        ColumnData::I64(s) => format!("I64 {:?}", s.as_slice()),
        ColumnData::U8(s) => format!("U8 {:?}", s.as_slice()),
        ColumnData::U16(s) => format!("U16 {:?}", s.as_slice()),
        ColumnData::U32(s) => format!("U32 {:?}", s.as_slice()),
        ColumnData::U64(s) => format!("U64 {:?}", s.as_slice()),
        ColumnData::F32(s) => format!("F32 {:?}", s.as_slice()),
        ColumnData::F64(s) => format!("F64 {:?}", s.as_slice()),
        ColumnData::Bool(s) => format!("Bool {:?}", s.as_slice()),
        ColumnData::Text(s) => format!("Text {:?}", s.as_slice()),
        other => format!("{other:?}"),
    }
}

/// The records of a place: their times, values and intervals (slices), and the typed view.
fn events_text(e: &EventColumns) -> String {
    format!(
        "{:?} {:?} {:?} {:?} {:?}",
        e.timestamps.as_slice(),
        e.values.as_ref().map(|v| v.as_slice()),
        e.typed,
        e.start.as_ref().map(|v| v.as_slice()),
        e.stop.as_ref().map(|v| v.as_slice())
    )
}

fn answer<T>(r: Result<T, Error>, text: impl Fn(&T) -> String) -> String {
    match r {
        Ok(v) => hashed(text(&v)),
        Err(e) => format!("error {} at {:?}", kind(e.clone()), e.location()),
    }
}

/// Every answer the parity tests compare, by question: the typed metadata (not `extra`, which V18 as HDF5 fills with its own attributes), every column whole, by four ranges and
/// at both precisions, the errors of requests the build cannot answer, and every sensor place whole, by index and by time.
fn snapshot(s: &dyn BuildSource) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let o = s.overview().unwrap();
    out.insert("overview/identity".into(), format!("{:?}", o.identity));
    out.insert("overview/layers".into(), format!("{:?}", o.layers));
    out.insert(
        "overview/layers_declared".into(),
        format!("{:?}", o.layers_declared),
    );
    out.insert(
        "overview/layer_thickness".into(),
        format!("{:?}", o.layer_thickness),
    );
    out.insert(
        "overview/outcome".into(),
        format!("{:?}", o.quality.outcome),
    );
    out.insert(
        "overview/lasers".into(),
        format!("{:?}", o.lasers.iter().map(|l| &l.key).collect::<Vec<_>>()),
    );
    for layer in o.layers.iter().copied() {
        let d = s.layer_meta(layer).unwrap();
        for l in &d.lasers {
            let k = format!("layer {}/{}", layer.0, l.key.key);
            out.insert(format!("{k}/presence"), format!("{:?}", l.entry.presence));
            out.insert(format!("{k}/time_axis"), format!("{:?}", l.entry.time_axis));
            out.insert(format!("{k}/complete"), format!("{:?}", l.entry.complete));
            out.insert(format!("{k}/channels"), format!("{:?}", l.channels));
        }
        out.insert(
            format!("layer {}/lasers", layer.0),
            format!("{:?}", s.lasers_in_layer(layer).unwrap()),
        );
    }
    let b = s.build().unwrap();
    out.insert(
        "build/layers".into(),
        format!("{:?}", b.layers.ids().collect::<Vec<_>>()),
    );
    for l in b.lasers() {
        out.insert(
            format!("build/{}/channels", l.key.key),
            format!("{:?}", l.channels),
        );
        for (id, e) in l.layers.iter() {
            out.insert(
                format!("build/{}/layer {}", l.key.key, id.0),
                format!("{:?} {:?}", e.presence, e.time_axis),
            );
        }
    }
    out.insert("build/events".into(), format!("{:?}", b.events));
    out.insert("validate".into(), format!("{:?}", s.validate().unwrap()));

    let context = ReadContext::new();
    for layer in 1..=4 {
        for l in [1, 2] {
            for channel in CHANNELS {
                let r = request(layer, l, channel);
                let k = format!("read/{layer}/{l}/{channel}");
                let whole = s.read(&r, &context);
                let n = whole.as_ref().map_or(0, |c| c.len() as u64);
                out.insert(k.clone(), answer(whole, column_text));
                for range in [0..0, 0..n.min(1), n / 3..n / 2, n.saturating_sub(5)..n] {
                    let rr = r.clone().with_range(ColumnRange::Indices(range.clone()));
                    out.insert(
                        format!("{k}/{range:?}"),
                        answer(s.read(&rr, &context), column_text),
                    );
                }
                for p in [Precision::F32, Precision::F64] {
                    out.insert(
                        format!("{k}/{p:?}"),
                        answer(s.read(&r.clone().with_precision(p), &context), column_text),
                    );
                }
            }
        }
    }
    let t = |v| TimeValue::from_file(v, None);
    for (i, r) in [
        request(9, 1, "Power"),
        request(1, 7, "Power"),
        request(1, 1, "Actual_Z"),
        request(1, 1, "Nothing"),
        request(1, 1, "Power").with_range(ColumnRange::Indices(0..1_000_000)),
        request(1, 1, "Power")
            .with_range(ColumnRange::Indices(std::ops::Range { start: 5, end: 4 })),
        request(1, 1, "Power").with_range(ColumnRange::Time {
            from: t(0),
            to: t(1),
        }),
        request(1, 9, "Power").with_range(ColumnRange::Time {
            from: t(0),
            to: t(1),
        }),
        ColumnRequest::new(LayerId(1), None, ChannelKey::new(["Power"])),
    ]
    .into_iter()
    .enumerate()
    {
        out.insert(
            format!("error/{i}"),
            answer(s.read(&r, &context), column_text),
        );
    }
    for series in &b.events {
        let mut places: Vec<EventPlace> = series
            .layers
            .iter()
            .map(|(id, _)| EventPlace::Layer(id))
            .collect();
        places.extend([
            EventPlace::NoLayer,
            EventPlace::Layer(LayerId(2)),
            EventPlace::Layer(LayerId(77)),
        ]);
        for place in places {
            let k = format!("events/{:?}/{place:?}", series.path);
            let r = EventRequest::new(series.kind.clone(), series.path.clone(), place);
            let whole = s.read_events(&r, &context);
            let n = whole.as_ref().map_or(0, |e| e.timestamps.len() as u64);
            out.insert(k.clone(), answer(whole, events_text));
            out.insert(
                format!("{k}/indices"),
                answer(
                    s.read_events(
                        &r.clone().with_range(ColumnRange::Indices(n / 2..n)),
                        &context,
                    ),
                    events_text,
                ),
            );
            let ns = |v| TimeValue::from_file(v, Some("ns"));
            out.insert(
                format!("{k}/time"),
                answer(
                    s.read_events(
                        &r.clone().with_range(ColumnRange::Time {
                            from: ns(950),
                            to: ns(1_000),
                        }),
                        &context,
                    ),
                    events_text,
                ),
            );
        }
        let missing = EventRequest::new(
            series.kind.clone(),
            vec!["Nothing".into()],
            EventPlace::NoLayer,
        );
        out.insert(
            "events/missing".into(),
            answer(s.read_events(&missing, &context), events_text),
        );
    }
    out
}

/// The questions whose answers differ, at most ten, with both answers.
fn differences(got: &BTreeMap<String, String>, want: &BTreeMap<String, String>) -> Vec<String> {
    got.keys()
        .chain(want.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|k| got.get(*k) != want.get(*k))
        .take(10)
        .map(|k| format!("{k}:\n  got  {:?}\n  want {:?}", got.get(k), want.get(k)))
        .collect()
}

#[test]
fn the_members_reader_answers_every_question_as_v18_as_hdf5_did() {
    let want = golden();
    assert!(want.len() > 400, "{}", want.len());
    for (label, options) in [
        ("small", small_options()),
        ("defaults", members::Options::default()),
    ] {
        let dir = TempDir::new(label);
        let path = dir.path("m.lbl");
        write_members(&path, options);
        let got = snapshot(open(production(), &path).unwrap().source());
        let diff = differences(&got, &want);
        assert!(diff.is_empty(), "{label}:\n{}", diff.join("\n"));
    }
}

#[test]
fn a_cancelled_read_is_cancelled() {
    let dir = TempDir::new("cancel");
    let path = dir.path("m.lbl");
    write_members(&path, small_options());
    let opened = open(production(), &path).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = ReadContext::new().with_cancel(cancel);
    assert!(matches!(
        opened
            .source()
            .read(&request(1, 1, "Power"), &cancelled)
            .unwrap_err()
            .kind(),
        ErrorKind::Cancelled
    ));
}

#[test]
fn a_column_read_again_within_the_budget_is_served_from_the_cache() {
    let dir = TempDir::new("cache");
    let path = dir.path("m.lbl");
    write_members(&path, small_options());
    let hits = |s: &dyn BuildSource| s.cache_stats().expect("V18 keeps a cache").hits;

    let kept = open(production(), &path).unwrap();
    let source = kept.source();
    let budget = ReadContext::new().with_cache_budget(64 << 20);
    let first = source.read(&request(1, 1, "Power"), &budget).unwrap();
    assert_eq!(hits(source), 0);
    assert_eq!(
        source.read(&request(1, 1, "Power"), &budget).unwrap(),
        first
    );
    let part = request(1, 1, "Power").with_range(ColumnRange::Indices(1..3));
    assert_eq!(
        source.read(&part, &budget).unwrap(),
        first.slice(1..3).unwrap()
    );
    assert_eq!(hits(source), 2);
    // another column of the same member, and the same column of another laser, are other blocks
    source.read(&request(1, 1, "State"), &budget).unwrap();
    source.read(&request(1, 2, "Power"), &budget).unwrap();
    assert_eq!(hits(source), 2);

    // with no budget (the default) nothing is kept, and every read decodes
    let unkept = open(production(), &path).unwrap();
    let none = ReadContext::new();
    for _ in 0..2 {
        assert_eq!(
            unkept
                .source()
                .read(&request(1, 1, "Power"), &none)
                .unwrap(),
            first
        );
    }
    assert_eq!(hits(unkept.source()), 0);
}

#[test]
fn a_recovered_build_reads_as_one_in_progress_with_the_samples_and_records_of_its_kept_layers() {
    let dir = TempDir::new("recovered");
    let (whole, cut) = (dir.path("whole.lbl"), dir.path("cut.lbl"));
    write_members(&whole, small_options());
    let mut w =
        members::BuildWriter::create(&cut, &info(), &Start::default(), small_options()).unwrap();
    for call in capture() {
        match call {
            Call::Begin(3) => break,
            Call::Begin(l) => w.begin_layer(l).unwrap(),
            Call::Samples(laser, layer, n) => blocks(laser, layer, n, channels_of(laser), |b| {
                w.append_laser(laser, b).unwrap()
            }),
            Call::Trim(laser, n) => w.discard_trailing(laser, n).unwrap(),
            Call::End(l, windows) => w.end_layer_windows(l, &windows).unwrap(),
            Call::Record(s, l, ts, v) => w.record(&record(s, l, ts, v)).unwrap(),
        }
    }
    w.flush().unwrap();
    drop(w);
    assert_eq!(members::recover(&cut, &small_options()).unwrap().layers, 2);
    let (whole, cut) = (
        open(production(), &whole).unwrap(),
        open(production(), &cut).unwrap(),
    );
    let (a, b) = (whole.source(), cut.source());
    let overview = b.overview().unwrap();
    assert_eq!(overview.layers, vec![LayerId(1), LayerId(2)]);
    assert_eq!(
        overview.quality.outcome,
        build_log_model::Outcome::InProgress
    );
    assert_eq!(overview.layers_declared, None);
    let context = ReadContext::new();
    for layer in 1..=2 {
        for l in [1, 2] {
            for channel in CHANNELS {
                let r = request(layer, l, channel);
                match (a.read(&r, &context), b.read(&r, &context)) {
                    (Ok(x), Ok(y)) => assert_eq!(x, y, "{layer} {l} {channel}"),
                    (Err(x), Err(y)) => assert_eq!(kind(x), kind(y)),
                    (x, y) => panic!("{layer} {l} {channel}: {x:?} against {y:?}"),
                }
            }
        }
    }
    for s in &b.build().unwrap().events {
        for place in [
            EventPlace::NoLayer,
            EventPlace::Layer(LayerId(1)),
            EventPlace::Layer(LayerId(2)),
        ] {
            let r = EventRequest::new(s.kind.clone(), s.path.clone(), place);
            match (a.read_events(&r, &context), b.read_events(&r, &context)) {
                (Ok(x), Ok(y)) => assert_eq!(x, y, "{:?} {place:?}", s.path),
                (Err(x), Err(y)) => assert_eq!(kind(x), kind(y)),
                (x, y) => panic!("{:?} {place:?}: {x:?} against {y:?}", s.path),
            }
        }
    }
    assert!(b.read(&request(3, 1, "Power"), &context).is_err());
}

#[test]
fn a_damaged_column_chunk_is_refused_and_names_its_column() {
    let dir = TempDir::new("damaged");
    let path = dir.path("m.lbl");
    write_members(&path, small_options());
    let opened = open(production(), &path).unwrap();
    let archive = opened.archive().unwrap();
    let member = archive
        .find("build/lasers/laser_1/layer_00001.parquet")
        .unwrap()
        .clone();
    let at = (member.data_offset + member.size / 2) as usize;
    drop(opened);
    let mut raw = fs::read(&path).unwrap();
    raw[at] ^= 0x5A;
    fs::write(&path, &raw).unwrap();
    let opened = open(production(), &path).unwrap();
    let mut refused = 0;
    for channel in [
        "Power",
        "State",
        "Actual_X",
        "Actual_Y",
        "Commanded_X",
        "Commanded_Y",
    ] {
        if let Err(e) = opened
            .source()
            .read(&request(1, 1, channel), &ReadContext::new())
        {
            match e.kind() {
                ErrorKind::Corrupt { detail } => assert!(
                    detail.contains(channel) && detail.contains("CRC-32"),
                    "{detail}"
                ),
                other => panic!("{other:?}"),
            }
            refused += 1;
        }
    }
    assert_eq!(
        refused, 1,
        "the damage is in one column chunk, and only that one is refused"
    );
}

/// A copy of the finished archive at `from` without its index (as a file is read when it has none), member by member, with `change` applied to each member's bytes.
fn copy_without_index(from: &Path, to: &Path, change: impl Fn(&str, Vec<u8>) -> Vec<u8>) {
    let a = FileArchive::open_path(from).unwrap();
    let mut out = GrowingArchive::create(to, a.header().unwrap()).unwrap();
    for m in a
        .members()
        .iter()
        .skip(2)
        .filter(|m| m.name != MANIFEST_MEMBER && m.name != "build/index.parquet")
    {
        let bytes = a.read_member(m, u64::MAX).unwrap();
        out.append(&m.name, &change(&m.name, bytes)).unwrap();
    }
    out.finish(a.manifest()).unwrap();
}

#[test]
fn a_column_chunk_with_no_recorded_crc_is_refused_not_read_unchecked() {
    let dir = TempDir::new("no-crc");
    let whole = dir.path("m.lbl");
    write_members(&whole, small_options());
    let stripped = dir.path("stripped.lbl");
    copy_without_index(&whole, &stripped, |name, bytes| {
        if !name.starts_with("build/layers/") {
            return bytes;
        }
        let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for laser in record["lasers"].as_array_mut().unwrap() {
            laser["crcs"] = serde_json::json!([]);
        }
        serde_json::to_vec(&record).unwrap()
    });
    let opened = open(production(), &stripped).unwrap();
    let e = opened
        .source()
        .read(&request(1, 1, "Power"), &ReadContext::new())
        .unwrap_err();
    match e.kind() {
        ErrorKind::Corrupt { detail } => {
            assert!(detail.contains("no CRC-32 was recorded"), "{detail}")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn without_the_index_sensor_records_come_from_the_chunks_and_never_from_an_unchecked_consolidated_member(
) {
    let dir = TempDir::new("no-index-sensors");
    let whole = dir.path("m.lbl");
    write_members(&whole, small_options());
    // without the index the consolidated member has no recorded CRC-32s: damage it, and every answer must still be the golden one
    let stripped = dir.path("stripped.lbl");
    copy_without_index(&whole, &stripped, |name, mut bytes| {
        if name == "build/sensors/by_sensor.parquet" {
            for at in (8..bytes.len() - 8).step_by(7) {
                bytes[at] ^= 0x5A;
            }
        }
        bytes
    });
    let opened = open(production(), &stripped).unwrap();
    let diffs = differences(&snapshot(opened.source()), &golden());
    assert!(diffs.is_empty(), "{diffs:#?}");
}

#[test]
fn a_crc_recorded_for_another_column_than_the_footer_names_is_refused() {
    let dir = TempDir::new("swapped-names");
    let whole = dir.path("m.lbl");
    write_members(&whole, small_options());
    // the CRC-32s of two columns of one type keep their places and bytes and swap their names: what a footer that names the columns the other way round would meet
    let swapped = dir.path("swapped.lbl");
    copy_without_index(&whole, &swapped, |name, bytes| {
        if name != "build/layers/layer_00001.json" {
            return bytes;
        }
        let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let laser = record["lasers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l["laser"] == 1)
            .unwrap();
        for crc in laser["crcs"].as_array_mut().unwrap() {
            let renamed = match crc["column"].as_str().unwrap() {
                "Actual_X" => "Actual_Y",
                "Actual_Y" => "Actual_X",
                other => other,
            }
            .to_string();
            crc["column"] = renamed.into();
        }
        serde_json::to_vec(&record).unwrap()
    });
    let opened = open(production(), &swapped).unwrap();
    let e = opened
        .source()
        .read(&request(1, 1, "Actual_X"), &ReadContext::new())
        .unwrap_err();
    match e.kind() {
        ErrorKind::Corrupt { detail } => assert!(
            detail.contains("the CRC-32 recorded there is of the column `Actual_Y`"),
            "{detail}"
        ),
        other => panic!("{other:?}"),
    }
    opened
        .source()
        .read(&request(1, 1, "Power"), &ReadContext::new())
        .expect("a column whose name is not swapped reads");
}

#[test]
fn a_column_chunk_whose_length_is_not_the_one_recorded_is_refused_before_it_is_read() {
    let dir = TempDir::new("length");
    let whole = dir.path("m.lbl");
    write_members(&whole, small_options());
    let changed = dir.path("changed.lbl");
    copy_without_index(&whole, &changed, |name, bytes| {
        if name != "build/layers/layer_00001.json" {
            return bytes;
        }
        let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let laser = record["lasers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l["laser"] == 1)
            .unwrap();
        for crc in laser["crcs"].as_array_mut().unwrap() {
            let len = crc["len"].as_u64().unwrap();
            crc["len"] = (len + 1).into();
        }
        serde_json::to_vec(&record).unwrap()
    });
    let opened = open(production(), &changed).unwrap();
    let e = opened
        .source()
        .read(&request(1, 1, "Power"), &ReadContext::new())
        .unwrap_err();
    match e.kind() {
        ErrorKind::Corrupt { detail } => assert!(
            detail.contains("bytes in its footer and") && detail.contains("in its CRC-32 record"),
            "{detail}"
        ),
        other => panic!("{other:?}"),
    }
}
/// What a read tells its progress sink, in order.
fn progress_of(read: impl FnOnce(&ReadContext)) -> Vec<(u64, u64)> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let sink = {
        let calls = Arc::clone(&calls);
        move |done: u64, total: u64| calls.lock().unwrap().push((done, total))
    };
    read(&ReadContext::new().with_progress(Arc::new(sink)));
    let got = calls.lock().unwrap().clone();
    got
}

#[test]
fn a_read_reports_its_progress_at_least_every_cancel_interval_and_ends_complete() {
    let dir = TempDir::new("progress");
    let whole = dir.path("m.lbl");
    write_members(&whole, small_options());
    let stripped = dir.path("stripped.lbl");
    copy_without_index(&whole, &stripped, |_, bytes| bytes);
    // the finished file reads the consolidated sensor member; without its index, the chunks
    for path in [&whole, &stripped] {
        let opened = open(production(), path).unwrap();
        let laser = progress_of(|c| {
            opened.source().read(&request(1, 1, "Power"), c).unwrap();
        });
        let sensor = progress_of(|c| {
            let r = EventRequest::new(
                EventKind::Sensor,
                vec!["Chamber_Oxygen".to_string()],
                EventPlace::Layer(LayerId(1)),
            );
            opened.source().read_events(&r, c).unwrap();
        });
        for (what, calls) in [("a laser column", &laser), ("a sensor series", &sensor)] {
            let name = path.file_name().unwrap().to_string_lossy();
            assert!(!calls.is_empty(), "{what} in {name}: no progress at all");
            assert!(
                calls.windows(2).all(|w| w[0].0 <= w[1].0),
                "{what} in {name}: progress went backwards: {calls:?}"
            );
            assert!(
                calls.iter().all(|(done, total)| done <= total),
                "{what} in {name}: {calls:?}"
            );
            let last = calls.last().unwrap();
            assert_eq!(last.0, last.1, "{what} in {name} did not end complete");
            // from nothing to the first report, and between reports, no more than the interval
            let mut before = 0;
            for (done, _) in calls {
                assert!(
                    done - before <= CANCEL_CHECK_INTERVAL as u64,
                    "{what} in {name}: {before} to {done} is more than {CANCEL_CHECK_INTERVAL} values: {calls:?}"
                );
                before = *done;
            }
        }
        // the laser column (24,963 samples after the trim) comes in batches of the interval, so the reads are several
        assert!(laser.len() >= 3, "{laser:?}");
        assert!(laser.last().unwrap().1 > 20_000, "{laser:?}");
    }
}
