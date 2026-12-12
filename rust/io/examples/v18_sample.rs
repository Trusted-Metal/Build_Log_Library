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

//! Writes a sample V18 build log for review, and is the example of the library's V18 writer and readers: by default 50 layers, two lasers at 100 kHz, OPC UA sensors named as the
//! fixture's are, dummy PNG images streamed in while the build runs, and the members of the agreed `.lbl` structure (the machine configuration in a folder with its siblings, the
//! runtime configuration, logs appended after the end). A follower reads each layer as it is written, as another system would; then the file is opened through the registry,
//! checked as the done check does, and described in a report next to it.
//!
//! `cargo run --release -p build-log-io --example v18_sample -- <output.lbl> [--layers N] [--exposure-ms M]`
//!
//! With `--image-mb M` it is the bandwidth run instead: the images are M MiB of random bytes (`--cameras N`, one or two, gives two or four a layer), every writer call is timed, a second thread
//! follows the file and reads what lands in it (`--no-consumer` turns it off), and the report ends with the writer's headroom against a layer every `--layer-s S` seconds (default 5).
//! Real layers are `--exposure-ms 4000`; the sizes in `docs/layouts/v18-members.md` section 7 are `--layers 100 --exposure-ms 4000 --image-mb 18.4`.
//!
//! Everything in it is made up. The laser data follows the shape of the fixture's: the commanded position is held for a stretch and then steps to the next point of a hatch line, and
//! the actual position follows it a few counts behind with noise of a few counts. The sensors are noise around a level, and the images are gradients. The library's V18 miniature
//! (`testdata/v18_members.lbl`) is this sample with `--layers 3 --exposure-ms 50`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use build_log_io::adapters::v18::write::{
    Attr, BuildInfo, BuildWriter, Calibration, CorrectionSet, Finish, LaserBlock, LaserInfo,
    Options, PositionChannels, PowerCalibration, RecordValue, SensorRecord, Start, StreamInfo,
};
use build_log_io::container::{
    append_members, AppendOptions, ExpectedMember, MemberSource, SealMember,
};
use build_log_io::dispatch::{follow, open, production};
use build_log_model::CapturedEncoding;

/// The number of layers and the exposure of each, in nanoseconds: `--layers` and `--exposure-ms`.
static SIZE: OnceLock<(u32, u64)> = OnceLock::new();

fn layers() -> u32 {
    SIZE.get().map_or(50, |s| s.0)
}

fn exposure_ns() -> u64 {
    SIZE.get().map_or(1_000_000_000, |s| s.1)
}
const LAYER_PERIOD_NS: u64 = 20_000_000_000;
const SAMPLE_PERIOD_NS: u64 = 10_000;
const T0_NS: u64 = 1_777_622_400_000_000_000; // 2026-05-01T08:00:00Z on the PLC clock
const PRE_BUILD_NS: u64 = 30_000_000_000;
const IMAGE_SIDE: u32 = 256;
const CAMERAS: [&str; 2] = ["camera_1", "camera_2"];

/// The bandwidth run (`--image-mb M [--cameras N] [--layer-s S] [--no-consumer]`): images of M MiB that do not compress, every writer call timed, and a second thread that
/// follows the file and reads what lands in it, as the central service would. Without `--image-mb` the sample is the small, reproducible one.
struct Bandwidth {
    image_bytes: usize,
    cameras: usize,
    layer_s: f64,
    consumer: bool,
}

static BANDWIDTH: OnceLock<Bandwidth> = OnceLock::new();

fn cameras() -> usize {
    BANDWIDTH.get().map_or(CAMERAS.len(), |b| b.cameras)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// In `-1.0..1.0`.
    fn signed(&mut self) -> f64 {
        (self.next() % 2_000_001) as f64 / 1_000_000.0 - 1.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() % 1_000_001) as f64 / 1_000_000.0
    }
}

// ---------------------------------------------------------------- the layers in time

fn layer_start_plc(layer: u32) -> u64 {
    T0_NS + (layer as u64 - 1) * LAYER_PERIOD_NS
}

/// The laser's clock is 1.25 s behind the PLC's here; the file does not record the difference.
fn fpga_of(plc_ns: u64) -> u64 {
    plc_ns - 1_250_000_000
}

/// The layer whose window holds a PLC time, or 0 before the build. After the last layer, the last.
fn label_of(plc_ns: u64) -> u32 {
    if plc_ns < layer_start_plc(1) {
        0
    } else {
        (((plc_ns - T0_NS) / LAYER_PERIOD_NS) as u32 + 1).min(layers())
    }
}

// ---------------------------------------------------------------- the laser data

struct Scan {
    positions: [Vec<i32>; 8],
    power: Vec<f32>,
    state: Vec<u8>,
}

/// One laser's exposure of one layer: hatch lines of points that the commanded position holds for a stretch each, with a jump between lines. 20-bit positions, as the SL2-100 gives.
fn scan(laser: u32, layer: u32, rng: &mut Rng) -> Scan {
    let n = (exposure_ns() / SAMPLE_PERIOD_NS) as usize;
    let mut s = Scan {
        positions: Default::default(),
        power: Vec::with_capacity(n),
        state: Vec::with_capacity(n),
    };
    let side = if laser == 1 { -1 } else { 1 };
    let rotate = (layer as i32 * 67) % 180;
    let hold = 40usize; // samples that a commanded point is held
    let points_per_line = 40usize;
    let line_len = hold * (points_per_line + 3);
    let mut previous = [0i32; 3];
    for i in 0..n {
        let line = i / line_len;
        let at = i % line_len;
        let sweeping = at < hold * points_per_line;
        let point = (at / hold).min(points_per_line) as i32;
        let along = if line.is_multiple_of(2) {
            point
        } else {
            points_per_line as i32 - point
        };
        let commanded = [
            side * 120_000 + along * 2_600 + rotate * 40,
            -250_000 + line as i32 * 3_500,
            1_000 + layer as i32,
        ];
        // the actual position follows the commanded one a little behind, and is noisy by a few counts
        let mut noise = || (rng.signed() * 3.0) as i32;
        let actual = [
            (commanded[0] + previous[0] * 3) / 4 + noise(),
            (commanded[1] + previous[1] * 3) / 4 + noise(),
            commanded[2] + noise(),
        ];
        previous = actual;
        for k in 0..3 {
            s.positions[k].push(actual[k]);
            s.positions[4 + k].push(commanded[k]);
        }
        s.power.push(if sweeping {
            3.5 + rng.signed() as f32 * 0.02
        } else {
            0.0
        });
        s.state.push(if sweeping { 2 } else { 1 });
    }
    s
}

// ---------------------------------------------------------------- the sensors

#[derive(Clone)]
enum Kind {
    Level {
        base: f64,
        noise: f64,
        rate_hz: f64,
    },
    Sawtooth {
        max: f64,
        period_s: f64,
        rate_hz: f64,
    },
    Steps {
        per_layer: f64,
    },
    Flag {
        rate_hz: f64,
    },
    Counter,
    Text {
        values: &'static [&'static str],
        rate_hz: f64,
    },
}

struct SensorDef {
    name: &'static str,
    units: Option<&'static str>,
    kind: Kind,
}

fn sensors() -> Vec<SensorDef> {
    let level = |name, units, base, noise, rate_hz| SensorDef {
        name,
        units,
        kind: Kind::Level {
            base,
            noise,
            rate_hz,
        },
    };
    vec![
        level("Chamber_Oxygen_Sensor_OPCUA", Some("ppm"), 80.0, 6.0, 2.0),
        level(
            "Chamber_Weighing_Scale_Current_Value_OPCUA",
            Some("kg"),
            120.0,
            0.05,
            1.0,
        ),
        level("Gas_Deltaflow_Flow_OPCUA", Some("l/min"), 28.0, 1.5, 2.0),
        level("Gas_Deltaflow_Temperature_OPCUA", Some("C"), 38.0, 0.3, 1.0),
        level(
            "Gas_Filter_Sensor_Current_Value_OPCUA",
            Some("mbar"),
            7.5,
            0.2,
            2.0,
        ),
        SensorDef {
            name: "Actuators_Slider_Drive_Node_Current_Position_OPCUA",
            units: Some("mm"),
            kind: Kind::Sawtooth {
                max: 250.0,
                period_s: 20.0,
                rate_hz: 5.0,
            },
        },
        SensorDef {
            name: "Actuators_Platform_1_Drive_Node_Current_Position_OPCUA",
            units: Some("mm"),
            kind: Kind::Steps { per_layer: -0.03 },
        },
        SensorDef {
            name: "Actuators_Slider_Drive_Node_Stopped_OPCUA",
            units: None,
            kind: Kind::Flag { rate_hz: 0.2 },
        },
        SensorDef {
            name: "Gas_Gas_Control_Static_Pressure_Mode_OPCUA",
            units: None,
            kind: Kind::Flag { rate_hz: 0.05 },
        },
        SensorDef {
            name: "Build_Layer_Counter_OPCUA",
            units: None,
            kind: Kind::Counter,
        },
        SensorDef {
            name: "Machine_State_OPCUA",
            units: None,
            kind: Kind::Text {
                values: &["Idle", "Recoating", "Exposing", "Waiting"],
                rate_hz: 0.5,
            },
        },
    ]
}

#[derive(Clone)]
enum Owned {
    Null,
    F64(f64),
    I64(i64),
    Bool(bool),
    Str(&'static str),
}

impl Owned {
    fn value(&self) -> RecordValue<'_> {
        match self {
            Owned::Null => RecordValue::Null,
            Owned::F64(v) => RecordValue::F64(*v),
            Owned::I64(v) => RecordValue::I64(*v),
            Owned::Bool(v) => RecordValue::Bool(*v),
            Owned::Str(v) => RecordValue::Str(v),
        }
    }
}

struct Rec {
    arrival_ns: u64,
    sensor: &'static str,
    layer: u32,
    source_ts_ns: u64,
    value: Owned,
}

fn rounded(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Every record of the build, in the order that the writer will see them: by arrival, with a few that are late.
fn records(rng: &mut Rng) -> Vec<Rec> {
    let start = T0_NS - PRE_BUILD_NS;
    let end = layer_start_plc(layers()) + LAYER_PERIOD_NS + 5_000_000_000;
    let mut out = Vec::new();
    for def in sensors() {
        let period_ns = match &def.kind {
            Kind::Level { rate_hz, .. }
            | Kind::Sawtooth { rate_hz, .. }
            | Kind::Flag { rate_hz }
            | Kind::Text { rate_hz, .. } => (1e9 / rate_hz) as u64,
            Kind::Steps { .. } | Kind::Counter => LAYER_PERIOD_NS,
        };
        let mut t = start;
        let mut flag = false;
        let mut text = 0usize;
        while t < end {
            let jitter = (rng.signed() * 3_000_000.0) as i64;
            let ts = (t as i64 + jitter) as u64;
            let layer = label_of(ts);
            let elapsed_s = ts.saturating_sub(start) as f64 / 1e9;
            let value = match &def.kind {
                Kind::Level { base, noise, .. } => {
                    if rng.unit() < 0.002 {
                        Owned::Null
                    } else {
                        Owned::F64(rounded(
                            base + rng.signed() * noise + (elapsed_s / 1000.0).sin(),
                        ))
                    }
                }
                Kind::Sawtooth { max, period_s, .. } => {
                    Owned::F64(rounded((elapsed_s % period_s) / period_s * max))
                }
                Kind::Steps { per_layer } => Owned::F64(rounded(per_layer * layer as f64)),
                Kind::Flag { .. } => {
                    if rng.unit() < 0.3 {
                        flag = !flag;
                    }
                    Owned::Bool(flag)
                }
                Kind::Counter => Owned::I64(layer as i64),
                Kind::Text { values, .. } => {
                    text = (text + 1) % values.len();
                    Owned::Str(values[text])
                }
            };
            // about 1 in 100 arrives late, by up to 25 seconds (a record for a layer that may already be sealed downstream)
            let late = if rng.unit() < 0.01 {
                (rng.unit() * 25e9) as u64
            } else {
                0
            };
            out.push(Rec {
                arrival_ns: ts + 5_000_000 + late,
                sensor: def.name,
                layer,
                source_ts_ns: ts,
                value,
            });
            t += period_ns;
        }
    }
    out.sort_by_key(|r| r.arrival_ns);
    out
}

// ---------------------------------------------------------------- the images

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    !data.iter().fold(!0u32, |c, b| {
        table[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8)
    })
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// An 8-bit grayscale PNG with its rows stored, not deflated (no compressor is needed for a dummy).
fn png(pixels: &[u8], side: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity((side as usize + 1) * side as usize);
    for row in pixels.chunks(side as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        z.push(u8::from(blocks.peek().is_none()));
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + *byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut header = Vec::new();
    header.extend_from_slice(&side.to_be_bytes());
    header.extend_from_slice(&side.to_be_bytes());
    header.extend_from_slice(&[8, 0, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &header);
    png_chunk(&mut out, b"IDAT", &z);
    png_chunk(&mut out, b"IEND", &[]);
    out
}

fn image(camera: usize, layer: u32, phase: u8, rng: &mut Rng) -> Vec<u8> {
    if let Some(run) = BANDWIDTH.get() {
        // a camera frame of real size: random bytes after a PNG signature, so nothing downstream can compress it
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        while out.len() < run.image_bytes {
            out.extend_from_slice(&rng.next().to_le_bytes());
        }
        out.truncate(run.image_bytes);
        return out;
    }
    let side = IMAGE_SIDE as usize;
    let mut pixels = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            let base = (x + y * 2 + layer as usize * 3 + camera * 40) % 200;
            // after the exposure, a bright track where the laser has been
            let track = if phase == 1 && (y / 8) % 2 == 0 && x > 40 && x < 216 {
                35
            } else {
                0
            };
            pixels.push((base + track + (rng.next() % 12) as usize).min(255) as u8);
        }
    }
    png(&pixels, IMAGE_SIDE)
}

// ---------------------------------------------------------------- the other members

fn machine_config(path: &Path) {
    let file = hdf5::File::create(path).expect("a machine configuration file");
    let machine = file.create_group("Machine").expect("a group");
    for (name, value) in [("Name", "SAMPLE-MACHINE-01"), ("Model", "Sample 2100")] {
        let text: hdf5::types::VarLenUnicode = value.parse().expect("text");
        machine
            .new_attr::<hdf5::types::VarLenUnicode>()
            .create(name)
            .and_then(|a| a.write_scalar(&text))
            .expect("an attribute");
    }
}

fn runtime_config() -> String {
    "{\n  \"schema\": 1,\n  \"captured_by\": \"ClearBox Capture 1.0.0\",\n  \"feed\": { \"url\": \"https://ingest.example.invalid\", \"credential\": \"[removed]\" },\n  \"layer_settle_seconds\": 5,\n  \"spool_max_gb\": 50,\n  \"images\": { \"cameras\": [\"camera_1\", \"camera_2\"], \"phases\": [\"pre\", \"post\"] }\n}\n".to_string()
}

fn log_text(lines: usize, who: &str) -> String {
    let mut s = String::new();
    for i in 0..lines {
        let _ = writeln!(
            s,
            "2026-05-01T08:{:02}:{:02}Z INFO {who} sample line {i}",
            i / 60 % 60,
            i % 60
        );
    }
    s
}

/// The laser's own attributes, as the fixture has them (an SL2-100 machine: 20-bit positions).
fn laser_attributes(number: u32) -> Vec<(String, Attr)> {
    let text = |s: &str| Attr::Text(s.to_string());
    let (x, y, rotation) = if number == 1 {
        (-87.5, 23.5, 0.0)
    } else {
        (86.074, -21.695, 180.0)
    };
    vec![
        ("Nominal_Working_Distance".into(), Attr::Float(670.0)),
        ("Nominal_Working_Distance_units".into(), text("mm")),
        ("Rayleigh_Length_Major".into(), Attr::Float(3.236)),
        ("Rayleigh_Length_Major_units".into(), text("mm")),
        ("Rayleigh_Length_Minor".into(), Attr::Float(3.236)),
        ("Rayleigh_Length_Minor_units".into(), text("mm")),
        ("Scan_Head_Offset_X".into(), Attr::Float(x)),
        ("Scan_Head_Offset_X_units".into(), text("mm")),
        ("Scan_Head_Offset_Y".into(), Attr::Float(y)),
        ("Scan_Head_Offset_Y_units".into(), text("mm")),
        ("Scan_Head_Rotation".into(), Attr::Float(rotation)),
        ("Scan_Head_Rotation_units".into(), text("degrees")),
        ("Wavelength".into(), Attr::Float(1070.0)),
        ("Wavelength_units".into(), text("nm")),
    ]
}

fn corrections(number: u32) -> CorrectionSet {
    let text = |s: &str| Attr::Text(s.to_string());
    CorrectionSet {
        file: vec![0x5A; 100_000],
        file_attributes: vec![
            (
                "document_name".into(),
                text(&format!("Sample_Laser_{number}.fc3")),
            ),
            ("document_type".into(), text("Scan Field Correction File")),
            ("file_size".into(), Attr::Int(100_000)),
        ],
        inverse: (0..257 * 257 * 2)
            .map(|i| (i % 257) as f64 * 1e-4)
            .collect(),
        inverse_shape: [257, 257, 2],
        // a made-up grid: what it means is not recorded (as in a file written before decision Q9)
        inverse_meaning: None,
        power: Some(PowerCalibration {
            attributes: vec![
                ("Algorithm_Equation".into(), text("W = a*V + b")),
                ("Algorithm_Type".into(), text("LINEAR")),
                ("Input_units".into(), text("Volts")),
                ("Output_units".into(), text("Watts")),
            ],
            constants: vec![("a".into(), 95.0), ("b".into(), -1.2)],
        }),
    }
}

// ---------------------------------------------------------------- the report

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

/// `--layers N` and `--exposure-ms M` after the output path, and the bandwidth run's options (see [`Bandwidth`]).
fn arguments() -> PathBuf {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut target = PathBuf::from("v18_sample.lbl");
    let (mut layers, mut exposure_ms) = (50u32, 1_000u64);
    let (mut image_mb, mut cameras, mut layer_s, mut consumer) = (None, 1usize, 5.0f64, true);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--image-mb" => {
                image_mb = Some(args[i + 1].parse::<f64>().expect("an image size in MiB"));
                i += 1;
            }
            "--cameras" => {
                cameras = args[i + 1].parse().expect("a number of cameras");
                assert!((1..=CAMERAS.len()).contains(&cameras), "1 or 2 cameras");
                i += 1;
            }
            "--layer-s" => {
                layer_s = args[i + 1].parse().expect("a layer period in seconds");
                i += 1;
            }
            "--no-consumer" => consumer = false,
            "--layers" => {
                layers = args[i + 1].parse().expect("a number of layers");
                i += 1;
            }
            "--exposure-ms" => {
                exposure_ms = args[i + 1].parse().expect("an exposure in milliseconds");
                i += 1;
            }
            other => target = PathBuf::from(other),
        }
        i += 1;
    }
    SIZE.set((layers, exposure_ms * 1_000_000))
        .expect("set once");
    if let Some(mb) = image_mb {
        let _ = BANDWIDTH.set(Bandwidth {
            image_bytes: (mb * 1_048_576.0) as usize,
            cameras,
            layer_s,
            consumer,
        });
    }
    target
}

// ---------------------------------------------------------------- the bandwidth run

/// When each layer's record and each image went to the writer, for the consumer to measure how long until it could read them.
type Submitted = Arc<Mutex<HashMap<String, Instant>>>;

#[derive(Default)]
struct Consumed {
    image_ms: Vec<f64>,
    layer_ms: Vec<f64>,
    bytes: u64,
}

/// Another process's job, in a thread: follow the file, and read each layer's samples and each image as soon as it is visible.
fn consume(target: PathBuf, submitted: Submitted, stop: Arc<AtomicBool>) -> Consumed {
    use build_log_model::{ChannelKey, ColumnRequest, LaserKey, ReadContext};
    let follower = follow(production(), &target).expect("a consumer");
    let context = ReadContext::new();
    let mut got = Consumed::default();
    let lag = |submitted: &Submitted, key: &str| {
        submitted
            .lock()
            .unwrap()
            .remove(key)
            .map(|t| t.elapsed().as_secs_f64() * 1e3)
    };
    loop {
        let stopping = stop.load(Ordering::Acquire);
        let refresh = follower.refresh().expect("the consumer refreshes");
        let source = follower.source();
        for layer in &refresh.layers_added {
            for laser in 1..=2u32 {
                for channel in ["Actual_X", "Power"] {
                    let column = source
                        .read(
                            &ColumnRequest::new(
                                *layer,
                                Some(LaserKey::new(format!("Laser_{laser}"), laser)),
                                ChannelKey::new([channel]),
                            ),
                            &context,
                        )
                        .expect("the consumer reads a column");
                    got.bytes += column.len() as u64 * 4;
                }
            }
            got.layer_ms
                .extend(lag(&submitted, &format!("layer {}", layer.0)));
        }
        for name in &refresh.attachments_added {
            let data = source
                .read_attachment(name)
                .expect("the consumer reads an image, checked against its SHA-256");
            got.bytes += data.len() as u64;
            got.image_ms.extend(lag(&submitted, name));
        }
        if stopping && refresh.layers_added.is_empty() && refresh.attachments_added.is_empty() {
            return got;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn member_len(member: &SealMember) -> u64 {
    match &member.source {
        MemberSource::Bytes(b) => b.len() as u64,
        _ => 0,
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

/// `median / 95th percentile / maximum` of a set of times in milliseconds.
fn spread(values: &[f64]) -> String {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    format!(
        "{:.1} / {:.1} / {:.1} ms",
        percentile(&v, 0.5),
        percentile(&v, 0.95),
        v.last().copied().unwrap_or(0.0)
    )
}

// ---------------------------------------------------------------- main

fn main() {
    let target = arguments();
    let work = target.with_extension("staging");
    let _ = fs::remove_dir_all(&work);
    let _ = fs::remove_file(&target);
    fs::create_dir_all(&work).expect("a staging folder");
    let started = Instant::now();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);

    // the machine configuration comes first, because the build names its hash
    let mcf = work.join("machine_config.h5");
    machine_config(&mcf);
    let mcf_hash = format!(
        "{:08x}",
        crc32(&fs::read(&mcf).expect("the machine configuration"))
    );

    let info = BuildInfo {
        build_id: "SAMPLE-0001".into(),
        date: "2026-05-01 08:00:00 UTC+00:00".into(),
        username: "reviewer".into(),
        alloy: "Ti-6Al-4V".into(),
        project_id: "SAMPLE-PROJECT".into(),
        number_of_parts: 6,
        layer_thickness: 0.03,
        layer_thickness_units: "mm".into(),
        source_mcf_name: "sample_machine.h5".into(),
        source_mcf_hash: mcf_hash,
        software_name: "ClearBox Capture".into(),
        software_version: "1.0.0-sample".into(),
        machine_serial: String::new(),
        sample_period_s: SAMPLE_PERIOD_NS as f64 / 1e9,
        lasers: (1..=2)
            .map(|number| {
                let mut laser = LaserInfo::new(number, PositionChannels::XYZ);
                // an SL2-100 machine: every stream is 20 bits, two's complement
                let stream = StreamInfo {
                    bit_resolution: Some(20),
                    encoding: Some(CapturedEncoding::TwosComplement),
                };
                for axis in &mut laser.axes {
                    axis.actual = Some(stream);
                    axis.commanded = Some(stream);
                }
                laser.attributes = laser_attributes(number);
                laser.corrections = Some(corrections(number));
                laser
            })
            .collect(),
    };
    // what the archive holds from the start: the machine configuration in its folder with its siblings, and the sensors' calibration
    let start = Start {
        machine_config: Some(SealMember {
            name: "machine_configuration/machine_config.h5".into(),
            source: MemberSource::File(mcf),
        }),
        members: vec![
            SealMember {
                name: "machine_configuration/clearbox_runtime_config.json".into(),
                source: MemberSource::Bytes(runtime_config().into_bytes()),
            },
            SealMember {
                name: "machine_configuration/config_changes.jsonl".into(),
                source: MemberSource::Bytes(
                    b"{\"t\":\"2026-05-01T08:07:00Z\",\"key\":\"layer_settle_seconds\",\"from\":3,\"to\":5}\n".to_vec(),
                ),
            },
        ],
        sensors: sensors()
            .iter()
            .filter_map(|d| {
                d.units.map(|u| {
                    (
                        d.name.to_string(),
                        Calibration {
                            output_units: u.to_string(),
                        },
                    )
                })
            })
            .collect(),
    };
    let mut writer =
        BuildWriter::create(&target, &info, &start, Options::default()).expect("a writer");
    // another system follows the file as it is written: it sees each layer once its record is in the file
    let follower = follow(production(), &target).expect("a follower");
    let mut seen_ms: Vec<f64> = Vec::new();
    let mut verified = 0;
    // the bandwidth run: every writer call timed, and a consumer on the same disk
    let submitted: Submitted = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let consumer = BANDWIDTH.get().filter(|b| b.consumer).map(|_| {
        let (target, submitted, stop) = (target.clone(), submitted.clone(), stop.clone());
        std::thread::spawn(move || consume(target, submitted, stop))
    });
    let (mut pre_ms, mut laser_ms, mut end_ms, mut post_ms, mut layer_total_ms) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut appended_bytes = 0u64;
    let submit = |names: &[SealMember]| {
        let now = Instant::now();
        let mut map = submitted.lock().unwrap();
        for m in names {
            map.insert(m.name.clone(), now);
        }
    };

    let all = records(&mut rng);
    let mut next = 0usize;
    let mut laser_samples = 0u64;
    let mut images = 0usize;
    let give = |writer: &mut BuildWriter, until: u64, next: &mut usize| {
        while *next < all.len() && all[*next].arrival_ns < until {
            let r = &all[*next];
            writer
                .record(&SensorRecord {
                    sensor: r.sensor,
                    layer: r.layer,
                    source_ts_ns: r.source_ts_ns,
                    value: r.value.value(),
                })
                .expect("a record");
            *next += 1;
        }
    };
    let camera_images = |layer: u32, phase: u8, label: &str, rng: &mut Rng| -> Vec<SealMember> {
        CAMERAS
            .iter()
            .take(cameras())
            .enumerate()
            .map(|(c, camera)| SealMember {
                name: format!("images/{camera}/layer_{layer:05}/{label}.png"),
                source: MemberSource::Bytes(image(c, layer, phase, rng)),
            })
            .collect()
    };
    for layer in 1..=layers() {
        let plc_start = layer_start_plc(layer);
        let exposure_plc = plc_start + 2_000_000_000;
        let fpga_start = fpga_of(exposure_plc);
        writer.begin_layer(layer).expect("a layer");
        // the cameras' images before the exposure arrive while the layer is open, and are written as they arrive
        let pre = camera_images(layer, 0, "pre", &mut rng);
        images += pre.len();
        appended_bytes += pre.iter().map(member_len).sum::<u64>();
        submit(&pre);
        let t = Instant::now();
        writer.attach(&pre).expect("the images before the exposure");
        let pre_took = t.elapsed().as_secs_f64() * 1e3;
        let mut laser_took = 0.0;
        for laser in [1u32, 2] {
            let s = scan(laser, layer, &mut rng);
            let n = s.power.len();
            let mut at = 0;
            // the samples arrive in blocks, as the FPGA delivers them
            while at < n {
                let end = (at + 2_000).min(n);
                let t = Instant::now();
                writer
                    .append_laser(
                        laser,
                        &LaserBlock {
                            positions: std::array::from_fn(|k| {
                                PositionChannels::XYZ
                                    .has(k)
                                    .then(|| &s.positions[k][at..end])
                            }),
                            power: &s.power[at..end],
                            state: &s.state[at..end],
                        },
                    )
                    .expect("a block");
                laser_took += t.elapsed().as_secs_f64() * 1e3;
                at = end;
            }
            laser_samples += n as u64;
        }
        give(&mut writer, plc_start + LAYER_PERIOD_NS, &mut next);
        submitted
            .lock()
            .unwrap()
            .insert(format!("layer {layer}"), Instant::now());
        let t = Instant::now();
        writer
            .end_layer(
                layer,
                (fpga_start / 1_000) as i64,
                ((fpga_start + exposure_ns()) / 1_000) as i64,
            )
            .expect("the layer ends");
        let end_took = t.elapsed().as_secs_f64() * 1e3;
        let ended = Instant::now();
        let refresh = follower.refresh().expect("the follower refreshes");
        assert!(refresh
            .layers_added
            .contains(&build_log_model::LayerId(layer)));
        seen_ms.push(ended.elapsed().as_secs_f64() * 1e3);
        if layer % 10 == 1 {
            let check = follower
                .source()
                .verify_layer(build_log_model::LayerId(layer))
                .expect("a layer check");
            assert!(check.is_ok(), "{check:?}");
            verified += 1;
        }
        // the images after the exposure arrive after the layer ends
        let post = camera_images(layer, 1, "post", &mut rng);
        images += post.len();
        appended_bytes += post.iter().map(member_len).sum::<u64>();
        submit(&post);
        let t = Instant::now();
        writer.attach(&post).expect("the images after the exposure");
        let post_took = t.elapsed().as_secs_f64() * 1e3;
        pre_ms.push(pre_took);
        laser_ms.push(laser_took);
        end_ms.push(end_took);
        post_ms.push(post_took);
        layer_total_ms.push(pre_took + laser_took + end_took + post_took);
        give(
            &mut writer,
            plc_start + LAYER_PERIOD_NS + 100_000_000,
            &mut next,
        );
    }
    give(&mut writer, u64::MAX, &mut next);
    let written = started.elapsed();
    // the logs come after the end: the manifest expects them, and the last append says the archive is final
    let finish = Finish {
        final_archive: false,
        expected: vec![
            ExpectedMember::present("logs/clearbox/capture.log"),
            ExpectedMember::present("logs/clearbox/daemon/"),
            ExpectedMember::present("logs/fpga/"),
            ExpectedMember::present("extensions/sample_vendor/"),
            ExpectedMember::present("images/"),
        ],
    };
    writer.finish(true, &finish).expect("the build ends");
    let finished = started.elapsed();
    let end = follower.refresh().expect("the follower refreshes");
    assert!(end.ended && end.finished);
    let appended = append_members(
        &target,
        &AppendOptions::new()
            .with_zip64(true)
            .with_member(
                "logs/clearbox/capture.log",
                MemberSource::Bytes(log_text(400, "ClearBox Capture").into_bytes()),
            )
            .with_member(
                "logs/clearbox/daemon/clearboxd.log",
                MemberSource::Bytes(log_text(800, "clearboxd").into_bytes()),
            )
            .with_member(
                "logs/fpga/laser_1.log",
                MemberSource::Bytes(log_text(200, "ClearBox FPGA laser 1").into_bytes()),
            )
            .with_member(
                "logs/fpga/laser_2.log",
                MemberSource::Bytes(log_text(200, "ClearBox FPGA laser 2").into_bytes()),
            )
            .with_member(
                "extensions/sample_vendor/scan_calibration.bin",
                MemberSource::Bytes(vec![0xA5; 20_000]),
            )
            .skip_member(
                "logs/opcua/",
                "the OPC UA server log is not captured by this version of ClearBox Capture",
            )
            .with_final(true),
    )
    .expect("the logs are appended");
    let finalized = started.elapsed();
    stop.store(true, Ordering::Release);
    let consumed = consumer.map(|handle| handle.join().expect("the consumer"));
    let _ = fs::remove_dir_all(&work);

    // read it back, and describe it
    let opened = open(production(), &target).expect("the archive opens through the registry");
    let done = opened
        .check_done()
        .expect("the done check reads the archive");
    let source = opened.source();
    let build = source.build().expect("the metadata");
    let mut report = String::new();
    let _ = writeln!(report, "V18 sample build log: {}", target.display());
    seen_ms.sort_by(f64::total_cmp);
    let _ = writeln!(
        report,
        "size {}, {} layers written in {:.1}s ({} laser samples, {images} images streamed in), finished in {:.1}s, {} members appended after the end in {:.1}s",
        bytes(fs::metadata(&target).map(|m| m.len()).unwrap_or(0)),
        layers(),
        written.as_secs_f64(),
        laser_samples,
        (finished - written).as_secs_f64(),
        appended.members_added,
        (finalized - finished).as_secs_f64()
    );
    let _ = writeln!(
        report,
        "a follower saw each layer {:.2} ms (median) and at most {:.2} ms after its writer ended it; {verified} layers checked as they arrived",
        seen_ms[seen_ms.len() / 2],
        seen_ms.last().copied().unwrap_or(0.0)
    );
    let content = done.content.clone().unwrap_or_default();
    if let Some(run) = BANDWIDTH.get() {
        let file_bytes = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        let busy_s = layer_total_ms.iter().sum::<f64>() / 1e3;
        let per_layer = layer_total_ms.iter().sum::<f64>() / layer_total_ms.len() as f64;
        let mut worst = layer_total_ms.clone();
        worst.sort_by(f64::total_cmp);
        let _ = writeln!(
            report,
            "\nBANDWIDTH: {} layers of {:.0} s, {} images of {} per layer ({} per layer), exposure {} ms",
            layers(),
            run.layer_s,
            cameras() * 2,
            bytes(run.image_bytes as u64),
            bytes(appended_bytes / layers() as u64),
            exposure_ns() / 1_000_000
        );
        let _ = writeln!(
            report,
            "  the file: {} ({} per layer); the writer's calls took {:.1} s in all, so {:.1} MiB/s while it was writing",
            bytes(file_bytes),
            bytes(file_bytes / layers() as u64),
            busy_s,
            file_bytes as f64 / 1_048_576.0 / busy_s
        );
        let _ = writeln!(
            report,
            "  writer time per layer: mean {per_layer:.0} ms, median / p95 / max {}; a layer comes every {:.0} s, so the writer has {:.1}x headroom on average and {:.1}x on its worst layer",
            spread(&layer_total_ms),
            run.layer_s,
            run.layer_s * 1e3 / per_layer,
            run.layer_s * 1e3 / worst.last().copied().unwrap_or(1.0)
        );
        let _ = writeln!(report, "  median / p95 / max of each call:");
        let _ = writeln!(
            report,
            "    attach before the exposure   {}",
            spread(&pre_ms)
        );
        let _ = writeln!(
            report,
            "    all laser blocks of a layer  {}",
            spread(&laser_ms)
        );
        let _ = writeln!(
            report,
            "    end_layer (with its fsync)   {}",
            spread(&end_ms)
        );
        let _ = writeln!(
            report,
            "    attach after the exposure    {}",
            spread(&post_ms)
        );
        match &consumed {
            Some(c) => {
                let _ = writeln!(
                    report,
                    "  a consumer on the same disk read {} ({} layers, {} images) while the build was written; it could read a layer {} and an image {} after the writer was handed it",
                    bytes(c.bytes),
                    c.layer_ms.len(),
                    c.image_ms.len(),
                    spread(&c.layer_ms),
                    spread(&c.image_ms)
                );
            }
            None => {
                let _ = writeln!(report, "  (no consumer)");
            }
        }
    }
    let _ = writeln!(
        report,
        "\nDONE CHECK: {} (build outcome {:?}; manifest final {:?}; {} members read and checked; damaged {:?}; missing {:?}; skipped {:?})",
        if done.is_done() { "done" } else { "NOT DONE" },
        done.outcome,
        done.archive.as_ref().and_then(|a| a.final_state),
        done.archive.as_ref().map_or(0, |a| a.members_checked),
        done.archive.as_ref().map(|a| a.damaged.clone()).unwrap_or_default(),
        done.archive.as_ref().map(|a| a.missing.clone()).unwrap_or_default(),
        done.archive.as_ref().map(|a| a.skipped.clone()).unwrap_or_default(),
    );
    let _ = writeln!(
        report,
        "CONTENT: {} leaves recomputed from the decoded values, {} members hashed, root {} ({}), mismatches {:?}, outside the root (appended after the end) {}",
        content.leaves,
        content.members,
        content.computed_root,
        if content.is_ok() { "as declared" } else { "NOT as declared" },
        content.mismatches,
        content.outside_root.len()
    );
    let _ = writeln!(
        report,
        "\nread through the registry: version {}, adapter {}, container {:?}, outcome {:?}, {} layers, {} lasers, {} layers declared",
        opened.key(),
        opened.adapter(),
        opened.container(),
        build.quality.outcome,
        source.layers().map(|l| l.len()).unwrap_or(0),
        build.lasers().len(),
        build.layers_declared.map(|n| n.to_string()).unwrap_or_default()
    );
    if let Some(archive) = opened.archive() {
        let _ = writeln!(
            report,
            "\nARCHIVE MEMBERS BY FOLDER (any ZIP tool lists and extracts them)"
        );
        let mut folders: std::collections::BTreeMap<String, (usize, u64)> = Default::default();
        for m in archive.members() {
            let folder = match m.name.rsplit_once('/') {
                Some((f, _)) if f.starts_with("images/") => {
                    "images/<camera>/layer_NNNNN".to_string()
                }
                Some((f, _)) => f.to_string(),
                None => "(root)".to_string(),
            };
            let e = folders.entry(folder).or_default();
            e.0 += 1;
            e.1 += m.size;
        }
        for (folder, (count, size)) in folders {
            let _ = writeln!(report, "  {folder:<45} {count:>5} members  {}", bytes(size));
        }
        let _ = writeln!(
            report,
            "\nMANIFEST machine_config = {:?}, schema_version = {:?}, final = {:?}, attachments listed = {}, index = {:?}",
            archive.manifest().machine_config,
            archive.manifest().schema_version,
            archive.manifest().final_state,
            archive.manifest().attachments.len(),
            archive.manifest().index
        );
        let _ = writeln!(report, "MANIFEST expected members:");
        for e in &archive.manifest().expected {
            let _ = writeln!(
                report,
                "  {:<45} {}",
                e.name,
                e.skipped
                    .as_ref()
                    .map_or("present".to_string(), |r| format!("skipped: {r}"))
            );
        }
    }
    let _ = writeln!(
        report,
        "\nSENSORS FOUND BY THE READER (name, records in all, records before the build, layers)"
    );
    for series in &build.events {
        let total: u64 = series.layers.iter().map(|(_, p)| p.records).sum::<u64>()
            + series.no_layer.as_ref().map(|p| p.records).unwrap_or(0);
        let _ = writeln!(
            report,
            "  {:<58} {:>6} records, {:>4} before the build, in {} layers",
            series.path.join("/"),
            total,
            series.no_layer.as_ref().map(|p| p.records).unwrap_or(0),
            series.layers.len()
        );
    }
    {
        use build_log_model::{
            ChannelKey, ColumnRange, ColumnRequest, EventKind, EventPlace, EventRequest, LaserKey,
            LayerId, ReadContext, TimeValue,
        };
        let context = ReadContext::new();
        let middle = LayerId(layers().div_ceil(2));
        let _ = writeln!(report, "\nSAMPLE READS");
        let started = Instant::now();
        let column = source
            .read(
                &ColumnRequest::new(
                    middle,
                    Some(LaserKey::new("Laser_1", 1)),
                    ChannelKey::new(["Actual_X"]),
                ),
                &context,
            )
            .expect("a laser column");
        let _ = writeln!(
            report,
            "  layer {}, Laser_1, Actual_X: {} samples as int32, first {:?}, in {:.1} ms",
            middle.0,
            column.len(),
            &column.as_i32().expect("int32")[..3],
            started.elapsed().as_secs_f64() * 1e3
        );
        let path = vec!["Chamber_Oxygen_Sensor_OPCUA".to_string()];
        let layer = source
            .read_events(
                &EventRequest::new(EventKind::Sensor, path.clone(), EventPlace::Layer(middle)),
                &context,
            )
            .expect("a layer's records");
        let (first, last) = (
            layer.timestamps.as_slice()[0],
            *layer.timestamps.as_slice().last().unwrap(),
        );
        let _ = writeln!(
            report,
            "  Chamber_Oxygen_Sensor_OPCUA in layer {}: {} records, source time {first} to {last}, first values {:?}",
            middle.0,
            layer.len(),
            &layer.values.as_ref().unwrap().as_slice()[..3]
        );
        let window = source
            .read_events(
                &EventRequest::new(EventKind::Sensor, path, EventPlace::Layer(middle)).with_range(
                    ColumnRange::Time {
                        from: TimeValue::from_file(first as i64, Some("ns")),
                        to: TimeValue::from_file(first as i64 + 5_000_000_000, Some("ns")),
                    },
                ),
                &context,
            )
            .expect("a time window");
        let _ = writeln!(
            report,
            "  the same sensor, first 5 s of that layer by time: {} records",
            window.len()
        );
        let image = follower
            .source()
            .read_attachment(&format!(
                "images/{}/layer_{:05}/post.png",
                CAMERAS[0], middle.0
            ))
            .expect("an image, checked against its SHA-256");
        let _ = writeln!(
            report,
            "  the first camera's image after the exposure of layer {}: {}",
            middle.0,
            bytes(image.len() as u64)
        );
    }

    let dump = target.with_extension("structure.txt");
    fs::write(&dump, &report).expect("the report");
    println!("{report}");
    println!("wrote {} and {}", target.display(), dump.display());
}
