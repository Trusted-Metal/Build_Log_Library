//! `member-bench`: V18 as it is (one HDF5 in a `.lbl`) against per-layer members in a stored ZIP (Parquet, Parquet over our
//! delta coding, or a native chunk format), on the same real laser layers and the same generated OPC UA records, through one
//! timed write loop and one set of read queries. Not part of the library.
//!
//! ```text
//! member-bench write  --format h5|h5enc|pq|pqcodec|native --path F --real SRC.h5 [--real-layers 40] [--max-layers N]
//!                     [--target-gb G] [--lasers 4] [--rate-hz 100000] [--batch 500] [--chunk 10000]
//!                     [--filters gzip3shufflef32] [--pq-comp zstd3|gzip3] [--level 3] [--realtime]
//!                     [--sensors 35] [--disorder 0.002] [--recoat-s 0] [--sensor-chunk 4096] [--sensor-value text|f64]
//!                     [--sensor-max-records 65536] [--sensor-max-s 10] [--page-stats] [--fsync] [--no-index-footers]
//!                     [--consolidate-sensors] [--consolidated-rg-rows 16384] [--progress P]
//! member-bench read   --path F [--index] [--verify-crc] [--repeat 3]
//! member-bench verify --a F1 --b F2 [--index | --index-a | --index-b] [--verify-crc]
//! member-bench live   --path F [--verify-crc] (while a `write --realtime` of a member archive runs: reads each layer as it
//!                     completes, by walking the growing archive to its layer records)
//! member-bench recover --path F               (finishes an interrupted member archive at its last complete layer)
//! member-bench check-source --path F --real SRC.h5 [same source options as write] [--index] [--verify-crc]
//!                     (every layer and sensor record in F equals what the writer was given)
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
mod record;
mod source;
mod zip64;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use build_log_io::container::{create_working_file, seal, SealOptions};
use gen::{opcua_layer, sensor_names, LaserLayer, OpcRec, OpcState, Rng};
use layout::{BuildWide, Core, Filters, Layout, Res};
use members::{
    write_sensor_chunk, Closed, Cols, Comp, Kind, MemberWriter, SensorRec, SensorRow, Slice,
};
use record::{
    layer_record_name, sha256_hex, IndexRow, LaserRef, LayerRecord, MemberRef, SensorRef,
};
use serde_json::{json, Value};

/// The generator's seed, as `layout_bench` has it: the same OPC UA records for every format.
pub const SEED: u64 = 0xC0FFEE;
pub const MIMETYPE: &str = "application/vnd.lbl+zip";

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
        "recover" => recover(&args),
        "check-source" => check_source(&args),
        _ => {
            eprintln!(
                "usage: member-bench write | read | verify | live | recover | check-source   (see the header of src/main.rs)"
            );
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
        json!({"n": v.len(), "p50_ms": p(0.5), "p99_ms": p(0.99), "max_ms": p(1.0), "total_s": self.total_s()})
    }
}

/// What the write loop is given: the real laser layers, tiled, and the OPC UA records of each layer.
struct Source {
    pool: Vec<Vec<LaserLayer>>,
    rate: usize,
    sensors: usize,
    disorder: f64,
    /// Time between layers with no laser data (recoating), during which OPC UA records keep arriving.
    recoat_ns: u64,
}

impl Source {
    fn from_args(a: &Args) -> Res<Source> {
        let real_path = a
            .text("real")
            .ok_or("--real SRC.h5 is required (real layers only)")?;
        let chunk: usize = a.get("chunk", 10_000);
        let pool = real::load(
            &real_path,
            a.get("lasers", 4),
            a.get("real-layers", 40),
            2 * chunk,
        )?;
        Ok(Source {
            pool,
            rate: a.get("rate-hz", 100_000),
            sensors: a.get("sensors", 35),
            disorder: a.get("disorder", 0.002),
            recoat_ns: (a.get::<f64>("recoat-s", 0.0) * 1e9) as u64,
        })
    }
    fn lasers(&self, layer: u32) -> &[LaserLayer] {
        &self.pool[(layer as usize - 1) % self.pool.len()]
    }
    /// How long the lasers of `layer` run.
    fn laser_ns(&self, layer: u32) -> u64 {
        (self.lasers(layer)[0].power.len() as u64 * 1_000_000_000) / self.rate as u64
    }
    /// The layer's whole time in the build: the lasers, then the recoat.
    fn layer_ns(&self, layer: u32) -> u64 {
        self.laser_ns(layer) + self.recoat_ns
    }
    /// The OPC UA records that arrive during `layer` (which starts at `start_ns` of the build) and its recoat, sorted by
    /// arrival. Each layer can be regenerated on its own.
    fn opcua(&self, layer: u32, start_ns: u64) -> Vec<OpcRec> {
        if self.sensors == 0 {
            return Vec::new();
        }
        opcua_layer(
            &mut Rng::seeded(SEED, layer, 99),
            &mut OpcState::new(self.sensors, self.disorder),
            layer,
            start_ns,
            self.layer_ns(layer),
        )
    }
}

// ---- sinks ----------------------------------------------------------------------------------------------------------------

trait Sink {
    fn begin(&mut self, layer: u32) -> Res<()>;
    fn append(&mut self, laser: u32, d: &LaserLayer, a: usize, b: usize) -> Res<()>;
    fn opcua(&mut self, layer: u32, recs: &[OpcRec]) -> Res<()>;
    fn end(&mut self, layer: u32, n: usize, data: &[LaserLayer]) -> Res<()>;
    fn size(&mut self) -> u64;
    /// Ends the build and returns what the ending cost (the V18 seal, or the members' index and directory).
    fn finish(self: Box<Self>, path: &Path, layers: u32) -> Res<Value>;
}

/// V18 as it is: the library's working file, the harness's laser writer (whole chunks, shuffle on coordinates only) and
/// its build-wide sensor layout, sealed.
struct HSink {
    lay: Box<dyn Layout>,
}

impl Sink for HSink {
    fn begin(&mut self, layer: u32) -> Res<()> {
        self.lay.core().begin_layer(layer)
    }
    fn append(&mut self, laser: u32, d: &LaserLayer, a: usize, b: usize) -> Res<()> {
        self.lay.core().append_laser(laser, d, a, b)
    }
    fn opcua(&mut self, layer: u32, recs: &[OpcRec]) -> Res<()> {
        self.lay.append_opcua(layer, recs)
    }
    fn end(&mut self, layer: u32, n: usize, data: &[LaserLayer]) -> Res<()> {
        self.lay.core().end_layer(layer, n, data)?;
        self.lay.end_layer(layer)
    }
    fn size(&mut self) -> u64 {
        self.lay.core().file.size()
    }
    fn finish(mut self: Box<Self>, path: &Path, layers: u32) -> Res<Value> {
        let t = Instant::now();
        let stages = self.lay.finish(layers)?;
        let encode_s = self.lay.core().encode_ns as f64 / 1e9;
        drop(self);
        let close_s = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let report = seal(path, &SealOptions::new())?;
        Ok(
            json!({"close_s": close_s, "seal_s": t.elapsed().as_secs_f64(), "encode_s": encode_s, "sensor_stages": stages,
                  "archive_bytes": report.archive_len, "hdf5_bytes": report.hdf5_len}),
        )
    }
}

/// Members, as the draft spec lays them out: `mimetype` and `lbl-header.json` first; for each layer, each laser's member
/// (written chunk by chunk while the layer runs and appended when it ends), the sensor chunks closed since the last layer,
/// and the layer record that makes the layer complete; at the end `end.json`, the index, the manifest and the directory.
struct MemberSink {
    zip: zip64::ZipOut,
    kind: Kind,
    comp: Comp,
    chunk: usize,
    lasers: u32,
    fsync: bool,
    index_footers: bool,
    /// Rows per row group of the consolidated sensor member written at the end; `None` writes none.
    consolidate: Option<usize>,
    progress: Option<PathBuf>,
    open: Vec<Option<MemberWriter>>,
    written: Vec<usize>,
    avail: Vec<usize>,
    records: Vec<LayerRecord>,
    footers: HashMap<String, Vec<u8>>,
    names: Vec<String>,
    sensor_text: bool,
    sensor_max_records: usize,
    sensor_max_ns: u64,
    buf: Vec<SensorRec>,
    buf_first_arrival: u64,
    chunks: u32,
    pending: Vec<SensorRef>,
    close_lat: Lat,
    hash_lat: Lat,
    append_lat: Lat,
    sensor_lat: Lat,
    sync_lat: Lat,
    member_bytes: u64,
    meta_bytes: u64,
    sensor_bytes: u64,
    record_bytes: u64,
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

    fn add_member(&mut self, name: &str, c: &Closed) -> Res<MemberRef> {
        let t = Instant::now();
        let sha256 = sha256_hex(&c.bytes);
        self.hash_lat.push(t.elapsed());
        let t = Instant::now();
        let e = self.zip.add(name, &c.bytes)?;
        self.append_lat.push(t.elapsed());
        if self.index_footers {
            self.footers.insert(name.to_string(), c.meta.clone());
        }
        self.meta_bytes += c.meta.len() as u64;
        Ok(MemberRef {
            member: name.to_string(),
            offset: e.data_offset,
            size: e.size,
            sha256,
            crcs: c.crcs.clone(),
        })
    }

    fn close_sensor_chunk(&mut self) -> Res<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let t = Instant::now();
        let (c, stats) = write_sensor_chunk(&self.buf, &self.names, self.sensor_text, self.comp)?;
        self.sensor_lat.push(t.elapsed());
        self.chunks += 1;
        let m = self.add_member(&source::sensor_chunk_name(self.chunks), &c)?;
        self.sensor_bytes += c.bytes.len() as u64;
        self.pending.push(SensorRef {
            chunk: self.chunks,
            m,
            stats,
        });
        self.buf.clear();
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
    /// Records are buffered as they arrive and a chunk is closed when it is full (by count or by time); whatever is left is
    /// closed when the layer ends, so a layer's records are readable with it.
    fn opcua(&mut self, layer: u32, recs: &[OpcRec]) -> Res<()> {
        for r in recs {
            if self.buf.is_empty() {
                self.buf_first_arrival = r.arrival_ns;
            }
            self.buf.push(SensorRec {
                sensor: r.sensor,
                ts: r.ts,
                value: r.value,
                layer,
            });
            if self.buf.len() >= self.sensor_max_records
                || r.arrival_ns.saturating_sub(self.buf_first_arrival) >= self.sensor_max_ns
            {
                self.close_sensor_chunk()?;
            }
        }
        Ok(())
    }
    fn end(&mut self, layer: u32, _n: usize, data: &[LaserLayer]) -> Res<()> {
        let ended_us = now_us();
        let mut lasers = Vec::with_capacity(self.lasers as usize);
        for i in 0..self.lasers as usize {
            let t = Instant::now();
            let avail = self.avail[i];
            self.write_ready(i, &data[i], avail)?;
            let c = self.open[i].take().ok_or("no open member")?.finish()?;
            self.close_lat.push(t.elapsed());
            let laser = i as u32 + 1;
            let m = self.add_member(&source::member_name(self.kind, layer, laser), &c)?;
            self.member_bytes += c.bytes.len() as u64;
            lasers.push(LaserRef {
                laser,
                rows: avail as u64,
                m,
            });
        }
        self.close_sensor_chunk()?;
        let rec = LayerRecord {
            layer,
            ended_us,
            lasers,
            sensor_chunks: std::mem::take(&mut self.pending),
        };
        let bytes = serde_json::to_vec(&rec)?;
        self.record_bytes += bytes.len() as u64;
        self.zip.add(&layer_record_name(layer), &bytes)?;
        self.records.push(rec);
        let t = Instant::now();
        self.zip.flush(self.fsync)?;
        self.sync_lat.push(t.elapsed());
        if let Some(p) = &self.progress {
            // the last layer whose record the writer has handed to the operating system (a torn write is tolerated)
            let _ = std::fs::write(p, layer.to_string());
        }
        Ok(())
    }
    fn size(&mut self) -> u64 {
        self.zip.pos
    }
    fn finish(mut self: Box<Self>, path: &Path, layers: u32) -> Res<Value> {
        let t = Instant::now();
        let mut footers = std::mem::take(&mut self.footers);
        let records = std::mem::take(&mut self.records);
        let mut extra = Vec::new();
        let mut consolidated = json!(null);
        if let (Some(rg_rows), true) = (self.consolidate, self.chunks > 0) {
            let t = Instant::now();
            let file = Arc::new(std::fs::File::open(path)?);
            let mut chunks: Vec<(Slice, members::Known)> = records
                .iter()
                .flat_map(|r| r.sensor_chunks.iter())
                .map(|c| {
                    let s = Slice {
                        file: file.clone(),
                        base: c.m.offset,
                        len: c.m.size,
                    };
                    let known = footers
                        .get(&c.m.member)
                        .map_or(members::Known::Nothing, |f| {
                            members::known_from_index(self.kind, f.clone())
                        });
                    (s, known)
                })
                .collect();
            let c =
                members::write_sensor_consolidated(&mut chunks, &self.names, self.comp, rg_rows)?;
            drop(chunks);
            let build_s = t.elapsed().as_secs_f64();
            let m = self.add_member(members::BY_SENSOR, &c)?;
            if let Some(f) = self.footers.remove(members::BY_SENSOR) {
                footers.insert(members::BY_SENSOR.to_string(), f);
            }
            consolidated = json!({"bytes": c.bytes.len(), "row_group_rows": rg_rows, "build_s": build_s,
                                  "total_s": t.elapsed().as_secs_f64()});
            extra.push(IndexRow {
                kind: 2,
                layer: 0,
                laser: 0,
                chunk: 0,
                rows: 0,
                footer: footers.get(&m.member).cloned().unwrap_or_default(),
                m,
                stats: Default::default(),
            });
        }
        let end = json!({"Build_Complete": 1, "Layer_Quantity": layers, "end_us": now_us()});
        let costs = json!({
            "member_close": self.close_lat.summary(), "member_sha256": self.hash_lat.summary(),
            "member_append": self.append_lat.summary(), "sensor_chunk_close": self.sensor_lat.summary(),
            "layer_flush": self.sync_lat.summary(), "fsync": self.fsync,
            "member_data_bytes": self.member_bytes, "member_footer_bytes": self.meta_bytes,
            "sensor_chunks": self.chunks, "sensor_chunk_bytes": self.sensor_bytes, "layer_record_bytes": self.record_bytes,
            "sensors_consolidated": consolidated,
        });
        let (index_bytes, members, total) =
            finish_archive(self.zip, &records, &footers, extra, Some(end))?;
        Ok(
            json!({"finish_s": t.elapsed().as_secs_f64(), "index_bytes": index_bytes, "members": members,
                  "archive_bytes": total, "costs": costs}),
        )
    }
}

/// Appends `end.json` (a clean end only), the index and the manifest, and writes the central directory.
fn finish_archive(
    mut zip: zip64::ZipOut,
    records: &[LayerRecord],
    footers: &HashMap<String, Vec<u8>>,
    extra: Vec<IndexRow>,
    end: Option<Value>,
) -> Res<(usize, usize, u64)> {
    let ended = end.is_some();
    if let Some(end) = end {
        zip.add(source::END, end.to_string().as_bytes())?;
    }
    let mut rows =
        IndexRow::from_records(records, &|n| footers.get(n).cloned().unwrap_or_default());
    rows.extend(extra);
    let index = record::write_index(&rows)?;
    zip.add(source::INDEX, &index)?;
    let manifest = json!({"lbl_container_version": 2, "final": true, "build_ended": ended, "layers": records.len()});
    zip.add(source::MANIFEST, manifest.to_string().as_bytes())?;
    let members = zip.entries.len();
    let total = zip.finish()?;
    Ok((index.len(), members, total))
}

// ---- the write loop -------------------------------------------------------------------------------------------------------

fn write(a: &Args) -> Res<()> {
    let format = a.text("format").ok_or("--format is required")?;
    let path: PathBuf = a.text("path").ok_or("--path is required")?.into();
    let lasers: u32 = a.get("lasers", 4);
    let rate: usize = a.get("rate-hz", 100_000);
    let block: usize = a.get("batch", 500);
    let chunk: usize = a.get("chunk", 10_000);
    let max_layers: u32 = a.get("max-layers", u32::MAX);
    let target_bytes = (a.get::<f64>("target-gb", 1e9) * 1e9) as u64;
    let realtime = a.flag("realtime");
    let comp = a.text("pq-comp").unwrap_or_else(|| "zstd3".into());
    let level: u32 = a.get("level", 3);
    let page_stats = a.flag("page-stats");
    let sensor_value = a.text("sensor-value").unwrap_or_else(|| "text".into());
    let filters_name = a
        .text("filters")
        .unwrap_or_else(|| "gzip3shufflef32".into());

    let src = Source::from_args(a)?;
    let lens: Vec<usize> = src.pool.iter().map(|s| s[0].power.len()).collect();
    eprintln!(
        "real pool: {} layers, {} to {} samples, tiled; {} sensors",
        lens.len(),
        lens.iter().min().unwrap(),
        lens.iter().max().unwrap(),
        src.sensors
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
            Box::new(HSink {
                lay: Box::new(BuildWide::new(
                    core,
                    src.sensors,
                    a.get("sensor-chunk", 4096),
                )?),
            })
        }
        other => {
            let kind = source::kind_from(other, &comp, level, page_stats)?;
            let mut zip = zip64::ZipOut::create(&path)?;
            zip.add("mimetype", MIMETYPE.as_bytes())?;
            let header = json!({
                "lbl_container_version": 2, "file_version": 18, "build_id": format!("bench-{}", now_us()),
                "created_utc": now_us(), "writer": concat!("member-bench ", env!("CARGO_PKG_VERSION")),
                "format": other, "comp": comp, "level": level, "chunk": chunk, "lasers": lasers, "page_stats": page_stats,
                "sensors": sensor_names(src.sensors), "sensor_value": sensor_value,
            });
            zip.add(source::HEADER, header.to_string().as_bytes())?;
            zip.flush(a.flag("fsync"))?;
            Box::new(MemberSink {
                zip,
                kind,
                comp: Comp::parse(&comp)?,
                chunk,
                lasers,
                fsync: a.flag("fsync"),
                index_footers: !a.flag("no-index-footers"),
                consolidate: a
                    .flag("consolidate-sensors")
                    .then(|| a.get("consolidated-rg-rows", 16_384)),
                progress: a.text("progress").map(PathBuf::from),
                open: Vec::new(),
                written: Vec::new(),
                avail: Vec::new(),
                records: Vec::new(),
                footers: HashMap::new(),
                names: sensor_names(src.sensors),
                sensor_text: sensor_value == "text",
                sensor_max_records: a.get("sensor-max-records", 65_536),
                sensor_max_ns: (a.get::<f64>("sensor-max-s", 10.0) * 1e9) as u64,
                buf: Vec::new(),
                buf_first_arrival: 0,
                chunks: 0,
                pending: Vec::new(),
                close_lat: Lat::default(),
                hash_lat: Lat::default(),
                append_lat: Lat::default(),
                sensor_lat: Lat::default(),
                sync_lat: Lat::default(),
                member_bytes: 0,
                meta_bytes: 0,
                sensor_bytes: 0,
                record_bytes: 0,
            })
        }
    };

    let (mut l_block, mut l_opc, mut l_begin, mut l_end) = (
        Lat::default(),
        Lat::default(),
        Lat::default(),
        Lat::default(),
    );
    let (mut raw_bytes, mut records) = (0u64, 0u64);
    let mut build_ns = 0u64;
    // the lasers' time alone: what `--realtime` paces to and what the headroom is measured against (a recoat costs no wait)
    let mut pace_ns = 0u64;
    let mut max_lag = Duration::ZERO;
    let started = Instant::now();
    let mut layers = 0u32;
    loop {
        layers += 1;
        let layer = layers;
        let data = src.lasers(layer);
        let n = data[0].power.len();
        let start_ns = build_ns;
        let recs = src.opcua(layer, start_ns);
        let t = Instant::now();
        sink.begin(layer)?;
        l_begin.push(t.elapsed());
        let mut next = 0usize;
        for b in 0..n.div_ceil(block) {
            let (lo, hi) = (b * block, ((b + 1) * block).min(n));
            for l in 1..=lasers {
                let t = Instant::now();
                sink.append(l, &data[l as usize - 1], lo, hi)?;
                l_block.push(t.elapsed());
            }
            raw_bytes += (lasers as usize * (hi - lo) * 29) as u64;
            let slice_end = start_ns + (hi as u64 * 1_000_000_000) / rate as u64;
            let from = next;
            while next < recs.len() && recs[next].arrival_ns < slice_end {
                next += 1;
            }
            if next > from {
                let t = Instant::now();
                sink.opcua(layer, &recs[from..next])?;
                l_opc.push(t.elapsed());
                raw_bytes += ((next - from) * 20) as u64;
            }
            if realtime {
                let due = started
                    + Duration::from_nanos(pace_ns + (hi as u64 * 1_000_000_000) / rate as u64);
                let now = Instant::now();
                if now < due {
                    std::thread::sleep(due - now);
                } else {
                    max_lag = max_lag.max(now - due);
                }
            }
        }
        if next < recs.len() {
            let t = Instant::now();
            sink.opcua(layer, &recs[next..])?;
            l_opc.push(t.elapsed());
            raw_bytes += ((recs.len() - next) * 20) as u64;
        }
        records += recs.len() as u64;
        let t = Instant::now();
        sink.end(layer, n, data)?;
        l_end.push(t.elapsed());
        build_ns += src.layer_ns(layer);
        pace_ns += src.laser_ns(layer);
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
    let sink_s = l_block.total_s() + l_opc.total_s() + l_begin.total_s() + l_end.total_s();
    let ending = sink.finish(&path, layers)?;
    let final_bytes = std::fs::metadata(&path)?.len();
    println!(
        "{}",
        json!({
            "what": "write", "format": format, "path": path.display().to_string(),
            "pq_comp": comp, "level": level, "filters": filters_name, "realtime": realtime, "page_stats": page_stats,
            "fsync": a.flag("fsync"), "sensor_value": sensor_value,
            "layers": layers, "lasers": lasers, "rate_hz": rate, "batch": block, "chunk": chunk,
            "sensors": src.sensors, "sensor_records": records,
            "raw_bytes": raw_bytes, "file_bytes_final": final_bytes, "compression_ratio": raw_bytes as f64 / final_bytes as f64,
            "wall_s": wall_s, "sink_s": sink_s, "raw_mb_s_in_sink": raw_bytes as f64 / 1e6 / sink_s,
            "realtime_factor_headroom": (pace_ns as f64 / 1e9) / sink_s, "realtime_max_lag_ms": max_lag.as_secs_f64() * 1000.0,
            "recoat_s": src.recoat_ns as f64 / 1e9, "build_s": build_ns as f64 / 1e9,
            "latency": {"batch": l_block.summary(), "opcua": l_opc.summary(), "layer_begin": l_begin.summary(), "layer_end": l_end.summary()},
            "ending": ending,
        })
    );
    Ok(())
}

// ---- recovery and the source check ----------------------------------------------------------------------------------------

/// The footer bytes of a Parquet member (what the index keeps), read from the member's tail.
fn footer_of(file: &std::fs::File, m: &MemberRef) -> Res<Vec<u8>> {
    let mut tail = [0u8; 8];
    zip64::read_at(file, m.offset + m.size - 8, &mut tail)?;
    if &tail[4..] != b"PAR1" {
        return Err(format!("{} is not a whole Parquet file", m.member).into());
    }
    let len = u32::from_le_bytes(tail[..4].try_into()?) as u64;
    let mut meta = vec![0u8; len as usize];
    zip64::read_at(file, m.offset + m.size - 8 - len, &mut meta)?;
    Ok(meta)
}

/// Cuts an interrupted member archive back to its last complete layer (everything after the last layer record is a layer
/// that did not complete, or a torn member) and finishes it with no `end.json`, so it reads as a build that did not end.
fn recover(a: &Args) -> Res<()> {
    let path: PathBuf = a.text("path").ok_or("--path is required")?.into();
    let t = Instant::now();
    let file = std::fs::File::open(&path)?;
    if zip64::read_directory(&file).is_ok() {
        return Err("the archive is already finished".into());
    }
    let len = file.metadata()?.len();
    let (header, records, keep, entries) = source::walk_records(&file)?;
    if header.is_null() {
        return Err("no lbl-header.json: nothing to recover".into());
    }
    let kind = source::kind_from_header(&header)?;
    let kept: Vec<zip64::Entry> = entries
        .into_iter()
        .filter(|e| e.data_offset + e.size <= keep)
        .collect();
    let mut footers = HashMap::new();
    if matches!(kind, Kind::Pq { .. }) {
        for r in &records {
            let refs = r
                .lasers
                .iter()
                .map(|l| &l.m)
                .chain(r.sensor_chunks.iter().map(|c| &c.m));
            for m in refs {
                footers.insert(m.member.clone(), footer_of(&file, m)?);
            }
        }
    }
    drop(file);
    let walk_s = t.elapsed().as_secs_f64();
    let zip = zip64::ZipOut::resume(&path, keep, kept)?;
    let (index_bytes, members, total) = finish_archive(zip, &records, &footers, Vec::new(), None)?;
    println!(
        "{}",
        json!({"what": "recover", "path": path.display().to_string(), "layers": records.len(),
               "bytes_before": len, "bytes_cut": len - keep, "walk_s": walk_s, "total_s": t.elapsed().as_secs_f64(),
               "index_bytes": index_bytes, "members": members, "archive_bytes": total})
    );
    Ok(())
}

fn cols_of(d: &LaserLayer) -> Cols {
    Cols {
        pos: std::array::from_fn(|k| Some(d.pos[k].clone())),
        power: Some(d.power.clone()),
        state: Some(d.state.clone()),
    }
}

/// Every layer of `--path` (finished, recovered or still growing) holds exactly the samples and sensor records the writer
/// was given for it, and no record is labelled with a layer the file does not have.
fn check_source(a: &Args) -> Res<()> {
    let path = a.text("path").ok_or("--path is required")?;
    let src = Source::from_args(a)?;
    let mut f = source::open(&path, a.flag("index"), a.flag("verify-crc"))?;
    let (layers, lasers) = (f.layers(), f.lasers());
    if lasers != a.get("lasers", 4) {
        return Err(format!("the file has {lasers} lasers").into());
    }
    let mut by_layer = if f.has_sensors() {
        source::sensor_rows_by_layer(f.as_mut())?
    } else {
        Default::default()
    };
    let norm = |rows: Vec<(String, u64, f64)>| {
        let mut v: Vec<(String, u64, u64)> = rows
            .into_iter()
            .map(|(s, t, x)| (s, t, x.to_bits()))
            .collect();
        v.sort();
        v
    };
    let names = sensor_names(src.sensors);
    let all: Vec<usize> = (0..8).collect();
    let (mut values, mut records, mut start_ns) = (0u64, 0u64, 0u64);
    for layer in 1..=layers {
        let data = src.lasers(layer);
        for laser in 1..=lasers {
            if f.read(layer, laser, &all, None)? != cols_of(&data[laser as usize - 1]) {
                return Err(format!("layer {layer} laser {laser} differs from the source").into());
            }
            values += data[laser as usize - 1].power.len() as u64;
        }
        let want = norm(
            src.opcua(layer, start_ns)
                .into_iter()
                .map(|r| (names[r.sensor as usize].clone(), r.ts, r.value))
                .collect(),
        );
        let got: Vec<SensorRow> = by_layer.remove(&layer).unwrap_or_default();
        let got = norm(
            got.into_iter()
                .map(|r| Ok((r.sensor, r.ts, r.value.parse::<f64>()?)))
                .collect::<Res<_>>()?,
        );
        if want != got {
            return Err(format!(
                "layer {layer}: {} sensor records, the source has {}",
                got.len(),
                want.len()
            )
            .into());
        }
        records += got.len() as u64;
        start_ns += src.layer_ns(layer);
    }
    if let Some(extra) = by_layer.keys().next() {
        return Err(format!(
            "sensor records labelled with layer {extra}, which the file does not have"
        )
        .into());
    }
    println!(
        "{}",
        json!({"what": "check_source", "path": path, "equal": true, "layers": layers, "values": values, "sensor_records": records})
    );
    Ok(())
}
