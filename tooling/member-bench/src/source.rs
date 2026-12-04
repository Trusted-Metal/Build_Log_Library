//! One read interface over every format under test, and the queries run against it: the V18 file (one HDF5 in the `.lbl`,
//! read through the stock binding, the way the library does) and the member archives (with or without the consolidated
//! index). Every query returns a checksum of the values it read, so the formats can be shown to hold the same data.

use std::collections::HashMap;
use std::fs::File;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};

use crate::gen::LASER_CHANNELS;
use crate::layout::Res;
use crate::members::{known_from_index, read_member, Cols, Comp, Kind, Known, Slice};
use crate::zip64::{data_offset, read_at, read_directory};
use crate::Args;

pub trait Src {
    fn layers(&self) -> u32;
    fn lasers(&self) -> u32;
    /// Channels `want` (0..6 coordinates, 6 power, 7 state) of one laser in one layer.
    fn read(&mut self, layer: u32, laser: u32, want: &[usize]) -> Res<Cols>;
}

// ---- V18: one HDF5 -------------------------------------------------------------------------------------------------------

pub struct HSrc {
    file: hdf5::File,
    layers: u32,
    lasers: u32,
}

impl HSrc {
    pub fn open(path: &str) -> Res<HSrc> {
        let file = hdf5::File::open(path)?;
        let layers = file
            .group("Build/Lasers/Laser_1/Monitoring_Data")?
            .member_names()?
            .len() as u32;
        let lasers = file.group("Build/Lasers")?.member_names()?.len() as u32;
        Ok(HSrc {
            file,
            layers,
            lasers,
        })
    }
}

impl Src for HSrc {
    fn layers(&self) -> u32 {
        self.layers
    }
    fn lasers(&self) -> u32 {
        self.lasers
    }
    fn read(&mut self, layer: u32, laser: u32, want: &[usize]) -> Res<Cols> {
        let g = self.file.group(&format!(
            "Build/Lasers/Laser_{laser}/Monitoring_Data/Layer_{layer}"
        ))?;
        let mut out = Cols::default();
        for &k in want {
            match k {
                0..=5 => out.pos[k] = Some(crate::codec::read_i32(&g.dataset(LASER_CHANNELS[k])?)?),
                6 => out.power = Some(g.dataset("Power")?.read_raw::<f32>()?),
                _ => out.state = Some(g.dataset("State")?.read_raw::<u8>()?),
            }
        }
        Ok(out)
    }
}

// ---- members --------------------------------------------------------------------------------------------------------------

pub const MANIFEST: &str = "lbl-manifest.json";
pub const INDEX: &str = "build/index.bin";

pub fn member_name(kind: Kind, layer: u32, laser: u32) -> String {
    format!(
        "build/lasers/laser_{laser}/layer_{layer:05}.{}",
        kind.extension()
    )
}

pub fn kind_from(format: &str, comp: &str, level: u32) -> Res<Kind> {
    Ok(match format {
        "pq" => Kind::Pq {
            ourcodec: false,
            comp: Comp::parse(comp)?,
        },
        "pqcodec" => Kind::Pq {
            ourcodec: true,
            comp: Comp::parse(comp)?,
        },
        "native" => Kind::Native { level },
        other => return Err(format!("not a member format: {other}").into()),
    })
}

pub fn encode_index(entries: &[(u32, u32, u64, u64, Vec<u8>)]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend((entries.len() as u32).to_le_bytes());
    for (layer, laser, off, len, meta) in entries {
        b.extend(layer.to_le_bytes());
        b.extend(laser.to_le_bytes());
        b.extend(off.to_le_bytes());
        b.extend(len.to_le_bytes());
        b.extend((meta.len() as u32).to_le_bytes());
        b.extend(meta);
    }
    b
}

struct Member {
    header_offset: u64,
    data_offset: u64, // 0 until known
    len: u64,
    known: Known,
}

pub struct MemberSrc {
    file: Arc<File>,
    kind: Kind,
    chunk: usize,
    layers: u32,
    lasers: u32,
    map: HashMap<(u32, u32), Member>,
}

fn read_whole(file: &File, off: u64, len: u64) -> Res<Vec<u8>> {
    let mut v = vec![0u8; len as usize];
    read_at(file, off, &mut v)?;
    Ok(v)
}

impl MemberSrc {
    /// Opens a finished member archive from its central directory. With `use_index`, the consolidated index member gives
    /// every member's data offset and metadata, so no member's footer or local header is read before its data.
    pub fn open(path: &str, use_index: bool) -> Res<MemberSrc> {
        let file = File::open(path)?;
        let dir = read_directory(&file)?;
        let find = |name: &str| dir.iter().find(|e| e.name == name);
        let m = find(MANIFEST).ok_or("no manifest")?;
        let mo = data_offset(&file, m.header_offset)?;
        let manifest: Value = serde_json::from_slice(&read_whole(&file, mo, m.size)?)?;
        let kind = kind_from(
            manifest["format"].as_str().ok_or("format")?,
            manifest["comp"].as_str().unwrap_or("zstd3"),
            manifest["level"].as_u64().unwrap_or(3) as u32,
        )?;
        let chunk = manifest["chunk"].as_u64().ok_or("chunk")? as usize;
        let layers = manifest["layers"].as_u64().ok_or("layers")? as u32;
        let lasers = manifest["lasers"].as_u64().ok_or("lasers")? as u32;
        let mut map = HashMap::new();
        if use_index {
            let ie = find(INDEX).ok_or("no index")?;
            let io = data_offset(&file, ie.header_offset)?;
            let b = read_whole(&file, io, ie.size)?;
            let n = u32::from_le_bytes(b[0..4].try_into()?) as usize;
            let mut i = 4;
            for _ in 0..n {
                let layer = u32::from_le_bytes(b[i..i + 4].try_into()?);
                let laser = u32::from_le_bytes(b[i + 4..i + 8].try_into()?);
                let off = u64::from_le_bytes(b[i + 8..i + 16].try_into()?);
                let len = u64::from_le_bytes(b[i + 16..i + 24].try_into()?);
                let ml = u32::from_le_bytes(b[i + 24..i + 28].try_into()?) as usize;
                let meta = b[i + 28..i + 28 + ml].to_vec();
                i += 28 + ml;
                map.insert(
                    (layer, laser),
                    Member {
                        header_offset: 0,
                        data_offset: off,
                        len,
                        known: known_from_index(kind, meta)?,
                    },
                );
            }
        } else {
            for e in &dir {
                let Some(rest) = e.name.strip_prefix("build/lasers/laser_") else {
                    continue;
                };
                let (laser, rest) = rest.split_once("/layer_").ok_or("member name")?;
                let layer = rest.split('.').next().ok_or("member name")?;
                map.insert(
                    (layer.parse()?, laser.parse()?),
                    Member {
                        header_offset: e.header_offset,
                        data_offset: 0,
                        len: e.size,
                        known: Known::Nothing,
                    },
                );
            }
        }
        Ok(MemberSrc {
            file: Arc::new(file),
            kind,
            chunk,
            layers,
            lasers,
            map,
        })
    }
}

impl Src for MemberSrc {
    fn layers(&self) -> u32 {
        self.layers
    }
    fn lasers(&self) -> u32 {
        self.lasers
    }
    fn read(&mut self, layer: u32, laser: u32, want: &[usize]) -> Res<Cols> {
        let m = self
            .map
            .get_mut(&(layer, laser))
            .ok_or_else(|| format!("no member for layer {layer} laser {laser}"))?;
        if m.data_offset == 0 {
            m.data_offset = data_offset(&self.file, m.header_offset)?;
        }
        let s = Slice {
            file: self.file.clone(),
            base: m.data_offset,
            len: m.len,
        };
        read_member(self.kind, &s, &m.known, want, self.chunk)
    }
}

/// Opens whichever format `path` is: a `.lbl` whose first member is HDF5 is V18; otherwise a member archive.
pub fn open(path: &str, use_index: bool) -> Res<Box<dyn Src>> {
    let mut magic = [0u8; 8];
    let f = File::open(path)?;
    read_at(&f, 4096, &mut magic)?;
    if &magic == b"\x89HDF\r\n\x1a\n" {
        Ok(Box::new(HSrc::open(path)?))
    } else {
        Ok(Box::new(MemberSrc::open(path, use_index)?))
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

fn sum_i32(v: &[i32]) -> i64 {
    v.iter().map(|&x| x as i64).sum()
}

fn checksum(c: &Cols) -> i64 {
    let mut s = 0i64;
    for v in c.pos.iter().flatten() {
        s = s.wrapping_add(sum_i32(v));
    }
    if let Some(p) = &c.power {
        s = s.wrapping_add(p.iter().map(|x| x.to_bits() as i64).sum::<i64>());
    }
    if let Some(st) = &c.state {
        s = s.wrapping_add(st.iter().map(|&x| x as i64).sum::<i64>());
    }
    s
}

pub fn read_cmd(a: &Args) -> Res<()> {
    let path = a.text("path").ok_or("--path is required")?;
    let repeat: usize = a.get("repeat", 3);
    let use_index = a.flag("index");
    let t = Instant::now();
    let mut src = open(&path, use_index)?;
    let open_ms = t.elapsed().as_secs_f64() * 1000.0;
    let (layers, lasers) = (src.layers(), src.lasers());
    let tag = json!({"path": path, "index": use_index});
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
                let c = src.read(l, laser, &all)?;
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

    let mid = (layers / 2).max(1);
    let (first, best, (rows, sum)) = runs(repeat, || {
        let c = src.read(mid, 1, &[0])?;
        Ok((c.rows(), checksum(&c)))
    })?;
    println!(
        "{}",
        json!({"what": "R6_one_channel_one_layer", "p": tag, "layer": mid, "first_ms": first, "best_ms": best, "rows": rows, "checksum": sum})
    );

    // R7 and the point cloud read the whole build: one timed pass each (a repeat would only time the operating system's cache)
    let t = Instant::now();
    let (mut bytes, mut sum) = (0u64, 0i64);
    for l in 1..=layers {
        let c = src.read(l, 1, &[0])?;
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
            let c = src.read(l, laser, &[0, 1, 2])?;
            bytes += c.rows() * 4;
            sum = sum.wrapping_add(checksum(&c));
        }
    }
    let s = t.elapsed().as_secs_f64();
    println!(
        "{}",
        json!({"what": "XYZ_point_cloud_scan", "p": tag, "seconds": s, "bytes": bytes, "mb_s": bytes as f64 / 1e6 / s, "checksum": sum})
    );
    Ok(())
}

/// Every channel of every layer of every laser of `--a` equals `--b`'s, value for value.
pub fn verify_cmd(a: &Args) -> Res<()> {
    let pa = a.text("a").ok_or("--a is required")?;
    let pb = a.text("b").ok_or("--b is required")?;
    let mut x = open(&pa, a.flag("index"))?;
    let mut y = open(&pb, a.flag("index"))?;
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
            let (cx, cy) = (x.read(l, laser, &all)?, y.read(l, laser, &all)?);
            if cx != cy {
                return Err(format!("layer {l} laser {laser} differs").into());
            }
            values += cx.rows();
        }
    }
    println!(
        "{}",
        json!({"what": "verify", "a": pa, "b": pb, "equal": true, "values": values})
    );
    Ok(())
}
