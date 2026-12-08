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

//! An archive on disk: the file is kept open so that nothing changes under it, and can be asked whether the path still names it.
//!
//! **Why.** The offsets of an archive and everything HDF5 has cached about its member are only true of the bytes that were there when the file was opened. A file that is changed in place under an open reader would give
//! results that mix two versions. So:
//!
//! * **Windows:** the file is opened with a sharing mode that **excludes writers** (readers and deleters are allowed). A writer that already has the file makes the open fail (a transient I/O error), and a writer that comes later
//!   fails instead of changing the file. Replacing a file by renaming a new one over it is how a new version is published; the open handle keeps reading the old file.
//! * **Every system:** [`GuardedFile::check`] compares the open handle with the path and with what it was when opened, and says `Unchanged`, `Superseded` (the path now names another file: the open handle is still consistent), `Removed`, or `Modified`
//!   (the bytes under the handle changed: whatever was read from it is unreliable). The check is cheap: two `stat`-like calls.
//! * **A file still being written** is not opened so: [`LiveFile`] follows a growing archive while its writer appends, lets the writer in on Windows, and counts only a file that
//!   became shorter as modified.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

use build_log_model::Error;

use crate::archive::Archive;
use crate::read_at::ReadAt;
use crate::zip::io_error;

/// Whether the file that was opened is still the file at its path, unchanged.
// closed: what can be true of an open file's path and bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    /// The path names the file that was opened, and it is as it was.
    Unchanged,
    /// The path now names another file (a new version was put in its place). The open handle still reads a consistent, older file.
    Superseded,
    /// There is no file at the path any more. The open handle still reads what it read.
    Removed,
    /// The bytes under the open handle changed. What was read from it is not reliable: open the file again.
    Modified,
}

/// A file opened for reading, kept as it was opened.
#[derive(Debug)]
pub struct GuardedFile {
    file: File,
    path: PathBuf,
    identity: same_file::Handle,
    len: u64,
    modified: Option<SystemTime>,
}

impl GuardedFile {
    /// Opens `path` for reading. On Windows other writers are excluded for as long as it is open; a writer that has it already makes this fail with a transient I/O error.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let what = format!("opening `{}`", path.display());
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ | FILE_SHARE_DELETE: readers and a delete or an atomic replace are allowed, writers are not
            options.share_mode(0x1 | 0x4);
        }
        let file = options.open(path).map_err(|e| io_error(&what, &e))?;
        let metadata = file.metadata().map_err(|e| io_error(&what, &e))?;
        let identity =
            same_file::Handle::from_file(file.try_clone().map_err(|e| io_error(&what, &e))?)
                .map_err(|e| io_error(&what, &e))?;
        Ok(GuardedFile {
            file,
            path: path.to_path_buf(),
            identity,
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    /// The path it was opened by.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the bytes under the open handle changed (its size or modification time differ from when it was opened). One call on the handle and nothing else, so it is cheap enough to ask before every query; it does not look at the path.
    pub fn is_modified(&self) -> bool {
        match self.file.metadata() {
            Ok(m) => m.len() != self.len || m.modified().ok() != self.modified,
            Err(_) => true,
        }
    }

    /// Compares the open file with what it was and with the path.
    pub fn check(&self) -> FileState {
        state_of(self.is_modified(), &self.path, &self.identity)
    }
}

/// What is true of an open file: modified, or else what its path names now.
fn state_of(modified: bool, path: &Path, identity: &same_file::Handle) -> FileState {
    if modified {
        return FileState::Modified;
    }
    match same_file::Handle::from_path(path) {
        Ok(now) if now == *identity => FileState::Unchanged,
        Ok(_) => FileState::Superseded,
        Err(e) if e.kind() == io::ErrorKind::NotFound => FileState::Removed,
        // the path cannot be looked at (permissions, a share): it is not the file that was opened, as far as anyone can tell
        Err(_) => FileState::Superseded,
    }
}

/// A file that a writer is still appending to (a growing archive, container version 2), opened to **follow** it: its length is the file's length now, at every call, so a
/// [`Walker`](crate::Walker) that advances again finds what was appended since.
///
/// * **Windows:** opened with a sharing mode that **allows the writer** (and readers and deleters), unlike [`GuardedFile`]; the writer's own sharing mode lets readers in and keeps
///   other writers out. A file being written can therefore be followed but not opened with [`FileArchive::open_path`] until it is finished.
/// * **Linux and other Unix systems:** there are no sharing modes. What the writer has written is visible to a reader on the same machine as soon as the writer's `write` returns,
///   without an `fsync` (which is about surviving a power cut, not about other processes). A file on a network file system (NFS, SMB) may show a reader a length or bytes some
///   time after they were written, depending on how it is mounted; follow a file on the machine that writes it.
/// * **Every system:** a file that grows is not modified. A file that becomes **shorter** than it was (a recovery cut it, or another file was written over it) is: whatever was read
///   from it may be gone, and [`LiveFile::check`] says `Modified`.
#[derive(Debug)]
pub struct LiveFile {
    file: File,
    path: PathBuf,
    identity: same_file::Handle,
    longest: AtomicU64,
    /// Set once the file was seen shorter than it had been, and never cleared: a file cut and then grown back past its old length is still not the file that was read.
    shortened: AtomicBool,
}

impl LiveFile {
    /// Opens `path` to follow it while a writer appends to it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let what = format!("opening `{}` to follow it", path.display());
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE: the writer that has the file keeps writing
            options.share_mode(0x1 | 0x2 | 0x4);
        }
        let file = options.open(path).map_err(|e| io_error(&what, &e))?;
        let len = file.metadata().map_err(|e| io_error(&what, &e))?.len();
        let identity =
            same_file::Handle::from_file(file.try_clone().map_err(|e| io_error(&what, &e))?)
                .map_err(|e| io_error(&what, &e))?;
        Ok(LiveFile {
            file,
            path: path.to_path_buf(),
            identity,
            longest: AtomicU64::new(len),
            shortened: AtomicBool::new(false),
        })
    }

    /// The path it was opened by.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the file is, or has once been seen, shorter than it was seen to be: what was read from it may no longer be there. Once true it stays true for this
    /// handle; open the file again to follow what it holds now.
    pub fn is_modified(&self) -> bool {
        if self.shortened.load(Ordering::Acquire) {
            return true;
        }
        // the high-water mark is taken before the length, so a length another thread sees later (the file grew meanwhile) cannot make this length look short
        let longest = self.longest.load(Ordering::Acquire);
        match self.file.metadata() {
            Ok(m) => self.note(m.len(), longest),
            Err(_) => true,
        }
    }

    /// Records a length seen against a high-water mark taken before it: shorter latches the file as modified; longer raises the mark.
    fn note(&self, len: u64, longest: u64) -> bool {
        if len < longest {
            self.shortened.store(true, Ordering::Release);
            return true;
        }
        self.longest.fetch_max(len, Ordering::AcqRel);
        false
    }

    /// Compares the open file with what it was and with the path: `Modified` if it became shorter; otherwise whether the path still names it.
    pub fn check(&self) -> FileState {
        state_of(self.is_modified(), &self.path, &self.identity)
    }
}

impl ReadAt for LiveFile {
    fn len(&self) -> io::Result<u64> {
        let longest = self.longest.load(Ordering::Acquire);
        let len = self.file.metadata()?.len();
        self.note(len, longest);
        Ok(len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read_at(offset, buf)
    }

    fn is_modified(&self) -> bool {
        LiveFile::is_modified(self)
    }
}

impl ReadAt for GuardedFile {
    fn len(&self) -> io::Result<u64> {
        Ok(self.len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read_at(offset, buf)
    }

    fn is_modified(&self) -> bool {
        GuardedFile::is_modified(self)
    }
}

/// An archive on disk.
pub type FileArchive = Archive<GuardedFile>;

impl Archive<GuardedFile> {
    /// Opens the archive at `path`, keeping the file as described for [`GuardedFile`].
    pub fn open_path(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        // a note means an append was started and not finished or recovered: whatever the file looks like (the old archive, the new one, or
        // neither), it is not to be used until `recover_append` has run
        if crate::append::append_interrupted(path) {
            return Err(Error::new(build_log_model::ErrorKind::Unsealed {
                detail: "an append to this archive was interrupted: call `recover_append` on it"
                    .to_string(),
            }));
        }
        Archive::open(GuardedFile::open(path)?)
    }

    /// The path the archive was opened by.
    pub fn path(&self) -> &Path {
        self.reader().path()
    }

    /// Whether the file is still the one that was opened, unchanged.
    pub fn check(&self) -> FileState {
        self.reader().check()
    }

    /// Whether the bytes under the open file changed: the cheap form of [`Self::check`], for before every query.
    pub fn is_modified(&self) -> bool {
        self.reader().is_modified()
    }
}
