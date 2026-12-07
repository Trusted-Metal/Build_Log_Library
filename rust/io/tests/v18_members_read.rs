//! The V18 reader of per-layer members (`docs/layouts/v18-members.md`), held to V18 as HDF5: **the same capture, written by both writers, reads the same through the library**: the
//! metadata, every sample of every channel, every sensor record, and the errors. V18 is provisional (decision F15).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_io::adapters::v18::input::{
    BuildInfo, LaserBlock, LaserInfo, LaserWindow, PositionChannels, RecordValue, SensorRecord,
};
use build_log_io::adapters::v18::members::{self, Finish, Start};
use build_log_io::adapters::v18::write as h5;
use build_log_io::container::{seal, SealOptions};
use build_log_io::dispatch::{open, production, Opened};
use build_log_model::{
    CancelToken, ChannelKey, ColumnRange, ColumnRequest, ContainerKind, Error, ErrorKind,
    EventPlace, EventRequest, LaserKey, LayerId, Precision, ReadContext, TimeValue,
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
    let positions: [Vec<i32>; 6] = std::array::from_fn(|k| {
        (0..n)
            .map(|i| ((i * 3 + k * 1000) as i32 - 5_000 + (layer * 7 + laser) as i32 * 11) % 70_000)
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

/// The capture as V18 HDF5, sealed.
fn write_h5(path: &Path) {
    let mut w = h5::BuildWriter::create(path, &info(), h5::Options::default()).unwrap();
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
    let working = w.finish(true).unwrap();
    seal(&working, &SealOptions::new().with_schema_version(18)).unwrap();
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

fn both(dir: &TempDir, options: members::Options) -> (Opened, Opened) {
    let (a, b) = (dir.path("h5.lbl"), dir.path("members.lbl"));
    write_h5(&a);
    write_members(&b, options);
    (
        open(production(), &a).unwrap(),
        open(production(), &b).unwrap(),
    )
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

#[test]
fn the_overview_the_layers_and_the_whole_build_are_those_of_v18_as_hdf5() {
    let dir = TempDir::new("meta");
    let (a, b) = both(&dir, members::Options::default());
    let (a, b) = (a.source(), b.source());
    let (oa, ob) = (a.overview().unwrap(), b.overview().unwrap());
    assert_eq!(oa.identity, ob.identity);
    assert_eq!(oa.layers, ob.layers);
    assert_eq!(
        oa.layers,
        vec![LayerId(1), LayerId(2), LayerId(3), LayerId(4)]
    );
    assert_eq!(oa.layers_declared, ob.layers_declared);
    assert_eq!(oa.layer_thickness, ob.layer_thickness);
    assert_eq!(oa.quality.outcome, ob.quality.outcome);
    assert_eq!(
        oa.lasers.iter().map(|l| &l.key).collect::<Vec<_>>(),
        ob.lasers.iter().map(|l| &l.key).collect::<Vec<_>>()
    );
    for layer in oa.layers.iter().copied() {
        let (da, db) = (a.layer_meta(layer).unwrap(), b.layer_meta(layer).unwrap());
        assert_eq!(da.lasers.len(), db.lasers.len(), "{layer}");
        for (la, lb) in da.lasers.iter().zip(&db.lasers) {
            assert_eq!(la.key, lb.key);
            assert_eq!(
                la.entry.presence, lb.entry.presence,
                "{layer} {}",
                la.key.key
            );
            assert_eq!(
                la.entry.time_axis, lb.entry.time_axis,
                "{layer} {}",
                la.key.key
            );
            assert_eq!(la.entry.complete, lb.entry.complete);
            assert_eq!(la.channels, lb.channels, "{layer} {}", la.key.key);
        }
        assert_eq!(
            a.lasers_in_layer(layer).unwrap(),
            b.lasers_in_layer(layer).unwrap()
        );
    }
    let (fa, fb) = (a.build().unwrap(), b.build().unwrap());
    assert_eq!(
        fa.layers.ids().collect::<Vec<_>>(),
        fb.layers.ids().collect::<Vec<_>>()
    );
    for (la, lb) in fa.lasers().iter().zip(fb.lasers()) {
        assert_eq!(la.key, lb.key);
        assert_eq!(la.channels, lb.channels, "{}", la.key.key);
        for (id, ea) in la.layers.iter() {
            let eb = lb.layers.get(id).expect("the same layers");
            assert_eq!(
                (&ea.presence, &ea.time_axis),
                (&eb.presence, &eb.time_axis),
                "{} {id}",
                la.key.key
            );
        }
    }
    assert_eq!(fa.events, fb.events);
    assert_eq!(a.validate().unwrap(), b.validate().unwrap());
}

#[test]
fn every_sample_of_every_channel_reads_the_same_whole_by_range_and_at_every_precision() {
    let dir = TempDir::new("samples");
    let (a, b) = both(&dir, small_options());
    let (a, b) = (a.source(), b.source());
    let context = ReadContext::new();
    let mut compared = 0;
    for layer in 1..=4 {
        for l in [1, 2] {
            for channel in CHANNELS {
                let r = request(layer, l, channel);
                match (a.read(&r, &context), b.read(&r, &context)) {
                    (Ok(x), Ok(y)) => {
                        assert_eq!(x, y, "{layer} {l} {channel}");
                        let n = x.len() as u64;
                        for range in [0..0, 0..n.min(1), n / 3..n / 2, n.saturating_sub(5)..n] {
                            let rr = r.clone().with_range(ColumnRange::Indices(range.clone()));
                            assert_eq!(
                                a.read(&rr, &context).unwrap(),
                                b.read(&rr, &context).unwrap(),
                                "{layer} {l} {channel} {range:?}"
                            );
                        }
                        for p in [Precision::F32, Precision::F64] {
                            let rp = r.clone().with_precision(p);
                            assert_eq!(
                                a.read(&rp, &context).unwrap(),
                                b.read(&rp, &context).unwrap()
                            );
                        }
                        compared += x.len();
                    }
                    (Err(x), Err(y)) => assert_eq!(kind(x), kind(y), "{layer} {l} {channel}"),
                    (x, y) => panic!("{layer} {l} {channel}: {x:?} against {y:?}"),
                }
            }
        }
    }
    assert!(compared > 300_000, "{compared}");
}

#[test]
fn a_request_the_build_cannot_answer_gets_the_same_error_as_from_v18_as_hdf5() {
    let dir = TempDir::new("errors");
    let (a, b) = both(&dir, small_options());
    let (a, b) = (a.source(), b.source());
    let context = ReadContext::new();
    let t = |v| TimeValue::from_file(v, None);
    for r in [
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
    ] {
        let (x, y) = (
            a.read(&r, &context).unwrap_err(),
            b.read(&r, &context).unwrap_err(),
        );
        assert_eq!(kind(x.clone()), kind(y.clone()), "{r:?}");
        assert_eq!(x.location(), y.location(), "{r:?}");
    }
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = ReadContext::new().with_cancel(cancel);
    assert!(matches!(
        b.read(&request(1, 1, "Power"), &cancelled)
            .unwrap_err()
            .kind(),
        ErrorKind::Cancelled
    ));
}

#[test]
fn every_sensor_record_of_every_place_reads_the_same_whole_by_index_and_by_time() {
    for (label, options) in [
        ("chunks-and-consolidated", small_options()),
        ("defaults", members::Options::default()),
    ] {
        let dir = TempDir::new(label);
        let (a, b) = both(&dir, options);
        let (a, b) = (a.source(), b.source());
        let context = ReadContext::new();
        let series = a.build().unwrap().events.clone();
        assert_eq!(series.len(), 2);
        for s in &series {
            let mut places: Vec<EventPlace> = s
                .layers
                .iter()
                .map(|(id, _)| EventPlace::Layer(id))
                .collect();
            if s.no_layer.is_some() {
                places.push(EventPlace::NoLayer);
            }
            places.push(EventPlace::Layer(LayerId(2)));
            places.push(EventPlace::Layer(LayerId(77)));
            for place in places {
                let r = EventRequest::new(s.kind.clone(), s.path.clone(), place);
                match (a.read_events(&r, &context), b.read_events(&r, &context)) {
                    (Ok(x), Ok(y)) => {
                        assert_eq!(x, y, "{:?} {place:?}", s.path);
                        let n = x.timestamps.len() as u64;
                        let ri = r.clone().with_range(ColumnRange::Indices(n / 2..n));
                        assert_eq!(
                            a.read_events(&ri, &context).unwrap(),
                            b.read_events(&ri, &context).unwrap()
                        );
                        let ns = |v| TimeValue::from_file(v, Some("ns"));
                        let rt = r.clone().with_range(ColumnRange::Time {
                            from: ns(950),
                            to: ns(1_000),
                        });
                        assert_eq!(
                            a.read_events(&rt, &context).unwrap(),
                            b.read_events(&rt, &context).unwrap()
                        );
                    }
                    (Err(x), Err(y)) => assert_eq!(kind(x), kind(y), "{:?} {place:?}", s.path),
                    (x, y) => panic!("{:?} {place:?}: {x:?} against {y:?}", s.path),
                }
            }
        }
        let missing = EventRequest::new(
            series[0].kind.clone(),
            vec!["Nothing".into()],
            EventPlace::NoLayer,
        );
        assert_eq!(
            kind(a.read_events(&missing, &context).unwrap_err()),
            kind(b.read_events(&missing, &context).unwrap_err())
        );
    }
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
