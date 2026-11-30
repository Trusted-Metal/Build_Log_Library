//! Writes a sample V18 build log for review: 50 layers, two lasers at 100 kHz, 14 OPC UA sensors, dummy PNG images from two cameras, and the members of the agreed `.lbl` structure
//! (the machine configuration in a folder with its siblings, the runtime configuration, logs). It is written with the V18 writer, sealed, opened again through the registry, and described
//! in a structure report next to it.
//!
//! `cargo run --release -p build-log-io --example v18_sample -- <output.lbl>`
//!
//! Everything in it is made up: the scan is a hatch, the sensors are noise around a level, and the images are gradients. The clocks follow the model that the benchmarks used: the PLC is
//! 1.25 s ahead of the FPGA and drifts 50 ppm.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use build_log_io::adapters::v18::write::{
    BuildInfo, BuildWriter, ImageEntry, LaserBlock, LaserInfo, LossEntry, Options, SensorRecord,
    Value, ValueType,
};
use build_log_io::container::{seal, MemberSource, SealOptions};
use build_log_io::dispatch::{open, production};
use hdf5::{Dataset, Group};

const LAYERS: u32 = 50;
const LAYER_PERIOD_NS: u64 = 20_000_000_000;
const EXPOSURE_NS: u64 = 1_000_000_000;
const SAMPLE_PERIOD_NS: u64 = 10_000;
const T0_NS: u64 = 1_777_622_400_000_000_000; // 2026-05-01T08:00:00Z on the PLC clock
const PRE_BUILD_NS: u64 = 30_000_000_000;
const IMAGE_SIDE: u32 = 256;
const CAMERAS: [&str; 2] = ["cam_recoater", "cam_chamber"];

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

// ---------------------------------------------------------------- the clocks

fn layer_start_plc(layer: u32) -> u64 {
    T0_NS + (layer as u64 - 1) * LAYER_PERIOD_NS
}

/// How far ahead of the FPGA the PLC is at `plc_ns`: 1.25 s, drifting 50 ppm.
fn offset_ns(plc_ns: u64) -> u64 {
    1_250_000_000 + ((plc_ns - T0_NS) as f64 * 50e-6) as u64
}

fn fpga_of(plc_ns: u64) -> u64 {
    plc_ns - offset_ns(plc_ns)
}

/// The layer whose window holds a PLC time, or 0 before the build. After the last layer, the last.
fn label_of(plc_ns: u64) -> u32 {
    if plc_ns < layer_start_plc(1) {
        0
    } else {
        (((plc_ns - T0_NS) / LAYER_PERIOD_NS) as u32 + 1).min(LAYERS)
    }
}

// ---------------------------------------------------------------- the laser data

struct Scan {
    positions: [Vec<i32>; 6],
    power: Vec<f32>,
    state: Vec<u8>,
}

/// One laser's exposure of one layer: hatch lines, with a jump between them. 20-bit positions.
fn scan(laser: u32, layer: u32, rng: &mut Rng) -> Scan {
    let n = (EXPOSURE_NS / SAMPLE_PERIOD_NS) as usize;
    let mut s = Scan {
        positions: Default::default(),
        power: Vec::with_capacity(n),
        state: Vec::with_capacity(n),
    };
    let side = if laser == 1 { -1 } else { 1 };
    let rotate = (layer as i32 * 67) % 180;
    let line_len = 1_500usize;
    for i in 0..n {
        let line = i / line_len;
        let at = i % line_len;
        let sweeping = at < line_len - 100;
        let along = if line % 2 == 0 {
            at as i32
        } else {
            (line_len - 100) as i32 - at.min(line_len - 100) as i32
        };
        let x = side * 120_000 + along * 150 + rotate * 40;
        let y = -250_000 + line as i32 * 3_500;
        let z = 1_000 + layer as i32;
        // the actual position follows the command a few samples late, with a little noise
        let direction = if line % 2 == 0 { 1 } else { -1 };
        let ax = if sweeping { x - 4 * 150 * direction } else { x };
        let mut noise = || (rng.signed() * 3.0) as i32;
        let actual = [ax + noise(), y + noise(), z + noise()];
        let commanded = [x, y, z];
        for k in 0..3 {
            s.positions[k].push(actual[k]);
            s.positions[3 + k].push(commanded[k]);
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
    kind: Kind,
}

fn sensors() -> Vec<SensorDef> {
    let level = |name, base, noise, rate_hz| SensorDef {
        name,
        kind: Kind::Level {
            base,
            noise,
            rate_hz,
        },
    };
    vec![
        level("Chamber/Oxygen_ppm", 80.0, 6.0, 10.0),
        level("Chamber/Pressure_mbar", 12.0, 0.4, 10.0),
        level("Chamber/Temp_C", 38.0, 0.3, 1.0),
        level("Gas/Flow_lpm", 28.0, 1.5, 10.0),
        level("Filter/DiffPressure_mbar", 7.5, 0.2, 2.0),
        level("Optics/Laser1_Temp_C", 24.0, 0.1, 1.0),
        level("Optics/Laser2_Temp_C", 24.5, 0.1, 1.0),
        SensorDef {
            name: "Recoater/Position_mm",
            kind: Kind::Sawtooth {
                max: 250.0,
                period_s: 20.0,
                rate_hz: 50.0,
            },
        },
        SensorDef {
            name: "Platform/Z_um",
            kind: Kind::Steps { per_layer: -30.0 },
        },
        SensorDef {
            name: "Door/Open",
            kind: Kind::Flag { rate_hz: 0.2 },
        },
        SensorDef {
            name: "Alarm/Active",
            kind: Kind::Flag { rate_hz: 0.1 },
        },
        SensorDef {
            name: "Build/Layer_Counter",
            kind: Kind::Counter,
        },
        SensorDef {
            name: "Recipe/Name",
            kind: Kind::Text {
                values: &["Ti64_30um_v3"],
                rate_hz: 0.05,
            },
        },
        SensorDef {
            name: "Machine/State",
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
    fn value(&self) -> Value<'_> {
        match self {
            Owned::Null => Value::Null,
            Owned::F64(v) => Value::F64(*v),
            Owned::I64(v) => Value::I64(*v),
            Owned::Bool(v) => Value::Bool(*v),
            Owned::Str(v) => Value::Str(v),
        }
    }
}

struct Rec {
    arrival_ns: u64,
    sensor: &'static str,
    layer: u32,
    source_ts_ns: u64,
    server_ts_ns: u64,
    value: Owned,
}

/// Every record of the build, in the order that the writer will see them: by arrival, with a few that are late.
fn records(rng: &mut Rng) -> Vec<Rec> {
    let start = T0_NS - PRE_BUILD_NS;
    let end = layer_start_plc(LAYERS) + LAYER_PERIOD_NS + 5_000_000_000;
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
            let elapsed_s = (ts - start) as f64 / 1e9;
            let value = match &def.kind {
                Kind::Level { base, noise, .. } => {
                    if rng.unit() < 0.002 {
                        Owned::Null
                    } else {
                        Owned::F64(base + rng.signed() * noise + (elapsed_s / 1000.0).sin())
                    }
                }
                Kind::Sawtooth { max, period_s, .. } => {
                    Owned::F64((elapsed_s % period_s) / period_s * max)
                }
                Kind::Steps { per_layer } => Owned::F64(per_layer * layer as f64),
                Kind::Flag { .. } => {
                    if rng.unit() < 0.05 {
                        flag = !flag;
                    }
                    Owned::Bool(flag)
                }
                Kind::Counter => Owned::I64(layer as i64),
                Kind::Text { values, .. } => {
                    if values.len() > 1 {
                        text = (text + 1) % values.len();
                    }
                    Owned::Str(values[text])
                }
            };
            let latency = 5_000_000 + (rng.unit() * 4_000_000.0) as u64;
            // about 1 in 100 arrives late, by up to 25 seconds (a record for a layer that may already be sealed downstream)
            let late = if rng.unit() < 0.01 {
                (rng.unit() * 25e9) as u64
            } else {
                0
            };
            out.push(Rec {
                arrival_ns: ts + latency + late,
                sensor: def.name,
                layer,
                source_ts_ns: ts,
                server_ts_ns: ts + latency,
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
    let optics = machine.create_group("Optical_Train_1").expect("a group");
    optics
        .new_dataset_builder()
        .with_data(&vec![0.001f64; 4096])
        .create("Correction_Grid_X")
        .expect("a grid");
}

fn runtime_config() -> String {
    "{\n  \"schema\": 1,\n  \"captured_by\": \"ClearBox Capture 1.0.0\",\n  \"feed\": { \"url\": \"https://ingest.example.invalid\", \"credential\": \"[removed]\" },\n  \"layer_settle_seconds\": 5,\n  \"spool_max_gb\": 50,\n  \"images\": { \"cameras\": [\"cam_recoater\", \"cam_chamber\"], \"phases\": [\"pre\", \"post\"] }\n}\n".to_string()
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

// ---------------------------------------------------------------- the structure report

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

fn describe(dataset: &Dataset, indent: &str, out: &mut String) {
    let name = dataset.name();
    let short = name.rsplit('/').next().unwrap_or(&name);
    let shape = dataset.shape();
    let element = dataset.dtype().map(|t| t.size() as u64).unwrap_or(0);
    let type_text = dataset
        .dtype()
        .and_then(|t| t.to_descriptor())
        .map(|d| d.to_string())
        .unwrap_or_else(|_| "?".into());
    let raw = shape.iter().product::<usize>() as u64 * element;
    let chunk = dataset
        .chunk()
        .map(|c| format!(" chunk {c:?}"))
        .unwrap_or_default();
    let names = dataset.attr_names().unwrap_or_default();
    let coded = if names.iter().any(|n| n.starts_with("h5path")) {
        " [delta coded]"
    } else {
        ""
    };
    let others: Vec<&String> = names.iter().filter(|n| !n.starts_with("h5path")).collect();
    let _ = writeln!(
        out,
        "{indent}{short}  {type_text} {shape:?}{chunk}{coded}  stored {} (raw {}){}",
        bytes(dataset.storage_size()),
        bytes(raw),
        if others.is_empty() {
            String::new()
        } else {
            format!("  attrs {others:?}")
        }
    );
}

fn walk(group: &Group, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    let mut names = group.member_names().unwrap_or_default();
    names.sort();
    let mut skipped = 0;
    for name in names {
        if let Ok(child) = group.group(&name) {
            if let Some(digits) = name.strip_prefix("Layer_") {
                let number: u32 = digits.parse().unwrap_or(0);
                if number > 2 && number != LAYERS {
                    skipped += 1;
                    continue;
                }
            }
            let attrs = child.attr_names().unwrap_or_default();
            let _ = writeln!(out, "{indent}{name}/  attrs {attrs:?}");
            walk(&child, depth + 1, out);
        } else if let Ok(dataset) = group.dataset(&name) {
            describe(&dataset, &indent, out);
        }
    }
    if skipped > 0 {
        let _ = writeln!(
            out,
            "{indent}... {skipped} more layer groups like the ones above"
        );
    }
}

// ---------------------------------------------------------------- main

fn main() {
    let target = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("v18_sample.lbl"));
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
        date: "2026-05-01".into(),
        username: "reviewer".into(),
        alloy: "Ti-6Al-4V".into(),
        project_id: "SAMPLE-PROJECT".into(),
        number_of_parts: 6,
        layer_thickness: 30.0,
        layer_thickness_units: "um".into(),
        source_mcf_name: "sample_machine.mcf".into(),
        source_mcf_hash: mcf_hash,
        software_name: "ClearBox Capture".into(),
        software_version: "1.0.0-sample".into(),
        lasers: (1..=2)
            .map(|number| LaserInfo {
                number,
                sample_period_s: SAMPLE_PERIOD_NS as f64 / 1e9,
            })
            .collect(),
    };
    let build_file = work.join("build.lbl");
    let mut writer = BuildWriter::create(&build_file, &info, Options::default()).expect("a writer");
    for def in sensors() {
        let kind = match def.kind {
            Kind::Level { .. } | Kind::Sawtooth { .. } | Kind::Steps { .. } => ValueType::F64,
            Kind::Flag { .. } => ValueType::Bool,
            Kind::Counter => ValueType::I64,
            Kind::Text { .. } => ValueType::Str,
        };
        writer
            .declare_sensor(def.name, kind)
            .expect("a declared sensor");
    }

    let all = records(&mut rng);
    let mut next = 0usize;
    let mut image_entries = Vec::new();
    let mut members: Vec<(String, Vec<u8>)> = Vec::new();
    let mut laser_samples = 0u64;
    let give = |writer: &mut BuildWriter, until: u64, next: &mut usize| {
        while *next < all.len() && all[*next].arrival_ns < until {
            let r = &all[*next];
            writer
                .record(&SensorRecord {
                    sensor: r.sensor,
                    layer: r.layer,
                    source_ts_ns: r.source_ts_ns,
                    server_ts_ns: r.server_ts_ns,
                    quality: 0,
                    value: r.value.value(),
                })
                .expect("a record");
            *next += 1;
        }
    };
    for layer in 1..=LAYERS {
        let plc_start = layer_start_plc(layer);
        let exposure_plc = plc_start + 2_000_000_000;
        let fpga_start = fpga_of(exposure_plc);
        writer.begin_layer(layer).expect("a layer");
        for laser in [1u32, 2] {
            let s = scan(laser, layer, &mut rng);
            let n = s.power.len();
            let mut at = 0;
            // the samples arrive in blocks, as the FPGA delivers them
            while at < n {
                let end = (at + 2_000).min(n);
                writer
                    .append_laser(
                        laser,
                        &LaserBlock {
                            positions: std::array::from_fn(|k| &s.positions[k][at..end]),
                            power: &s.power[at..end],
                            state: &s.state[at..end],
                        },
                    )
                    .expect("a block");
                at = end;
            }
            laser_samples += n as u64;
        }
        writer
            .end_layer(
                layer,
                (fpga_start / 1_000) as i64,
                ((fpga_start + EXPOSURE_NS) / 1_000) as i64,
            )
            .expect("the layer ends");
        writer.clock_sample(layer, fpga_of(plc_start), plc_start);
        give(
            &mut writer,
            plc_start + LAYER_PERIOD_NS + 100_000_000,
            &mut next,
        );

        for (c, camera) in CAMERAS.iter().enumerate() {
            for (phase, label) in [(0u8, "pre"), (1u8, "post")] {
                let data = image(c, layer, phase, &mut rng);
                let member = format!("images/{camera}/layer_{layer:05}/{label}.png");
                image_entries.push(ImageEntry {
                    layer,
                    phase,
                    camera: camera.to_string(),
                    member: member.clone(),
                    width: IMAGE_SIDE,
                    height: IMAGE_SIDE,
                    bytes: data.len() as u64,
                    crc32: crc32(&data),
                    source_ts_ns: exposure_plc
                        + if phase == 0 {
                            0
                        } else {
                            EXPOSURE_NS + 200_000_000
                        },
                });
                members.push((member, data));
            }
        }
        if layer == 17 {
            writer.add_loss(LossEntry {
                layer,
                laser: 2,
                from_index: 41_000,
                to_index: 41_039,
                ts_ns: fpga_start + 410_000_000,
                source: "fpga".into(),
                detail: "frame counter jumped by 40".into(),
            });
        }
        writer.flush().expect("a flush");
    }
    give(&mut writer, u64::MAX, &mut next);
    for entry in image_entries {
        writer.add_image(entry);
    }
    let written = started.elapsed();
    let working = writer.finish(true).expect("the build ends");
    let finished = started.elapsed();

    let mut options = SealOptions::new()
        .with_machine_config_at(
            "machine_configuration/machine_config.h5",
            MemberSource::File(mcf),
        )
        .with_member(
            "machine_configuration/clearbox_runtime_config.json",
            MemberSource::Bytes(runtime_config().into_bytes()),
        )
        .with_member(
            "machine_configuration/config_changes.jsonl",
            MemberSource::Bytes(
                b"{\"t\":\"2026-05-01T08:07:00Z\",\"key\":\"layer_settle_seconds\",\"from\":3,\"to\":5}\n"
                    .to_vec(),
            ),
        )
        .with_member(
            "logs/clearbox/capture.log",
            MemberSource::Bytes(log_text(400, "capture").into_bytes()),
        )
        .with_member(
            "logs/clearbox/daemon/clearboxd.log",
            MemberSource::Bytes(log_text(800, "daemon").into_bytes()),
        )
        .with_member(
            "logs/fpga/laser_1.log",
            MemberSource::Bytes(log_text(200, "fpga1").into_bytes()),
        )
        .with_member(
            "logs/fpga/laser_2.log",
            MemberSource::Bytes(log_text(200, "fpga2").into_bytes()),
        )
        .with_member(
            "extensions/sample_vendor/scan_calibration.bin",
            MemberSource::Bytes(vec![0xA5; 20_000]),
        )
        .with_schema_version(18)
        .with_zip64(true);
    for (name, data) in members {
        options = options.with_member(name, MemberSource::Bytes(data));
    }
    seal(&working, &options).expect("the archive seals");
    fs::rename(&working, &target).expect("the archive is moved into place");
    let sealed = started.elapsed();
    let _ = fs::remove_dir_all(&work);

    // read it back, and describe it
    let opened = open(production(), &target).expect("the archive opens through the registry");
    let source = opened.source();
    let build = source.build().expect("the metadata");
    let mut report = String::new();
    let _ = writeln!(report, "V18 sample build log: {}", target.display());
    let _ = writeln!(
        report,
        "size {}, written in {:.1}s, finished in {:.1}s, sealed in {:.1}s; {} laser samples in all",
        bytes(fs::metadata(&target).map(|m| m.len()).unwrap_or(0)),
        written.as_secs_f64(),
        (finished - written).as_secs_f64(),
        (sealed - finished).as_secs_f64(),
        laser_samples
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
        build
            .layers_declared
            .map(|n| n.to_string())
            .unwrap_or_default()
    );
    if let Some(archive) = opened.archive() {
        let _ = writeln!(report, "\nARCHIVE MEMBERS (image folders summarised)");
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
            "\nMANIFEST machine_config = {:?}, schema_version = {:?}, attachments listed = {}",
            archive.manifest().machine_config,
            archive.manifest().schema_version,
            archive.manifest().attachments.len()
        );
        let _ = writeln!(report, "\nOTHER MEMBERS");
        for m in archive
            .members()
            .iter()
            .filter(|m| !m.name.starts_with("images/"))
        {
            let _ = writeln!(report, "  {:<55} {}", m.name, bytes(m.size));
        }
    }
    let _ = writeln!(
        report,
        "\nSENSORS FOUND BY THE READER (path, records in all, records in no layer, layers)"
    );
    for series in &build.events {
        let total: u64 = series.layers.iter().map(|(_, p)| p.records).sum::<u64>()
            + series.no_layer.as_ref().map(|p| p.records).unwrap_or(0);
        let _ = writeln!(
            report,
            "  {:<32} {:>6} records, {:>4} before the build, in {} layers",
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
        let _ = writeln!(report, "\nSAMPLE READS");
        let started = Instant::now();
        let power = source
            .read(
                &ColumnRequest::new(
                    LayerId(25),
                    Some(LaserKey::new("Laser_1", 1)),
                    ChannelKey::new(["Actual_X"]),
                ),
                &context,
            )
            .expect("a laser column");
        let _ = writeln!(
            report,
            "  layer 25, Laser_1, Actual_X: {} samples as int32 (decoded from the stored coding), first {:?}, in {:.1} ms",
            power.len(),
            &power.as_i32().expect("int32")[..3],
            started.elapsed().as_secs_f64() * 1e3
        );
        let path = vec!["Chamber".to_string(), "Oxygen_ppm".to_string()];
        let layer = source
            .read_events(
                &EventRequest::new(
                    EventKind::Sensor,
                    path.clone(),
                    EventPlace::Layer(LayerId(25)),
                ),
                &context,
            )
            .expect("a layer's records");
        let (first, last) = (
            layer.timestamps.as_slice()[0],
            *layer.timestamps.as_slice().last().unwrap(),
        );
        let _ = writeln!(
            report,
            "  Chamber/Oxygen_ppm in layer 25: {} records, source time {first} to {last}, first values {:?}",
            layer.len(),
            &layer.values.as_ref().unwrap().as_slice()[..3]
        );
        let window = source
            .read_events(
                &EventRequest::new(EventKind::Sensor, path, EventPlace::Layer(LayerId(25)))
                    .with_range(ColumnRange::Time {
                        from: TimeValue::from_file(first as i64, Some("ns")),
                        to: TimeValue::from_file(first as i64 + 5_000_000_000, Some("ns")),
                    }),
                &context,
            )
            .expect("a time window");
        let _ = writeln!(
            report,
            "  the same sensor, first 5 s of that layer by time: {} records",
            window.len()
        );
    }
    let _ = writeln!(report, "\nHDF5 CONTENT (layers 3 to 49 summarised)");
    let file = hdf5::File::open(&target).expect("a stock HDF5 open of the .lbl");
    walk(&file.group("/").expect("the root"), 0, &mut report);

    let dump = target.with_extension("structure.txt");
    fs::write(&dump, &report).expect("the report");
    println!("{report}");
    println!("wrote {} and {}", target.display(), dump.display());
}
