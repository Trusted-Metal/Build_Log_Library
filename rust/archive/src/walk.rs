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

//! Reading an archive that is still being written, or whose writing was interrupted (container version 2): it has no central directory yet, so its members are found by
//! reading their local headers one after another from the start. A writer appends each member whole (header, then data) and never changes it, so every member that is
//! whole in the file now stays as it is.

use build_log_model::Error;

use crate::member::Member;
use crate::read_at::ReadAt;
use crate::zip::{
    corrupt, io_error, u16_at, u32_at, u64_at, EXTRA_ZIP64, FLAG_ENCRYPTED, SIG_CENTRAL, SIG_LOCAL,
    U32_MAX,
};

/// A local header's fixed part.
const LOCAL_FIXED: u64 = 30;
/// The bit of a local header's flags that says the sizes follow the data (a data descriptor): such a member cannot be walked, and this library never writes one.
const FLAG_DESCRIPTOR: u16 = 0x0008;
/// The length of the ZIP64 extra field a writer of this library puts in a local header (id, length, and two sizes).
const ZIP64_LOCAL_EXTRA: u64 = 20;

/// What follows the last whole member that a [`Walker`] found.
// closed: what can be at the end of the bytes a walk read
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tail {
    /// Nothing yet, or the start of a member that is not whole yet (the writer is writing it, or was interrupted while it did).
    Growing,
    /// The central directory: the archive was finished, and every member is known.
    Finished,
    /// Bytes that are not a local header where one should start: the file is damaged there, or was not written by a writer of this library.
    Unknown,
}

/// The members of an archive found by reading its local headers in order. [`Walker::advance`] reads what is new since the last call, so a reader that follows a growing file
/// reads each header once.
#[derive(Debug, Clone, Default)]
pub struct Walker {
    next: u64,
    members: Vec<Member>,
    tail: Option<Tail>,
}

/// A local header and where its member's data would be, as read at one offset.
struct Local {
    member: Member,
    descriptor: bool,
}

/// Reads the local header at `at` if the file holds a whole one there (`Ok(None)` if it is cut short), and fills in where its data is and how large it is.
fn read_local<R: ReadAt + ?Sized>(reader: &R, at: u64, len: u64) -> Result<Option<Local>, Error> {
    if at + LOCAL_FIXED > len {
        return Ok(None);
    }
    let mut fixed = [0u8; LOCAL_FIXED as usize];
    reader
        .read_exact_at(at, &mut fixed)
        .map_err(|e| io_error(&format!("reading a local header at {at}"), &e))?;
    if u32_at(&fixed, 0) != SIG_LOCAL {
        return Err(corrupt(format!("there is no local header at {at}")));
    }
    let flags = u16_at(&fixed, 6);
    let method = u16_at(&fixed, 8);
    let crc32 = u32_at(&fixed, 14);
    let mut compressed = u64::from(u32_at(&fixed, 18));
    let mut size = u64::from(u32_at(&fixed, 22));
    let name_len = u64::from(u16_at(&fixed, 26));
    let extra_len = u64::from(u16_at(&fixed, 28));
    if at + LOCAL_FIXED + name_len + extra_len > len {
        return Ok(None);
    }
    let mut rest = vec![0u8; (name_len + extra_len) as usize];
    reader
        .read_exact_at(at + LOCAL_FIXED, &mut rest)
        .map_err(|e| io_error(&format!("reading a local header at {at}"), &e))?;
    let name = String::from_utf8_lossy(&rest[..name_len as usize]).into_owned();
    let mut extra = &rest[name_len as usize..];
    while extra.len() >= 4 {
        let id = u16_at(extra, 0);
        let field_len = usize::from(u16_at(extra, 2));
        if 4 + field_len > extra.len() {
            return Err(corrupt(format!(
                "an extra field of `{name}` runs past its local header at {at}"
            )));
        }
        if id == EXTRA_ZIP64 {
            let field = &extra[4..4 + field_len];
            // in a local header the ZIP64 field holds both sizes, uncompressed first, when either is saturated
            if size == U32_MAX || compressed == U32_MAX {
                if field.len() < 16 {
                    return Err(corrupt(format!(
                        "the ZIP64 field of `{name}` at {at} is too short"
                    )));
                }
                size = u64_at(field, 0);
                compressed = u64_at(field, 8);
            }
        }
        extra = &extra[4 + field_len..];
    }
    let data_offset = at + LOCAL_FIXED + name_len + extra_len;
    Ok(Some(Local {
        member: Member {
            name,
            header_offset: at,
            data_offset,
            size,
            compressed_size: compressed,
            crc32,
            stored: method == 0 && flags & FLAG_ENCRYPTED == 0,
        },
        descriptor: flags & FLAG_DESCRIPTOR != 0,
    }))
}

impl Walker {
    /// A walk from the start of the file.
    pub fn new() -> Self {
        Walker::default()
    }

    /// Reads every member that has become whole since the last call, and returns how many there are. It stops at a member that is not whole yet, at the central
    /// directory, or at bytes that are not a local header ([`Walker::tail`] says which); a later call starts again from there.
    pub fn advance<R: ReadAt + ?Sized>(&mut self, reader: &R) -> Result<usize, Error> {
        let len = reader
            .len()
            .map_err(|e| io_error("reading the length of the file", &e))?;
        let before = self.members.len();
        loop {
            if self.next + 4 > len {
                self.tail = Some(Tail::Growing);
                break;
            }
            let mut sig = [0u8; 4];
            reader
                .read_exact_at(self.next, &mut sig)
                .map_err(|e| io_error(&format!("reading at {}", self.next), &e))?;
            match u32_at(&sig, 0) {
                SIG_LOCAL => {}
                SIG_CENTRAL => {
                    self.tail = Some(Tail::Finished);
                    break;
                }
                _ => {
                    self.tail = Some(Tail::Unknown);
                    break;
                }
            }
            let Some(local) = read_local(reader, self.next, len)? else {
                self.tail = Some(Tail::Growing);
                break;
            };
            if local.descriptor {
                return Err(corrupt(format!(
                    "`{}` at {} was written with its sizes after its data: an archive of this library is never written so, and it cannot be walked",
                    local.member.name, self.next
                )));
            }
            if local.member.data_end() > len {
                self.tail = Some(Tail::Growing);
                break;
            }
            self.next = local.member.data_end();
            self.members.push(local.member);
        }
        Ok(self.members.len() - before)
    }

    /// The whole members found so far, in the order of the file.
    pub fn members(&self) -> &[Member] {
        &self.members
    }

    /// Where the next member's local header is expected: the end of the last whole member.
    pub fn position(&self) -> u64 {
        self.next
    }

    /// A walk that starts at `position`, which must be where a member's local header starts (the end of a member found before). A reader of a growing file keeps the members
    /// it has checked and walks the rest again from there later, so a header it read while the writer was still writing it is read again.
    pub fn at(position: u64) -> Self {
        Walker {
            next: position,
            ..Walker::default()
        }
    }

    /// What the last [`Walker::advance`] found after the last whole member (`None` before the first call).
    pub fn tail(&self) -> Option<Tail> {
        self.tail
    }
}

/// Whether the file starts as a growing archive does: `mimetype`, then `lbl-header.json`, both whole.
pub(crate) fn is_growing<R: ReadAt + ?Sized>(reader: &R) -> bool {
    let mut walker = Walker::new();
    // two members are enough to tell; a damaged file is not a growing one
    if walker.advance(reader).is_err() {
        return false;
    }
    let m = walker.members();
    m.len() >= 2
        && m[0].name == crate::archive::MIMETYPE_MEMBER
        && m[1].name == crate::header::HEADER_MEMBER
}

/// The member whose data starts at `data_offset`, if the local header just before it names `name` (`Ok(None)` if it does not, or if there is no such header). This is how a
/// reader checks an offset that the file itself records (in an index, or a layer record), which is only a hint: a copy of the file whose members were removed or appended in another
/// order has other offsets. It costs one small read.
pub fn member_at<R: ReadAt + ?Sized>(
    reader: &R,
    data_offset: u64,
    name: &str,
) -> Result<Option<Member>, Error> {
    let len = reader
        .len()
        .map_err(|e| io_error("reading the length of the file", &e))?;
    let base = LOCAL_FIXED + name.len() as u64;
    // a writer of this library puts no extra field in a local header, or the ZIP64 field alone
    for extra in [0, ZIP64_LOCAL_EXTRA] {
        let Some(at) = data_offset.checked_sub(base + extra) else {
            continue;
        };
        let mut sig = [0u8; 4];
        if at + 4 > len {
            continue;
        }
        reader
            .read_exact_at(at, &mut sig)
            .map_err(|e| io_error(&format!("reading at {at}"), &e))?;
        if u32_at(&sig, 0) != SIG_LOCAL {
            continue;
        }
        if let Some(local) = read_local(reader, at, len)? {
            if local.member.name == name
                && local.member.data_offset == data_offset
                && !local.descriptor
                && local.member.data_end() <= len
            {
                return Ok(Some(local.member));
            }
        }
    }
    Ok(None)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::zip::{local_header, HeaderSpec};

    /// A file with one member at `offset` whose local header carries the ZIP64 field (as a member of 4 GiB or more does), and `len` bytes of it.
    fn zip64_member(offset: u64, len: usize) -> (Vec<u8>, u64) {
        let (header, data_offset) = local_header(&HeaderSpec {
            name: "big.parquet",
            offset,
            size: len as u64,
            crc32: 7,
            force_zip64: true,
            dos_time: 0,
            dos_date: 0,
        });
        let mut file = vec![0u8; offset as usize];
        file.extend_from_slice(&header);
        file.extend(std::iter::repeat_n(1u8, len));
        (file, data_offset)
    }

    #[test]
    fn a_member_with_the_zip64_field_is_walked_and_found_at_its_offset() {
        let (file, data_offset) = zip64_member(0, 100);
        assert_eq!(data_offset, LOCAL_FIXED + 11 + ZIP64_LOCAL_EXTRA);
        let found = member_at(&file, data_offset, "big.parquet")
            .unwrap()
            .unwrap();
        assert_eq!((found.size, found.crc32, found.header_offset), (100, 7, 0));
        let mut walker = Walker::new();
        assert_eq!(walker.advance(&file).unwrap(), 1);
        assert_eq!(walker.members()[0], found);
        // cut short, it is not believed and not walked
        assert_eq!(
            member_at(&file[..file.len() - 1], data_offset, "big.parquet").unwrap(),
            None
        );
        let mut walker = Walker::new();
        assert_eq!(walker.advance(&file[..file.len() - 1].to_vec()).unwrap(), 0);
        assert_eq!(walker.tail(), Some(Tail::Growing));
    }
}
