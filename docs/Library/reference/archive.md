# Archive: `build-log-archive`

The crate `build-log-archive` handles the `.lbl` archive, the container of a build from V18 on. This page lists every public item, with the methods of each. A consumer reaches the crate as `build_log::archive` (facade feature `archive`, implied by `hdf5`).

Source: [`rust/archive/src`](../../../rust/archive/src). The format itself, with the order of every write, is specified in [The `.lbl` archive](../../archive.md).

## Contents

- [The format in brief](#the-format-in-brief)
- [Availability on wasm32](#availability-on-wasm32)
- [Constants](#constants)
- [Reading](#reading)
- [Files on disk](#files-on-disk)
- [Manifest and members](#manifest-and-members)
- [Sealing, packing and unsealing](#sealing-packing-and-unsealing)
- [Appending and recovery](#appending-and-recovery)

## The format in brief

An `.lbl` file is a ZIP archive whose members are **stored, never compressed**, so every byte of a member sits at a known offset in the file and can be read on its own.

| Member | Content |
|---|---|
| `mimetype` | `application/vnd.lbl+zip`, first, so a tool can tell the type from the first bytes |
| `build.h5` (default name) | The HDF5 file with the build. Its data starts at byte 4096 (`USERBLOCK`) |
| `machine_config.h5` (optional) | The machine configuration. Never read by this library |
| Others (`logs/capture.log`, images) | Opaque attachments |
| `lbl-manifest.json` | Which member is which, and the done state: whether the archive is final and which members it expects |

HDF5 looks for its superblock at byte 0, then at 512, 1024, 2048, 4096 and so on, and ignores the bytes before it (the userblock). Because the HDF5 member starts at 4096, a stock HDF5 library opens the `.lbl` file directly. The ZIP headers of the first two members fit in those 4096 bytes.

```mermaid
stateDiagram-v2
    state "Working file" as WorkingFile
    state "Bare HDF5 file" as BareHdf5
    state "Sealed, not final" as Sealed
    state "Appended, not final" as Appended
    state "Final" as Final
    state "Append note left" as Interrupted
    [*] --> WorkingFile: create_working_file
    WorkingFile --> WorkingFile: HDF5 writes the build
    WorkingFile --> Sealed: seal
    WorkingFile --> Final: seal with with_final(true)
    BareHdf5 --> Sealed: pack
    Sealed --> WorkingFile: unseal
    Appended --> WorkingFile: unseal
    Final --> WorkingFile: unseal
    Sealed --> Appended: append_members
    Appended --> Appended: append_members
    Sealed --> Final: append_members with with_final(true)
    Appended --> Final: append_members with with_final(true)
    Sealed --> Interrupted: append interrupted
    Appended --> Interrupted: append interrupted
    Interrupted --> Sealed: recover_append, RolledBack (as before the append)
    Interrupted --> Appended: recover_append, Finished
    Interrupted --> Final: recover_append, Finished (the append was finalising)
    Final --> [*]: check_done, then read with FileArchive
```

1. **Working file.** A writer creates the HDF5 file at its final path with a 4096-byte userblock (`build_log::io::create_working_file`) and writes the build into it. Opening it as an archive gives `Unsealed`.
2. **Seal.** `seal` writes the ZIP headers into the userblock, appends the other members and the manifest, and writes the central directory **last**. An interrupted seal leaves a working file, never a damaged archive. A sealed archive is not final unless `SealOptions::with_final(true)` says so.
3. **Read.** `FileArchive::open_path` reads the central directory, the `mimetype` and the manifest only, so opening costs the same for any size. Members are read by range.
4. **Append, and finish.** `append_members` adds members (images and logs known only after the seal), replaces the manifest and writes a new central directory, without moving or reading the HDF5 member or any other member. The last append says the archive is **final**; a final archive takes no more. `Archive::check_done` reads every member and reports whether the archive is done.
5. **Recover.** An append that was interrupted leaves a note, `<path>.append`. While it exists the archive is not used: opening it gives `Unsealed`, and `seal` and `append_members` refuse. `recover_append` cuts the file back to its length before the append (`RolledBack`; an archive that was already appended to returns to that state) or keeps an append that had finished (`Finished`).
6. **Unseal and seal again** to change the HDF5 member. HDF5 writes past the end of its own data, where the other members are, so `unseal` saves them to a side file and cuts the file back first. The done state travels with them.

## Availability on wasm32

The crate builds for `wasm32` without its file-system part.

| Available everywhere | Not available on `wasm32` |
|---|---|
| `Archive` (over any `ReadAt`, `check_done` included), `DoneReport`, `Sniff`, `ReadAt`, `Manifest`, `ExpectedMember`, `Member`, all constants | `FileArchive`, `FileState`, `GuardedFile`, `seal`, `pack`, `unseal`, `Detached`, `MemberSource`, `SealMember`, `SealOptions`, `SealReport`, `append_members`, `AppendOptions`, `AppendReport`, `recover_append`, `Recovery` |

On `wasm32`, read an archive held in memory with `Archive::open(bytes)`, where `bytes` is a `Vec<u8>`. Writing, appending and recovery need a file system, so they are not there.

## Constants

| Constant | Value | Meaning |
|---|---|---|
| `USERBLOCK: u64` | `4096` | The userblock size of a working file, and so where the HDF5 data starts in an archive |
| `DEFAULT_PRIMARY: &str` | `"build.h5"` | The default name of the HDF5 member |
| `MACHINE_CONFIG_MEMBER: &str` | `"machine_config.h5"` | The name given to the machine configuration member |
| `MIMETYPE: &str` | `"application/vnd.lbl+zip"` | The content of the `mimetype` member |
| `MIMETYPE_MEMBER: &str` | `"mimetype"` | The name of the `mimetype` member |
| `MANIFEST_MEMBER: &str` | `"lbl-manifest.json"` | The name of the manifest member |
| `CONTAINER_VERSION: u64` | `1` | The archive format version this crate reads and writes. A newer one is refused |

Sources: [`archive.rs`](../../../rust/archive/src/archive.rs), [`manifest.rs`](../../../rust/archive/src/manifest.rs).

## Reading

### `ReadAt`

```rust
pub trait ReadAt: Send + Sync {
    fn len(&self) -> io::Result<u64>;
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
    fn is_modified(&self) -> bool;                                   // provided: false
    fn is_empty(&self) -> io::Result<bool>;                          // provided
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>; // provided
}
```

A source of bytes that can be read at any offset from several threads at once. It has no cursor. `read_at` returns fewer bytes only at the end, and zero at the end. `read_exact_at` fails with `UnexpectedEof` if the data ends first, and retries on `Interrupted`. `is_modified` says whether the bytes behind the reader changed since it was opened. Memory cannot change, so the default is `false`; `GuardedFile` answers from its handle. `Archive::check_done` asks it before and after it reads.

Implemented for `[u8]`, `Vec<u8>`, `std::fs::File` (not on `wasm32`; positional reads) and `GuardedFile`. Source: [`read_at.rs`](../../../rust/archive/src/read_at.rs).

### `Sniff`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff { Hdf5, Archive, WorkingFile, Unknown }

impl Sniff {
    pub fn of<R: ReadAt + ?Sized>(reader: &R) -> io::Result<Sniff>
}
```

What a file is, from its first bytes.

| Variant | Found |
|---|---|
| `Hdf5` | The HDF5 signature at byte 0 |
| `Archive` | A ZIP local header at byte 0: a sealed archive, or a seal that was interrupted (opening tells which) |
| `WorkingFile` | The HDF5 signature at byte `USERBLOCK` |
| `Unknown` | None of these |

### `Archive<R: ReadAt>`

```rust
pub struct Archive<R: ReadAt> { /* private */ }
```

A sealed archive: the directory of its members and the reader of their bytes. Source: [`archive.rs`](../../../rust/archive/src/archive.rs).

#### `Archive::open`

```rust
pub fn open(reader: R) -> Result<Archive<R>, Error>
```

Opens an archive by reading its central directory, the `mimetype` member and the manifest, nothing else.

| Error | When |
|---|---|
| `Unsealed` | The file is a working file, or starts like an archive with no end records (an interrupted seal) |
| `Corrupt` | The file is damaged; is a bare HDF5 file; is a ZIP file whose `mimetype` is not `MIMETYPE`; has a malformed manifest; has no HDF5 member |
| `UnsupportedInVersion` | The manifest's container version is newer than `CONTAINER_VERSION`, or the HDF5 member is compressed or encrypted |
| `ValidationError` | The manifest names a primary member that the archive does not have |
| `BudgetExceeded` | The manifest is larger than 1 MiB |
| `IoError` | The reader fails |

The HDF5 member (the *primary*) is the one the manifest names, or else the first member whose name ends in `.h5` and is not `machine_config.h5`.

#### Accessors

| Method | Returns | Purpose |
|---|---|---|
| `reader(&self)` | `&R` | The reader the archive reads through |
| `members(&self)` | `&[Member]` | All members in directory order (HDF5 member first in an archive this library wrote) |
| `find(&self, name: &str)` | `Option<&Member>` | A member by name |
| `manifest(&self)` | `&Manifest` | The manifest (defaults if the archive has none) |
| `primary(&self)` | `&Member` | The member holding the build's HDF5 file |
| `primary_userblock(&self)` | `Option<u64>` | The primary member's data offset if a stock HDF5 library finds it there by itself (0, or a power of two of at least 512); `None` otherwise |
| `machine_config(&self)` | `Option<&Member>` | The machine configuration member: the manifest's `machine_config`, else a member named `machine_config.h5` |

#### Reading members

| Method | Purpose | Errors |
|---|---|---|
| `read_member_at(&self, member: &Member, offset: u64, buf: &mut [u8]) -> Result<usize, Error>` | Reads up to `buf.len()` bytes of `member` from `offset` within it. Fewer only at its end; zero at the end | `UnsupportedInVersion` for a member that is not stored; `InvalidIndex` for an offset past the end; `IoError` |
| `read_member(&self, member: &Member, limit: u64) -> Result<Vec<u8>, Error>` | The whole member, if it is at most `limit` bytes | `BudgetExceeded` if larger; as above |
| `verify(&self, member: &Member) -> Result<(), Error>` | Checks the member's bytes against its recorded CRC-32. **Reads the whole member**: for ingest and archival, not every query | `Corrupt` on a mismatch; as above |

```rust
use build_log::archive::FileArchive;

let archive = FileArchive::open_path("build.lbl")?;
for member in archive.members() {
    println!("{} ({} bytes)", member.name, member.size);
}
if let Some(config) = archive.machine_config() {
    let bytes = archive.read_member(config, 64 << 20)?;
}
archive.verify(archive.primary())?;
```

#### `Archive::check_done`

```rust
pub fn check_done(&self) -> Result<DoneReport, Error>
```

The archive's part of the **done** check (decision F41): reads every member once and checks it against its CRC-32, then compares what the manifest expects with the members the archive holds. **It reads the whole archive**, the HDF5 member too, so it is the final verification before a capture deletes its local copy, not a check for every query.

A damaged member is listed in `DoneReport::damaged` and does not stop the check; only a failure to read is an error. The answer is about the bytes that were opened: if the reader reports a change (`ReadAt::is_modified`) before or after the reads, the answer is `FileChanged`, never a report. Whether the path still names the file that was verified is a separate question, which `FileArchive::check` answers.

| Error | When |
|---|---|
| `FileChanged` | The file was modified in place before or while it was read. Open it again and check again |
| `UnsupportedInVersion` | A member is compressed or encrypted, so it cannot be read |
| `IoError` | The reader fails |

For a build opened with the facade, `Opened::check_done` adds how the build ended and whether the path still names the file (see [Facade: `Done`](facade.md#done)).

```rust
use build_log::archive::FileArchive;

let archive = FileArchive::open_path("build.lbl")?;
let report = archive.check_done()?; // reads every byte of the archive
if !report.is_done() {
    println!("final: {:?}, damaged: {:?}, missing: {:?}", report.final_state, report.damaged, report.missing);
}
```

### `DoneReport`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DoneReport {
    pub final_state: Option<bool>,
    pub members_checked: usize,
    pub damaged: Vec<String>,
    pub missing: Vec<String>,
    pub skipped: Vec<(String, String)>,
}

impl DoneReport {
    pub fn is_done(&self) -> bool
}
```

What `Archive::check_done` found. Constructed by the library only. Source: [`archive.rs`](../../../rust/archive/src/archive.rs).

| Field | Meaning |
|---|---|
| `final_state` | What the manifest says of the archive being final. `None` if it does not say (an archive written before the done state existed) |
| `members_checked` | How many members were read and checked |
| `damaged` | The members whose bytes do not match their CRC-32 |
| `missing` | The expected members (or folders) that are not in the archive and were not skipped |
| `skipped` | The expected members that were skipped, each with its reason. A skip is recorded and does not stop an archive from being done |

`is_done` is `true` when `final_state` is `Some(true)`, `damaged` is empty and `missing` is empty.

## Files on disk

Not available on `wasm32`. Source: [`file.rs`](../../../rust/archive/src/file.rs).

### `GuardedFile`

```rust
#[derive(Debug)]
pub struct GuardedFile { /* private */ }
```

A file opened for reading and kept as it was opened. On Windows it is opened with a sharing mode that excludes other writers (readers, deletes and atomic replaces are allowed). Implements `ReadAt`; its `len` is the length at open time.

| Method | Returns | Purpose |
|---|---|---|
| `open(path: impl AsRef<Path>)` | `Result<GuardedFile, Error>` | Opens `path` for reading. On Windows, if another process already has it open for writing, this fails with a transient `IoError` |
| `path(&self)` | `&Path` | The path it was opened by |
| `is_modified(&self)` | `bool` | Whether the size or modification time under the open handle changed. One call on the handle; cheap enough before every query |
| `check(&self)` | `FileState` | Compares the open file with what it was and with the path |

### `FileState`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileState { Unchanged, Superseded, Removed, Modified }
```

| Variant | Meaning |
|---|---|
| `Unchanged` | The path names the file that was opened, unchanged |
| `Superseded` | The path now names another file (a new version was put in its place, or the path cannot be inspected). The open handle still reads a consistent older file |
| `Removed` | No file at the path. The open handle still reads what it read |
| `Modified` | The bytes under the open handle changed. What was read is not reliable: open the file again |

### `FileArchive`

```rust
pub type FileArchive = Archive<GuardedFile>;
```

An archive on disk. It has every `Archive` method, plus:

| Method | Returns | Purpose |
|---|---|---|
| `open_path(path: impl AsRef<Path>)` | `Result<FileArchive, Error>` | `GuardedFile::open`, then `Archive::open`. Errors of both, and `Unsealed` while an append note `<path>.append` exists, whatever the file looks like (see [Appending and recovery](#appending-and-recovery)) |
| `path(&self)` | `&Path` | The path the archive was opened by |
| `check(&self)` | `FileState` | As `GuardedFile::check` |
| `is_modified(&self)` | `bool` | As `GuardedFile::is_modified`: the cheap check, for before every query |

## Manifest and members

### `Manifest`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Manifest {
    pub container_version: u64,
    pub primary: Option<String>,
    pub machine_config: Option<String>,
    pub schema_version: Option<i64>,
    pub attachments: Vec<String>,
    pub created_by: Option<String>,
    pub created_utc: Option<String>,
    pub final_state: Option<bool>,
    pub expected: Vec<ExpectedMember>,
}
```

What the `lbl-manifest.json` member says. It names which member is which and holds the done state; a reader trusts the ZIP directory and the HDF5 file for everything else. Source: [`manifest.rs`](../../../rust/archive/src/manifest.rs).

| Field | JSON key | Meaning |
|---|---|---|
| `container_version` | `lbl_container_version` | The archive format version. Absent means 1 |
| `primary` | `primary` | The HDF5 member. Absent: the first `*.h5` member that is not the machine configuration |
| `machine_config` | `machine_config` | The machine configuration member. Absent: a member named `machine_config.h5` |
| `schema_version` | `schema_version` | The build file's version, as a hint only; the HDF5 file's own marker is the authority |
| `attachments` | `attachments` | The names of the other members. An append adds the names of the members it adds |
| `created_by` | `created_by` | What wrote the archive |
| `created_utc` | `created_utc` | When it was written, as text |
| `final_state` | `final` | `Some(false)` while members may still be appended; `Some(true)` once the last append said nothing more will come. `None`: the archive does not say (one written before the done state existed). `seal` always writes it |
| `expected` | `expected` | The members the writer expects, each present or skipped with a reason (see [`ExpectedMember`](#expectedmember)) |

In JSON, `expected` is a list of objects with `name`, `status` (`"present"` or `"skipped"`) and, for a skipped one, `reason`:

```json
{
  "lbl_container_version": 1,
  "primary": "build.h5",
  "final": true,
  "expected": [
    { "name": "images/", "status": "present" },
    { "name": "logs/fpga/1.log", "status": "skipped", "reason": "too large" }
  ]
}
```

| Item | Purpose |
|---|---|
| `Default` | `container_version: CONTAINER_VERSION`, everything else empty (`final_state: None`, no `expected`) |
| `from_json(bytes: &[u8]) -> Result<Manifest, Error>` | Reads a manifest. Unknown keys are ignored and not kept. `Corrupt` if it is not a JSON object; a known key has the wrong type; `lbl_container_version` is not a whole number above zero; `final` is not `true` or `false`; `expected` is not a list; an entry of `expected` is not an object, has no `name`, or has a `status` other than `present` or `skipped`; or a skipped entry has no `reason`, or one that is empty or blank |
| `to_json(&self) -> Vec<u8>` | The manifest as pretty-printed JSON, as a writer stores it (also writes `"schema": "lbl.buildlog"`). `final` is written only when `final_state` is `Some`, and `expected` only when it is not empty |

### `ExpectedMember`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExpectedMember {
    pub name: String,
    pub skipped: Option<String>,
}

impl ExpectedMember {
    pub fn present(name: impl Into<String>) -> Self
    pub fn skipped(name: impl Into<String>, reason: impl Into<String>) -> Self
    pub fn covers(&self, member: &str) -> bool
}
```

A member, or a folder of members, that the writer expects the archive to hold, and what became of it. Source: [`manifest.rs`](../../../rust/archive/src/manifest.rs).

| Item | Meaning |
|---|---|
| `name` | A member's name, or a folder's, which ends in `/` and stands for any member under it (`images/`) |
| `skipped` | `None`: expected to be present. `Some(reason)`: skipped, and why. A build never fails because an attachment is missing, too large or unreadable; the archive records it |
| `present(name)` | An expectation that `name` is in the archive |
| `skipped(name, reason)` | An expectation that was skipped, with the reason |
| `covers(&self, member)` | Whether `member` satisfies this expectation: the same name, or, for a folder, a name that starts with it (`images/` covers `images/camera_1/layer_00001/pre.png` and not `imagesx/a`) |

Writers do not build these directly: `SealOptions` and `AppendOptions` have `expect_member` and `skip_member`.

### `Member`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Member {
    pub name: String,
    pub header_offset: u64,
    pub data_offset: u64,
    pub size: u64,
    pub compressed_size: u64,
    pub crc32: u32,
    pub stored: bool,
}
```

A member as the central directory describes it. Source: [`member.rs`](../../../rust/archive/src/member.rs).

| Field | Meaning |
|---|---|
| `name` | As the archive spells it (`build.h5`, `logs/capture.log`) |
| `header_offset` | Where the member's local header starts |
| `data_offset` | Where its bytes start, as an offset in the archive file: byte `n` of the member is byte `data_offset + n` of the file |
| `size` | The size of its bytes |
| `compressed_size` | The size as stored; equal to `size` for a stored member |
| `crc32` | The recorded CRC-32 |
| `stored` | Not compressed and not encrypted, so readable by range. Other members are listed but cannot be read |

`data_end(&self) -> u64` is one past the member's last byte in the file (`data_offset + compressed_size`).

## Sealing, packing and unsealing

Not available on `wasm32`. Source: [`seal.rs`](../../../rust/archive/src/seal.rs).

### `seal`

```rust
pub fn seal(path: &Path, options: &SealOptions) -> Result<SealReport, Error>
```

Seals the working file at `path` into an archive, in place, with no copy:

1. Find where the HDF5 data ends (from its superblock) and cut off anything after it (the leftovers of an interrupted seal).
2. Read the HDF5 data once, for its CRC-32.
3. Write the ZIP headers of `mimetype` and the HDF5 member into the userblock.
4. Append the machine configuration, the other members and the manifest. Each member's data starts on a 4096-byte boundary.
5. Write the central directory and end records, last. The file is an archive only once they are complete.

**Preconditions:** the file is a working file (HDF5 superblock at byte `USERBLOCK`); no HDF5 handle and no other process has it open; no append note `<path>.append` exists.

The manifest it writes always says whether the archive is final (`final`, from `SealOptions::with_final`, default `false`) and lists the expectations given with `expect_member` and `skip_member`.

| Error | When |
|---|---|
| `ValidationError` | The options name an invalid or duplicate member, an invalid expected name, or a skip without a reason; the file is already sealed (unseal it first); an append note `<path>.append` exists (an append was interrupted: call `recover_append`) |
| `Corrupt` | No HDF5 file at byte 4096; an unknown superblock version; the HDF5 data is truncated; the headers of the first two members do not fit in the userblock (an HDF5 member name that is too long) |
| `IoError` | The file cannot be opened or written. On Windows a reader holding it open gives a transient `IoError` |

### `pack`

```rust
pub fn pack(source: &Path, dest: &Path, options: &SealOptions) -> Result<SealReport, Error>
```

Makes an archive at `dest` from an existing bare HDF5 file: 4096 zero bytes, then the file copied as it is, then `seal`. For a build written as a bare file, and for tests. `dest` is created exclusively and removed again if anything fails. The source is read twice (copy, then CRC), so a writer that starts with `create_working_file` is cheaper.

**Errors:** `ValidationError` if `source` does not start with the HDF5 signature at byte 0, or the options are invalid; `IoError` if `dest` exists or a read or write fails; the errors of `seal` on `dest` (so an append note `<dest>.append` is refused too, and `dest` is removed again).

### `unseal`

```rust
pub fn unseal(path: &Path, limit: u64) -> Result<Detached, Error>
```

Takes every member other than the HDF5 member out of the sealed archive at `path` and cuts the file back to the HDF5 data, which makes it a working file that HDF5 can open for writing.

1. Read the other members into memory and check each against its CRC-32.
2. Write them to a side file `<path>.detached.zip`, atomically (through a `.part` file and a rename).
3. Only then cut the archive back to its HDF5 data.

The side file keeps the done state too (whether the archive was final, and its expectations), so sealing back with `Detached::to_options` restores it.

| Error | When |
|---|---|
| `ValidationError` | A side file already exists (a previous unseal was not finished: use `Detached::load`); the HDF5 member does not start at `USERBLOCK` (not sealed by this library) |
| `Unsealed` | An append note `<path>.append` exists: call `recover_append` first |
| `BudgetExceeded` | The other members together exceed `limit` bytes |
| `Corrupt` | A member fails its CRC-32 check |
| Errors of `FileArchive::open_path`, `IoError` | Opening, writing or cutting fails |

### `Detached`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detached { /* private */ }
```

The members `unseal` took out and the side file holding them.

| Method | Returns | Purpose |
|---|---|---|
| `sidecar(&self)` | `&Path` | The side file |
| `member_names(&self)` | `Vec<&str>` | The names taken out, in the order they will be sealed back (the machine configuration under the name it had) |
| `to_options(&self)` | `SealOptions` | Options that seal them back as they were: HDF5 member name, version hint, machine configuration (and its name), the other members, whether the archive was final, and its expectations |
| `finish(self)` | `Result<(), Error>` | Removes the side file, once the archive is sealed again |
| `load(path: &Path)` | `Result<Option<Detached>, Error>` | Reads the side file of the archive at `path` after a process died between unseal and seal. `None` if there is none; `Corrupt` if it is not an archive |

```rust
use build_log::archive::{seal, unseal, Detached};

let detached = unseal(path, 256 << 20)?;
// ... open `path` with HDF5 for writing and change the build ...
seal(path, &detached.to_options())?;
detached.finish()?;

// After a crash between unseal and seal:
if let Some(detached) = Detached::load(path)? {
    seal(path, &detached.to_options())?;
    detached.finish()?;
}
```

### `SealOptions`

```rust
#[derive(Clone)]
pub struct SealOptions { /* private */ }
```

What `seal` and `pack` put in the archive besides the HDF5 member. Builder methods take and return `Self`. Implements `Debug` and `Default`.

| Method | Default | Purpose |
|---|---|---|
| `new()` | | Seal the HDF5 file and nothing else |
| `with_primary_name(name)` | `"build.h5"` | The HDF5 member's name |
| `with_machine_config(source: MemberSource)` | none | The machine configuration, sealed in as `machine_config.h5` and named in the manifest. Copied as it is |
| `with_machine_config_at(name, source: MemberSource)` | none | The same, sealed in under `name` (such as `machine_configuration/machine_config.h5`). The name follows the rules of any member's |
| `with_member(name, source: MemberSource)` | none | Another member, such as a log or an image |
| `with_schema_version(version: i64)` | none | The build file's version, as a hint in the manifest |
| `with_created_by(created_by)` | `"build-log-archive/<version>"` | The manifest's `created_by` |
| `with_zip64(always: bool)` | `false` | Write ZIP64 fields for every member (a member of 4 GiB or more always gets them). For testing readers with small files |
| `with_final(finalize: bool)` | `false` | Marks the archive final in its manifest: nothing more will be appended, and `append_members` refuses it. The default is not final, because a seal is usually followed by images and logs |
| `expect_member(name)` | none | The archive is expected to hold `name`, a member or a folder (a name ending in `/`). `check_done` reports it missing until it is there |
| `skip_member(name, reason)` | none | `name` was expected and is skipped, with the reason |
| `with_progress(callback: impl Fn(u64, u64) + Send + Sync + 'static)` | none | Called with `(bytes done, bytes in all)` while the HDF5 data is checksummed and members are copied |

An expectation replaces an earlier one of the same name, so a later `expect_member("x")` undoes a `skip_member("x", ...)` and the reverse.

**Member names** must be non-empty, with no leading `/`, no `\`, no `..` and no trailing `/`, and must not repeat or reuse `mimetype`, `lbl-manifest.json`, the HDF5 member's name or (with a machine configuration) the machine configuration's name. **Expected names** follow the same rules, except that a folder's ends in exactly one `/`. A **skip reason** must be text that says something: an empty or blank one is refused. Otherwise `seal` and `pack` return `ValidationError` listing every problem.

```rust
use build_log::archive::{seal, MemberSource, SealOptions};

let options = SealOptions::new()
    .with_machine_config(MemberSource::File("machine_config.h5".into()))
    .with_member("logs/capture.log", MemberSource::Bytes(log_bytes))
    .with_schema_version(18)
    .expect_member("images/")
    .with_progress(|done, total| eprintln!("{done} of {total} bytes"));
let report = seal(path, &options)?;
```

### `MemberSource` and `SealMember`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberSource {
    Bytes(Vec<u8>),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealMember {
    pub name: String,
    pub source: MemberSource,
}
```

| Item | Meaning |
|---|---|
| `MemberSource::Bytes` | Bytes in memory |
| `MemberSource::File` | A file, copied in as it is at seal time |
| `SealMember` | A member to seal in, other than the HDF5 member: its name in the archive and where its bytes come from |

### `SealReport`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SealReport {
    pub members: Vec<Member>,
    pub archive_len: u64,
    pub hdf5_len: u64,
    pub hdf5_crc32: u32,
    pub discarded_bytes: u64,
}
```

| Field | Meaning |
|---|---|
| `members` | The members of the sealed archive, as a reader sees them |
| `archive_len` | The size of the archive file |
| `hdf5_len` | The size of the HDF5 member |
| `hdf5_crc32` | The CRC-32 of the HDF5 member |
| `discarded_bytes` | Bytes after the HDF5 data that were cut off: zero for a cleanly closed working file, more after an interrupted seal |

## Appending and recovery

Not available on `wasm32`. Source: [`seal.rs`](../../../rust/archive/src/seal.rs). The order of the writes and what an interruption leaves are specified in [The `.lbl` archive: Appending](../../archive.md#appending-order-interruption-and-what-it-leaves).

Images and logs are often known only after the seal. `append_members` adds them to a sealed archive and the last append marks it final:

1. A note, `<path>.append`, is written and synced. It records how long the archive was.
2. The new members, the new manifest and the new central directory are written after the end of the file, **the end records last**. Until they are complete, the old directory is still the archive's.
3. The file is synced and the note is removed.

**Existing members are never replaced or moved**, and the HDF5 data is not read. A name that is already in the archive is refused. The old manifest and the old central directory stay in the file as unused bytes (**dead bytes**, `AppendReport::dead_bytes`). A ZIP reader never sees them, but they are not reclaimed, so append in a few large steps rather than one image at a time.

**While the note exists, the archive is not used**, whatever the file looks like (the old archive, the new one, or a torn tail): `FileArchive::open_path` (and so `build_log::open` and `unseal`) gives `Unsealed`, and `seal` and `append_members` give `ValidationError`, until `recover_append` runs. An append that fails while the process is alive puts the file back by itself and removes the note.

Like `seal`, an append needs the file to itself: on Windows a reader that has it open makes the append fail with a transient `IoError`, and a reader on another system sees `Modified`.

### `append_members`

```rust
pub fn append_members(path: &Path, options: &AppendOptions) -> Result<AppendReport, Error>
```

Adds the members of `options` to the sealed archive at `path`, merges the options' expectations into the manifest, sets whether the archive is final, and writes a new central directory, in the order above.

The new manifest keeps everything the old one said, adds the new members to `attachments`, and replaces any expectation of the same name. It is final if the options say `with_final(true)`, and not final otherwise.

| Error | When |
|---|---|
| `ValidationError` | The options are invalid (a bad member name, a name used twice in the options, a reserved name `mimetype` or `lbl-manifest.json`, a bad expected name, a skip without a reason); an append note `<path>.append` exists; the file is not a sealed archive (a working file: seal it first); the archive has no manifest (not sealed by this library); the archive is **final**; a member name is already in the archive (a member is never replaced) |
| `UnsupportedInVersion` | The manifest's container version is newer than `CONTAINER_VERSION` |
| `Corrupt` | The manifest is larger than 1 MiB or malformed; the directory cannot be read |
| `IoError` | The file cannot be opened or written. On Windows a reader holding it open gives a transient `IoError` |

```rust
use build_log::archive::{append_members, AppendOptions, MemberSource};

// later, when the images are known
append_members(path, &AppendOptions::new()
    .with_member("images/camera_1/layer_00001/pre.png", MemberSource::File(png.into())))?;

// the last append: record what was skipped, and say nothing more will come
let report = append_members(path, &AppendOptions::new()
    .with_member("logs/capture.log", MemberSource::Bytes(log_bytes))
    .skip_member("logs/fpga/1.log", "too large")
    .with_final(true))?;
assert!(report.is_final);
```

### `AppendOptions`

```rust
#[derive(Clone, Default)]
pub struct AppendOptions { /* private */ }
```

What `append_members` adds to a sealed archive. Builder methods take and return `Self`. Implements `Debug` and `Default`.

| Method | Default | Purpose |
|---|---|---|
| `new()` | | Options that add nothing; with no other call, an append only rewrites the manifest (not final) |
| `with_member(name, source: MemberSource)` | none | Another member, such as a log or an image. Its name must not be in the archive already |
| `expect_member(name)` | none | The archive is expected to hold `name` (a member, or a folder ending in `/`). Replaces what the manifest said of that name |
| `skip_member(name, reason)` | none | `name` was expected and is skipped, with the reason. Replaces what the manifest said of that name |
| `with_final(finalize: bool)` | not final | Whether the archive is final after this append. `true` is the last append there will be |
| `with_zip64(always: bool)` | `false` | Write ZIP64 fields for every new member |
| `with_progress(callback: impl Fn(u64, u64) + Send + Sync + 'static)` | none | Called with `(bytes done, bytes in all)` while members are copied in |

Member names, expected names and skip reasons follow the rules of [`SealOptions`](#sealoptions).

### `AppendReport`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AppendReport {
    pub members_added: usize,
    pub archive_len: u64,
    pub dead_bytes: u64,
    pub is_final: bool,
}
```

| Field | Meaning |
|---|---|
| `members_added` | How many members were added. The manifest is replaced and not counted |
| `archive_len` | The size of the archive file now |
| `dead_bytes` | Bytes of the old manifest and the old central directory left in the file, unused. Each append leaves the previous ones behind |
| `is_final` | Whether the archive is final now |

### `recover_append`

```rust
pub fn recover_append(path: &Path) -> Result<Recovery, Error>
```

Makes the archive at `path` whole after an `append_members` that was interrupted (the process died, or the machine lost power), and removes the note. Safe to call at any time: with no note it does nothing.

| Error | When |
|---|---|
| `Corrupt` | The note does not say how long the archive was; the file is shorter than it was before the append; the file does not read as an archive after it is cut back |
| `IoError` | The note or the file cannot be read, written or removed |

```rust
use build_log::archive::{recover_append, Recovery};

match recover_append(path)? {
    Recovery::NothingToRecover => {}
    Recovery::Finished => println!("the last append had finished"),
    Recovery::RolledBack => println!("the last append was undone; append again"),
}
```

### `Recovery`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery { NothingToRecover, Finished, RolledBack }
```

What `recover_append` found.

| Variant | Meaning |
|---|---|
| `NothingToRecover` | No append was under way, or it had not written a byte (the note is removed) |
| `Finished` | The append had written everything and only its note was left: the archive is kept as appended |
| `RolledBack` | The append had not finished: the file is cut back to its length before the append, and can be appended to again |

## See also

- [The `.lbl` archive](../../archive.md): the format specification, with the order of seal, append and unseal.
- [Archives](../guide/tasks/archives.md): the task guide.
- [Facade](facade.md): `Opened::archive`, `Opened::check_file`, `Opened::check_done` and `Done`, and `io::create_working_file`.
- [IO](io.md): how `open` detects an archive and guards its source.
- [Capabilities and errors](model/capabilities-errors.md): `ContainerKind` and the error kinds used here.
