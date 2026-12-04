//! `member-bench`: V18 as it is (one HDF5 in a `.lbl`) against per-layer members in a stored ZIP (Parquet, Parquet over our
//! delta coding, or a native chunk format), on the same real laser layers, through one timed write loop and one set of
//! read queries. Laser data only (OPC UA is phase 2). Not part of the library.
//!
//! ```text
//! member-bench write  --format h5|h5enc|pq|pqcodec|native --path F --real SRC.h5 [--real-layers 40] [--max-layers N]
//!                     [--target-gb G] [--lasers 4] [--rate-hz 100000] [--batch 500] [--chunk 10000]
//!                     [--filters gzip3shufflef32] [--pq-comp zstd3|gzip3] [--level 3] [--realtime] [--sidecar]
//! member-bench read   --path F [--index] [--repeat 3]
//! member-bench verify --a F1 --b F2 [--index]
//! member-bench live   --path F          (while a `write --sidecar --realtime` runs: reads each layer as it completes)
//! ```
//!
//! Output: one JSON object per line on stdout; progress on stderr.

#![allow(clippy::too_many_arguments)]
// the shared harness files must build on the library's Rust 1.85.1, which has no `is_multiple_of` or `as_chunks`
#![allow(
    clippy::manual_is_multiple_of,
    clippy::needless_range_loop,
    clippy::chunks_exact_to_as_chunks
)]

#[allow(dead_code)]
#[path = "../../../rust/io/examples/layout_bench/codec.rs"]
mod codec;
#[allow(dead_code)]
#[path = "../../../rust/io/examples/layout_bench/gen.rs"]
mod gen;
#[allow(dead_code)]
#[path = "../../../rust/io/examples/layout_bench/layout.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../../../rust/io/examples/layout_bench/real.rs"]
mod real;

mod live;
mod members;
mod source;
mod zip64;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use build_log_io::container::{create_working_file, seal, SealOptions};
use gen::LaserLayer;
use layout::{Core, Filters, Res};
use members::{Kind, MemberWriter};
use serde_json::{json, Value};

pub struct Args(HashMap<String, String>);

impl Args {
    fn parse(it: impl Iterator<Item = String>) -> Args {
        let mut m = HashMap::new();
        let v: Vec<String> = it.collect();
        let mut i = 0;
        while i < v.len() {
            if let Some(k) = v[i].strip_prefix("--") {
                if i + 1 < v.len() && !v[i + 1].starts_with("--") {
                    m.insert(k.to_string(), v[i + 1].clone());
                    i += 2;
                } else {
                    m.insert(k.to_string(), "true".into());
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
        Args(m)
    }
    pub fn get<T: std::str::FromStr>(&self, k: &str, default: T) -> T {
        self.0
            .get(k)
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }
    pub fn flag(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }
    pub fn text(&self, k: &str) -> Option<String> {
        self.0.get(k).cloned()
    }
}

fn main() -> Res<()> {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().unwrap_or_default();
    let args = Args::parse(it);
    match cmd.as_str() {
        "write" => write(&args),
        "read" => source::read_cmd(&args),
        "verify" => source::verify_cmd(&args),
        "live" => live::run(&args),
        _ => {
            eprintln!("usage: member-bench write | read | verify | live   (see the header of src/main.rs)");
            std::process::exit(2);
        }
    }
}

pub fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64
}

/// Latencies in microseconds.
#[derive(Default)]
pub struct Lat(pub Vec<u64>);

impl Lat {
    pub fn push(&mut self, d: Duration) {
        self.0.push(d.as_micros() as u64);
    }
    fn total_s(&self) -> f64 {
        self.0.iter().sum::<u64>() as f64 / 1e6
    }
    pub fn summary(&self) -> Value {
        if self.0.is_empty() {
            return json!(null);
        }
        let mut v = self.0.clone();
        v.sort_unstable();
        let p = |q: f64| v[((v.len() as f64 - 1.0) * q).round() as usize] as f64 / 1000.0;
        json!({"n": v.len(), "p50_ms": p(0.5), "p99_ms": p(0.99), "max_ms": p(1.0)})
    }
}

// ---- sinks ----------------------------------------------------------------------------------------------------------------

trait Sink {
    fn begin(&mut self, layer: u32) -> Res<()>;
    fn append(&mut self, laser: u32, d: &LaserLayer, a: usize, b: usize) -> Res<()>;
    fn end(&mut self, layer: u32, n: usize, data: &[LaserLayer]) -> Res<()>;
    fn size(&self) -> u64;
    /// Ends the build and returns what the ending cost (the V18 seal, or the members' index and directory).
    fn finish(self: Box<Self>, path: &Path, layers: u32) -> Res<Value>;
}

/// V18 as it is: the library's working file, the harness's laser writer (whole chunks, shuffle on coordinates only), sealed.
struct HSink {
    core: Core,
}

impl Sink for HSink {
    fn begin(&mut self, layer: u32) -> Res<()> {
        self.core.begin_layer(layer)
    }
    fn append(&mut self, laser: u32, d: &LaserLayer, a: usize, b: usize) -> Res<()> {
        self.core.append_laser(laser, d, a, b)
    }
    fn end(&mut self, layer: u32, n: usize, data: &[LaserLayer]) -> Res<()> {
        self.core.end_layer(layer, n, data)
    }
    fn size(&self) -> u64 {
        self.core.file.size()
    }
    fn finish(self: Box<Self>, path: &Path, _layers: u32) -> Res<Value> {
        let encode_s = self.core.encode_ns as f64 / 1e9;
        let t = Instant::now();
        drop(self);
        let close_s = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let report = seal(path, &SealOptions::new())?;
        Ok(
            json!({"close_s": close_s, "seal_s": t.elapsed().as_secs_f64(), "encode_s": encode_s,
                  "archive_bytes": report.archive_len, "hdf5_bytes": report.hdf5_len}),
        )
    }
}

/// Members: each laser's layer is written chunk by chunk into its member, which is closed and appended to the archive when
/// the layer ends. With a sidecar, each appended member is announced (for the live reader) with the moment its layer ended.
struct MemberSink {
    zip: zip64::ZipOut,
    kind: Kind,
    format: String,
    comp: String,
    level: u32,
    chunk: usize,
    lasers: u32,
    open: Vec<Option<MemberWriter>>,
    written: Vec<usize>,
    avail: Vec<usize>,
    index: Vec<(u32, u32, u64, u64, Vec<u8>)>,
    sidecar: Option<std::fs::File>,
    close_lat: Lat,
    append_lat: Lat,
    member_bytes: u64,
    meta_bytes: u64,
}

impl MemberSink {
    fn write_ready(&mut self, i: usize, d: &LaserLayer, upto: usize) -> Res<()> {
        let w = self.written[i];
        if upto > w {
            self.open[i]
                .as_mut()
                .ok_or("no open member")?
                .write(d, w, upto)?;
            self.written[i] = upto;
        }
        Ok(())
    }
}

impl Sink for MemberSink {
    fn begin(&mut self, _layer: u32) -> Res<()> {
        self.open = (0..self.lasers)
            .map(|_| MemberWriter::new(self.kind, self.chunk).map(Some))
            .collect::<Res<_>>()?;
        self.written = vec![0; self.lasers as usize];
        self.avail = vec![0; self.lasers as usize];
        Ok(())
    }
    fn append(&mut self, laser: u32, d: &LaserLayer, a: usize, b: usize) -> Res<()> {
        let i = laser as usize - 1;
        debug_assert_eq!(a, self.avail[i]);
        self.avail[i] = b;
        let ready = self.avail[i] / self.chunk * self.chunk;
        self.write_ready(i, d, ready)
    }
    fn end(&mut self, layer: u32, _n: usize, data: &[LaserLayer]) -> Res<()> {
        let ended = now_us();
        for i in 0..self.lasers as usize {
            let t = Instant::now();
            let avail = self.avail[i];
            self.write_ready(i, &data[i], avail)?;
            let (bytes, meta) = self.open[i].take().ok_or("no open member")?.finish()?;
            self.close_lat.push(t.elapsed());
            let t = Instant::now();
            let laser = i as u32 + 1;
            let e = self
                .zip
                .add(&source::member_name(self.kind, layer, laser), &bytes)?;
            self.append_lat.push(t.elapsed());
            self.member_bytes += bytes.len() as u64;
            self.meta_bytes += meta.len() as u64;
            if let Some(s) = &mut self.sidecar {
                writeln!(
                    s,
                    "{layer} {laser} {} {} {ended} {}",
                    e.data_offset,
                    e.size,
                    now_us()
                )?;
                s.flush()?;
            }
            self.index.push((layer, laser, e.data_offset, e.size, meta));
        }
        Ok(())
    }
    fn size(&self) -> u64 {
        self.zip.pos
    }
    fn finish(mut self: Box<Self>, _path: &Path, layers: u32) -> Res<Value> {
        let t = Instant::now();
        let index = source::encode_index(&self.index);
        let index_bytes = index.len();
        self.zip.add(source::INDEX, &index)?;
        let manifest = json!({"format": self.format, "comp": self.comp, "level": self.level, "chunk": self.chunk,
                              "layers": layers, "lasers": self.lasers});
        self.zip
            .add(source::MANIFEST, manifest.to_string().as_bytes())?;
        if let Some(s) = &mut self.sidecar {
            writeln!(s, "END")?;
            s.flush()?;
        }
        let members = self.zip.entries.len();
        let (close, append) = (self.close_lat.summary(), self.append_lat.summary());
        let (member_bytes, meta_bytes) = (self.member_bytes, self.meta_bytes);
        let total = self.zip.finish()?;
        Ok(
            json!({"finish_s": t.elapsed().as_secs_f64(), "index_bytes": index_bytes, "members": members,
                  "archive_bytes": total, "member_data_bytes": member_bytes, "member_meta_bytes": meta_bytes,
                  "member_close": close, "member_append": append}),
        )
    }
}

// ---- the write loop -------------------------------------------------------------------------------------------------------

fn write(a: &Args) -> Res<()> {
    let format = a.text("format").ok_or("--format is required")?;
    let path: PathBuf = a.text("path").ok_or("--path is required")?.into();
    let real_path = a
        .text("real")
        .ok_or("--real SRC.h5 is required (real layers only)")?;
    let lasers: u32 = a.get("lasers", 4);
    let rate: usize = a.get("rate-hz", 100_000);
    let block: usize = a.get("batch", 500);
    let chunk: usize = a.get("chunk", 10_000);
    let max_layers: u32 = a.get("max-layers", u32::MAX);
    let target_bytes = (a.get::<f64>("target-gb", 1e9) * 1e9) as u64;
    let realtime = a.flag("realtime");
    let comp = a.text("pq-comp").unwrap_or_else(|| "zstd3".into());
    let level: u32 = a.get("level", 3);
    let filters_name = a
        .text("filters")
        .unwrap_or_else(|| "gzip3shufflef32".into());

    let pool = real::load(&real_path, lasers, a.get("real-layers", 40), 2 * chunk)?;
    let lens: Vec<usize> = pool.iter().map(|s| s[0].power.len()).collect();
    eprintln!(
        "real pool: {} layers, {} to {} samples, tiled",
        lens.len(),
        lens.iter().min().unwrap(),
        lens.iter().max().unwrap()
    );

    let mut sink: Box<dyn Sink> = match format.as_str() {
        "h5" | "h5enc" => {
            let mut core = Core::new(
                create_working_file(&path)?,
                lasers,
                Filters::parse(&filters_name)?,
                chunk,
                rate,
            )?;
            core.encode = format == "h5enc";
            Box::new(HSink { core })
        }
        other => {
            let kind = source::kind_from(other, &comp, level)?;
            let sidecar = if a.flag("sidecar") {
                let mut f = std::fs::File::create(sidecar_path(&path))?;
                writeln!(f, "HEADER {other} {comp} {level} {chunk}")?;
                f.flush()?;
                Some(f)
            } else {
                None
            };
            Box::new(MemberSink {
                zip: zip64::ZipOut::create(&path)?,
                kind,
                format: other.to_string(),
                comp: comp.clone(),
                level,
                chunk,
                lasers,
                open: Vec::new(),
                written: Vec::new(),
                avail: Vec::new(),
                index: Vec::new(),
                sidecar,
                close_lat: Lat::default(),
                append_lat: Lat::default(),
                member_bytes: 0,
                meta_bytes: 0,
            })
        }
    };

    let (mut l_block, mut l_begin, mut l_end) = (Lat::default(), Lat::default(), Lat::default());
    let mut raw_bytes = 0u64;
    let mut build_ns = 0u64;
    let started = Instant::now();
    let mut layers = 0u32;
    loop {
        layers += 1;
        let layer = layers;
        let data = &pool[(layer as usize - 1) % pool.len()];
        let n = data[0].power.len();
        let layer_ns = (n as u64 * 1_000_000_000) / rate as u64;
        let t = Instant::now();
        sink.begin(layer)?;
        l_begin.push(t.elapsed());
        for b in 0..n.div_ceil(block) {
            let (lo, hi) = (b * block, ((b + 1) * block).min(n));
            for l in 1..=lasers {
                let t = Instant::now();
                sink.append(l, &data[l as usize - 1], lo, hi)?;
                l_block.push(t.elapsed());
            }
            raw_bytes += (lasers as usize * (hi - lo) * 29) as u64;
            if realtime {
                let due = started
                    + Duration::from_nanos(build_ns + (hi as u64 * 1_000_000_000) / rate as u64);
                let now = Instant::now();
                if now < due {
                    std::thread::sleep(due - now);
                }
            }
        }
        let t = Instant::now();
        sink.end(layer, n, data)?;
        l_end.push(t.elapsed());
        build_ns += layer_ns;
        if layers % 100 == 0 {
            eprintln!(
                "layer {layers}: {:.2} GB, {}s",
                sink.size() as f64 / 1e9,
                started.elapsed().as_secs()
            );
        }
        if layers >= max_layers || sink.size() >= target_bytes {
            break;
        }
    }
    let wall_s = started.elapsed().as_secs_f64();
    let sink_s = l_block.total_s() + l_begin.total_s() + l_end.total_s();
    let ending = sink.finish(&path, layers)?;
    let final_bytes = std::fs::metadata(&path)?.len();
    println!(
        "{}",
        json!({
            "what": "write", "format": format, "path": path.display().to_string(),
            "pq_comp": comp, "level": level, "filters": filters_name, "realtime": realtime,
            "layers": layers, "lasers": lasers, "rate_hz": rate, "batch": block, "chunk": chunk,
            "raw_bytes": raw_bytes, "file_bytes_final": final_bytes, "compression_ratio": raw_bytes as f64 / final_bytes as f64,
            "wall_s": wall_s, "sink_s": sink_s, "raw_mb_s_in_sink": raw_bytes as f64 / 1e6 / sink_s,
            "realtime_factor_headroom": (build_ns as f64 / 1e9) / sink_s,
            "latency": {"batch": l_block.summary(), "layer_begin": l_begin.summary(), "layer_end": l_end.summary()},
            "ending": ending,
        })
    );
    Ok(())
}

pub fn sidecar_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".live");
    PathBuf::from(s)
}
