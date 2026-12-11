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

//! Following a V18 build that **another process** writes (`docs/layouts/v18-members.md`, section 8): the writer runs in a child process (this test binary again, told so by an
//! environment variable), and the parent follows the file, layer by layer, as a second system on the same machine would. The two share nothing but the file and a few marker files
//! that keep them in step: after each layer the child waits until the parent has seen it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use build_log_io::adapters::v18::write::{
    BuildInfo, BuildWriter, Finish, LaserBlock, LaserInfo, LaserWindow, Options, PositionChannels,
    RecordValue, SensorRecord, Start,
};
use build_log_io::dispatch::{follow, open, production};
use build_log_model::{ChannelKey, ColumnRequest, LaserKey, LayerId, Outcome, ReadContext};

/// The environment variable that makes this binary the writer: the path of the file to write.
const CHILD: &str = "BUILD_LOG_CROSS_PROCESS_WRITER";
const LAYERS: u32 = 5;
const WAIT: Duration = Duration::from_secs(120);

fn marker(path: &Path, what: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{what}"));
    PathBuf::from(name)
}

/// Waits until `path` exists.
fn wait_for(path: &Path) {
    let started = Instant::now();
    while !path.exists() {
        assert!(
            started.elapsed() < WAIT,
            "{} never appeared",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn info() -> BuildInfo {
    BuildInfo {
        build_id: "cross-process".into(),
        layer_thickness: 0.03,
        sample_period_s: 1e-5,
        lasers: vec![LaserInfo::new(1, PositionChannels::XY)],
        ..BuildInfo::default()
    }
}

fn samples(layer: u32) -> (Vec<i32>, Vec<f32>, Vec<u8>) {
    let n = 20_000 + layer as usize * 1_000;
    (
        (0..n)
            .map(|i| (i as i32 * 3 + layer as i32) % 50_000)
            .collect(),
        (0..n).map(|i| (i % 17) as f32).collect(),
        (0..n).map(|i| u8::from(i % 3 > 0)).collect(),
    )
}

/// The writer: runs only in the child, which the parent starts with [`CHILD`] set. In a normal run it does nothing.
#[test]
fn cross_process_writer() {
    let Ok(path) = std::env::var(CHILD) else {
        return;
    };
    let path = PathBuf::from(path);
    let mut options = Options::default();
    // a layer must be visible to the other process without an fsync
    options.sync_each_layer = false;
    let mut w = BuildWriter::create(&path, &info(), &Start::default(), options).unwrap();
    fs::write(marker(&path, "started"), b"").unwrap();
    // the first layer only once the follower is following, so it sees every layer come
    wait_for(&marker(&path, "following"));
    for layer in 1..=LAYERS {
        w.begin_layer(layer).unwrap();
        let (x, power, state) = samples(layer);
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
        w.record(&SensorRecord {
            sensor: "Chamber_Oxygen",
            layer,
            source_ts_ns: u64::from(layer) * 1_000,
            value: RecordValue::F64(20.0 + f64::from(layer)),
        })
        .unwrap();
        w.end_layer_windows(
            layer,
            &[LaserWindow {
                laser: 1,
                start_us: 0,
                end_us: 1,
            }],
        )
        .unwrap();
        fs::write(marker(&path, &format!("layer{layer}")), b"").unwrap();
        // the next layer only once the follower has seen this one, so it can check that no later one is visible
        wait_for(&marker(&path, &format!("seen{layer}")));
    }
    w.finish(true, &Finish::default()).unwrap();
}

#[test]
fn a_build_written_by_another_process_is_followed_layer_by_layer_and_reads_as_the_finished_file() {
    let dir = std::env::temp_dir().join(format!("build-log-cross-process-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("written-elsewhere.lbl");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "cross_process_writer",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, &path)
        .stdout(Stdio::null())
        .spawn()
        .expect("the writer process starts");

    wait_for(&marker(&path, "started"));
    let followed =
        follow(production(), &path).expect("the file the other process writes is followed");
    fs::write(marker(&path, "following"), b"").unwrap();
    let live = followed.source();
    let context = ReadContext::new();
    let power = |layer: u32| {
        ColumnRequest::new(
            LayerId(layer),
            Some(LaserKey::new("Laser_1", 1)),
            ChannelKey::new(["Power"]),
        )
    };
    for layer in 1..=LAYERS {
        wait_for(&marker(&path, &format!("layer{layer}")));
        let refresh = followed.refresh().unwrap();
        assert_eq!(refresh.layers_added, vec![LayerId(layer)], "{refresh:?}");
        assert_eq!(
            live.layers().unwrap(),
            (1..=layer).map(LayerId).collect::<Vec<_>>()
        );
        assert_eq!(
            live.read(&power(layer), &context).unwrap().len(),
            samples(layer).1.len()
        );
        let check = live.verify_layer(LayerId(layer)).unwrap();
        assert!(check.is_ok(), "{check:?}");
        fs::write(marker(&path, &format!("seen{layer}")), b"").unwrap();
    }
    let status = child.wait().expect("the writer process ends");
    assert!(status.success(), "the writer process failed: {status}");
    let end = followed.refresh().unwrap();
    assert!(end.ended && end.finished, "{end:?}");
    assert_eq!(live.overview().unwrap().quality.outcome, Outcome::Complete);
    let opened = open(production(), &path).unwrap();
    for layer in 1..=LAYERS {
        assert_eq!(
            live.read(&power(layer), &context).unwrap(),
            opened.source().read(&power(layer), &context).unwrap()
        );
    }
    assert!(opened.check_done().unwrap().content.unwrap().is_ok());
    drop(opened);
    drop(followed);
    let _ = fs::remove_dir_all(&dir);
}
