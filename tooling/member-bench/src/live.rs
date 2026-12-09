//! The live reader: a second process that reads each layer as soon as it is complete, while the writer is still appending.
//! It walks the growing archive member by member (local headers; there is no central directory yet), and when it reaches a
//! layer record it reads every member the record lists: every channel of each laser and every record of each sensor chunk.
//! It reports how long after the layer ended it saw the record and had the data decoded.

use std::fs::File;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::layout::Res;
use crate::members::{read_member, read_sensor_chunk, Kind, Known, ReadOpts, SensorFilter, Slice};
use crate::record::LayerRecord;
use crate::source::{crcs_to_verify, kind_from_header, END, HEADER, INDEX};
use crate::zip64::{next_member, read_at};
use crate::{now_us, Args, Lat};

fn read_whole(file: &File, off: u64, len: u64) -> Res<Vec<u8>> {
    let mut v = vec![0u8; len as usize];
    read_at(file, off, &mut v)?;
    Ok(v)
}

pub fn run(a: &Args) -> Res<()> {
    let path = std::path::PathBuf::from(a.text("path").ok_or("--path is required")?);
    let verify = a.flag("verify-crc");
    let idle_limit = Duration::from_secs(a.get("idle-s", 120));
    let started = Instant::now();
    let file = loop {
        if let Ok(f) = File::open(&path) {
            break Arc::new(f);
        }
        if started.elapsed() > idle_limit {
            return Err("the archive never appeared".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let all: Vec<usize> = (0..8).collect();
    let (mut seen, mut decoded, mut decode) = (Lat::default(), Lat::default(), Lat::default());
    let (mut layers, mut values, mut records, mut bytes) = (0u64, 0u64, 0u64, 0u64);
    let mut header = Value::Null;
    let mut at = 0u64;
    let mut idle = Instant::now();
    loop {
        let len = file.metadata()?.len();
        let Some(e) = next_member(&file, at, len)? else {
            if idle.elapsed() > idle_limit {
                return Err(
                    format!("no new member for {}s at byte {at}", idle_limit.as_secs()).into(),
                );
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        // the header and a layer record are parsed only once their bytes match the CRC-32 of their local header: the length can be visible before
        // every byte is (Windows), so a mismatch is waited out at the same place, without counting as progress
        let metadata = e.name == HEADER || e.name.starts_with("build/layers/");
        let raw = if metadata {
            let raw = read_whole(&file, e.data_offset, e.size)?;
            if crc32fast::hash(&raw) != e.crc {
                if idle.elapsed() > idle_limit {
                    return Err(format!(
                        "`{}` at byte {at} did not match its CRC-32 for {}s",
                        e.name,
                        idle_limit.as_secs()
                    )
                    .into());
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            raw
        } else {
            Vec::new()
        };
        idle = Instant::now();
        at = e.data_offset + e.size;
        if e.name == HEADER {
            header = serde_json::from_slice(&raw)?;
            continue;
        }
        if e.name == END || e.name == INDEX {
            break;
        }
        if !e.name.starts_with("build/layers/") {
            continue;
        }
        let t_seen = now_us();
        let t = Instant::now();
        let kind = kind_from_header(&header)?;
        let chunk = header["chunk"].as_u64().ok_or("chunk")? as usize;
        let rec: LayerRecord = serde_json::from_slice(&raw)?;
        for l in &rec.lasers {
            let s = Slice {
                file: file.clone(),
                base: l.m.offset,
                len: l.m.size,
            };
            let opts = ReadOpts {
                crcs: crcs_to_verify(
                    verify && matches!(kind, Kind::Pq { .. }),
                    "a laser member",
                    &l.m.crcs,
                )?,
                rows: None,
                prefetch: true,
            };
            values += read_member(kind, &s, &mut Known::Nothing, &all, chunk, &opts)?.rows();
            bytes += l.m.size;
        }
        for c in &rec.sensor_chunks {
            let s = Slice {
                file: file.clone(),
                base: c.m.offset,
                len: c.m.size,
            };
            let crcs = crcs_to_verify(verify, "a sensor chunk", &c.m.crcs)?;
            records += read_sensor_chunk(&s, &mut Known::Nothing, &SensorFilter::default(), crcs)?
                .len() as u64;
            bytes += c.m.size;
        }
        decode.push(t.elapsed());
        seen.0.push(t_seen.saturating_sub(rec.ended_us));
        decoded.0.push(now_us().saturating_sub(rec.ended_us));
        layers += 1;
    }
    println!(
        "{}",
        json!({"what": "live", "path": path.display().to_string(), "verify_crc": verify, "layers": layers, "values": values,
               "sensor_records": records, "member_bytes": bytes,
               "layer_end_to_record_seen": seen.summary(),
               "layer_end_to_data_decoded_by_reader": decoded.summary(),
               "reader_decode_per_layer": decode.summary()})
    );
    Ok(())
}
