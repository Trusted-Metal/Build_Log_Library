# Archives

This page explains the `.lbl` archive: what it holds, how it is laid out, and how to read, seal, unseal and pack one. Use it if your application reads the extra members of a build (the machine configuration, logs, images) or if it writes builds of a version that lives in an archive.

## What an archive is

An `.lbl` file is a **ZIP archive whose members are stored, never compressed**. Because nothing is compressed, every byte of a member sits at a known offset in the file and can be read without reading anything else.

- One member holds the build: the HDF5 file, named `build.h5` by default.
- The other members travel with the build: the machine configuration file (`machine_config.h5`), logs and images. The library lists them and hands out their bytes, but it never interprets them.

Which kind of file a build lives in depends on its version:

| File version | Lives in | Extension | `ContainerKind` |
|---|---|---|---|
| 17 and earlier | a bare HDF5 file | `.h5`, `.hdf5` | `BareHdf5` |
| 18 and later | an `.lbl` archive | `.lbl` | `Archive` |

Each adapter declares the container that its version lives in. The dispatcher does not contain a rule such as "18 or higher". The archive layer, the container rules and the error kinds are complete and tested with mock versions. The V18 adapter is not built yet, so no production version opens from an archive today (see [Status and roadmap](../contributors/status-and-roadmap.md)).

The archive format is in the crate `build-log-archive` ([`rust/archive`](../../../../rust/archive)). It has no HDF5 dependency and treats the HDF5 member as bytes. The IO layer adds detection, the guarded source and the working file ([`rust/io/src/container`](../../../../rust/io/src/container)).

## The layout

```mermaid
flowchart TD
    A["byte 0: local header and content of 'mimetype'"] --> B["local header of build.h5, padded to end at byte 4096"]
    B --> C["byte 4096: build.h5, the HDF5 data as HDF5 wrote it"]
    C --> D["machine_config.h5 (optional, data aligned to 4096)"]
    D --> E["other members such as logs (optional, data aligned to 4096)"]
    E --> F["lbl-manifest.json (data aligned to 4096)"]
    F --> G["central directory, ZIP64 end record and locator, end record"]
```

| Part | What it is |
|---|---|
| `mimetype` | The first member. It holds the text `application/vnd.lbl+zip` (`MIMETYPE`), so a tool can tell the file type from the first bytes. If present, a reader checks it. An archive whose `mimetype` holds other text is refused as `Corrupt`. |
| HDF5 member | Its data starts at byte **4096** (`USERBLOCK`). The local headers of the first two members fit in those first 4096 bytes. |
| Other members | Each member's data starts at a multiple of 4096, so reads line up with disk blocks. The padding is an extra field of the local header. |
| Manifest | `lbl-manifest.json` (`MANIFEST_MEMBER`): which member is which, a version hint, and who wrote the archive. See [The manifest](#the-manifest). |
| Central directory | It is written **last**. The ZIP64 end record and its locator are always written, so a reader uses the same path for every file size. A member uses ZIP64 fields when it is 4 GiB or larger, when it starts at or beyond 4 GiB, or when `SealOptions::with_zip64(true)` asks for them. |

A reader takes the start of a member's data from the member's **local** header and checks it against the central directory.

### Why a stock HDF5 library reads it

HDF5 looks for its superblock at byte 0, and then at 512, 1024, 2048, 4096 and so on. It treats the bytes before the superblock as a *userblock* and ignores them. The archive puts the HDF5 data at byte 4096, so a stock HDF5 library (1.10.8 to 2.x) opens the `.lbl` file directly and reads the build from the first member. This needs no extraction, no copy and no custom driver, and it is as fast as reading a bare file.

`Archive::primary_userblock` returns the offset at which HDF5 finds the HDF5 member without help. That offset is byte 0 or a power of two from 512 up. An archive that this library sealed always returns `Some(4096)`. An archive whose HDF5 member starts elsewhere is refused on open with `UnsupportedInVersion`.

## The life of an archive

```mermaid
stateDiagram-v2
    state "Working file" as Working
    state "Sealed archive" as Sealed
    state "Unsealed (side file kept)" as Unsealed
    state "Bare HDF5 file" as Bare
    [*] --> Working: create_working_file
    Working --> Working: the writer writes the build
    Working --> Sealed: seal
    Bare --> Sealed: pack
    Sealed --> Sealed: open and read members
    Sealed --> Unsealed: unseal
    Unsealed --> Unsealed: HDF5 writes to the build
    Unsealed --> Sealed: seal again with the detached members
```

1. **Working file.** A writer calls `create_working_file(path)` with the **final path** of the archive. The call creates an HDF5 file with a 4096-byte userblock and returns the HDF5 `File`. The writer writes the build into it as the build runs, then drops it. The file is created exclusively, so an existing path is an error and nothing is overwritten. Until it is sealed, opening it fails with `Unsealed`.
2. **Seal.** `seal(path, &options)` turns the working file into an archive in place, without copying it (see [Sealing](#sealing)). A sealed archive is not modified again. To publish a new version, write it next to the old one and rename it over the old one.
3. **Read.** An open reads the central directory, the `mimetype` and the manifest, and nothing else. It costs the same for a megabyte as for a terabyte. Members are read by range.
4. **Unseal and seal again.** To change the HDF5 member of a sealed archive, call `unseal` first, let HDF5 write, then call `seal` again (see [Changing a sealed archive](#changing-a-sealed-archive)).
5. **Pack.** `pack(source, dest, &options)` makes an archive from an existing bare HDF5 file.

## Reading an archive

### Through `open`

`build_log::open` accepts a bare file or an archive and decides which it is from the content. For an archive, it keeps the file open and guarded. It also gives access to the archive's members:

```rust
use build_log::archive::FileState;

let opened = build_log::open("build.lbl")?;
println!("{:?}", opened.container()); // ContainerKind::Archive or ContainerKind::BareHdf5

if let Some(archive) = opened.archive() {
    for member in archive.members() {
        println!("{}: {} bytes at {}", member.name, member.size, member.data_offset);
    }
    if let Some(config) = archive.machine_config() {
        // a range of the member, without reading the rest
        let mut head = [0u8; 8];
        let n = archive.read_member_at(config, 0, &mut head)?;
        println!("{n} bytes read");
    }
}

match opened.check_file() {
    Some(FileState::Unchanged) | None => {}
    Some(state) => println!("the file is now {state:?}"),
}
```

`Opened::archive` and `Opened::check_file` return `None` for a bare HDF5 file, because bare files are not watched.

`open` checks the file in this order:

1. **Kind of file.** The first bytes and the extension decide (see [Detection](#detection)). An archive is opened here and kept open. A working file is `Unsealed`, and a damaged archive is `Corrupt`.
2. **Marker.** The version marker is read from the HDF5 member. A version with no adapter is `UnsupportedVersion`. That error comes before any container check.
3. **Container.** The version's declared container must match the file's kind, or the open fails with `WrongContainer`.
4. **Guard.** A source read from an archive is wrapped in a `GuardedSource`, which checks before every call that the file has not changed in place.

`open_at` gets a group from a file that the caller holds open. It does not look at the container, and its `Opened::archive` is `None`. For `open_at`, `Opened::container` reports the kind that the version declares.

### Detection

`build_log_io::container::detect` combines what `Sniff::of` finds in the first bytes with the extension that `extension_kind` reads (in any case):

| Content | Extension `.lbl` | Extension `.h5` or `.hdf5` | Any other extension, or none |
|---|---|---|---|
| HDF5 signature at byte 0 | `WrongContainer` | bare HDF5 file | bare HDF5 file |
| ZIP local header at byte 0, or HDF5 signature at byte 4096 | archive | `WrongContainer` | archive |

So an unfinished download or a temporary name lets the content decide. A file that matches neither row (or cannot be read) is handed to HDF5 as is, which reports the problem in the library's usual terms.

`Sniff` has four values:

| `Sniff` | The file has |
|---|---|
| `Hdf5` | the HDF5 signature at byte 0 |
| `Archive` | a ZIP local header at byte 0: a sealed archive, or one whose seal was interrupted |
| `WorkingFile` | zeros where an archive's headers go, and the HDF5 signature at byte 4096 |
| `Unknown` | none of these |

### Directly, without HDF5

The archive layer works without HDF5. `FileArchive::open_path` opens an archive on disk, and `Archive::open` opens any `ReadAt` source, such as a `Vec<u8>` in a test or on `wasm32`:

```rust
use build_log::archive::FileArchive;

let archive = FileArchive::open_path("build.lbl")?;
let primary = archive.primary();            // the HDF5 member
let manifest = archive.manifest();          // defaults if there is no manifest
let log = archive.find("logs/capture.log"); // Option<&Member>

// a whole member, refused with BudgetExceeded if it is larger than the limit
if let Some(log) = log {
    let bytes = archive.read_member(log, 1 << 20)?;
}

// check every member against its CRC-32 (this reads every byte)
for member in archive.members() {
    archive.verify(member)?;
}
```

`Sniff::of` tells what a file is from its first bytes. It returns `std::io::Result`, not the library's `Error`, so call it where `?` converts I/O errors:

```rust
use build_log::archive::Sniff;

fn sniff(path: &str) -> std::io::Result<Sniff> {
    Sniff::of(&std::fs::File::open(path)?) // Hdf5, Archive, WorkingFile or Unknown
}
```

Range reads:

- `read_member_at(member, offset, buf)` reads up to `buf.len()` bytes and returns fewer only at the end of the member. It returns `0` at the end, and `InvalidIndex` for an offset past the end.
- Only a stored member can be read. A compressed or encrypted member is listed (`Member::stored` is `false`), but reading it fails with `UnsupportedInVersion`. If the HDF5 member itself is not stored, the open fails.
- Reads take no cursor (`ReadAt`), so many threads can read one archive at once.

`verify` reads the whole member, so call it at ingest or archival time, not on every query. For per-read integrity of the samples, the datasets need HDF5's own checksum filter.

### The manifest

`lbl-manifest.json` describes the archive. The archive's own directory and the HDF5 file are the authority, and the manifest only names which member is which.

| JSON key | `Manifest` field | Meaning |
|---|---|---|
| `lbl_container_version` | `container_version` | The archive format version. This library reads format `1` (`CONTAINER_VERSION`), and a newer one is `UnsupportedInVersion`. |
| `primary` | `primary` | The HDF5 member. If absent, the first `*.h5` member that is not `machine_config.h5`. |
| `machine_config` | `machine_config` | The machine configuration member. If absent, a member named `machine_config.h5`. |
| `schema_version` | `schema_version` | The file version, as a hint. The marker in the HDF5 file is the authority. |
| `attachments` | `attachments` | The names of the other members. |
| `created_by`, `created_utc` | `created_by`, `created_utc` | What wrote the archive, and when. |

A reader ignores unknown keys. A known key with the wrong type is `Corrupt`.

## Writing an archive

### Sealing

A writer of a version that lives in an archive follows these steps:

```rust
use build_log::archive::{seal, MemberSource, SealOptions};
use build_log::io::create_working_file;

let path = std::path::Path::new("D:/builds/build-0042.lbl");

// 1. the working file, at the final path
let file = create_working_file(path)?;
// 2. ... write the build into `file` with the HDF5 binding (build_log::hdf5) ...
drop(file); // 3. close it: no HDF5 handle may be open when sealing

// 4. seal it in place
let options = SealOptions::new()
    .with_machine_config(MemberSource::File("D:/machine/config.h5".into()))
    .with_member("logs/capture.log", MemberSource::Bytes(log_bytes))
    .with_schema_version(18)
    .with_progress(|done, total| println!("{done} of {total} bytes"));
let report = seal(path, &options)?;
println!("{} bytes, HDF5 CRC-32 {:08x}", report.archive_len, report.hdf5_crc32);
```

`seal` works in this order, so an interruption leaves a working file and never a damaged archive:

1. It reads where the HDF5 data ends from the HDF5 superblock and cuts off anything after that point, such as the leftovers of an interrupted seal. `SealReport::discarded_bytes` reports how much was cut.
2. It reads the HDF5 data once to compute its CRC-32, reporting progress as it goes.
3. It writes the headers of `mimetype` and the HDF5 member into the userblock.
4. It appends the machine configuration, the other members and the manifest.
5. It writes the central directory and the end records **last**. The file is an archive only once they are complete.

If a seal is interrupted, opening the file gives `Unsealed`, and calling `seal` again completes it.

`seal` refuses these cases:

| Case | Error |
|---|---|
| A member name is empty, starts with `/`, contains `\` or `..`, ends with `/`, is used twice, or is a reserved name (`mimetype`, `lbl-manifest.json`, the HDF5 member's name, `machine_config.h5` when a machine configuration is given). This is checked before anything is written. | `ValidationError` |
| The file is already sealed | `ValidationError` |
| There is no HDF5 superblock at byte 4096, or the HDF5 data is truncated | `Corrupt` |
| A member file changes size while it is copied in | `ValidationError` |
| Another process has the file open (Windows) | `IoError` with `transient: true` |

`SealOptions` builder methods:

| Method | Default | Effect |
|---|---|---|
| `with_primary_name(name)` | `build.h5` | The name of the HDF5 member. |
| `with_machine_config(source)` | none | Seals the source in as `machine_config.h5` and names it in the manifest. It is copied as is. |
| `with_member(name, source)` | none | Adds another member, such as a log or an image. |
| `with_schema_version(v)` | none | The version hint written to the manifest. |
| `with_created_by(text)` | `build-log-archive/<version>` | The manifest's `created_by`. |
| `with_zip64(true)` | `false` | Writes ZIP64 fields for every member, so readers can be tested with small files. |
| `with_progress(f)` | none | Calls `f(done, total)` while the HDF5 data is checksummed and while members are copied in. |

`MemberSource` is either `Bytes(Vec<u8>)` (in memory) or `File(PathBuf)` (copied in as it is at seal time). `SealMember` pairs a name with a `MemberSource`.

### Packing a bare file

`pack(source, dest, &options)` writes 4096 zero bytes to `dest`, copies the bare HDF5 file after them, and seals the result. Use it for a build that was written as a bare file, or in tests.

- `dest` is created exclusively, and is removed again if the seal fails.
- The source must have the HDF5 signature at byte 0, or `pack` fails with `ValidationError`.
- The source is read twice: once to copy it and once to compute the CRC-32. A writer that starts from `create_working_file` pays for one pass only.

### Changing a sealed archive

HDF5 writes new data after the end of its own data, which is exactly where the archive keeps its other members. When it closes, HDF5 also cuts the file back to its own end. So **opening a sealed archive for writing with HDF5 destroys it, even to change one attribute.** Unseal it first:

```rust
use build_log::archive::{seal, unseal};

// 1. move the other members to a side file, then cut the file back to the HDF5 data
let detached = unseal(path, 64 << 20)?;
{
    // 2. the file is a working file again: HDF5 may write to it
    let file = build_log::hdf5::File::open_rw(path).expect("HDF5 opens the working file");
    // ...
}
// 3. put the members back
seal(path, &detached.to_options())?;
// 4. remove the side file
detached.finish()?;
```

How `unseal(path, limit)` protects the members:

- It reads the other members into memory and checks each one against its CRC-32. It fails with `BudgetExceeded` if together they exceed `limit` bytes.
- It writes them to a side file, `<name>.detached.zip`, next to the archive. The side file is written to a temporary name and then renamed, so it either exists whole or not at all.
- It cuts the archive only after the side file is in place.

Recovery and restrictions:

- If the process dies before the archive is sealed again, `Detached::load(path)` reads the side file back and returns `Some(Detached)`. Seal with its `to_options()` and then call `finish()`.
- `unseal` refuses to run while a side file exists (`ValidationError`).
- It also refuses an archive whose HDF5 member does not start at byte 4096, because such an archive was not sealed by this library.

`Detached` also has `sidecar()` (the side file's path) and `member_names()`.

## Changes to the file while it is open

The offsets of an archive, and everything HDF5 has cached, are only valid for the bytes that were there when the file was opened. `FileArchive` (an `Archive<GuardedFile>`) therefore keeps the file open, and the source read from it is guarded.

| Situation | Windows | Other systems |
|---|---|---|
| A writer opens the file while a reader has it open | Refused. The archive is opened with a sharing mode that allows readers and deletion but not writers. `seal` and `unseal` are refused too, with a transient `IoError`. | Not prevented, but detected (next row). |
| The bytes under the open file change | Cannot happen. | Every later call on the source fails with `FileChanged`. |
| A reader opens the file while a writer has it | `IoError` with `transient: true`, which can be retried. | Not prevented. |
| A new version is renamed over the file | Allowed. The source keeps reading the file it opened, and `check` reports `Superseded`. | The same. |
| The file is deleted | Allowed. The source keeps reading, and `check` reports `Removed`. | The same. |

The checks:

- `FileArchive::check()` (and `Opened::check_file()`) compares the open handle with the path and returns a `FileState`: `Unchanged`, `Superseded`, `Removed` or `Modified`. It makes two `stat`-like calls.
- `FileArchive::is_modified()` is the cheap form. It looks only at the handle's size and modification time, and the guarded source calls it before every call.
- Handing over the source with `Opened::into_source` keeps the archive open and guarded for as long as the source lives.

## Errors

| Error kind | When | Retry? |
|---|---|---|
| `Unsealed` | The file is a working file, or a seal or unseal was interrupted. | Yes: it opens once it is sealed. |
| `WrongContainer { found, expected, detail }` | The extension contradicts the content, or the version lives in the other kind of file (a V18-style version in a bare `.h5`, or a bare version inside an `.lbl`). | No. |
| `FileChanged` | The archive changed in place under an open source. Close the source and open the file again. | Yes, after reopening. |
| `Corrupt` | A damaged directory, a ZIP file that is not an `.lbl`, a bad manifest, or a CRC-32 mismatch reported by `verify`. | No. |
| `UnsupportedInVersion` | A newer archive format, a compressed HDF5 member, an HDF5 member at an offset that HDF5 does not search, or a range read of a compressed member. | No. |
| `BudgetExceeded` | `read_member` or `unseal` would read more than the given limit. | Yes, with a larger limit. |
| `IoError { transient: true, .. }` | On Windows, another process holds the file in a way that excludes this one. | Yes. |

See [Errors](errors.md) for how to handle error kinds in general.

## Pitfalls

- **Do not open a sealed archive for writing with HDF5.** It destroys the archive. Unseal it first.
- **Close every HDF5 handle before `seal`.** That includes the `File` that `create_working_file` returned and any open source.
- **A leftover side file blocks the next unseal.** If `<name>.detached.zip` exists, a previous unseal did not finish. Recover it with `Detached::load`, seal, then `finish`.
- **Do not call `verify` on every query.** It reads the whole member.
- **Bare files are not watched.** `check_file()` is `None` for them, and nothing stops another process from changing them.
- **Limits are bytes.** Choose the limit for `read_member` and `unseal` so that an unexpectedly large attachment is never read into memory.

## Feature gates

| Item | Gate |
|---|---|
| `build_log::archive` (the whole crate `build-log-archive`) | *(feature `archive`)*, which `hdf5` turns on |
| `FileArchive`, `GuardedFile`, `FileState`, `seal`, `unseal`, `pack`, `SealOptions`, `Detached` | *(feature `archive`)*, and not on `wasm32` |
| `build_log::io::create_working_file`, `Opened::archive`, `Opened::check_file` | *(feature `hdf5`)* |

## Next

[Errors](errors.md)

## See also

- [Archive reference](../../reference/archive.md): every type and function of `build-log-archive`.
- [IO reference](../../reference/io.md): `detect`, `GuardedSource`, `create_working_file`.
- [Facade reference](../../reference/facade.md): `open`, `Opened::container`, `Opened::archive`, `Opened::check_file`.
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `ContainerKind` and the error kinds.
- Sources: [`rust/archive/src/lib.rs`](../../../../rust/archive/src/lib.rs), [`rust/archive/src/seal.rs`](../../../../rust/archive/src/seal.rs), [`rust/archive/src/file.rs`](../../../../rust/archive/src/file.rs), [`rust/io/src/container/detect.rs`](../../../../rust/io/src/container/detect.rs), and the end-to-end example [`rust/io/examples/lbl_check.rs`](../../../../rust/io/examples/lbl_check.rs).
