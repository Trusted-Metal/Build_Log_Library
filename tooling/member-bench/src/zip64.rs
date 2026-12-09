//! A stored (uncompressed) ZIP64 archive written one member at a time, as each member is complete: local header, data, and
//! the central directory once, at the end. A member is a byte range of the file, so it is read in place. A growing file (no
//! central directory yet) is read by walking the local headers from the start. This is the container shape under test for
//! the redefined V18 (`docs/layouts/v18-members.md`); the library's archive crate would own it in production.

use std::fs::File;
use std::io::Write;

use crate::layout::Res;

/// Reads exactly `buf.len()` bytes at `offset`, without the file's cursor (each reader keeps its own position).
pub fn read_at(file: &File, mut offset: u64, mut buf: &mut [u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(file, buf, offset)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(file, buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "past the end of the file",
            ));
        }
        offset += n as u64;
        buf = &mut buf[n..];
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub crc: u32,
    pub size: u64,
    pub header_offset: u64,
    pub data_offset: u64,
}

pub struct ZipOut {
    file: File,
    pub pos: u64,
    pub entries: Vec<Entry>,
}

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const EOCD64: u32 = 0x0606_4b50;
const LOCATOR: u32 = 0x0706_4b50;
const EOCD: u32 = 0x0605_4b50;
const UTF8: u16 = 0x0800;
const DOS_DATE: u16 = 0x21; // 1980-01-01: the time is not part of what is measured

impl ZipOut {
    pub fn create(path: &std::path::Path) -> Res<ZipOut> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        Ok(ZipOut {
            file,
            pos: 0,
            entries: Vec::new(),
        })
    }

    /// Continues an interrupted file: everything after `keep` is cut off, and `entries` are the members before it.
    pub fn resume(path: &std::path::Path, keep: u64, entries: Vec<Entry>) -> Res<ZipOut> {
        let file = std::fs::OpenOptions::new().write(true).open(path)?;
        file.set_len(keep)?;
        let mut z = ZipOut {
            file,
            pos: keep,
            entries,
        };
        use std::io::Seek;
        z.file.seek(std::io::SeekFrom::Start(keep))?;
        z.pos = keep;
        Ok(z)
    }

    /// Appends one complete member (stored) and returns where its data is. A member under 4 GiB has its sizes in the local
    /// header itself; a larger one in a ZIP64 extra field. `mimetype` goes first with no extra field, so it is at byte 38.
    pub fn add(&mut self, name: &str, data: &[u8]) -> Res<Entry> {
        let crc = crc32fast::hash(data);
        let size = data.len() as u64;
        let big = size >= u32::MAX as u64;
        let mut h = Vec::with_capacity(50 + name.len());
        h.extend(LOCAL.to_le_bytes());
        h.extend(if big { 45u16 } else { 20u16 }.to_le_bytes());
        h.extend(UTF8.to_le_bytes());
        h.extend(0u16.to_le_bytes()); // stored
        h.extend(0u16.to_le_bytes());
        h.extend(DOS_DATE.to_le_bytes());
        h.extend(crc.to_le_bytes());
        let s32 = if big { u32::MAX } else { size as u32 };
        h.extend(s32.to_le_bytes());
        h.extend(s32.to_le_bytes());
        h.extend((name.len() as u16).to_le_bytes());
        h.extend(if big { 20u16 } else { 0u16 }.to_le_bytes());
        h.extend(name.as_bytes());
        if big {
            h.extend(1u16.to_le_bytes());
            h.extend(16u16.to_le_bytes());
            h.extend(size.to_le_bytes());
            h.extend(size.to_le_bytes());
        }
        self.file.write_all(&h)?;
        self.file.write_all(data)?;
        let e = Entry {
            name: name.to_string(),
            crc,
            size,
            header_offset: self.pos,
            data_offset: self.pos + h.len() as u64,
        };
        self.pos = e.data_offset + size;
        self.entries.push(e.clone());
        Ok(e)
    }

    /// Makes what was written so far durable: `sync` is an fsync; otherwise the bytes are only handed to the operating system.
    pub fn flush(&mut self, sync: bool) -> Res<()> {
        self.file.flush()?;
        if sync {
            self.file.sync_data()?;
        }
        Ok(())
    }

    /// Writes the central directory and the end records: from here on any ZIP tool reads the file.
    pub fn finish(mut self) -> Res<u64> {
        let cd_offset = self.pos;
        let mut cd = Vec::new();
        for e in &self.entries {
            cd.extend(CENTRAL.to_le_bytes());
            cd.extend(45u16.to_le_bytes());
            cd.extend(45u16.to_le_bytes());
            cd.extend(UTF8.to_le_bytes());
            cd.extend(0u16.to_le_bytes());
            cd.extend(0u16.to_le_bytes());
            cd.extend(DOS_DATE.to_le_bytes());
            cd.extend(e.crc.to_le_bytes());
            cd.extend(u32::MAX.to_le_bytes());
            cd.extend(u32::MAX.to_le_bytes());
            cd.extend((e.name.len() as u16).to_le_bytes());
            cd.extend(28u16.to_le_bytes());
            cd.extend(0u16.to_le_bytes()); // comment
            cd.extend(0u16.to_le_bytes()); // disk
            cd.extend(0u16.to_le_bytes()); // internal attributes
            cd.extend(0u32.to_le_bytes()); // external attributes
            cd.extend(u32::MAX.to_le_bytes());
            cd.extend(e.name.as_bytes());
            cd.extend(1u16.to_le_bytes());
            cd.extend(24u16.to_le_bytes());
            cd.extend(e.size.to_le_bytes());
            cd.extend(e.size.to_le_bytes());
            cd.extend(e.header_offset.to_le_bytes());
        }
        let n = self.entries.len() as u64;
        let eocd64_offset = cd_offset + cd.len() as u64;
        cd.extend(EOCD64.to_le_bytes());
        cd.extend(44u64.to_le_bytes());
        cd.extend(45u16.to_le_bytes());
        cd.extend(45u16.to_le_bytes());
        cd.extend(0u32.to_le_bytes());
        cd.extend(0u32.to_le_bytes());
        cd.extend(n.to_le_bytes());
        cd.extend(n.to_le_bytes());
        cd.extend((eocd64_offset - cd_offset).to_le_bytes());
        cd.extend(cd_offset.to_le_bytes());
        cd.extend(LOCATOR.to_le_bytes());
        cd.extend(0u32.to_le_bytes());
        cd.extend(eocd64_offset.to_le_bytes());
        cd.extend(1u32.to_le_bytes());
        cd.extend(EOCD.to_le_bytes());
        cd.extend(0u16.to_le_bytes());
        cd.extend(0u16.to_le_bytes());
        cd.extend(0xFFFFu16.to_le_bytes());
        cd.extend(0xFFFFu16.to_le_bytes());
        cd.extend(u32::MAX.to_le_bytes());
        cd.extend(u32::MAX.to_le_bytes());
        cd.extend(0u16.to_le_bytes());
        self.file.write_all(&cd)?;
        self.file.flush()?;
        Ok(self.pos + cd.len() as u64)
    }
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

/// The members of a finished archive, from its central directory. The data offset is **not** in the central directory (it
/// depends on the local header), so it is left 0 here and found with [`data_offset`] when the member is first read.
pub fn read_directory(file: &File) -> Res<Vec<Entry>> {
    let len = file.metadata()?.len();
    let mut tail = [0u8; 42];
    read_at(file, len - 42, &mut tail)?;
    if u32_at(&tail, 20) != EOCD || u32_at(&tail, 0) != LOCATOR {
        return Err("not a finished ZIP64 archive written by this tool".into());
    }
    let eocd64_offset = u64_at(&tail, 8);
    let mut e64 = [0u8; 56];
    read_at(file, eocd64_offset, &mut e64)?;
    if u32_at(&e64, 0) != EOCD64 {
        return Err("no ZIP64 end record".into());
    }
    let count = u64_at(&e64, 32) as usize;
    let cd_size = u64_at(&e64, 40) as usize;
    let cd_offset = u64_at(&e64, 48);
    let mut cd = vec![0u8; cd_size];
    read_at(file, cd_offset, &mut cd)?;
    let mut out = Vec::with_capacity(count);
    let mut i = 0;
    for _ in 0..count {
        if u32_at(&cd, i) != CENTRAL {
            return Err("damaged central directory".into());
        }
        let crc = u32_at(&cd, i + 16);
        let name_len = u16_at(&cd, i + 28) as usize;
        let extra_len = u16_at(&cd, i + 30) as usize;
        let comment_len = u16_at(&cd, i + 32) as usize;
        let name = String::from_utf8_lossy(&cd[i + 46..i + 46 + name_len]).into_owned();
        let x = i + 46 + name_len;
        // our ZIP64 extra field: id, size, uncompressed, compressed, local header offset
        let size = u64_at(&cd, x + 4);
        let header_offset = u64_at(&cd, x + 20);
        out.push(Entry {
            name,
            crc,
            size,
            header_offset,
            data_offset: 0,
        });
        i = x + extra_len + comment_len;
    }
    Ok(out)
}

/// Where a member's data starts: after its local header, whose length is read from the header itself (one small read).
pub fn data_offset(file: &File, header_offset: u64) -> Res<u64> {
    let mut h = [0u8; 30];
    read_at(file, header_offset, &mut h)?;
    if u32_at(&h, 0) != LOCAL {
        return Err("no local header".into());
    }
    Ok(header_offset + 30 + u16_at(&h, 26) as u64 + u16_at(&h, 28) as u64)
}

/// The next complete member of a growing archive, starting at the local header at `at`: `None` if the file does not yet hold
/// a whole member there (the writer is still writing it, or a crash tore it), or if the central directory begins there.
pub fn next_member(file: &File, at: u64, len: u64) -> Res<Option<Entry>> {
    if at + 30 > len {
        return Ok(None);
    }
    let mut h = [0u8; 30];
    read_at(file, at, &mut h)?;
    if u32_at(&h, 0) != LOCAL {
        return Ok(None);
    }
    let crc = u32_at(&h, 14);
    let name_len = u16_at(&h, 26) as u64;
    let extra_len = u16_at(&h, 28) as u64;
    if at + 30 + name_len + extra_len > len {
        return Ok(None);
    }
    let mut ne = vec![0u8; (name_len + extra_len) as usize];
    read_at(file, at + 30, &mut ne)?;
    let name = String::from_utf8_lossy(&ne[..name_len as usize]).into_owned();
    let mut size = u32_at(&h, 22) as u64;
    if size == u32::MAX as u64 && extra_len >= 20 {
        size = u64_at(&ne, name_len as usize + 4);
    }
    let data_offset = at + 30 + name_len + extra_len;
    if data_offset + size > len {
        return Ok(None);
    }
    Ok(Some(Entry {
        name,
        crc,
        size,
        header_offset: at,
        data_offset,
    }))
}
