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

//! The container of a build log, with real files (V18 on): a V18 build written as an `.lbl` archive and read back through the registry; the rule that a version lives in one kind of
//! file; the extension rules; an archive that is not finished, and one without a header; members appended after the end; the done check; and what the open archive guards.
//!
//! V18 is the version that lives in an archive. The mock versions stand in where a version of the other kind, or one with no reader of archives, is needed (decision D00-4: 9000 to 9999
//! are for tests): `9002` lives in an archive and has no reader of archives, `9001` lives in a bare file.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use build_log_archive::{GrowingArchive, LblHeader, Manifest, CONTAINER_VERSION, HEADER_MEMBER};
use build_log_io::adapters::mock;
use build_log_io::adapters::v18::write::{self as v18, BuildInfo, BuildWriter, Finish, Start};
use build_log_io::container::{
    append_members, extension_kind, AppendOptions, ExpectedMember, FileArchive, FileState,
    GuardedSource, MemberSource, SealMember,
};
use build_log_io::dispatch::{open, open_at, production, Registry};
use build_log_model::{
    AvailabilityReport, BuildMeta, BuildOverview, BuildSource, CacheStats, ChannelDescriptor,
    ChannelKey, ColumnData, ColumnRequest, ColumnSource, ContainerKind, Error, ErrorKind,
    EventColumns, EventKind, EventPlace, EventRequest, GridData, GridRequest, ImageData,
    ImageRequest, LaserKey, LaserParameters, LaserRows, LayerDetail, LayerId, ReadContext,
    ReadSelection, Revision, SelectedColumn, ValidationReport,
};
use hdf5::File;

// ---------------------------------------------------------------- helpers

struct Dir(PathBuf);

impl Dir {
    fn new(label: &str) -> Dir {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "build-log-io-container-{}-{}-{label}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("a temporary folder");
        Dir(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const BARE: &str = "9001";
const ARCHIVED: &str = "9002";

/// The registry of the mocks: `9001` in a bare file, and `9002` in an archive.
fn registry() -> Registry {
    Registry::new()
        .with(mock::adapter_set_in(BARE, ContainerKind::BareHdf5).unwrap())
        .unwrap()
        .with(mock::adapter_set_in(ARCHIVED, ContainerKind::Archive).unwrap())
        .unwrap()
}

const MACHINE_CONFIG: &str = "machine_configuration/machine_config.h5";
const MACHINE_CONFIG_BYTES: &[u8] = b"the machine configuration, opaque to this library";
const LOG: &str = "logs/capture.log";

fn start() -> Start {
    Start {
        machine_config: Some(SealMember {
            name: MACHINE_CONFIG.into(),
            source: MemberSource::Bytes(MACHINE_CONFIG_BYTES.repeat(300)),
        }),
        members: vec![SealMember {
            name: LOG.into(),
            source: MemberSource::Bytes(b"capture started\n".repeat(100)),
        }],
        ..Start::default()
    }
}

fn info(build_id: &str) -> BuildInfo {
    BuildInfo {
        build_id: build_id.into(),
        ..BuildInfo::default()
    }
}

/// A V18 build that ended, written by the V18 writer: the start's members and no layer. `final_archive` says whether more will be appended after the end.
fn v18_build(dir: &Dir, name: &str, build_id: &str, final_archive: bool) -> PathBuf {
    let path = dir.path(name);
    let writer = BuildWriter::create(&path, &info(build_id), &start(), v18::Options::default())
        .expect("the writer starts");
    writer
        .finish(
            true,
            &Finish {
                final_archive,
                expected: vec![ExpectedMember::present("images/")],
            },
        )
        .expect("the build ends");
    path
}

/// A finished archive whose header names `file_version`, and nothing else in it.
fn archive_naming(dir: &Dir, name: &str, file_version: u64) -> PathBuf {
    let path = dir.path(name);
    let archive =
        GrowingArchive::create(&path, &LblHeader::new(CONTAINER_VERSION, file_version)).unwrap();
    archive.finish(&Manifest::new(CONTAINER_VERSION)).unwrap();
    path
}

/// A bare HDF5 file with the mock `key` mount.
fn bare_build(dir: &Dir, name: &str, key: &str, build_id: &str) -> PathBuf {
    let path = dir.path(name);
    let file = File::create(&path).expect("a bare file");
    let mount = file.create_group(&mock::mount_for(key)).expect("the mount");
    mock::write_mock_file_for(&mount, key, build_id, 3).expect("a mock file");
    path
}

fn kind_of<T>(result: Result<T, Error>) -> ErrorKind {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(e) => e.kind().clone(),
    }
}

fn build_id(opened: &build_log_io::dispatch::Opened) -> String {
    opened
        .source()
        .build()
        .expect("the metadata")
        .identity
        .build_id
        .clone()
        .expect("a build id")
}

// ---------------------------------------------------------------- opening through the registry

#[test]
fn a_v18_archive_opens_through_the_registry_with_its_container_members_and_machine_configuration() {
    let dir = Dir::new("registry");
    let path = v18_build(&dir, "build.lbl", "archived-1", true);
    let opened = open(production(), &path).expect("the archive opens");
    assert_eq!(build_id(&opened), "archived-1");
    assert_eq!(opened.key().as_str(), "18");
    assert_eq!(opened.container(), ContainerKind::Archive);
    let archive = opened.archive().expect("an archive");
    let header = archive.header().expect("its header");
    assert_eq!(
        (header.container_version, header.file_version),
        (CONTAINER_VERSION, 18)
    );
    let mcf = archive
        .machine_config()
        .expect("the machine configuration is a member");
    assert_eq!(mcf.name, MACHINE_CONFIG);
    assert_eq!(
        archive.read_member(mcf, 1 << 20).unwrap(),
        MACHINE_CONFIG_BYTES.repeat(300)
    );
    assert!(archive.find(LOG).is_some());
    for member in archive.members() {
        archive
            .verify(member)
            .unwrap_or_else(|e| panic!("{}: {e}", member.name));
    }
    assert_eq!(opened.check_file(), Some(FileState::Unchanged));
}

#[test]
fn a_bare_file_opens_as_a_bare_file_and_is_not_watched() {
    let dir = Dir::new("bare");
    let path = bare_build(&dir, "old.h5", BARE, "bare-1");
    let opened = open(&registry(), &path).expect("the bare file opens");
    assert_eq!(build_id(&opened), "bare-1");
    assert_eq!(opened.container(), ContainerKind::BareHdf5);
    assert!(opened.archive().is_none());
    assert_eq!(opened.check_file(), None);
    assert!(opened.check_done().unwrap().archive.is_none());
}

#[test]
fn production_versions_live_in_the_container_their_number_says() {
    // V17 and earlier are bare HDF5 files; V18 and later are archives. The rule is each adapter's data (versions are matched exactly, with no "18 or higher" in the dispatcher), and this holds the list to it.
    let mut checked = 0;
    for set in production().sets() {
        let number: u32 = set
            .key()
            .as_str()
            .parse()
            .expect("a production version is a number");
        let expected = if number >= 18 {
            ContainerKind::Archive
        } else {
            ContainerKind::BareHdf5
        };
        assert_eq!(
            set.container(),
            expected,
            "version {} lives in {expected}",
            set.key()
        );
        checked += 1;
    }
    assert!(checked >= 3, "V16, V17 and V18 are registered");
}

// ---------------------------------------------------------------- the rules

#[test]
fn a_version_that_lives_in_an_archive_is_refused_as_a_bare_file_and_the_reverse() {
    let dir = Dir::new("rule");
    // an archived version's marker in a bare file
    let bare = bare_build(&dir, "wrong.h5", ARCHIVED, "x");
    match kind_of(open(&registry(), &bare)) {
        ErrorKind::WrongContainer {
            found, expected, ..
        } => assert_eq!(
            (found, expected),
            (ContainerKind::BareHdf5, ContainerKind::Archive)
        ),
        other => panic!("{other:?}"),
    }
    // an archive whose header names a version that lives in a bare file: a mock, and V17
    for (registry, version) in [(&registry(), 9001), (production(), 17)] {
        let archive = archive_naming(&dir, &format!("wrong-{version}.lbl"), version);
        match kind_of(open(registry, &archive)) {
            ErrorKind::WrongContainer {
                found,
                expected,
                detail,
            } => {
                assert_eq!(
                    (found, expected),
                    (ContainerKind::Archive, ContainerKind::BareHdf5)
                );
                assert!(
                    detail.contains(&version.to_string()),
                    "the detail names the version: {detail}"
                );
            }
            other => panic!("{version}: {other:?}"),
        }
    }
}

#[test]
fn an_unknown_version_is_unsupported_before_its_container_is_judged_and_an_archive_needs_a_reader_of_archives(
) {
    let dir = Dir::new("order");
    // a version that nobody registered, named by an archive's header: the registry knows no adapter for it, and that is what is said
    let unknown = archive_naming(&dir, "unknown.lbl", 9003);
    let only_bare = Registry::new()
        .with(mock::adapter_set_in(BARE, ContainerKind::BareHdf5).unwrap())
        .unwrap();
    assert!(matches!(
        kind_of(open(&only_bare, &unknown)),
        ErrorKind::UnsupportedVersion { .. }
    ));
    // a version that lives in an archive and whose adapter reads none
    let unread = archive_naming(&dir, "unread.lbl", 9002);
    assert!(matches!(
        kind_of(open(&registry(), &unread)),
        ErrorKind::UnsupportedInVersion { .. }
    ));
}

#[test]
fn an_archive_without_a_header_is_of_container_version_1_and_is_refused() {
    let dir = Dir::new("no-header");
    let path = archive_naming(&dir, "old.lbl", 18);
    // the header under another name, in its local header and in the directory: a ZIP file that reads, with no `lbl-header.json`
    let mut bytes = fs::read(&path).unwrap();
    let name = HEADER_MEMBER.as_bytes();
    let at: Vec<usize> = (0..bytes.len() - name.len())
        .filter(|&i| &bytes[i..i + name.len()] == name)
        .collect();
    assert_eq!(at.len(), 2);
    for i in at {
        bytes[i..i + name.len()].copy_from_slice(b"old-header.json");
    }
    fs::write(&path, &bytes).unwrap();
    let error = open(production(), &path).expect_err("container version 1 is not read");
    assert!(
        matches!(error.kind(), ErrorKind::UnsupportedInVersion { feature, .. } if feature.contains("container version 1")),
        "{error}"
    );
}

#[test]
fn an_extension_that_contradicts_the_content_is_a_wrong_container_whatever_the_version() {
    let dir = Dir::new("extension");
    // a bare HDF5 file named like an archive
    let bare_content = bare_build(&dir, "old.h5", BARE, "a");
    let named_lbl = dir.path("looks-like-an-archive.lbl");
    fs::copy(&bare_content, &named_lbl).unwrap();
    match kind_of(open(&registry(), &named_lbl)) {
        ErrorKind::WrongContainer {
            found, expected, ..
        } => assert_eq!(
            (found, expected),
            (ContainerKind::BareHdf5, ContainerKind::Archive)
        ),
        other => panic!("{other:?}"),
    }
    // an archive named like a bare HDF5 file, in either spelling
    let archive = v18_build(&dir, "real.lbl", "b", true);
    for name in ["looks-bare.h5", "LOOKS-BARE.HDF5"] {
        let renamed = dir.path(name);
        fs::copy(&archive, &renamed).unwrap();
        match kind_of(open(production(), &renamed)) {
            ErrorKind::WrongContainer {
                found, expected, ..
            } => assert_eq!(
                (found, expected),
                (ContainerKind::Archive, ContainerKind::BareHdf5),
                "{name}"
            ),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn any_other_extension_lets_the_content_decide() {
    let dir = Dir::new("other-extension");
    let archive = v18_build(&dir, "real.lbl", "c", true);
    let bare = bare_build(&dir, "old.h5", BARE, "d");
    let mocks = registry();
    for (source, name, id, registry) in [
        (&archive, "download.part", "c", production()),
        (&archive, "no_extension", "c", production()),
        (&bare, "old.tmp", "d", &mocks),
    ] {
        let copy = dir.path(name);
        fs::copy(source, &copy).unwrap();
        assert_eq!(extension_kind(&copy), None);
        let opened = open(registry, &copy).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(build_id(&opened), id, "{name}");
    }
}

// ---------------------------------------------------------------- an archive that is not finished

#[test]
fn an_archive_whose_writer_stopped_is_not_finished_until_it_is_recovered() {
    let dir = Dir::new("unfinished");
    let path = dir.path("build.lbl");
    let writer = BuildWriter::create(
        &path,
        &info("in-progress"),
        &start(),
        v18::Options::default(),
    )
    .unwrap();
    drop(writer); // the capture stops: no end, no manifest, no directory
    let error = open(production(), &path).expect_err("an archive that is not finished");
    assert!(
        matches!(error.kind(), ErrorKind::Unsealed { .. }),
        "{error}"
    );
    assert!(error.is_retryable(), "it opens once it is finished");
    v18::recover(&path, &v18::Options::default()).expect("the archive is recovered");
    assert_eq!(build_id(&open(production(), &path).unwrap()), "in-progress");
}

// ---------------------------------------------------------------- after the end, and the done check

#[test]
fn members_appended_after_the_end_are_read_and_the_done_check_follows_the_final_state() {
    let dir = Dir::new("done");
    let path = v18_build(&dir, "build.lbl", "done", false);
    let done = open(production(), &path).unwrap().check_done().unwrap();
    let archive = done.archive.as_ref().expect("the archive's part");
    assert_eq!(archive.final_state, Some(false));
    assert_eq!(archive.missing, ["images/"]);
    assert!(archive.damaged.is_empty());
    assert!(
        done.content.as_ref().is_some_and(|c| c.is_ok()),
        "{:?}",
        done.content
    );
    assert!(
        !done.is_done(),
        "not final, and an image folder is expected"
    );

    append_members(
        &path,
        &AppendOptions::new()
            .with_member(
                "images/camera_1/layer_00001/pre.png",
                MemberSource::Bytes(vec![7; 1_000]),
            )
            .with_final(true),
    )
    .expect("members are appended after the end");
    let opened = open(production(), &path).unwrap();
    assert!(opened
        .archive()
        .unwrap()
        .find("images/camera_1/layer_00001/pre.png")
        .is_some());
    let done = opened.check_done().unwrap();
    assert_eq!(done.file, Some(FileState::Unchanged));
    assert!(done.is_done(), "{done:?}");
    drop(opened);
    // a final archive takes no more
    assert!(matches!(
        kind_of(append_members(
            &path,
            &AppendOptions::new().with_member("late.log", MemberSource::Bytes(vec![1]))
        )),
        ErrorKind::ValidationError { .. }
    ));
}

// ---------------------------------------------------------------- the mount primitive does not look at the container

#[test]
fn a_group_the_caller_holds_is_opened_without_a_container_check() {
    let dir = Dir::new("open-at");
    // 9002 declares an archive, and here its data is in a bare file the caller holds: the caller's file is not looked at
    let bare = bare_build(&dir, "held.h5", ARCHIVED, "held");
    let file = File::open(&bare).unwrap();
    let mount = file.group(&mock::mount_for(ARCHIVED)).unwrap();
    let opened = open_at(&registry(), &mount).expect("a mount opens wherever it is");
    assert_eq!(build_id(&opened), "held");
    assert_eq!(
        opened.container(),
        ContainerKind::Archive,
        "it reports the kind the version declares"
    );
    assert!(opened.archive().is_none() && opened.check_file().is_none());
}

// ---------------------------------------------------------------- what the open archive guards

#[test]
fn a_new_version_put_in_place_of_an_open_archive_is_reported_and_the_open_source_keeps_reading_the_old_one(
) {
    let dir = Dir::new("superseded");
    let path = v18_build(&dir, "build.lbl", "old", true);
    let opened = open(production(), &path).unwrap();
    assert_eq!(opened.check_file(), Some(FileState::Unchanged));

    let next = v18_build(&dir, "next.lbl", "new", true);
    fs::rename(&next, &path).expect("a new version replaces the file, even while it is open");
    assert_eq!(opened.check_file(), Some(FileState::Superseded));
    assert_eq!(
        build_id(&opened),
        "old",
        "the source reads the consistent file it opened"
    );
    drop(opened);
    assert_eq!(
        build_id(&open(production(), &path).unwrap()),
        "new",
        "and a new open reads the new version"
    );
}

#[test]
fn a_done_check_says_whether_the_path_still_names_the_file_it_verified() {
    let dir = Dir::new("done-file");
    let path = v18_build(&dir, "build.lbl", "old", true);
    let opened = open(production(), &path).unwrap();
    let next = v18_build(&dir, "next.lbl", "new", true);
    fs::rename(&next, &path).expect("a new version replaces the file, even while it is open");
    let done = opened.check_done().unwrap();
    assert!(done.archive.is_some(), "the opened file is verified");
    assert_eq!(done.file, Some(FileState::Superseded));
    assert!(!done.is_done());

    let opened = open(production(), &path).unwrap();
    fs::remove_file(&path).expect("a file can be deleted while it is open");
    let done = opened.check_done().unwrap();
    assert_eq!(done.file, Some(FileState::Removed));
    assert!(!done.is_done());
}

#[test]
fn a_deleted_archive_is_reported_removed_and_the_open_source_keeps_reading() {
    let dir = Dir::new("removed");
    let path = v18_build(&dir, "build.lbl", "gone", true);
    let opened = open(production(), &path).unwrap();
    fs::remove_file(&path).expect("a file can be deleted while it is open");
    assert_eq!(opened.check_file(), Some(FileState::Removed));
    assert_eq!(build_id(&opened), "gone");
}

#[cfg(windows)]
#[test]
fn on_windows_nothing_can_write_to_an_archive_while_a_source_of_it_exists_even_once_handed_over() {
    let dir = Dir::new("windows-exclusion");
    let path = v18_build(&dir, "build.lbl", "held", false);
    let writable = |path: &std::path::Path| fs::OpenOptions::new().write(true).open(path).is_ok();
    let opened = open(production(), &path).unwrap();
    assert!(
        !writable(&path),
        "a writer is refused while a source is open"
    );
    assert!(
        append_members(&path, &AppendOptions::new()).is_err_and(|e| matches!(
            e.kind(),
            ErrorKind::IoError {
                transient: true,
                ..
            }
        ))
    );
    // handing the source over keeps the archive open and guarded for as long as the source lives
    let source = opened.into_source();
    assert!(!writable(&path), "the source holds the archive");
    assert!(source.build().is_ok());
    drop(source);
    assert!(writable(&path), "it can be written once the source is gone");
}

#[cfg(windows)]
#[test]
fn on_windows_an_archive_that_a_writer_has_open_is_a_transient_error_and_not_a_half_read_file() {
    let dir = Dir::new("windows-writer");
    let path = v18_build(&dir, "build.lbl", "busy", true);
    let writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
    let error = open(production(), &path).expect_err("a writer has the file");
    assert!(error.is_retryable(), "{error}");
    drop(writer);
    assert!(open(production(), &path).is_ok());
}

#[cfg(unix)]
#[test]
fn on_unix_a_change_in_place_under_an_open_source_makes_every_call_fail_with_file_changed() {
    use std::io::{Seek, SeekFrom, Write};
    let dir = Dir::new("unix-modified");
    let path = v18_build(&dir, "build.lbl", "changed", true);
    let opened = open(production(), &path).unwrap();
    assert!(opened.source().build().is_ok());
    let mut writer = fs::OpenOptions::new().write(true).open(&path).unwrap();
    writer.seek(SeekFrom::End(0)).unwrap();
    writer.write_all(b"more").unwrap();
    writer.sync_all().unwrap();
    assert_eq!(opened.check_file(), Some(FileState::Modified));
    let error = opened.source().build().expect_err("the file changed");
    assert!(
        matches!(error.kind(), ErrorKind::FileChanged { .. }),
        "{error}"
    );
    assert!(opened.source().layers().is_err(), "and it stays so");
}

// ---------------------------------------------------------------- the guard delegates every method

/// A source that says which of its methods was called.
#[derive(Default)]
struct Recording(Mutex<Vec<&'static str>>);

impl Recording {
    fn note(&self, name: &'static str) {
        self.0.lock().unwrap().push(name);
    }
}

impl ColumnSource for Recording {
    fn read(&self, _: &ColumnRequest, _: &ReadContext) -> Result<ColumnData, Error> {
        self.note("read");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn read_events(&self, _: &EventRequest, _: &ReadContext) -> Result<EventColumns, Error> {
        self.note("read_events");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn read_image(&self, _: &ImageRequest, _: &ReadContext) -> Result<ImageData, Error> {
        self.note("read_image");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn read_grid(&self, _: &GridRequest, _: &ReadContext) -> Result<GridData, Error> {
        self.note("read_grid");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn cache_stats(&self) -> Option<CacheStats> {
        self.note("cache_stats");
        None
    }
    fn reads_in_parallel(&self) -> bool {
        self.note("reads_in_parallel");
        false
    }
}

impl BuildSource for Recording {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.note("build");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn revision(&self) -> Result<Revision, Error> {
        self.note("revision");
        Ok(Revision::default())
    }
    fn layers(&self) -> Result<Vec<LayerId>, Error> {
        self.note("layers");
        Ok(Vec::new())
    }
    fn lasers_in_layer(&self, _: LayerId) -> Result<Vec<LaserKey>, Error> {
        self.note("lasers_in_layer");
        Ok(Vec::new())
    }
    fn validate(&self) -> Result<Arc<ValidationReport>, Error> {
        self.note("validate");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn availability(&self) -> Result<Arc<AvailabilityReport>, Error> {
        self.note("availability");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn channels(&self, _: &LaserKey) -> Result<Vec<ChannelDescriptor>, Error> {
        self.note("channels");
        Ok(Vec::new())
    }
    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        self.note("overview");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn layer_meta(&self, _: LayerId) -> Result<Arc<LayerDetail>, Error> {
        self.note("layer_meta");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn laser_parameters(&self, _: &LaserKey) -> Result<Option<LaserParameters>, Error> {
        self.note("laser_parameters");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn read_selected(
        &self,
        _: &ColumnRequest,
        _: &ReadSelection,
        _: &ReadContext,
    ) -> Result<SelectedColumn, Error> {
        self.note("read_selected");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn laser_rows(
        &self,
        _: LayerId,
        _: &LaserKey,
        _: &ReadSelection,
        _: &ReadContext,
    ) -> Result<LaserRows, Error> {
        self.note("laser_rows");
        Err(Error::new(ErrorKind::Cancelled))
    }
    fn read_rows(
        &self,
        _: &ColumnRequest,
        _: &LaserRows,
        _: &ReadContext,
    ) -> Result<SelectedColumn, Error> {
        self.note("read_rows");
        Err(Error::new(ErrorKind::Cancelled))
    }
}

/// Lets a test see what the wrapped source was asked, after the wrapper has taken it.
struct Shared(Arc<Recording>);

impl ColumnSource for Shared {
    fn read(&self, r: &ColumnRequest, c: &ReadContext) -> Result<ColumnData, Error> {
        self.0.read(r, c)
    }
    fn read_events(&self, r: &EventRequest, c: &ReadContext) -> Result<EventColumns, Error> {
        self.0.read_events(r, c)
    }
    fn read_image(&self, r: &ImageRequest, c: &ReadContext) -> Result<ImageData, Error> {
        self.0.read_image(r, c)
    }
    fn read_grid(&self, r: &GridRequest, c: &ReadContext) -> Result<GridData, Error> {
        self.0.read_grid(r, c)
    }
    fn cache_stats(&self) -> Option<CacheStats> {
        self.0.cache_stats()
    }
    fn reads_in_parallel(&self) -> bool {
        self.0.reads_in_parallel()
    }
}

impl BuildSource for Shared {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.0.build()
    }
    fn revision(&self) -> Result<Revision, Error> {
        self.0.revision()
    }
    fn layers(&self) -> Result<Vec<LayerId>, Error> {
        self.0.layers()
    }
    fn lasers_in_layer(&self, l: LayerId) -> Result<Vec<LaserKey>, Error> {
        self.0.lasers_in_layer(l)
    }
    fn validate(&self) -> Result<Arc<ValidationReport>, Error> {
        self.0.validate()
    }
    fn availability(&self) -> Result<Arc<AvailabilityReport>, Error> {
        self.0.availability()
    }
    fn channels(&self, l: &LaserKey) -> Result<Vec<ChannelDescriptor>, Error> {
        self.0.channels(l)
    }
    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        self.0.overview()
    }
    fn layer_meta(&self, l: LayerId) -> Result<Arc<LayerDetail>, Error> {
        self.0.layer_meta(l)
    }
    fn laser_parameters(&self, l: &LaserKey) -> Result<Option<LaserParameters>, Error> {
        self.0.laser_parameters(l)
    }
    fn read_selected(
        &self,
        r: &ColumnRequest,
        s: &ReadSelection,
        c: &ReadContext,
    ) -> Result<SelectedColumn, Error> {
        self.0.read_selected(r, s, c)
    }
    fn laser_rows(
        &self,
        layer: LayerId,
        laser: &LaserKey,
        s: &ReadSelection,
        c: &ReadContext,
    ) -> Result<LaserRows, Error> {
        self.0.laser_rows(layer, laser, s, c)
    }
    fn read_rows(
        &self,
        r: &ColumnRequest,
        rows: &LaserRows,
        c: &ReadContext,
    ) -> Result<SelectedColumn, Error> {
        self.0.read_rows(r, rows, c)
    }
}

#[test]
fn the_guard_delegates_every_method_of_both_traits_to_the_source_it_wraps() {
    let dir = Dir::new("delegation");
    let path = archive_naming(&dir, "build.lbl", 18);
    let archive = Arc::new(FileArchive::open_path(&path).unwrap());
    let recording = Arc::new(Recording::default());
    let guarded = GuardedSource::new(Box::new(Shared(Arc::clone(&recording))), archive);

    let context = ReadContext::new();
    let laser = LaserKey::new("a", 1);
    let layer = LayerId(1);
    let _ = guarded.read(
        &ColumnRequest::new(
            layer,
            Some(laser.clone()),
            ChannelKey::new(["position", "x"]),
        ),
        &context,
    );
    let _ = guarded.read_events(
        &EventRequest::new(
            EventKind::Sensor,
            vec!["s".to_string()],
            EventPlace::NoLayer,
        ),
        &context,
    );
    let _ = guarded.read_image(
        &ImageRequest::new(layer, ChannelKey::new(["images", "pre"])),
        &context,
    );
    let _ = guarded.read_grid(&GridRequest::new(laser.clone(), "grid"), &context);
    let _ = guarded.cache_stats();
    // a source that answers `false` must still say so through the guard (the default would say `true`)
    assert!(!guarded.reads_in_parallel());
    let _ = guarded.build();
    let _ = guarded.revision();
    let _ = guarded.layers();
    let _ = guarded.lasers_in_layer(layer);
    let _ = guarded.validate();
    let _ = guarded.availability();
    let _ = guarded.channels(&laser);
    let _ = guarded.overview();
    let _ = guarded.layer_meta(layer);
    // a defaulted method that the guard did not delegate would call `build` here, and walk the whole build for one laser
    let _ = guarded.laser_parameters(&laser);
    // the read selection (IP-27 phase 27C, decision D27-17): provided methods, delegated like the others
    let column = ColumnRequest::new(
        layer,
        Some(laser.clone()),
        ChannelKey::new(["position", "x"]),
    );
    let selection = ReadSelection::new().with_stride(2);
    let _ = guarded.read_selected(&column, &selection, &context);
    let _ = guarded.laser_rows(layer, &laser, &selection, &context);
    let rows = LaserRows::new(layer, laser.clone(), selection, None, None);
    let _ = guarded.read_rows(&column, &rows, &context);

    // each call reached the method of the same name, and no call turned into another (a defaulted method that was not delegated would call `build` instead)
    let seen = recording.0.lock().unwrap().clone();
    assert_eq!(
        seen,
        [
            "read",
            "read_events",
            "read_image",
            "read_grid",
            "cache_stats",
            "reads_in_parallel",
            "build",
            "revision",
            "layers",
            "lasers_in_layer",
            "validate",
            "availability",
            "channels",
            "overview",
            "layer_meta",
            "laser_parameters",
            "read_selected",
            "laser_rows",
            "read_rows"
        ]
    );
}
