//! The live reader: a second process that reads each layer as soon as its member is in the archive, while the writer is still
//! appending. It learns of new members from the writer's sidecar (in production that would be the archive's own growing
//! index), reads every channel of each from the growing file, and reports how long after the layer ended it had the data.

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::layout::Res;
use crate::members::{read_member, Known, Slice};
use crate::{now_us, sidecar_path, Args, Lat};

pub fn run(a: &Args) -> Res<()> {
    let path = std::path::PathBuf::from(a.text("path").ok_or("--path is required")?);
    let side = sidecar_path(&path);
    let started = Instant::now();
    // wait for the writer to start
    let side_file = loop {
        if let Ok(f) = File::open(&side) {
            break f;
        }
        if started.elapsed() > Duration::from_secs(120) {
            return Err("the writer's sidecar never appeared".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut lines = BufReader::new(side_file);
    let mut header = String::new();
    while header.is_empty() {
        lines.read_line(&mut header)?;
        if header.is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let h: Vec<&str> = header.split_whitespace().collect();
    let kind = crate::source::kind_from(h[1], h[2], h[3].parse()?)?;
    let chunk: usize = h[4].parse()?;
    let archive = Arc::new(File::open(&path)?);
    let all: Vec<usize> = (0..8).collect();

    let (mut to_readable, mut to_announced, mut decode) =
        (Lat::default(), Lat::default(), Lat::default());
    let (mut members, mut values) = (0u64, 0u64);
    let mut pos = lines.stream_position()?;
    loop {
        let mut line = String::new();
        let n = lines.read_line(&mut line)?;
        if n == 0 || !line.ends_with('\n') {
            // nothing new yet (or a line half written): wait and read again from where the last whole line ended
            lines.seek(SeekFrom::Start(pos))?;
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        pos += n as u64;
        let line = line.trim();
        if line == "END" {
            break;
        }
        let f: Vec<u64> = line
            .split_whitespace()
            .map(|x| x.parse())
            .collect::<Result<_, _>>()?;
        let (off, len, ended, announced) = (f[2], f[3], f[4], f[5]);
        let t = Instant::now();
        let s = Slice {
            file: archive.clone(),
            base: off,
            len,
        };
        let cols = read_member(kind, &s, &Known::Nothing, &all, chunk)?;
        decode.push(t.elapsed());
        let done = now_us();
        to_readable.0.push(done.saturating_sub(ended));
        to_announced.0.push(announced.saturating_sub(ended));
        members += 1;
        values += cols.rows();
    }
    println!(
        "{}",
        json!({"what": "live", "path": path.display().to_string(), "members": members, "values": values,
               "layer_end_to_member_appended": to_announced.summary(),
               "layer_end_to_data_decoded_by_reader": to_readable.summary(),
               "reader_decode_per_member": decode.summary()})
    );
    Ok(())
}
