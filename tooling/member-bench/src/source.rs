//! One read interface over every format under test, and the queries run against it: the V18 file (one HDF5 in the `.lbl`,
//! read through the stock binding, the way the library does) and the member archives, finished (through the central
//! directory, with or without the consolidated index) or growing (by walking the archive and its layer records). Every query
//! returns a checksum of the values it read, so the formats can be shown to hold the same data.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};

use crate::gen::LASER_CHANNELS;
use crate::layout::Res;
use crate::members::{
    known_from_index, pq_metadata, read_member, read_sensor_chunk, read_sensor_consolidated,
    ChunkStats, ColCrc, Cols, Comp, Kind, Known, ReadOpts, SensorFilter, SensorRow, Slice,
};
use crate::record::{read_index, LayerRecord};
use crate::zip64::{data_offset, next_member, read_at, read_directory};
use crate::Args;

pub trait Src {
    fn layers(&self) -> u32;
    fn lasers(&self) -> u32;
    /// Samples in one laser's layer.
    fn rows(&mut self, layer: u32, laser: u32) -> Res<u64>;
    /// Channels `want` (0..6 coordinates, 6 power, 7 state) of one laser in one layer, all its samples or `rows` of them.
    fn read(
        &mut self,
        layer: u32,
        laser: u32,
        want: &[usize],
        rows: Option<Range<usize>>,
    ) -> Res<Cols>;
    fn has_sensors(&self) -> bool;
    /// The sensor records that pass `f`.
    fn sensors(&mut self, f: &SensorFilter) -> Res<Vec<SensorRow>>;
    /// The earliest and latest source time of any sensor record.
    fn sensor_span(&mut self) -> Res<(u64, u64)>;
    fn sensor_names(&mut self) -> Res<Vec<String>>;
    /// Read each needed column chunk in one request (members only).
    fn set_prefetch(&mut self, _on: bool) {}
}

// ---- V18: one HDF5 -------------------------------------------------------------------------------------------------------

pub struct HSrc {
    file: hdf5::File,
    layers: u32,
    lasers: u32,
    sensors: Vec<String>,
    chunk: usize,
}

impl HSrc {
    pub fn open(path: &str) -> Res<HSrc> {
        let file = hdf5::File::open(path)?;
        let layers = file
            .group("Build/Lasers/Laser_1/Monitoring_Data")?
            .member_names()?
            .len() as u32;
        let lasers = file.group("Build/Lasers")?.member_names()?.len() as u32;
        let mut sensors = match file.group("Build/Sensors") {
            Ok(g) => g.member_names()?,
            Err(_) => Vec::new(),
        };
        sensors.sort();
        Ok(HSrc {
            file,
            layers,
            lasers,
            sensors,
            chunk: 4096,
        })
    }
    fn laser_group(&self, layer: u32, laser: u32) -> Res<hdf5::Group> {
        Ok(self.file.group(&format!(
            "Build/Lasers/Laser_{laser}/Monitoring_Data/Layer_{layer}"
        ))?)
    }
}

/// A range of a coordinate dataset, decoded if it is encoded (an encoded run restarts every `restart` values, so the read
/// starts at the restart point before the range).
fn read_i32_range(ds: &hdf5::Dataset, r: Range<usize>) -> Res<Vec<i32>> {
    match crate::codec::restart_of(ds)? {
        None => Ok(ds.read_slice_1d::<i32, _>(r)?.to_vec()),
        Some(restart) => {
            let a = r.start / restart * restart;
            let z = ds.read_slice_1d::<u32, _>(a..r.end)?.to_vec();
            let mut out = Vec::with_capacity(z.len());
            crate::codec::decode(&z, restart, &mut out);
            Ok(out[r.start - a..].to_vec())
        }
    }
}

impl Src for HSrc {
    fn layers(&self) -> u32 {
        self.layers
    }
    fn lasers(&self) -> u32 {
        self.lasers
    }
    fn rows(&mut self, layer: u32, laser: u32) -> Res<u64> {
        Ok(self.laser_group(layer, laser)?.dataset("Power")?.size() as u64)
    }
    fn read(
        &mut self,
        layer: u32,
        laser: u32,
        want: &[usize],
        rows: Option<Range<usize>>,
    ) -> Res<Cols> {
        let g = self.laser_group(layer, laser)?;
        let mut out = Cols::default();
        for &k in want {
            match (k, &rows) {
                (0..=5, None) => {
                    out.pos[k] = Some(crate::codec::read_i32(&g.dataset(LASER_CHANNELS[k])?)?)
                }
                (0..=5, Some(r)) => {
                    out.pos[k] = Some(read_i32_range(&g.dataset(LASER_CHANNELS[k])?, r.clone())?)
                }
                (6, None) => out.power = Some(g.dataset("Power")?.read_raw::<f32>()?),
                (6, Some(r)) => {
                    out.power = Some(
                        g.dataset("Power")?
                            .read_slice_1d::<f32, _>(r.clone())?
                            .to_vec(),
                    )
                }
                (_, None) => out.state = Some(g.dataset("State")?.read_raw::<u8>()?),
                (_, Some(r)) => {
                    out.state = Some(
                        g.dataset("State")?
                            .read_slice_1d::<u8, _>(r.clone())?
                            .to_vec(),
                    )
                }
            }
        }
        Ok(out)
    }
    fn has_sensors(&self) -> bool {
        !self.sensors.is_empty()
    }
    fn sensor_names(&mut self) -> Res<Vec<String>> {
        Ok(self.sensors.clone())
    }
    fn sensor_span(&mut self) -> Res<(u64, u64)> {
        let (mut lo, mut hi) = (u64::MAX, 0u64);
        for s in &self.sensors {
            let ds = self
                .file
                .dataset(&format!("Build/Sensors/{s}/Monitoring_Data/Source_Ts"))?;
            let n = ds.size();
            if n == 0 {
                continue;
            }
            lo = lo.min(ds.read_slice_1d::<u64, _>(0..1)?[0]);
            hi = hi.max(ds.read_slice_1d::<u64, _>(n - 1..n)?[0]);
        }
        Ok((lo, hi))
    }
    /// The build-wide layout's own routes: a sensor's columns; a time window through `Ts_Index`; a layer through
    /// `Layer_Index` (as `layout_bench read` does).
    fn sensors(&mut self, f: &SensorFilter) -> Res<Vec<SensorRow>> {
        let mut out = Vec::new();
        for s in &self.sensors {
            if f.sensor.as_deref().is_some_and(|x| x != s) {
                continue;
            }
            let g = self
                .file
                .group(&format!("Build/Sensors/{s}/Monitoring_Data"))?;
            let ts_ds = g.dataset("Source_Ts")?;
            let n = ts_ds.size();
            let chunk = ts_ds.chunk().map_or(self.chunk, |c| c[0]);
            let range: Option<Range<usize>> = if let Some((lo, hi)) = f.ts {
                let idx = g.dataset("Ts_Index")?.read_raw::<u64>()?;
                let c0 = idx.partition_point(|&t| t < lo).saturating_sub(1);
                let c1 = idx.partition_point(|&t| t <= hi);
                Some(c0 * chunk..(c1 * chunk).min(n))
            } else if let Some(layer) = f.layer {
                let li = self.file.group(&format!("Build/Sensors/{s}/Layer_Index"))?;
                let labels = li.dataset("Layer")?.read_raw::<u32>()?;
                match labels.iter().position(|&x| x == layer) {
                    Some(k) => {
                        let first = li.dataset("First_Row")?.read_raw::<u64>()?[k] as usize;
                        let last = li.dataset("Last_Row")?.read_raw::<u64>()?[k] as usize;
                        Some(first..last + 1)
                    }
                    None => continue,
                }
            } else {
                Some(0..n)
            };
            let Some(r) = range else { continue };
            if r.start >= r.end {
                continue;
            }
            let ts = ts_ds.read_slice_1d::<u64, _>(r.clone())?;
            let val = g.dataset("Value")?.read_slice_1d::<f64, _>(r.clone())?;
            let lab = g.dataset("Layer")?.read_slice_1d::<u32, _>(r.clone())?;
            for i in 0..ts.len() {
                if f.admits(s, ts[i], lab[i]) {
                    out.push(SensorRow {
                        sensor: s.clone(),
                        ts: ts[i],
                        value: format!("{}", val[i]),
                        layer: lab[i],
                    });
                }
            }
        }
        Ok(out)
    }
}

// ---- members --------------------------------------------------------------------------------------------------------------

pub const HEADER: &str = "lbl-header.json";
pub const MANIFEST: &str = "lbl-manifest.json";
pub const INDEX: &str = "build/index.parquet";
pub const END: &str = "build/end.json";

pub fn member_name(kind: Kind, layer: u32, laser: u32) -> String {
    format!(
        "build/lasers/laser_{laser}/layer_{layer:05}.{}",
        kind.extension()
    )
}

pub fn sensor_chunk_name(chunk: u32) -> String {
    format!("build/sensors/chunk_{chunk:06}.parquet")
}

pub fn kind_from(format: &str, comp: &str, level: u32, page_stats: bool) -> Res<Kind> {
    Ok(match format {
        "pq" => Kind::Pq {
            ourcodec: false,
            comp: Comp::parse(comp)?,
            page_stats,
        },
        "pqcodec" => Kind::Pq {
            ourcodec: true,
            comp: Comp::parse(comp)?,
            page_stats,
        },
        "native" => Kind::Native { level },
        other => return Err(format!("not a member format: {other}").into()),
    })
}

pub fn kind_from_header(h: &Value) -> Res<Kind> {
    kind_from(
        h["format"].as_str().ok_or("format")?,
        h["comp"].as_str().unwrap_or("zstd3"),
        h["level"].as_u64().unwrap_or(3) as u32,
        h["page_stats"].as_bool().unwrap_or(false),
    )
}

struct Member {
    header_offset: u64,
    offset: u64, // 0 until known
    size: u64,
    rows: Option<u64>,
    known: Known,
    crcs: Vec<ColCrc>,
}

struct Chunk {
    header_offset: u64,
    offset: u64,
    size: u64,
    known: Known,
    stats: Option<ChunkStats>,
    crcs: Vec<ColCrc>,
}

/// The CRCs a verifying read checks against. Asking for verification when none were recorded or loaded is an error, not a
/// read that skips the check and reports itself verified.
pub fn crcs_to_verify<'a>(
    verify: bool,
    what: &str,
    crcs: &'a [ColCrc],
) -> Res<Option<&'a [ColCrc]>> {
    if !verify {
        return Ok(None);
    }
    if crcs.is_empty() {
        return Err(format!(
            "no column-chunk CRC-32s are available for {what} (a finished archive needs --index to load them)"
        )
        .into());
    }
    Ok(Some(crcs))
}

pub struct MemberSrc {
    file: Arc<File>,
    kind: Kind,
    chunk: usize,
    layers: u32,
    lasers: u32,
    verify: bool,
    lasers_map: HashMap<(u32, u32), Member>,
    chunks: Vec<Chunk>,
    /// The consolidated sensor member of a finished file, if it has one and the index was read.
    by_sensor: Option<Chunk>,
    names: Vec<String>,
    prefetch: bool,
}

fn read_whole(file: &File, off: u64, len: u64) -> Res<Vec<u8>> {
    let mut v = vec![0u8; len as usize];
    read_at(file, off, &mut v)?;
    Ok(v)
}

/// The layer records of a growing (or interrupted) archive, found by walking it from the start, and where the last complete
/// one ends. Members after that point belong to a layer that is not complete.
pub fn walk_records(file: &File) -> Res<(Value, Vec<LayerRecord>, u64, Vec<crate::zip64::Entry>)> {
    let len = file.metadata()?.len();
    let (mut at, mut header, mut records, mut entries) =
        (0u64, Value::Null, Vec::new(), Vec::new());
    let mut keep = 0u64;
    while let Some(e) = next_member(file, at, len)? {
        at = e.data_offset + e.size;
        if e.name == HEADER {
            header = serde_json::from_slice(&read_whole(file, e.data_offset, e.size)?)?;
            keep = at;
        } else if e.name.starts_with("build/layers/") {
            records.push(serde_json::from_slice(&read_whole(
                file,
                e.data_offset,
                e.size,
            )?)?);
            keep = at;
        }
        entries.push(e);
    }
    Ok((header, records, keep, entries))
}

impl MemberSrc {
    /// Opens a member archive. A finished one is opened from its central directory, and with `use_index` from the
    /// consolidated index too (every member's place, statistics and footer); a growing or interrupted one by walking it.
    pub fn open(path: &str, use_index: bool, verify: bool) -> Res<MemberSrc> {
        let file = File::open(path)?;
        let mut lasers_map = HashMap::new();
        let mut chunks = Vec::new();
        let mut by_sensor = None;
        let (header, layers) = match read_directory(&file) {
            Ok(dir) => {
                let find = |name: &str| dir.iter().find(|e| e.name == name);
                let h = find(HEADER).ok_or("no header")?;
                let ho = data_offset(&file, h.header_offset)?;
                let header: Value = serde_json::from_slice(&read_whole(&file, ho, h.size)?)?;
                let kind = kind_from_header(&header)?;
                let mut layers = 0u32;
                if use_index {
                    let ie = find(INDEX).ok_or("no index")?;
                    let io = data_offset(&file, ie.header_offset)?;
                    for r in read_index(read_whole(&file, io, ie.size)?)? {
                        let known = known_from_index(kind, r.footer);
                        if r.kind == 2 {
                            by_sensor = Some(Chunk {
                                header_offset: 0,
                                offset: r.m.offset,
                                size: r.m.size,
                                known,
                                stats: None,
                                crcs: r.m.crcs,
                            });
                        } else if r.kind == 0 {
                            layers = layers.max(r.layer);
                            lasers_map.insert(
                                (r.layer, r.laser),
                                Member {
                                    header_offset: 0,
                                    offset: r.m.offset,
                                    size: r.m.size,
                                    rows: Some(r.rows),
                                    known,
                                    crcs: r.m.crcs,
                                },
                            );
                        } else {
                            chunks.push(Chunk {
                                header_offset: 0,
                                offset: r.m.offset,
                                size: r.m.size,
                                known,
                                stats: Some(r.stats),
                                crcs: r.m.crcs,
                            });
                        }
                    }
                } else {
                    // the names alone: no statistics, no footers, no CRCs
                    for e in &dir {
                        if let Some(rest) = e.name.strip_prefix("build/lasers/laser_") {
                            let (laser, rest) = rest.split_once("/layer_").ok_or("member name")?;
                            let layer: u32 =
                                rest.split('.').next().ok_or("member name")?.parse()?;
                            layers = layers.max(layer);
                            lasers_map.insert(
                                (layer, laser.parse()?),
                                Member {
                                    header_offset: e.header_offset,
                                    offset: 0,
                                    size: e.size,
                                    rows: None,
                                    known: Known::Nothing,
                                    crcs: Vec::new(),
                                },
                            );
                        } else if e.name.starts_with("build/sensors/chunk_") {
                            chunks.push(Chunk {
                                header_offset: e.header_offset,
                                offset: 0,
                                size: e.size,
                                known: Known::Nothing,
                                stats: None,
                                crcs: Vec::new(),
                            });
                        }
                    }
                }
                (header, layers)
            }
            Err(_) => {
                let (header, records, _, _) = walk_records(&file)?;
                let mut layers = 0;
                for r in &records {
                    layers = layers.max(r.layer);
                    for l in &r.lasers {
                        lasers_map.insert(
                            (r.layer, l.laser),
                            Member {
                                header_offset: 0,
                                offset: l.m.offset,
                                size: l.m.size,
                                rows: Some(l.rows),
                                known: Known::Nothing,
                                crcs: l.m.crcs.clone(),
                            },
                        );
                    }
                    for c in &r.sensor_chunks {
                        chunks.push(Chunk {
                            header_offset: 0,
                            offset: c.m.offset,
                            size: c.m.size,
                            known: Known::Nothing,
                            stats: Some(c.stats.clone()),
                            crcs: c.m.crcs.clone(),
                        });
                    }
                }
                (header, layers)
            }
        };
        let mut names: Vec<String> = header["sensors"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        Ok(MemberSrc {
            kind: kind_from_header(&header)?,
            chunk: header["chunk"].as_u64().ok_or("chunk")? as usize,
            lasers: header["lasers"].as_u64().ok_or("lasers")? as u32,
            file: Arc::new(file),
            layers,
            verify,
            lasers_map,
            chunks,
            by_sensor,
            names,
            prefetch: false,
        })
    }

    fn member(&mut self, layer: u32, laser: u32) -> Res<(&mut Member, Slice)> {
        let file = self.file.clone();
        let m = self
            .lasers_map
            .get_mut(&(layer, laser))
            .ok_or_else(|| format!("no member for layer {layer} laser {laser}"))?;
        if m.offset == 0 {
            m.offset = data_offset(&file, m.header_offset)?;
        }
        let s = Slice {
            file,
            base: m.offset,
            len: m.size,
        };
        Ok((m, s))
    }
}

impl Src for MemberSrc {
    fn layers(&self) -> u32 {
        self.layers
    }
    fn lasers(&self) -> u32 {
        self.lasers
    }
    fn rows(&mut self, layer: u32, laser: u32) -> Res<u64> {
        let kind = self.kind;
        let (m, s) = self.member(layer, laser)?;
        if let Some(r) = m.rows {
            return Ok(r);
        }
        let r = match kind {
            Kind::Pq { .. } => pq_metadata(&s, &mut m.known, false)?
                .metadata()
                .file_metadata()
                .num_rows() as u64,
            Kind::Native { .. } => {
                let mut tail = [0u8; 8];
                read_at(&s.file, s.base + s.len - 8, &mut tail)?;
                let tlen = u32::from_le_bytes(tail[0..4].try_into()?) as u64;
                let mut rows = [0u8; 8];
                read_at(&s.file, s.base + s.len - 8 - tlen, &mut rows)?;
                u64::from_le_bytes(rows)
            }
        };
        m.rows = Some(r);
        Ok(r)
    }
    fn read(
        &mut self,
        layer: u32,
        laser: u32,
        want: &[usize],
        rows: Option<Range<usize>>,
    ) -> Res<Cols> {
        let (kind, chunk, verify, prefetch) = (self.kind, self.chunk, self.verify, self.prefetch);
        let (m, s) = self.member(layer, laser)?;
        let crcs = m.crcs.clone();
        // a member of the native format keeps its CRC-32s in its own chunk table and is always checked
        let checked = if matches!(kind, Kind::Pq { .. }) {
            crcs_to_verify(verify, &format!("layer {layer} laser {laser}"), &crcs)?
        } else {
            None
        };
        let opts = ReadOpts {
            crcs: checked,
            rows,
            prefetch,
        };
        read_member(kind, &s, &mut m.known, want, chunk, &opts)
    }
    fn set_prefetch(&mut self, on: bool) {
        self.prefetch = on;
    }
    fn has_sensors(&self) -> bool {
        !self.chunks.is_empty()
    }
    /// The names the header lists (reading them from the records would read every record).
    fn sensor_names(&mut self) -> Res<Vec<String>> {
        Ok(self.names.clone())
    }
    fn sensor_span(&mut self) -> Res<(u64, u64)> {
        if self.chunks.iter().all(|c| c.stats.is_some()) {
            let lo = self
                .chunks
                .iter()
                .map(|c| c.stats.as_ref().unwrap().min_ts)
                .min()
                .unwrap_or(0);
            let hi = self
                .chunks
                .iter()
                .map(|c| c.stats.as_ref().unwrap().max_ts)
                .max()
                .unwrap_or(0);
            return Ok((lo, hi));
        }
        let all = self.sensors(&SensorFilter::default())?;
        Ok((
            all.iter().map(|r| r.ts).min().unwrap_or(0),
            all.iter().map(|r| r.ts).max().unwrap_or(0),
        ))
    }
    /// A query that names a sensor (or wants everything) reads the consolidated member if there is one, skipping row groups
    /// by their statistics; a time window or a layer label reads the chunks, skipping those whose statistics cannot hold a
    /// match (a chunk spans seconds, a sensor's row group can span the build).
    fn sensors(&mut self, f: &SensorFilter) -> Res<Vec<SensorRow>> {
        let file = self.file.clone();
        let verify = self.verify;
        let wants_sensor = f.sensor.is_some() || (f.ts.is_none() && f.layer.is_none());
        if let (Some(c), true) = (&mut self.by_sensor, wants_sensor) {
            let s = Slice {
                file,
                base: c.offset,
                len: c.size,
            };
            let crcs = crcs_to_verify(verify, "the consolidated sensor member", &c.crcs)?;
            return read_sensor_consolidated(&s, &mut c.known, f, crcs);
        }
        let mut out = Vec::new();
        for c in self.chunks.iter_mut() {
            if let Some(st) = &c.stats {
                if f.ts
                    .is_some_and(|(lo, hi)| st.max_ts < lo || st.min_ts > hi)
                {
                    continue;
                }
                if f.layer
                    .is_some_and(|l| l < st.min_layer || l > st.max_layer)
                {
                    continue;
                }
            }
            if c.offset == 0 {
                c.offset = data_offset(&file, c.header_offset)?;
            }
            let s = Slice {
                file: file.clone(),
                base: c.offset,
                len: c.size,
            };
            let crcs = crcs_to_verify(verify, "a sensor chunk", &c.crcs)?;
            out.extend(read_sensor_chunk(&s, &mut c.known, f, crcs)?);
        }
        Ok(out)
    }
}

/// Opens whichever format `path` is: a `.lbl` whose HDF5 member starts at byte 4096 is V18 as it was; otherwise a member
/// archive.
pub fn open(path: &str, use_index: bool, verify: bool) -> Res<Box<dyn Src>> {
    let mut magic = [0u8; 8];
    let f = File::open(path)?;
    if f.metadata()?.len() > 4104 {
        read_at(&f, 4096, &mut magic)?;
    }
    if &magic == b"\x89HDF\r\n\x1a\n" {
        Ok(Box::new(HSrc::open(path)?))
    } else {
        Ok(Box::new(MemberSrc::open(path, use_index, verify)?))
    }
}

// ---- queries --------------------------------------------------------------------------------------------------------------

fn runs<T>(repeat: usize, mut f: impl FnMut() -> Res<T>) -> Res<(f64, f64, T)> {
    let t = Instant::now();
    let mut out = f()?;
    let first = t.elapsed().as_secs_f64() * 1000.0;
    let mut best = f64::MAX;
    for _ in 1..repeat.max(1) {
        let t = Instant::now();
        out = f()?;
        best = best.min(t.elapsed().as_secs_f64() * 1000.0);
    }
    Ok((first, if best == f64::MAX { first } else { best }, out))
}

fn checksum(c: &Cols) -> i64 {
    let mut s = 0i64;
    for v in c.pos.iter().flatten() {
        s = s.wrapping_add(v.iter().map(|&x| x as i64).sum::<i64>());
    }
    if let Some(p) = &c.power {
        s = s.wrapping_add(p.iter().map(|x| x.to_bits() as i64).sum::<i64>());
    }
    if let Some(st) = &c.state {
        s = s.wrapping_add(st.iter().map(|&x| x as i64).sum::<i64>());
    }
    s
}

/// A checksum of sensor records that does not depend on their order, or on whether the value was stored as text or float64.
pub fn sensor_checksum(rows: &[SensorRow]) -> i64 {
    rows.iter().fold(0i64, |s, r| {
        let v = r
            .value
            .parse::<f64>()
            .map(|x| x.to_bits() as i64)
            .unwrap_or(r.value.len() as i64);
        s.wrapping_add(r.ts as i64)
            .wrapping_add(r.layer as i64)
            .wrapping_add(v)
    })
}

pub fn read_cmd(a: &Args) -> Res<()> {
    let path = a.text("path").ok_or("--path is required")?;
    let repeat: usize = a.get("repeat", 3);
    let use_index = a.flag("index");
    let verify = a.flag("verify-crc");
    let t = Instant::now();
    let mut src = open(&path, use_index, verify)?;
    src.set_prefetch(a.flag("prefetch"));
    let open_ms = t.elapsed().as_secs_f64() * 1000.0;
    let (layers, lasers) = (src.layers(), src.lasers());
    let tag = json!({"path": path, "index": use_index, "verify_crc": verify, "prefetch": a.flag("prefetch")});
    println!(
        "{}",
        json!({"what": "open", "p": tag, "open_ms": open_ms, "layers": layers, "lasers": lasers,
               "file_bytes": std::fs::metadata(&path)?.len()})
    );
    let all: Vec<usize> = (0..8).collect();

    for (at, l) in [
        ("first", 1u32),
        ("middle", (layers / 2).max(1)),
        ("last", layers),
    ] {
        let (first, best, (rows, sum)) = runs(repeat, || {
            let (mut rows, mut sum) = (0u64, 0i64);
            for laser in 1..=lasers {
                let c = src.read(l, laser, &all, None)?;
                rows += c.rows();
                sum = sum.wrapping_add(checksum(&c));
            }
            Ok((rows, sum))
        })?;
        println!(
            "{}",
            json!({"what": "R5_one_layer_everything", "p": tag, "at": at, "layer": l, "first_ms": first, "best_ms": best, "rows": rows, "checksum": sum})
        );
    }

    // R6 and its range version on a long layer in the middle of the build: the whole channel, then 10,000 samples from its middle
    let mut long = (layers / 2).max(1);
    while long < layers && src.rows(long, 1)? < 200_000 {
        long += 1;
    }
    let n = src.rows(long, 1)? as usize;
    let (first, best, (rows, sum)) = runs(repeat, || {
        let c = src.read(long, 1, &[0], None)?;
        Ok((c.rows(), checksum(&c)))
    })?;
    println!(
        "{}",
        json!({"what": "R6_one_channel_one_layer", "p": tag, "layer": long, "first_ms": first, "best_ms": best, "rows": rows, "checksum": sum})
    );
    let r = n / 2..(n / 2 + 10_000).min(n);
    let (first, best, (rows, sum)) = runs(repeat, || {
        let c = src.read(long, 1, &[0], Some(r.clone()))?;
        Ok((c.rows(), checksum(&c)))
    })?;
    println!(
        "{}",
        json!({"what": "R6r_10k_samples_of_one_channel", "p": tag, "layer": long, "range": [r.start, r.end], "first_ms": first, "best_ms": best, "rows": rows, "checksum": sum})
    );

    // R7 and the point cloud read the whole build: one timed pass each (a repeat would only time the operating system's cache)
    let t = Instant::now();
    let (mut bytes, mut sum) = (0u64, 0i64);
    for l in 1..=layers {
        let c = src.read(l, 1, &[0], None)?;
        bytes += c.rows() * 4;
        sum = sum.wrapping_add(checksum(&c));
    }
    let s = t.elapsed().as_secs_f64();
    println!(
        "{}",
        json!({"what": "R7_scan_one_channel", "p": tag, "seconds": s, "bytes": bytes, "mb_s": bytes as f64 / 1e6 / s, "checksum": sum})
    );
    let t = Instant::now();
    let (mut bytes, mut sum) = (0u64, 0i64);
    for l in 1..=layers {
        for laser in 1..=lasers {
            let c = src.read(l, laser, &[0, 1, 2], None)?;
            bytes += c.rows() * 4;
            sum = sum.wrapping_add(checksum(&c));
        }
    }
    let s = t.elapsed().as_secs_f64();
    println!(
        "{}",
        json!({"what": "XYZ_point_cloud_scan", "p": tag, "seconds": s, "bytes": bytes, "mb_s": bytes as f64 / 1e6 / s, "checksum": sum})
    );

    if src.has_sensors() {
        sensor_queries(src.as_mut(), &tag, repeat, layers)?;
    }
    Ok(())
}

fn sensor_queries(src: &mut dyn Src, tag: &Value, repeat: usize, layers: u32) -> Res<()> {
    let (t0, t1) = src.sensor_span()?;
    let names = src.sensor_names()?;
    println!(
        "{}",
        json!({"what": "sensor_span", "p": tag, "seconds": (t1 - t0) as f64 / 1e9, "sensors": names.len()})
    );
    // R2: a time window across every sensor, at the start, middle and end of the build
    for (label, secs) in [("1s", 1u64), ("1min", 60), ("1h", 3600)] {
        let win = (secs * 1_000_000_000).min(t1 - t0);
        for (pos, frac) in [("start", 0.0f64), ("middle", 0.5), ("end", 1.0)] {
            let lo = t0 + (((t1 - t0 - win) as f64) * frac) as u64;
            let f = SensorFilter {
                ts: Some((lo, lo + win)),
                ..Default::default()
            };
            let (first, best, rows) = runs(repeat, || src.sensors(&f))?;
            println!(
                "{}",
                json!({"what": "R2_window_all_sensors", "p": tag, "window": label, "at": pos, "first_ms": first, "best_ms": best,
                       "rows": rows.len(), "checksum": sensor_checksum(&rows)})
            );
        }
    }
    // R4: one sensor over the whole build (a slow one and the fastest)
    for name in [names.first(), names.iter().find(|n| n.contains("_06_"))]
        .into_iter()
        .flatten()
    {
        let f = SensorFilter {
            sensor: Some(name.clone()),
            ..Default::default()
        };
        let (first, best, rows) = runs(repeat, || src.sensors(&f))?;
        println!(
            "{}",
            json!({"what": "R4_one_sensor_whole_build", "p": tag, "sensor": name, "first_ms": first, "best_ms": best,
                   "rows": rows.len(), "checksum": sensor_checksum(&rows)})
        );
    }
    // R8L: the records the machine labelled with one layer (F29's condition, by the label the file stores)
    for (pos, l) in [
        ("first", 1u32),
        ("middle", (layers / 2).max(1)),
        ("last", layers),
    ] {
        let f = SensorFilter {
            layer: Some(l),
            ..Default::default()
        };
        let (first, best, rows) = runs(repeat, || src.sensors(&f))?;
        println!(
            "{}",
            json!({"what": "R8_records_of_one_layer", "p": tag, "layer": l, "at": pos, "first_ms": first, "best_ms": best,
                   "rows": rows.len(), "checksum": sensor_checksum(&rows)})
        );
    }
    Ok(())
}

/// Every channel of every layer of every laser of `--a` equals `--b`'s, value for value, and so does every sensor record.
pub fn verify_cmd(a: &Args) -> Res<()> {
    let pa = a.text("a").ok_or("--a is required")?;
    let pb = a.text("b").ok_or("--b is required")?;
    let mut x = open(
        &pa,
        a.flag("index") || a.flag("index-a"),
        a.flag("verify-crc"),
    )?;
    let mut y = open(
        &pb,
        a.flag("index") || a.flag("index-b"),
        a.flag("verify-crc"),
    )?;
    if (x.layers(), x.lasers()) != (y.layers(), y.lasers()) {
        return Err(format!(
            "different shapes: {} layers x {} lasers against {} x {}",
            x.layers(),
            x.lasers(),
            y.layers(),
            y.lasers()
        )
        .into());
    }
    let all: Vec<usize> = (0..8).collect();
    let mut values = 0u64;
    for l in 1..=x.layers() {
        for laser in 1..=x.lasers() {
            let (cx, cy) = (x.read(l, laser, &all, None)?, y.read(l, laser, &all, None)?);
            if cx != cy {
                return Err(format!("layer {l} laser {laser} differs").into());
            }
            values += cx.rows();
        }
    }
    let mut records = 0u64;
    if x.has_sensors() || y.has_sensors() {
        let norm = |mut v: Vec<SensorRow>| -> Vec<(String, u64, u64, u32)> {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v.into_iter()
                .map(|r| {
                    (
                        r.sensor,
                        r.ts,
                        r.value.parse::<f64>().map(f64::to_bits).unwrap_or(0),
                        r.layer,
                    )
                })
                .collect::<Vec<_>>()
        };
        let mut rx = norm(x.sensors(&SensorFilter::default())?);
        let mut ry = norm(y.sensors(&SensorFilter::default())?);
        rx.sort();
        ry.sort();
        if rx != ry {
            return Err(format!(
                "the sensor records differ: {} against {}",
                rx.len(),
                ry.len()
            )
            .into());
        }
        records = rx.len() as u64;
    }
    println!(
        "{}",
        json!({"what": "verify", "a": pa, "b": pb, "equal": true, "values": values, "sensor_records": records})
    );
    Ok(())
}

/// The sensor records per layer label, for the source checker.
pub fn sensor_rows_by_layer(src: &mut dyn Src) -> Res<BTreeMap<u32, Vec<SensorRow>>> {
    let mut m: BTreeMap<u32, Vec<SensorRow>> = BTreeMap::new();
    for r in src.sensors(&SensorFilter::default())? {
        m.entry(r.layer).or_default().push(r);
    }
    Ok(m)
}
