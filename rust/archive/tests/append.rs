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

//! Appending to a finished archive and the done state (decision F41): `append_members` leaves every member where it is, the manifest holds whether the archive is final and what it
//! expects, `check_done` reads the whole archive once, and an append that was interrupted is made whole by `recover_append`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_archive::{
    append_members, recover_append, AppendOptions, ExpectedMember, FileArchive, GrowingArchive,
    LblHeader, Manifest, MemberSource, Recovery, CONTAINER_VERSION,
};
use build_log_model::ErrorKind;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-archive-append-{}-{}",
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

const DATA: &str = "build/data.bin";
const MACHINE_CONFIG: &str = "machine_configuration/machine_config.h5";

fn kind<T>(result: Result<T, build_log_model::Error>) -> ErrorKind {
    result.err().expect("an error").kind().clone()
}

fn read(archive: &FileArchive, name: &str) -> Vec<u8> {
    let member = archive
        .find(name)
        .unwrap_or_else(|| panic!("{name} is a member"));
    archive.read_member(member, 1 << 30).unwrap()
}

/// A growing archive with the build's data and a machine configuration, not finished.
fn growing(dir: &TempDir) -> (PathBuf, GrowingArchive) {
    let path = dir.path("build.lbl");
    let mut archive =
        GrowingArchive::create(&path, &LblHeader::new(CONTAINER_VERSION, 18)).unwrap();
    archive.append(DATA, &filler(1, 200_000)).unwrap();
    archive.append(MACHINE_CONFIG, &filler(2, 5_000)).unwrap();
    (path, archive)
}

/// A finished archive with the build's data and a machine configuration, expecting an image folder and a log, and not final.
fn finished(dir: &TempDir) -> PathBuf {
    let (path, archive) = growing(dir);
    let mut manifest = Manifest::new(CONTAINER_VERSION);
    manifest.machine_config = Some(MACHINE_CONFIG.into());
    manifest.schema_version = Some(18);
    manifest.final_state = Some(false);
    manifest.expected = vec![
        ExpectedMember::present("images/"),
        ExpectedMember::present("logs/capture.log"),
    ];
    archive.finish(&manifest).unwrap();
    path
}

#[test]
fn appending_adds_members_and_leaves_everything_else_where_it_was() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let before = fs::read(&path).unwrap();
    let (data_before, config_before) = {
        let a = FileArchive::open_path(&path).unwrap();
        (read(&a, DATA), read(&a, MACHINE_CONFIG))
    };

    let image = filler(3, 70_000);
    let report = append_members(
        &path,
        &AppendOptions::new()
            .with_member(
                "images/camera_1/layer_00001/pre.png",
                MemberSource::Bytes(image.clone()),
            )
            .with_member(
                "logs/capture.log",
                MemberSource::Bytes(b"started\n".to_vec()),
            ),
    )
    .unwrap();
    assert_eq!(report.members_added, 2);
    assert!(!report.is_final);
    assert!(report.dead_bytes > 0);

    // everything that was in the file is byte for byte where it was: only the end grew
    let after = fs::read(&path).unwrap();
    assert_eq!(&after[..before.len()], &before[..]);
    assert!(after.len() > before.len());
    assert_eq!(report.archive_len, after.len() as u64);

    let a = FileArchive::open_path(&path).unwrap();
    assert_eq!(read(&a, DATA), data_before);
    assert_eq!(read(&a, MACHINE_CONFIG), config_before);
    assert_eq!(read(&a, "images/camera_1/layer_00001/pre.png"), image);
    assert_eq!(read(&a, "logs/capture.log"), b"started\n");
    let manifest = a.manifest();
    assert_eq!(manifest.final_state, Some(false));
    assert_eq!(manifest.schema_version, Some(18));
    assert!(manifest
        .attachments
        .contains(&"images/camera_1/layer_00001/pre.png".to_string()));
    assert_eq!(manifest.machine_config.as_deref(), Some(MACHINE_CONFIG));
    // the member names are the directory's: the old manifest is not a second member
    assert_eq!(
        a.members()
            .iter()
            .filter(|m| m.name == "lbl-manifest.json")
            .count(),
        1
    );
    for member in a.members() {
        a.verify(member).unwrap();
    }
    // no note is left behind
    assert!(!dir.path("build.lbl.append").exists());
}

#[test]
fn an_archive_can_be_appended_to_many_times_until_it_is_final_and_a_final_archive_takes_no_more() {
    let dir = TempDir::new();
    let path = finished(&dir);
    for i in 0..3 {
        append_members(
            &path,
            &AppendOptions::new().with_member(
                format!("images/camera_1/layer_{i:05}/pre.png"),
                MemberSource::Bytes(filler(10 + i, 3_000)),
            ),
        )
        .unwrap();
    }
    // the last call adds a member and says it is the last
    let report = append_members(
        &path,
        &AppendOptions::new()
            .with_member("logs/capture.log", MemberSource::Bytes(b"x".to_vec()))
            .with_final(true),
    )
    .unwrap();
    assert!(report.is_final);
    let a = FileArchive::open_path(&path).unwrap();
    assert_eq!(a.manifest().final_state, Some(true));
    assert_eq!(
        a.members().len(),
        2 + 2 + 3 + 1 + 1,
        "mimetype, header, data, config, 3 images, the log, the manifest"
    );
    drop(a);

    let error = kind(append_members(
        &path,
        &AppendOptions::new().with_member("late.bin", MemberSource::Bytes(vec![1])),
    ));
    assert!(
        matches!(&error, ErrorKind::ValidationError { violations } if violations[0].to_string().contains("final")),
        "{error:?}"
    );
}

#[test]
fn saying_only_that_the_archive_is_final_changes_the_manifest_and_nothing_else() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let report = append_members(&path, &AppendOptions::new().with_final(true)).unwrap();
    assert_eq!(report.members_added, 0);
    let a = FileArchive::open_path(&path).unwrap();
    assert_eq!(a.manifest().final_state, Some(true));
    assert_eq!(
        a.members().len(),
        5,
        "mimetype, header, data, config, manifest"
    );
}

#[test]
fn a_member_is_never_replaced_and_reserved_and_bad_names_are_refused() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let before = fs::read(&path).unwrap();
    for name in [
        DATA,
        MACHINE_CONFIG,
        "mimetype",
        "lbl-header.json",
        "lbl-manifest.json",
        "../x",
        "/x",
        "a\\b",
        "",
    ] {
        let result = append_members(
            &path,
            &AppendOptions::new().with_member(name, MemberSource::Bytes(vec![1])),
        );
        assert!(
            matches!(kind(result), ErrorKind::ValidationError { .. }),
            "{name:?}"
        );
    }
    let twice = append_members(
        &path,
        &AppendOptions::new()
            .with_member("a.bin", MemberSource::Bytes(vec![1]))
            .with_member("a.bin", MemberSource::Bytes(vec![2])),
    );
    assert!(matches!(kind(twice), ErrorKind::ValidationError { .. }));
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "a refused append changes nothing"
    );
    assert!(!dir.path("build.lbl.append").exists());
}

#[test]
fn an_append_that_fails_puts_the_file_back() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let before = fs::read(&path).unwrap();
    let result = append_members(
        &path,
        &AppendOptions::new()
            .with_member("a.bin", MemberSource::Bytes(vec![1; 10_000]))
            .with_member("b.bin", MemberSource::File(dir.path("not-there.bin"))),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!dir.path("build.lbl.append").exists());
    FileArchive::open_path(&path).unwrap();
}

#[test]
fn a_member_copied_in_from_a_file_reads_back() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let source = dir.path("frame.png");
    let image = filler(5, 120_000);
    fs::write(&source, &image).unwrap();
    append_members(
        &path,
        &AppendOptions::new().with_member("images/frame.png", MemberSource::File(source)),
    )
    .unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    assert_eq!(read(&a, "images/frame.png"), image);
    a.verify(a.find("images/frame.png").unwrap()).unwrap();
}

#[test]
fn the_done_check_needs_final_intact_members_and_every_expected_member_present_or_skipped() {
    let dir = TempDir::new();
    let path = finished(&dir);

    // not final, and two expected members are missing
    let report = FileArchive::open_path(&path).unwrap().check_done().unwrap();
    assert_eq!(report.final_state, Some(false));
    assert_eq!(report.missing, ["images/", "logs/capture.log"]);
    assert!(report.damaged.is_empty());
    assert!(!report.is_done());

    // the folder is satisfied by any member under it; the log is skipped, with the reason
    append_members(
        &path,
        &AppendOptions::new()
            .with_member(
                "images/camera_1/layer_00001/pre.png",
                MemberSource::Bytes(vec![7; 100]),
            )
            .skip_member("logs/capture.log", "the log was larger than the cap")
            .with_final(true),
    )
    .unwrap();
    let report = FileArchive::open_path(&path).unwrap().check_done().unwrap();
    assert!(report.missing.is_empty(), "{report:?}");
    assert_eq!(
        report.skipped,
        [(
            "logs/capture.log".to_string(),
            "the log was larger than the cap".to_string()
        )]
    );
    assert_eq!(report.members_checked, 6);
    assert!(report.is_done(), "{report:?}");

    // a member whose bytes changed is damaged, and the archive is not done
    let a = FileArchive::open_path(&path).unwrap();
    let at = a
        .find("images/camera_1/layer_00001/pre.png")
        .unwrap()
        .data_offset as usize;
    drop(a);
    let mut bytes = fs::read(&path).unwrap();
    bytes[at + 5] ^= 0xFF;
    fs::write(&path, &bytes).unwrap();
    let report = FileArchive::open_path(&path).unwrap().check_done().unwrap();
    assert_eq!(report.damaged, ["images/camera_1/layer_00001/pre.png"]);
    assert!(!report.is_done());
}

#[test]
fn a_skipped_expectation_can_become_present_when_the_member_arrives_later() {
    let dir = TempDir::new();
    let path = finished(&dir);
    append_members(
        &path,
        &AppendOptions::new().skip_member("logs/capture.log", "not ready"),
    )
    .unwrap();
    append_members(
        &path,
        &AppendOptions::new()
            .with_member("logs/capture.log", MemberSource::Bytes(b"x".to_vec()))
            .expect_member("logs/capture.log")
            .expect_member("images/")
            .with_member("images/a/layer_00001/pre.png", MemberSource::Bytes(vec![1]))
            .with_final(true),
    )
    .unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    assert!(a
        .manifest()
        .expected
        .contains(&ExpectedMember::present("logs/capture.log")));
    assert_eq!(a.manifest().expected.len(), 2);
    assert!(a.check_done().unwrap().is_done());
}

#[test]
fn an_append_that_was_cut_short_is_refused_everywhere_and_rolled_back_by_recovery() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let before = fs::read(&path).unwrap();

    // what an interrupted append leaves: the note, and a tail that is members and no end records
    fs::write(
        dir.path("build.lbl.append"),
        format!("{{\"valid_len\": {}}}\n", before.len()),
    )
    .unwrap();
    let mut cut = before.clone();
    cut.extend(vec![0xAB; 900_000]);
    fs::write(&path, &cut).unwrap();

    let opened = FileArchive::open_path(&path);
    assert!(
        matches!(kind(opened), ErrorKind::Unsealed { detail } if detail.contains("recover_append"))
    );
    // a second append would build on bytes that are not the archive's, so it refuses
    assert!(matches!(
        kind(append_members(&path, &AppendOptions::new())),
        ErrorKind::ValidationError { .. }
    ));

    assert_eq!(recover_append(&path).unwrap(), Recovery::RolledBack);
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!dir.path("build.lbl.append").exists());
    FileArchive::open_path(&path).unwrap();
    assert_eq!(recover_append(&path).unwrap(), Recovery::NothingToRecover);
}

#[test]
fn recovery_finds_an_append_that_had_finished_and_only_lost_its_note() {
    let dir = TempDir::new();
    let path = finished(&dir);
    let before_len = fs::metadata(&path).unwrap().len();
    append_members(
        &path,
        &AppendOptions::new().with_member("a.bin", MemberSource::Bytes(vec![1; 5_000])),
    )
    .unwrap();
    let after = fs::read(&path).unwrap();
    fs::write(
        dir.path("build.lbl.append"),
        format!("{{\"valid_len\": {before_len}}}\n"),
    )
    .unwrap();
    assert_eq!(recover_append(&path).unwrap(), Recovery::Finished);
    assert_eq!(fs::read(&path).unwrap(), after, "a finished append is kept");
    let a = FileArchive::open_path(&path).unwrap();
    assert!(a.find("a.bin").is_some());
}

#[test]
fn an_archive_with_zip64_fields_is_appended_to_and_reads_back() {
    let dir = TempDir::new();
    let path = finished(&dir);
    append_members(
        &path,
        &AppendOptions::new()
            .with_zip64(true)
            .with_member("a.bin", MemberSource::Bytes(filler(4, 9_000)))
            .with_member("images/a.png", MemberSource::Bytes(filler(5, 100)))
            .skip_member("logs/capture.log", "none was written"),
    )
    .unwrap();
    append_members(&path, &AppendOptions::new().with_final(true)).unwrap();
    let a = FileArchive::open_path(&path).unwrap();
    assert_eq!(read(&a, "a.bin"), filler(4, 9_000));
    assert!(a.check_done().unwrap().is_done());
}

#[test]
fn a_growing_file_and_a_file_that_is_not_an_archive_cannot_be_appended_to() {
    let dir = TempDir::new();
    let (path, archive) = growing(&dir);
    drop(archive);
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        kind(append_members(&path, &AppendOptions::new())),
        ErrorKind::ValidationError { .. }
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(append_members(&dir.path("missing.lbl"), &AppendOptions::new()).is_err());
}

#[test]
fn a_note_makes_the_archive_unusable_until_it_is_recovered_whatever_the_file_looks_like() {
    // the append died before it wrote a byte: the file is the old archive, which parses, and only the note says it is not to be used
    let dir = TempDir::new();
    let path = finished(&dir);
    let len = fs::metadata(&path).unwrap().len();
    fs::write(
        dir.path("build.lbl.append"),
        format!("{{\"valid_len\": {len}}}\n"),
    )
    .unwrap();
    assert!(
        matches!(kind(FileArchive::open_path(&path)), ErrorKind::Unsealed { detail } if detail.contains("recover_append"))
    );
    assert_eq!(recover_append(&path).unwrap(), Recovery::NothingToRecover);
    FileArchive::open_path(&path).unwrap();

    // the append wrote its end records and died before it removed the note: the new archive parses, and the note still stands
    let before_len = fs::metadata(&path).unwrap().len();
    append_members(
        &path,
        &AppendOptions::new().with_member("a.bin", MemberSource::Bytes(vec![1; 5_000])),
    )
    .unwrap();
    fs::write(
        dir.path("build.lbl.append"),
        format!("{{\"valid_len\": {before_len}}}\n"),
    )
    .unwrap();
    assert!(
        matches!(kind(FileArchive::open_path(&path)), ErrorKind::Unsealed { detail } if detail.contains("recover_append"))
    );

    // a torn end record reads as damage on its own; with the note it says what to do
    let dir2 = TempDir::new();
    let path2 = finished(&dir2);
    let good = fs::read(&path2).unwrap();
    fs::write(
        dir2.path("build.lbl.append"),
        format!("{{\"valid_len\": {}}}\n", good.len()),
    )
    .unwrap();
    let mut torn = good.clone();
    torn.truncate(good.len() - 10);
    torn.extend(vec![0xCD; 40]);
    fs::write(&path2, &torn).unwrap();
    assert!(
        matches!(kind(FileArchive::open_path(&path2)), ErrorKind::Unsealed { detail } if detail.contains("recover_append"))
    );
}

#[test]
fn a_skipped_attachment_needs_a_reason() {
    let dir = TempDir::new();
    let path = finished(&dir);
    // an empty or blank reason is refused, and the file is left as it was
    let before = fs::read(&path).unwrap();
    for reason in ["", "   "] {
        assert!(matches!(
            kind(append_members(
                &path,
                &AppendOptions::new().skip_member("logs/capture.log", reason)
            )),
            ErrorKind::ValidationError { .. }
        ));
    }
    assert_eq!(fs::read(&path).unwrap(), before);
}
