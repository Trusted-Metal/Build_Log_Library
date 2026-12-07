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

//! The archive layer on files: a finished archive read back by range, what a file that is not a finished archive looks like, an archive without a header, damage, and what the open file guards.
//!
//! The archives here are written with `GrowingArchive` and hold bytes: the archive layer treats every member as bytes, and the IO layer's tests write real builds.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use build_log_archive::{
    append_members, AppendOptions, Archive, FileArchive, FileState, GrowingArchive, LblHeader,
    Manifest, ReadAt, Sniff, CONTAINER_VERSION, HEADER_MEMBER, MACHINE_CONFIG_MEMBER,
    MANIFEST_MEMBER, MIMETYPE,
};
use build_log_model::ErrorKind;

// ---------------------------------------------------------------- helpers

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-archive-tests-{}-{}-{label}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("a temporary folder");
        TempDir(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Deterministic filler: the same seed gives the same bytes.
fn filler(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The member that stands for the build's data.
const DATA: &str = "build/data.bin";

/// A finished archive and the bytes of its members.
struct Built {
    path: PathBuf,
    data: Vec<u8>,
    mcf: Vec<u8>,
    log: Vec<u8>,
    image: Vec<u8>,
    archive_len: u64,
}

/// An archive at `dir/name` with the build's data, a machine configuration, a log and an image (copied in from a file), finished with a manifest that names them.
fn build(dir: &TempDir, name: &str, seed: u64, final_state: bool) -> Built {
    let data = filler(seed, 300_000);
    let mcf = filler(seed + 100, 10_000);
    let log = b"2026-11-13 capture started\n".repeat(50);
    let image = filler(seed + 200, 200_000);
    let image_path = dir.path(&format!("{name}.frame.png"));
    fs::write(&image_path, &image).expect("an image");
    let path = dir.path(name);
    let mut archive = GrowingArchive::create(&path, &LblHeader::new(CONTAINER_VERSION, 18))
        .expect("the archive is created");
    archive.append(DATA, &data).unwrap();
    archive.append(MACHINE_CONFIG_MEMBER, &mcf).unwrap();
    archive.append("logs/capture.log", &log).unwrap();
    archive
        .append_file("attachments/frame.png", &image_path)
        .unwrap();
    let mut manifest = Manifest::new(CONTAINER_VERSION);
    manifest.machine_config = Some(MACHINE_CONFIG_MEMBER.into());
    manifest.schema_version = Some(18);
    manifest.attachments = vec!["logs/capture.log".into(), "attachments/frame.png".into()];
    manifest.created_by = Some("a test".into());
    manifest.final_state = Some(final_state);
    let report = archive.finish(&manifest).expect("the archive is finished");
    Built {
        path,
        data,
        mcf,
        log,
        image,
        archive_len: report.archive_len,
    }
}

fn error_kind<T>(result: Result<T, build_log_model::Error>) -> ErrorKind {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.kind().clone(),
    }
}

/// Replaces every `from` in the file at `path` with `to`, of the same length, and says how many there were.
fn replace_all(path: &Path, from: &[u8], to: &[u8]) -> usize {
    assert_eq!(from.len(), to.len());
    let mut bytes = fs::read(path).unwrap();
    let mut count = 0;
    let mut at = 0;
    while at + from.len() <= bytes.len() {
        if &bytes[at..at + from.len()] == from {
            bytes[at..at + from.len()].copy_from_slice(to);
            count += 1;
            at += from.len();
        } else {
            at += 1;
        }
    }
    fs::write(path, bytes).unwrap();
    count
}

// ---------------------------------------------------------------- reading back

#[test]
fn a_finished_archive_reads_back_every_member_byte_for_byte() {
    let dir = TempDir::new("roundtrip");
    let built = build(&dir, "build.lbl", 1, false);
    let archive = FileArchive::open_path(&built.path).expect("the archive opens");
    let names: Vec<&str> = archive.members().iter().map(|m| m.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "mimetype",
            HEADER_MEMBER,
            DATA,
            "machine_config.h5",
            "logs/capture.log",
            "attachments/frame.png",
            MANIFEST_MEMBER
        ]
    );
    let read = |name: &str| {
        archive
            .read_member(archive.find(name).unwrap(), 1 << 30)
            .unwrap()
    };
    assert_eq!(read("mimetype"), MIMETYPE.as_bytes());
    assert_eq!(read(DATA), built.data);
    assert_eq!(read("machine_config.h5"), built.mcf);
    assert_eq!(read("logs/capture.log"), built.log);
    assert_eq!(read("attachments/frame.png"), built.image);
    for member in archive.members() {
        archive
            .verify(member)
            .unwrap_or_else(|e| panic!("{}: {e}", member.name));
        assert!(member.stored, "{}", member.name);
    }
    assert_eq!(archive.reader().len().unwrap(), built.archive_len);
}

#[test]
fn mimetype_comes_first_and_every_member_starts_right_after_its_header() {
    let dir = TempDir::new("layout");
    let built = build(&dir, "build.lbl", 2, false);
    let archive = FileArchive::open_path(&built.path).unwrap();
    for member in archive.members() {
        assert_eq!(
            member.data_offset,
            member.header_offset + 30 + member.name.len() as u64,
            "{}: no padding and no extra field",
            member.name
        );
    }
    // `mimetype` is first, so a tool can tell the type from the first bytes: its text is at byte 38
    let head = fs::read(&built.path).unwrap();
    assert_eq!(&head[38..38 + MIMETYPE.len()], MIMETYPE.as_bytes());
}

#[test]
fn the_header_and_the_manifest_say_what_the_archive_is_and_name_its_members() {
    let dir = TempDir::new("manifest");
    let built = build(&dir, "build.lbl", 3, false);
    let archive = FileArchive::open_path(&built.path).unwrap();
    let header = archive.header().expect("every archive that opens has one");
    assert_eq!(
        (header.container_version, header.file_version),
        (CONTAINER_VERSION, 18)
    );
    assert!(header
        .created_utc
        .as_deref()
        .is_some_and(|t| t.ends_with('Z') && t.len() == 20));
    let manifest: &Manifest = archive.manifest();
    assert_eq!(manifest.container_version, CONTAINER_VERSION);
    assert_eq!(
        manifest.machine_config.as_deref(),
        Some(MACHINE_CONFIG_MEMBER)
    );
    assert_eq!(manifest.schema_version, Some(18));
    assert_eq!(
        manifest.attachments,
        ["logs/capture.log", "attachments/frame.png"]
    );
    assert_eq!(manifest.created_by.as_deref(), Some("a test"));
    assert_eq!(manifest.final_state, Some(false));
    assert_eq!(
        archive.machine_config().map(|m| m.name.as_str()),
        Some("machine_config.h5")
    );
}

#[test]
fn a_range_read_stops_at_the_end_of_the_member_and_refuses_to_start_past_it() {
    let dir = TempDir::new("ranges");
    let built = build(&dir, "build.lbl", 6, false);
    let archive = FileArchive::open_path(&built.path).unwrap();
    let data = archive.find(DATA).unwrap().clone();
    let mut buf = vec![0u8; 100];
    assert_eq!(archive.read_member_at(&data, 10, &mut buf).unwrap(), 100);
    assert_eq!(buf, built.data[10..110]);
    // asking for more than is left gives what is left, and at the end, nothing
    assert_eq!(
        archive
            .read_member_at(&data, data.size - 40, &mut buf)
            .unwrap(),
        40
    );
    assert_eq!(
        archive.read_member_at(&data, data.size, &mut buf).unwrap(),
        0
    );
    let kind = error_kind(archive.read_member_at(&data, data.size + 1, &mut buf));
    assert!(matches!(kind, ErrorKind::InvalidIndex { .. }), "{kind:?}");
    // a member is not read whole past the budget the caller set
    let kind = error_kind(archive.read_member(&data, 1000));
    assert!(
        matches!(
            kind,
            ErrorKind::BudgetExceeded {
                limit_bytes: 1000,
                ..
            }
        ),
        "{kind:?}"
    );
}

#[test]
fn many_threads_reading_ranges_of_one_archive_do_not_disturb_each_other() {
    let dir = TempDir::new("threads");
    let built = build(&dir, "build.lbl", 7, false);
    let archive = Arc::new(FileArchive::open_path(&built.path).unwrap());
    let expected = Arc::new(built.data);
    let threads: Vec<_> = (0..8u64)
        .map(|t| {
            let (archive, expected) = (Arc::clone(&archive), Arc::clone(&expected));
            std::thread::spawn(move || {
                let data = archive.find(DATA).unwrap().clone();
                for i in 0..200u64 {
                    let at = (t * 7919 + i * 104_729) % (data.size - 512);
                    let mut buf = vec![0u8; 512];
                    assert_eq!(archive.read_member_at(&data, at, &mut buf).unwrap(), 512);
                    assert_eq!(buf, expected[at as usize..at as usize + 512]);
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("a reader thread");
    }
}

// ---------------------------------------------------------------- files that are not finished archives

#[test]
fn a_growing_file_is_not_finished_and_other_files_are_not_archives() {
    let dir = TempDir::new("not-archives");
    let growing = dir.path("growing.lbl");
    let mut archive =
        GrowingArchive::create(&growing, &LblHeader::new(CONTAINER_VERSION, 18)).unwrap();
    archive.append(DATA, &filler(8, 5_000)).unwrap();
    drop(archive);
    let kind = error_kind(FileArchive::open_path(&growing));
    assert!(matches!(kind, ErrorKind::Unsealed { .. }), "{kind:?}");
    assert_eq!(
        Sniff::of(&fs::File::open(&growing).unwrap()).unwrap(),
        Sniff::Archive
    );

    let bare = dir.path("bare.h5");
    let mut hdf5 = vec![0x89, b'H', b'D', b'F', b'\r', b'\n', 0x1a, b'\n'];
    hdf5.extend_from_slice(&filler(9, 5_000));
    fs::write(&bare, &hdf5).unwrap();
    assert_eq!(
        Sniff::of(&fs::File::open(&bare).unwrap()).unwrap(),
        Sniff::Hdf5
    );
    assert!(matches!(
        error_kind(FileArchive::open_path(&bare)),
        ErrorKind::Corrupt { .. }
    ));

    let junk = dir.path("junk.lbl");
    fs::write(&junk, filler(10, 9_000)).unwrap();
    assert_eq!(
        Sniff::of(&fs::File::open(&junk).unwrap()).unwrap(),
        Sniff::Unknown
    );
    assert!(matches!(
        error_kind(FileArchive::open_path(&junk)),
        ErrorKind::Corrupt { .. }
    ));

    let missing = dir.path("missing.lbl");
    assert!(matches!(
        error_kind(FileArchive::open_path(&missing)),
        ErrorKind::IoError { .. }
    ));
}

#[test]
fn an_archive_without_a_header_is_of_container_version_1_and_is_not_read() {
    let dir = TempDir::new("no-header");
    let built = build(&dir, "build.lbl", 11, false);
    // the same archive with its header under another name, in the local header and in the directory: a ZIP file that reads, with no `lbl-header.json`
    assert_eq!(
        replace_all(&built.path, HEADER_MEMBER.as_bytes(), b"old-header.json"),
        2
    );
    for kind in [
        error_kind(FileArchive::open_path(&built.path)),
        error_kind(Archive::open(fs::read(&built.path).unwrap())),
        error_kind(append_members(&built.path, &AppendOptions::new())),
    ] {
        assert!(
            matches!(&kind, ErrorKind::UnsupportedInVersion { feature, .. } if feature.contains("container version 1") && feature.contains("no longer")),
            "{kind:?}"
        );
    }
}

// ---------------------------------------------------------------- damage

fn flip(path: &Path, at: u64) {
    let mut bytes = fs::read(path).unwrap();
    bytes[at as usize] ^= 0xFF;
    fs::write(path, bytes).unwrap();
}

#[test]
fn a_damaged_member_fails_its_own_check_and_no_other() {
    let dir = TempDir::new("damage");
    let built = build(&dir, "build.lbl", 19, false);
    let (mcf_at, data_at) = {
        let a = FileArchive::open_path(&built.path).unwrap();
        (
            a.machine_config().unwrap().data_offset + 5,
            a.find(DATA).unwrap().data_offset + 5_000,
        )
    };
    flip(&built.path, mcf_at);
    let archive =
        FileArchive::open_path(&built.path).expect("the directory is intact, so the archive opens");
    for member in archive.members() {
        let result = archive.verify(member);
        if member.name == "machine_config.h5" {
            assert!(matches!(error_kind(result), ErrorKind::Corrupt { .. }));
        } else {
            result.unwrap_or_else(|e| panic!("{}: {e}", member.name));
        }
    }
    drop(archive);
    flip(&built.path, data_at);
    let archive = FileArchive::open_path(&built.path).unwrap();
    assert!(matches!(
        error_kind(archive.verify(archive.find(DATA).unwrap())),
        ErrorKind::Corrupt { .. }
    ));
    let report = archive.check_done().unwrap();
    assert_eq!(report.damaged, [DATA, "machine_config.h5"]);
}

#[test]
fn a_damaged_directory_is_corrupt_and_a_zip_that_is_not_an_lbl_is_refused() {
    let dir = TempDir::new("directory");
    let built = build(&dir, "build.lbl", 20, false);
    let path = &built.path;
    let original = fs::read(path).unwrap();
    let (manifest, data_entry_at) = {
        let a = FileArchive::open_path(path).unwrap();
        let manifest = a.find(MANIFEST_MEMBER).unwrap().clone();
        // the directory starts right after the manifest; its third entry is the build's data
        let directory_at = manifest.data_end() as usize;
        let entries: Vec<usize> = (directory_at..original.len() - 4)
            .filter(|&i| original[i..i + 4] == [0x50, 0x4B, 0x01, 0x02])
            .collect();
        (manifest, entries[2])
    };
    let restore = || fs::write(path, &original).unwrap();

    // the signature of the first entry of the central directory
    flip(path, manifest.data_end());
    assert!(matches!(
        error_kind(FileArchive::open_path(path)),
        ErrorKind::Corrupt { .. }
    ));
    restore();

    // `mimetype` that says another type
    let mut other = original.clone();
    other[38..38 + MIMETYPE.len()].copy_from_slice(b"application/vnd.xyz+zip");
    fs::write(path, &other).unwrap();
    let kind = error_kind(FileArchive::open_path(path));
    assert!(
        matches!(&kind, ErrorKind::Corrupt { detail } if detail.contains("not an .lbl")),
        "{kind:?}"
    );
    restore();

    // a manifest, or a header, of a newer format of the archive
    for member in [MANIFEST_MEMBER, HEADER_MEMBER] {
        let entry = FileArchive::open_path(path)
            .unwrap()
            .find(member)
            .unwrap()
            .clone();
        let json = String::from_utf8_lossy(
            &original[entry.data_offset as usize..entry.data_end() as usize],
        )
        .into_owned();
        let key = "\"lbl_container_version\": 2";
        let at = entry.data_offset as usize + json.find(key).expect(member) + key.len() - 1;
        let mut newer = original.clone();
        newer[at] = b'3';
        fs::write(path, &newer).unwrap();
        let kind = error_kind(FileArchive::open_path(path));
        assert!(
            matches!(kind, ErrorKind::UnsupportedInVersion { .. }),
            "{member}: {kind:?}"
        );
        // a header and a manifest that disagree
        newer[at] = b'1';
        fs::write(path, &newer).unwrap();
        let kind = error_kind(FileArchive::open_path(path));
        assert!(
            matches!(kind, ErrorKind::Corrupt { .. }),
            "{member}: {kind:?}"
        );
        restore();
    }

    // a finished archive ends with its manifest
    assert_eq!(
        replace_all(path, MANIFEST_MEMBER.as_bytes(), b"old-manifest.json"),
        2
    );
    let kind = error_kind(FileArchive::open_path(path));
    assert!(
        matches!(&kind, ErrorKind::Corrupt { detail } if detail.contains(MANIFEST_MEMBER)),
        "{kind:?}"
    );
    restore();

    // a compressed member is listed, and cannot be read by range
    let mut compressed = original.clone();
    compressed[data_entry_at + 10] = 8;
    fs::write(path, &compressed).unwrap();
    let archive = FileArchive::open_path(path).unwrap();
    let data = archive.find(DATA).unwrap();
    assert!(!data.stored);
    let kind = error_kind(archive.read_member(data, 1 << 30));
    assert!(
        matches!(kind, ErrorKind::UnsupportedInVersion { .. }),
        "{kind:?}"
    );
    drop(archive);

    // and the untouched archive still opens
    restore();
    FileArchive::open_path(path).unwrap();
}

// ---------------------------------------------------------------- what the open file guards

#[test]
fn an_open_archive_reports_unchanged_and_then_superseded_when_a_new_version_takes_its_place() {
    let dir = TempDir::new("superseded");
    let built = build(&dir, "build.lbl", 25, false);
    let archive = FileArchive::open_path(&built.path).unwrap();
    assert_eq!(archive.check(), FileState::Unchanged);

    let next = build(&dir, "next.lbl", 26, false);
    fs::rename(&next.path, &built.path)
        .expect("a new version replaces the file, even while a reader has it open");
    assert_eq!(archive.check(), FileState::Superseded);
    // the open archive still reads the version it opened, consistently
    assert_eq!(
        archive
            .read_member(archive.find(DATA).unwrap(), 1 << 30)
            .unwrap(),
        built.data
    );
    for member in archive.members() {
        archive.verify(member).unwrap();
    }
}

#[test]
fn an_open_archive_reports_removed_when_its_file_is_deleted_and_still_reads() {
    let dir = TempDir::new("removed");
    let built = build(&dir, "build.lbl", 27, false);
    let archive = FileArchive::open_path(&built.path).unwrap();
    fs::remove_file(&built.path).expect("a file can be deleted while a reader has it open");
    assert_eq!(archive.check(), FileState::Removed);
    assert_eq!(
        archive
            .read_member(archive.find(DATA).unwrap(), 1 << 30)
            .unwrap(),
        built.data
    );
}

#[cfg(windows)]
#[test]
fn on_windows_an_open_archive_keeps_writers_out_and_a_writer_keeps_the_archive_from_opening() {
    let dir = TempDir::new("sharing");
    let built = build(&dir, "build.lbl", 28, false);
    let path = &built.path;
    {
        let _archive = FileArchive::open_path(path).unwrap();
        // nobody can change the file under it
        assert!(
            fs::OpenOptions::new().write(true).open(path).is_err(),
            "a writer is refused while the archive is open"
        );
        // an append, which writes, is refused too, with an error that says to try again
        let appending = error_kind(append_members(path, &AppendOptions::new()));
        assert!(
            matches!(
                appending,
                ErrorKind::IoError {
                    transient: true,
                    ..
                }
            ),
            "{appending:?}"
        );
        // readers are not excluded
        FileArchive::open_path(path).expect("a second reader");
    }
    let writer = fs::OpenOptions::new().write(true).open(path).unwrap();
    let kind = error_kind(FileArchive::open_path(path));
    assert!(
        matches!(
            &kind,
            ErrorKind::IoError {
                transient: true,
                ..
            }
        ),
        "{kind:?}"
    );
    drop(writer);
    FileArchive::open_path(path).expect("it opens once the writer is gone");
}

#[cfg(unix)]
#[test]
fn on_unix_a_change_in_place_under_an_open_archive_is_reported_modified() {
    use std::io::{Seek, SeekFrom, Write};
    let dir = TempDir::new("modified");
    let built = build(&dir, "build.lbl", 29, false);
    let archive = FileArchive::open_path(&built.path).unwrap();
    assert_eq!(archive.check(), FileState::Unchanged);
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .open(&built.path)
        .unwrap();
    writer.seek(SeekFrom::End(0)).unwrap();
    writer.write_all(b"more").unwrap();
    writer.sync_all().unwrap();
    assert_eq!(archive.check(), FileState::Modified);
}

/// A reader over the bytes of an archive that says it was modified once `changed_after` reads were made (or at once, with 0): the way a file changed in place under an open handle looks to
/// the archive layer, on a system where that can be made to happen in a test.
struct Changing {
    bytes: Vec<u8>,
    reads: std::sync::atomic::AtomicUsize,
    changed_after: usize,
}

impl ReadAt for Changing {
    fn len(&self) -> std::io::Result<u64> {
        Ok(self.bytes.len() as u64)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.bytes.as_slice().read_at(offset, buf)
    }

    fn is_modified(&self) -> bool {
        self.reads.load(Ordering::SeqCst) >= self.changed_after
    }
}

#[test]
fn the_done_check_is_not_a_report_when_the_file_changed_before_or_while_it_was_read() {
    let dir = TempDir::new("done_changed");
    let built = build(&dir, "build.lbl", 31, true);
    let bytes = fs::read(&built.path).unwrap();
    let opening = |changed_after| {
        let reader = Changing {
            bytes: bytes.clone(),
            reads: AtomicUsize::new(0),
            changed_after,
        };
        // opening reads some bytes of its own, so the change is counted from then
        let probe = Archive::open(Changing {
            bytes: bytes.clone(),
            reads: AtomicUsize::new(0),
            changed_after: usize::MAX,
        })
        .unwrap();
        let reads_to_open = probe.reader().reads.load(Ordering::SeqCst);
        let reader = Changing {
            changed_after: if changed_after == usize::MAX {
                usize::MAX
            } else {
                reads_to_open + changed_after
            },
            ..reader
        };
        Archive::open(reader).unwrap()
    };

    // never changed: a report, and it says the archive is done
    assert!(opening(usize::MAX).check_done().unwrap().is_done());
    // changed while its members were being read: the verdict mixes two versions, so there is no report
    for after in [0, 1, 3] {
        let error = opening(after).check_done().expect_err("the file changed");
        assert!(
            matches!(error.kind(), ErrorKind::FileChanged { .. }),
            "{after}: {error:?}"
        );
    }
}

#[test]
fn a_memory_archive_cannot_change_and_a_file_that_was_replaced_is_still_verified_as_opened() {
    let dir = TempDir::new("done_unchanged");
    let built = build(&dir, "build.lbl", 32, true);
    // bytes in memory never change
    let in_memory = Archive::open(fs::read(&built.path).unwrap()).unwrap();
    assert!(!in_memory.reader().is_modified());
    assert!(in_memory.check_done().unwrap().is_done());
    // a replaced file is not a change of the bytes that were opened: the report stands, and `check` is what says the path moved on
    let archive = FileArchive::open_path(&built.path).unwrap();
    let next = build(&dir, "next.lbl", 33, false);
    fs::rename(&next.path, &built.path).unwrap();
    assert_eq!(archive.check(), FileState::Superseded);
    assert!(archive.check_done().unwrap().is_done());
}
