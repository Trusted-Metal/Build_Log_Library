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

//! Attachments streamed into a growing V18 build (section 2 of `docs/layouts/v18-members.md`): **images and logs are appended whole whenever they arrive, a record makes each batch
//! complete, a follower sees them at once, a crash keeps every batch its record completed, and the digest and the deep check cover them**.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_archive::{FileArchive, GrowingArchive, MemberSource, SealMember, MANIFEST_MEMBER};
use build_log_io::adapters::v18::input::{
    BuildInfo, LaserBlock, LaserInfo, LaserWindow, PositionChannels, RecordValue, SensorRecord,
};
use build_log_io::adapters::v18::layout::EndJson;
use build_log_io::adapters::v18::write::{self as members, recover, BuildWriter, Finish, Start};
use build_log_io::digest;
use build_log_io::dispatch::{follow, open, production};
use build_log_model::{ErrorKind, LayerId};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-v18-attach-{}-{}-{label}",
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

fn info() -> BuildInfo {
    BuildInfo {
        build_id: "attach-1".into(),
        layer_thickness: 0.03,
        sample_period_s: 1e-5,
        lasers: vec![LaserInfo::new(1, PositionChannels::XY)],
        ..BuildInfo::default()
    }
}

fn start() -> Start {
    Start {
        machine_config: Some(SealMember {
            name: MACHINE_CONFIG.into(),
            source: MemberSource::Bytes(b"machine configuration".to_vec()),
        }),
        ..Start::default()
    }
}

fn options() -> members::Options {
    let mut o = members::Options::default();
    o.page_rows = 1000;
    o.trim_holdback = 2000;
    o.sync_each_layer = false;
    o.sensor_chunk_records = 2;
    o
}

fn image(name: &str, seed: u8, len: usize) -> SealMember {
    SealMember {
        name: name.into(),
        source: MemberSource::Bytes((0..len).map(|i| (i as u8).wrapping_mul(seed)).collect()),
    }
}

fn bytes_of(m: &SealMember) -> Vec<u8> {
    match &m.source {
        MemberSource::Bytes(b) => b.clone(),
        MemberSource::File(p) => fs::read(p).unwrap(),
    }
}

fn samples(w: &mut BuildWriter, n: usize) {
    let x: Vec<i32> = (0..n as i32).collect();
    let power = vec![1.5f32; n];
    let state = vec![1u8; n];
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
            power: &power,
            state: &state,
        },
    )
    .unwrap();
}

fn record(w: &mut BuildWriter, layer: u32, ts: u64) {
    w.record(&SensorRecord {
        sensor: "Chamber_Oxygen",
        layer,
        source_ts_ns: ts,
        value: RecordValue::F64(20.5),
    })
    .unwrap();
}

fn end_layer(w: &mut BuildWriter, layer: u32) {
    w.end_layer_windows(
        layer,
        &[LaserWindow {
            laser: 1,
            start_us: 0,
            end_us: 1,
        }],
    )
    .unwrap();
}

#[test]
fn images_attached_during_a_layer_are_visible_to_a_follower_at_once_and_read_back_as_written() {
    let dir = TempDir::new("follow");
    let path = dir.path("b.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), options()).unwrap();
    let f = follow(production(), &path).unwrap();
    let live = f.source();
    // the start's attachments are listed by the first record
    let names = |live: &dyn build_log_io::live::LiveSource| -> Vec<String> {
        live.attachments()
            .unwrap()
            .into_iter()
            .map(|a| a.name)
            .collect()
    };
    assert_eq!(names(live), vec![MACHINE_CONFIG.to_string()]);
    assert_eq!(
        live.read_attachment(MACHINE_CONFIG).unwrap(),
        b"machine configuration"
    );

    // a layer is open; two images arrive (one from a file) and are visible before the layer ends
    w.begin_layer(1).unwrap();
    samples(&mut w, 3_000);
    let on_disk = dir.path("recoat.png");
    fs::write(&on_disk, b"a recoat image from a file").unwrap();
    let batch = [
        image("images/cam_1/layer_00001/exposure.png", 3, 40_000),
        SealMember {
            name: "images/cam_1/layer_00001/recoat.png".into(),
            source: MemberSource::File(on_disk),
        },
    ];
    let before = live.revision().unwrap();
    w.attach(&batch).unwrap();
    let r = f.refresh().unwrap();
    assert_eq!(
        r.attachments_added,
        vec![batch[0].name.clone(), batch[1].name.clone()]
    );
    assert!(r.layers_added.is_empty());
    assert!(r.revision > before);
    for m in &batch {
        assert_eq!(live.read_attachment(&m.name).unwrap(), bytes_of(m));
        let listed = live
            .attachments()
            .unwrap()
            .into_iter()
            .find(|a| a.name == m.name)
            .unwrap();
        assert_eq!(listed.sha256, digest::to_hex(&digest::sha256(&bytes_of(m))));
        assert_eq!(listed.size, bytes_of(m).len() as u64);
    }
    record(&mut w, 1, 10);
    end_layer(&mut w, 1);
    assert_eq!(f.refresh().unwrap().layers_added, vec![LayerId(1)]);

    // between layers, and a log
    let later = [image("logs/capture-0001.log", 7, 1_000)];
    w.attach(&later).unwrap();
    assert_eq!(
        f.refresh().unwrap().attachments_added,
        vec![later[0].name.clone()]
    );
    w.finish(
        true,
        &Finish {
            final_archive: true,
            ..Finish::default()
        },
    )
    .unwrap();
    let r = f.refresh().unwrap();
    assert!(r.finished && r.attachments_added.is_empty(), "{r:?}");
    // the finished file lists them from its index, and the digest covers them
    assert_eq!(names(live).len(), 4);
    assert_eq!(
        live.read_attachment(&later[0].name).unwrap(),
        bytes_of(&later[0])
    );
    let done = open(production(), &path).unwrap().check_done().unwrap();
    assert!(done.is_done(), "{done:?}");
    let a = FileArchive::open_path(&path).unwrap();
    let end: EndJson = serde_json::from_slice(
        &a.read_member(a.find("build/end.json").unwrap(), u64::MAX)
            .unwrap(),
    )
    .unwrap();
    let d = end.digest.unwrap();
    for m in batch.iter().chain(&later) {
        assert_eq!(
            d.attachments[&m.name],
            digest::to_hex(&digest::sha256(&bytes_of(m)))
        );
        assert!(a.manifest().attachments.contains(&m.name));
    }
}

#[test]
fn an_attachment_never_replaces_a_member_nor_takes_a_reserved_name_and_a_refused_batch_appends_nothing(
) {
    let dir = TempDir::new("refused");
    let path = dir.path("b.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), options()).unwrap();
    w.attach(&[image("images/a.png", 1, 10)]).unwrap();
    let len = fs::metadata(&path).unwrap().len();
    for batch in [
        vec![image("images/b.png", 1, 10), image("images/b.png", 2, 10)],
        vec![image("images/c.png", 1, 10), image("images/a.png", 1, 10)],
        vec![image(MACHINE_CONFIG, 1, 10)],
        vec![image("build/lasers/laser_1/layer_00001.parquet", 1, 10)],
        vec![image("build/x.png", 1, 10)],
        vec![image("mimetype", 1, 10)],
        vec![image("lbl-manifest.json", 1, 10)],
        vec![image("images/../x.png", 1, 10)],
        vec![image("/images/x.png", 1, 10)],
        vec![image("images\\x.png", 1, 10)],
        vec![image("", 1, 10)],
    ] {
        let e = w.attach(&batch).unwrap_err();
        assert!(
            matches!(e.kind(), ErrorKind::ValidationError { .. }),
            "{:?}: {e}",
            batch[0].name
        );
        assert_eq!(
            fs::metadata(&path).unwrap().len(),
            len,
            "{:?} appended something",
            batch[0].name
        );
    }
}

#[test]
fn a_crash_keeps_every_attachment_its_record_completed_and_cuts_one_whose_record_is_torn() {
    let dir = TempDir::new("crash");
    let path = dir.path("b.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), options()).unwrap();
    w.begin_layer(1).unwrap();
    samples(&mut w, 1_000);
    end_layer(&mut w, 1);
    // layer 2 is in progress: a full sensor chunk is appended, then a batch of images, then another whose record is cut
    w.begin_layer(2).unwrap();
    samples(&mut w, 1_000);
    for ts in 0..4 {
        record(&mut w, 2, ts);
    }
    let kept = image("images/cam_1/layer_00002/exposure.png", 5, 20_000);
    w.attach(std::slice::from_ref(&kept)).unwrap();
    w.attach(&[image("images/cam_1/layer_00002/recoat.png", 9, 20_000)])
        .unwrap();
    w.flush().unwrap();
    drop(w);
    let len = fs::metadata(&path).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(len - 5)
        .unwrap();

    let report = recover(&path, &options()).unwrap();
    assert_eq!(report.layers, 1);
    let a = FileArchive::open_path(&path).unwrap();
    assert!(
        a.find("images/cam_1/layer_00002/recoat.png").is_none(),
        "its record was torn"
    );
    assert_eq!(
        a.read_member(a.find(&kept.name).unwrap(), u64::MAX)
            .unwrap(),
        bytes_of(&kept)
    );
    assert!(a.manifest().attachments.contains(&kept.name));
    let opened = open(production(), &path).unwrap();
    assert_eq!(opened.source().layers().unwrap(), vec![LayerId(1)]);
    let content = opened.check_done().unwrap().content.unwrap();
    // the build did not end (no root), and nothing else is wrong: the sensor chunk of the layer in progress is in the file and no record lists it
    assert_eq!(content.mismatches.len(), 1, "{content:?}");
    let f = follow(production(), &path).unwrap();
    assert_eq!(
        f.source().read_attachment(&kept.name).unwrap(),
        bytes_of(&kept)
    );
}

/// A copy of the finished archive, member by member, with `change` applied to each member's bytes.
fn copy_with(from: &Path, to: &Path, change: impl Fn(&str, Vec<u8>) -> Vec<u8>) {
    let a = FileArchive::open_path(from).unwrap();
    let mut out = GrowingArchive::create(to, a.header().unwrap()).unwrap();
    for m in a
        .members()
        .iter()
        .skip(2)
        .filter(|m| m.name != MANIFEST_MEMBER)
    {
        out.append(
            &m.name,
            &change(&m.name, a.read_member(m, u64::MAX).unwrap()),
        )
        .unwrap();
    }
    out.finish(a.manifest()).unwrap();
}

#[test]
fn an_attachment_whose_bytes_changed_is_named_by_the_check_and_refused_when_read() {
    let dir = TempDir::new("changed");
    let path = dir.path("b.lbl");
    let mut w = BuildWriter::create(&path, &info(), &start(), options()).unwrap();
    w.begin_layer(1).unwrap();
    samples(&mut w, 1_000);
    end_layer(&mut w, 1);
    let img = image("images/cam_1/layer_00001/exposure.png", 3, 5_000);
    w.attach(std::slice::from_ref(&img)).unwrap();
    w.finish(
        true,
        &Finish {
            final_archive: true,
            ..Finish::default()
        },
    )
    .unwrap();
    let changed = dir.path("changed.lbl");
    copy_with(&path, &changed, |name, mut bytes| {
        if name == img.name {
            bytes[100] ^= 1;
        }
        bytes
    });
    let content = open(production(), &changed)
        .unwrap()
        .check_done()
        .unwrap()
        .content
        .unwrap();
    assert!(!content.is_ok());
    assert!(
        content
            .mismatches
            .iter()
            .any(|m| m.contains("not the ones its attachment record lists")),
        "{content:?}"
    );
    let f = follow(production(), &changed).unwrap();
    let e = f.source().read_attachment(&img.name).unwrap_err();
    assert!(matches!(e.kind(), ErrorKind::Corrupt { .. }), "{e}");
    assert!(matches!(
        f.source()
            .read_attachment("images/nothing.png")
            .unwrap_err()
            .kind(),
        ErrorKind::NotPresent { .. }
    ));
}
