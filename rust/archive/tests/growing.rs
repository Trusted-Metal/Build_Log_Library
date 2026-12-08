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

//! Container version 2: an archive written as the build runs. Creating, appending and finishing it; following it while it grows; recovering it after an interruption;
//! checking a recorded offset; and appending to it after the end.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use build_log_archive::{
    append_members, member_at, AppendOptions, Archive, ExpectedMember, FileArchive, GrowingArchive,
    LblHeader, Manifest, MemberSource, Tail, Walker, CONTAINER_VERSION, HEADER_MEMBER,
    MANIFEST_MEMBER, MIMETYPE,
};
use build_log_model::ErrorKind;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-growing-tests-{}-{}-{label}",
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

fn header() -> LblHeader {
    let mut h = LblHeader::new(CONTAINER_VERSION, 18);
    h.build_id = Some("build-7".into());
    h
}

fn bytes(seed: u8, len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// A growing archive of `layers` layers, each two data members and a record, written to `path`; returns the members' names and bytes in order.
fn write_layers(archive: &mut GrowingArchive, layers: u32) -> Vec<(String, Vec<u8>)> {
    let mut written = Vec::new();
    for layer in 1..=layers {
        for (name, data) in [
            (
                format!("build/lasers/laser_1/layer_{layer:05}.parquet"),
                bytes(layer as u8, 1000 + layer as usize),
            ),
            (
                format!("build/sensors/chunk_{layer:06}.parquet"),
                bytes(layer as u8 + 100, 300),
            ),
            (
                format!("build/layers/layer_{layer:05}.json"),
                format!("{{\"layer\":{layer}}}").into_bytes(),
            ),
        ] {
            archive.append(&name, &data).unwrap();
            written.push((name, data));
        }
    }
    written
}

fn manifest() -> Manifest {
    let mut m = Manifest::new(CONTAINER_VERSION);
    m.index = Some("build/index.parquet".into());
    m.final_state = Some(false);
    m
}

fn walk(bytes: &[u8]) -> Walker {
    let mut w = Walker::new();
    w.advance(&bytes.to_vec()).unwrap();
    w
}

#[test]
fn a_growing_archive_is_finished_into_one_that_any_reader_opens() {
    let dir = TempDir::new("finish");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    let written = write_layers(&mut archive, 3);
    let report = archive.finish(&manifest()).unwrap();
    assert_eq!(report.archive_len, fs::metadata(&path).unwrap().len());

    let raw = fs::read(&path).unwrap();
    // `mimetype` is first, its data at byte 38 with no extra field, as a sniffer expects
    assert_eq!(&raw[38..38 + MIMETYPE.len()], MIMETYPE.as_bytes());

    let opened = FileArchive::open_path(&path).unwrap();
    let h = opened.header().unwrap();
    assert_eq!(
        (h.container_version, h.file_version, &h.build_id),
        (CONTAINER_VERSION, 18, &header().build_id)
    );
    // the time it was created, filled in by the writer
    assert!(
        h.created_utc.as_deref().is_some_and(|t| t.ends_with('Z')),
        "{h:?}"
    );
    assert_eq!(opened.manifest().container_version, CONTAINER_VERSION);
    assert_eq!(
        opened.manifest().index.as_deref(),
        Some("build/index.parquet")
    );
    let names: Vec<&str> = opened.members().iter().map(|m| m.name.as_str()).collect();
    assert_eq!(&names[..2], ["mimetype", HEADER_MEMBER]);
    assert_eq!(names.last(), Some(&MANIFEST_MEMBER));
    assert_eq!(report.members, names.len());
    for (name, data) in &written {
        let m = opened.find(name).unwrap();
        assert_eq!(&opened.read_member(m, 1 << 20).unwrap(), data);
    }
    let done = opened.check_done().unwrap();
    assert!(done.damaged.is_empty());
    assert_eq!(done.members_checked, names.len());
}

#[test]
fn a_walk_finds_exactly_the_whole_members_of_any_prefix_of_the_file() {
    let dir = TempDir::new("prefix");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    write_layers(&mut archive, 2);
    let members = archive.members().to_vec();
    archive.finish(&manifest()).unwrap();
    let raw = fs::read(&path).unwrap();
    let ends: Vec<u64> = members.iter().map(|m| m.data_end()).collect();
    let last = *ends.last().unwrap() as usize;
    for cut in 0..=last {
        let w = walk(&raw[..cut]);
        let whole = ends.iter().filter(|&&e| e as usize <= cut).count();
        assert_eq!(w.members().len(), whole, "cut at {cut}");
        assert_eq!(w.members(), &members[..whole], "cut at {cut}");
        assert_eq!(w.tail(), Some(Tail::Growing), "cut at {cut}");
    }
    // the finished file: every member, then the manifest, then the directory
    let w = walk(&raw);
    assert_eq!(w.tail(), Some(Tail::Finished));
    assert_eq!(&w.members()[..members.len()], &members[..]);
    assert_eq!(w.members().last().unwrap().name, MANIFEST_MEMBER);
}

#[test]
fn a_walker_follows_a_file_while_it_grows_and_reads_each_header_once() {
    let dir = TempDir::new("follow");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    let mut walker = Walker::new();
    let reader = || fs::File::open(&path).unwrap();
    assert_eq!(walker.advance(&reader()).unwrap(), 2);
    assert_eq!(walker.advance(&reader()).unwrap(), 0);
    archive.append("a", b"one").unwrap();
    archive.append("b", b"two").unwrap();
    assert_eq!(walker.advance(&reader()).unwrap(), 2);
    assert_eq!(walker.members()[3].name, "b");
    assert_eq!(walker.position(), archive.len());
    archive.append("c", b"three").unwrap();
    assert_eq!(walker.advance(&reader()).unwrap(), 1);
    archive.finish(&manifest()).unwrap();
    assert_eq!(walker.advance(&reader()).unwrap(), 1); // the manifest
    assert_eq!(walker.tail(), Some(Tail::Finished));
}

#[test]
fn bytes_that_are_not_a_header_stop_the_walk_and_say_so() {
    let dir = TempDir::new("junk");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    archive.append("a", b"one").unwrap();
    drop(archive);
    let mut raw = fs::read(&path).unwrap();
    raw.extend_from_slice(b"not a header at all");
    let w = walk(&raw);
    assert_eq!(w.members().len(), 3);
    assert_eq!(w.tail(), Some(Tail::Unknown));
}

#[test]
fn recovery_keeps_the_prefix_the_caller_chooses_and_cuts_the_rest() {
    let dir = TempDir::new("recover");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    let written = write_layers(&mut archive, 3);
    drop(archive);
    // a crash in the middle of layer 3's sensor chunk: its laser member is whole, the chunk is not
    let raw = fs::read(&path).unwrap();
    let w = walk(&raw);
    let chunk3 = w
        .members()
        .iter()
        .find(|m| m.name == "build/sensors/chunk_000003.parquet")
        .unwrap()
        .clone();
    fs::write(&path, &raw[..(chunk3.data_offset + 10) as usize]).unwrap();

    let recovered = GrowingArchive::recover(&path, |h, found| {
        assert_eq!(h.build_id, header().build_id);
        // keep up to the last layer record
        Ok(found
            .iter()
            .rposition(|m| m.name.starts_with("build/layers/"))
            .unwrap()
            + 1)
    })
    .unwrap();
    assert_eq!(recovered.found, 2 + 7); // two layers whole, and layer 3's laser member
    let layer3 = &written[6].0;
    let mut archive = recovered.archive;
    assert!(archive.members().iter().all(|m| &m.name != layer3));
    assert_eq!(archive.len(), fs::metadata(&path).unwrap().len());
    assert!(recovered.cut_bytes > 1000);
    // it continues: the members of layer 3 can be written again, and the file finished
    archive.append(layer3, &written[6].1).unwrap();
    archive.append("build/index.parquet", b"index").unwrap();
    archive.finish(&manifest()).unwrap();
    let opened = FileArchive::open_path(&path).unwrap();
    for (name, data) in &written[..6] {
        assert_eq!(
            &opened
                .read_member(opened.find(name).unwrap(), 1 << 20)
                .unwrap(),
            data
        );
    }
    assert!(opened.find("build/sensors/chunk_000003.parquet").is_none());
    assert!(opened.check_done().unwrap().damaged.is_empty());
}

#[test]
fn recovery_refuses_a_finished_file_a_file_with_no_header_and_a_choice_out_of_range() {
    let dir = TempDir::new("recover-refusals");
    let finished = dir.path("f.lbl");
    let mut a = GrowingArchive::create(&finished, &header()).unwrap();
    a.append("a", b"x").unwrap();
    a.finish(&manifest()).unwrap();
    let error = GrowingArchive::recover(&finished, |_, f| Ok(f.len())).unwrap_err();
    assert!(
        matches!(error.kind(), ErrorKind::ValidationError { .. }),
        "{error}"
    );

    let torn = dir.path("t.lbl");
    GrowingArchive::create(&torn, &header()).unwrap();
    let raw = fs::read(&torn).unwrap();
    fs::write(&torn, &raw[..raw.len() - 3]).unwrap(); // the header is not whole
    assert!(GrowingArchive::recover(&torn, |_, f| Ok(f.len())).is_err());

    let fine = dir.path("g.lbl");
    let mut g = GrowingArchive::create(&fine, &header()).unwrap();
    g.append("a", b"x").unwrap();
    drop(g);
    for bad in [0usize, 1, 4] {
        assert!(
            GrowingArchive::recover(&fine, move |_, _| Ok(bad)).is_err(),
            "keep {bad}"
        );
    }
    assert_eq!(
        GrowingArchive::recover(&fine, |_, f| Ok(f.len()))
            .unwrap()
            .cut_bytes,
        0
    );
}

#[test]
fn opening_a_growing_file_as_an_archive_says_that_it_is_still_being_written() {
    let dir = TempDir::new("unsealed");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    archive.append("a", b"one").unwrap();
    let error = Archive::open(fs::read(&path).unwrap()).unwrap_err();
    match error.kind() {
        ErrorKind::Unsealed { detail } => {
            assert!(detail.contains("still being written"), "{detail}")
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_recorded_offset_is_believed_only_when_its_local_header_names_the_member() {
    let dir = TempDir::new("member-at");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    let a = archive.append("build/a.parquet", &bytes(1, 500)).unwrap();
    let b = archive.append("build/b.parquet", &bytes(2, 700)).unwrap();
    drop(archive);
    let raw = fs::read(&path).unwrap();
    assert_eq!(
        member_at(&raw, a.data_offset, "build/a.parquet").unwrap(),
        Some(a.clone())
    );
    assert_eq!(
        member_at(&raw, b.data_offset, "build/b.parquet").unwrap(),
        Some(b.clone())
    );
    // the right offset with another name, another offset, an offset past the end, and a member cut short
    assert_eq!(
        member_at(&raw, a.data_offset, "build/b.parquet").unwrap(),
        None
    );
    assert_eq!(
        member_at(&raw, a.data_offset + 1, "build/a.parquet").unwrap(),
        None
    );
    assert_eq!(member_at(&raw, 1 << 40, "build/a.parquet").unwrap(), None);
    assert_eq!(
        member_at(&raw[..raw.len() - 1], b.data_offset, "build/b.parquet").unwrap(),
        None
    );
    assert_eq!(member_at(&raw, 3, "x").unwrap(), None);
}

#[test]
fn a_member_name_is_checked_and_never_used_twice_and_the_file_is_created_only_once() {
    let dir = TempDir::new("names");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    archive.append("a", b"one").unwrap();
    for bad in ["a", "", "/abs", "x\\y", "../up", "dir/", HEADER_MEMBER] {
        assert!(archive.append(bad, b"x").is_err(), "{bad:?}");
    }
    assert!(GrowingArchive::create(&path, &header()).is_err());
    assert!(GrowingArchive::create(dir.path("v1.lbl"), &LblHeader::new(1, 18)).is_err());
    assert!(archive.finish(&Manifest::new(1)).is_err());
}

#[test]
fn a_file_is_copied_in_whole() {
    let dir = TempDir::new("file");
    let path = dir.path("b.lbl");
    let source = dir.path("mcf.h5");
    let data = bytes(9, 20_000);
    fs::write(&source, &data).unwrap();
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    let m = archive
        .append_file("machine_configuration/mcf.h5", &source)
        .unwrap();
    assert_eq!(m.size, data.len() as u64);
    archive.finish(&manifest()).unwrap();
    let opened = FileArchive::open_path(&path).unwrap();
    let found = opened.find("machine_configuration/mcf.h5").unwrap();
    assert_eq!(opened.read_member(found, 1 << 20).unwrap(), data);
    opened.verify(found).unwrap();
}

fn after_end(path: &Path) -> FileArchive {
    let options = AppendOptions::new()
        .with_member(
            "images/camera_1/layer_00001/pre.png",
            MemberSource::Bytes(bytes(5, 3000)),
        )
        .expect_member("images/")
        .with_final(true);
    append_members(path, &options).unwrap();
    FileArchive::open_path(path).unwrap()
}

#[test]
fn members_appended_after_the_end_start_right_after_their_headers() {
    let dir = TempDir::new("append");
    let path = dir.path("b.lbl");
    let mut archive = GrowingArchive::create(&path, &header()).unwrap();
    write_layers(&mut archive, 1);
    archive.finish(&manifest()).unwrap();
    let opened = after_end(&path);
    let image = opened.find("images/camera_1/layer_00001/pre.png").unwrap();
    // no alignment padding in container version 2: the data follows the header and its name
    assert_eq!(
        image.data_offset,
        image.header_offset + 30 + image.name.len() as u64
    );
    assert_eq!(
        opened.manifest().index.as_deref(),
        Some("build/index.parquet")
    );
    assert_eq!(
        opened.manifest().expected,
        vec![ExpectedMember::present("images/")]
    );
    let done = opened.check_done().unwrap();
    assert!(done.is_done(), "{done:?}");
}
