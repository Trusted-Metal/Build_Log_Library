# Archives

This page explains the `.lbl` archive: what it holds, how it is laid out, and how to read, seal, append to, check, unseal and pack one. Use it if your application reads the extra members of a build (the machine configuration, logs, images), if it writes builds of a version that lives in an archive, or if it must decide when a captured archive is complete and safe to keep as the only copy.

The format itself is specified in [The `.lbl` archive](../../../archive.md); this page shows how to use it.

## What an archive is

An `.lbl` file is a **ZIP archive whose members are stored, never compressed**. Because nothing is compressed, every byte of a member sits at a known offset in the file and can be read without reading anything else.

- One member holds the build: the HDF5 file, named `build.h5` by default.
- The other members travel with the build: the machine configuration file (`machine_config.h5`), logs and images. The library lists them and hands out their bytes, but it never interprets them.

Which kind of file a build lives in depends on its version:

| File version | Lives in | Extension | `ContainerKind` |
|---|---|---|---|
| 17 and earlier | a bare HDF5 file | `.h5`, `.hdf5` | `BareHdf5` |
| 18 and later | an `.lbl` archive | `.lbl` | `Archive` |

Each adapter declares the container that its version lives in. The dispatcher does not contain a rule such as "18 or higher". The V18 adapter reads V18 builds from an archive (registered as `"18"`, container `Archive`); its writer is not registered yet, so a writer seals and appends with the functions below (see [Status and roadmap](../contributors/status-and-roadmap.md)).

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
    G --> H["after an append: new members, new manifest, new central directory and end records"]
```

| Part | What it is |
|---|---|
| `mimetype` | The first member. It holds the text `application/vnd.lbl+zip` (`MIMETYPE`), so a tool can tell the file type from the first bytes. If present, a reader checks it. An archive whose `mimetype` holds other text is refused as `Corrupt`. |
| HDF5 member | Its data starts at byte **4096** (`USERBLOCK`). The local headers of the first two members fit in those first 4096 bytes. |
| Other members | Each member's data starts at a multiple of 4096, so reads line up with disk blocks. The padding is an extra field of the local header. |
| Manifest | `lbl-manifest.json` (`MANIFEST_MEMBER`): which member is which, a version hint, who wrote the archive, and the done state. See [The manifest](#the-manifest). |
| Central directory | It is written **last**. The ZIP64 end record and its locator are always written, so a reader uses the same path for every file size. A member uses ZIP64 fields when it is 4 GiB or larger, when it starts at or beyond 4 GiB, or when `SealOptions::with_zip64(true)` asks for them. |
| After an append | The new members, a new manifest and a new central directory follow the old end records. The old manifest and directory stay in the file as unused bytes; a ZIP reader follows the last end records and never sees them. |

A reader takes the start of a member's data from the member's **local** header and checks it against the central directory.

### Why a stock HDF5 library reads it

HDF5 looks for its superblock at byte 0, and then at 512, 1024, 2048, 4096 and so on. It treats the bytes before the superblock as a *userblock* and ignores them. The archive puts the HDF5 data at byte 4096, so a stock HDF5 library (1.10.8 to 2.x) opens the `.lbl` file directly and reads the build from the first member. This needs no extraction, no copy and no custom driver, and it is as fast as reading a bare file.

`Archive::primary_userblock` returns the offset at which HDF5 finds the HDF5 member without help. That offset is byte 0 or a power of two from 512 up. An archive that this library sealed always returns `Some(4096)`. An archive whose HDF5 member starts elsewhere is refused on open with `UnsupportedInVersion`.

## The life of an archive

```mermaid
stateDiagram-v2
    state "Working file" as Working
    state "Sealed archive, not final" as Sealed
    state "Final archive" as Final
    state "Append interrupted (note left)" as Interrupted
    state "Unsealed (side file kept)" as Unsealed
    state "Bare HDF5 file" as Bare
    [*] --> Working: create_working_file
    Working --> Working: the writer writes the build
    Working --> Sealed: seal
    Bare --> Sealed: pack
    Sealed --> Sealed: append_members
    Sealed --> Final: append_members with with_final(true)
    Sealed --> Interrupted: the process dies during an append
    Interrupted --> Sealed: recover_append
    Final --> Final: open, read members, check_done
    Sealed --> Unsealed: unseal
    Final --> Unsealed: unseal
    Unsealed --> Unsealed: HDF5 writes to the build
    Unsealed --> Sealed: seal again with the detached members
```

1. **Working file.** A writer calls `create_working_file(path)` with the **final path** of the archive. The call creates an HDF5 file with a 4096-byte userblock and returns the HDF5 `File`. The writer writes the build into it as the build runs, then drops it. The file is created exclusively, so an existing path is an error and nothing is overwritten. Until it is sealed, opening it fails with `Unsealed`.
2. **Seal.** `seal(path, &options)` turns the working file into an archive in place, without copying it (see [Sealing](#sealing)). The archive is not final unless `SealOptions::with_final(true)` says so.
3. **Append, and finish.** `append_members(path, &options)` adds members known only after the seal, such as images and logs, without touching the HDF5 member or any member already written. The last append says `with_final(true)`, and a final archive takes no more (see [Appending members](#appending-members)). If an append is interrupted, `recover_append` makes the archive whole.
4. **Read.** An open reads the central directory, the `mimetype` and the manifest, and nothing else. It costs the same for a megabyte as for a terabyte. Members are read by range.
5. **Check.** `check_done` reads the whole archive once and says whether it is final, intact and holds every member it expects (see [Checking whether an archive is done](#checking-whether-an-archive-is-done)).
6. **Unseal and seal again.** To change the HDF5 member of a sealed archive, call `unseal` first, let HDF5 write, then call `seal` again (see [Changing a sealed archive](#changing-a-sealed-archive)). The done state is carried across.
7. **Pack.** `pack(source, dest, &options)` makes an archive from an existing bare HDF5 file.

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

1. **Kind of file.** The first bytes and the extension decide (see [Detection](#detection)). An archive is opened here and kept open. A working file, or an archive whose append was interrupted (an append note is next to it), is `Unsealed`, and a damaged archive is `Corrupt`.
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

`lbl-manifest.json` describes the archive. The archive's own directory and the HDF5 file are the authority, and the manifest only names which member is which and records the done state.

| JSON key | `Manifest` field | Meaning |
|---|---|---|
| `lbl_container_version` | `container_version` | The archive format version. This library reads format `1` (`CONTAINER_VERSION`), and a newer one is `UnsupportedInVersion`. |
| `primary` | `primary` | The HDF5 member. If absent, the first `*.h5` member that is not `machine_config.h5`. |
| `machine_config` | `machine_config` | The machine configuration member. If absent, a member named `machine_config.h5`. |
| `schema_version` | `schema_version` | The file version, as a hint. The marker in the HDF5 file is the authority. |
| `attachments` | `attachments` | The names of the other members. |
| `created_by`, `created_utc` | `created_by`, `created_utc` | What wrote the archive, and when. |
| `final` | `final_state` | `false` while members may still be appended, `true` once the last append said nothing more will come. Absent (`None`) in an archive written before the done state existed. |
| `expected` | `expected` | A list of `{name, status, reason}`: each member the writer expects, `"present"` or `"skipped"` with a reason. A name ending in `/` stands for any member under that folder. |

A reader ignores unknown keys. A known key with the wrong type is `Corrupt`, and so is a skipped entry of `expected` without a reason, or with an empty or blank one: a skip is never left unexplained.

```json
{
  "lbl_container_version": 1,
  "primary": "build.h5",
  "attachments": ["logs/capture.log", "images/camera_1/layer_00001/pre.png"],
  "final": true,
  "expected": [
    { "name": "images/", "status": "present" },
    { "name": "logs/fpga/1.log", "status": "skipped", "reason": "too large" }
  ]
}
```

## Checking whether an archive is done

A capture that keeps a local copy of a build deletes it only when the archive is **done**: final, every member intact, and every expected member present or recorded as skipped. `check_done` answers that.

> **Warning:** `check_done` reads **every byte of the archive**, the HDF5 member too, to check each member against its CRC-32. On a large build it takes as long as reading the whole file. Call it once, as the final verification before deleting a copy, never on every query.

For a build, use `Opened::check_done`. It adds how the build ended, from the build's own record, and whether the path still names the file that was verified:

```rust
let opened = build_log::open("D:/builds/build-0042.lbl")?;
let done = opened.check_done()?; // reads the whole archive
if done.is_done() {
    // the build is complete, the archive is final and whole, and the path still names it
    std::fs::remove_file("C:/capture/build-0042.local.lbl")?;
} else {
    println!("outcome: {:?}, file: {:?}", done.outcome, done.file);
    if let Some(report) = &done.archive {
        println!("final: {:?}", report.final_state);
        println!("damaged: {:?}", report.damaged);
        println!("missing: {:?}", report.missing);
        println!("skipped: {:?}", report.skipped);
    }
}
```

`Done::is_done()` needs all three: `outcome` is `Outcome::Complete`, `archive` is a `DoneReport` whose `is_done()` is true, and `file` is `Some(FileState::Unchanged)`. A bare HDF5 file has no archive (`archive` and `file` are `None`), so it is never done in this sense.

Without HDF5, `FileArchive::check_done` (or `Archive::check_done` over any `ReadAt`) gives the archive's part only, a `DoneReport`:

| `DoneReport` field | Meaning |
|---|---|
| `final_state` | What the manifest says: `Some(true)`, `Some(false)`, or `None` if it does not say. |
| `members_checked` | How many members were read. |
| `damaged` | Members whose bytes do not match their CRC-32. A damaged member is reported here, not as an error. |
| `missing` | Expected members (or folders) that are not in the archive and were not skipped. |
| `skipped` | Expected members that were skipped, each with its reason. A skip does not stop an archive from being done. |

If the file changes in place before or while it is read, `check_done` fails with `FileChanged` rather than give a report: what it read mixes two versions. Open the file again and check again.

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

// 4. seal it in place; images and logs that are not ready yet are appended later
let options = SealOptions::new()
    .with_machine_config(MemberSource::File("D:/machine/config.h5".into()))
    .with_member("logs/capture.log", MemberSource::Bytes(log_bytes))
    .with_schema_version(18)
    .expect_member("images/")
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

If a **seal** is interrupted, opening the file gives `Unsealed`, and calling `seal` again completes it: it cuts off what the first attempt appended and starts over. This is not the same as an interrupted **append**, which leaves an append note next to the archive. Calling `seal` again does not recover an append; it is refused while the note exists. Call `recover_append` instead (see [Recovering an interrupted append](#recovering-an-interrupted-append)).

`seal` refuses these cases:

| Case | Error |
|---|---|
| A member name is empty, starts with `/`, contains `\` or `..`, ends with `/`, is used twice, or is a reserved name (`mimetype`, `lbl-manifest.json`, the HDF5 member's name, the machine configuration's name when one is given). An expected name is not a member or folder name, or a skip has an empty or blank reason. This is checked before anything is written. | `ValidationError` |
| The file is already sealed | `ValidationError` |
| An append note `<path>.append` exists (an append was interrupted) | `ValidationError` |
| There is no HDF5 superblock at byte 4096, or the HDF5 data is truncated | `Corrupt` |
| A member file changes size while it is copied in | `ValidationError` |
| Another process has the file open (Windows) | `IoError` with `transient: true` |

`SealOptions` builder methods:

| Method | Default | Effect |
|---|---|---|
| `with_primary_name(name)` | `build.h5` | The name of the HDF5 member. |
| `with_machine_config(source)` | none | Seals the source in as `machine_config.h5` and names it in the manifest. It is copied as is. |
| `with_machine_config_at(name, source)` | none | The same, under another name, such as `machine_configuration/machine_config.h5`. |
| `with_member(name, source)` | none | Adds another member, such as a log or an image. |
| `with_schema_version(v)` | none | The version hint written to the manifest. |
| `with_created_by(text)` | `build-log-archive/<version>` | The manifest's `created_by`. |
| `with_zip64(true)` | `false` | Writes ZIP64 fields for every member, so readers can be tested with small files. |
| `with_final(true)` | `false` | Marks the archive final: nothing will be appended. Use it when everything is known at the seal. |
| `expect_member(name)` | none | Records that the archive is expected to hold `name`, a member or a folder ending in `/`. `check_done` reports it missing until it is there. |
| `skip_member(name, reason)` | none | Records that `name` was expected and skipped, and why. |
| `with_progress(f)` | none | Calls `f(done, total)` while the HDF5 data is checksummed and while members are copied in. |

A later `expect_member` or `skip_member` of the same name replaces the earlier one.

`MemberSource` is either `Bytes(Vec<u8>)` (in memory) or `File(PathBuf)` (copied in as it is at seal time). `SealMember` pairs a name with a `MemberSource`.

### Packing a bare file

`pack(source, dest, &options)` writes 4096 zero bytes to `dest`, copies the bare HDF5 file after them, and seals the result. Use it for a build that was written as a bare file, or in tests.

- `dest` is created exclusively, and is removed again if the seal fails.
- The source must have the HDF5 signature at byte 0, or `pack` fails with `ValidationError`.
- The source is read twice: once to copy it and once to compute the CRC-32. A writer that starts from `create_working_file` pays for one pass only.

### Appending members

Images and logs are often known only after the seal. `append_members(path, &options)` adds them to the sealed archive, replaces its manifest and writes a new central directory. It **never touches the HDF5 member or any member already written**, and it does not read the HDF5 data, so an append costs only the bytes it adds.

```rust
use build_log::archive::{append_members, AppendOptions, MemberSource};

// any number of appends while the capture runs
append_members(path, &AppendOptions::new()
    .with_member("images/camera_1/layer_00001/pre.png", MemberSource::File(png_path.into()))
    .with_member("images/camera_1/layer_00002/pre.png", MemberSource::File(png_path_2.into())))?;

// the last one: what is left, what was skipped and why, and "nothing more will come"
let report = append_members(path, &AppendOptions::new()
    .with_member("logs/opcua.log", MemberSource::Bytes(opcua_log))
    .skip_member("logs/fpga/1.log", "larger than the attachment limit")
    .with_final(true))?;
println!("{} added, {} dead bytes, final: {}", report.members_added, report.dead_bytes, report.is_final);
```

`AppendOptions` builder methods:

| Method | Default | Effect |
|---|---|---|
| `with_member(name, source)` | none | Adds a member. Its name must not be in the archive already. |
| `expect_member(name)` | none | Records that `name` (a member, or a folder ending in `/`) is expected. Replaces what the manifest said of that name. |
| `skip_member(name, reason)` | none | Records that `name` is skipped, and why. Replaces what the manifest said of that name, so a skip can later become present and the reverse. |
| `with_final(true)` | not final | The archive is final after this append. Without it, the archive is not final after the append. |
| `with_zip64(true)` | `false` | Writes ZIP64 fields for every new member. |
| `with_progress(f)` | none | Calls `f(done, total)` while members are copied in. |

Rules:

- **A member is never replaced.** A name that is already in the archive is refused with `ValidationError`. To change a member, write a new archive.
- **A final archive takes no more.** Appending to it is `ValidationError`. Only the last append says `with_final(true)`, and `AppendOptions::new().with_final(true)` on its own finishes an archive without adding anything.
- **Each append leaves dead bytes.** The old manifest and the old central directory stay in the file, unused (`AppendReport::dead_bytes`). With one directory entry per image, many small appends waste more and more space, so append in a few large steps, not one image at a time.
- **An append needs the file to itself**, as a seal does. On Windows a reader that has it open makes the append fail with a transient `IoError`. On other systems a reader that has it open sees `Modified`.
- **An append that fails while the process is alive** (a member file that cannot be read, a full disk) puts the file back as it was before returning the error.

`append_members` refuses these cases:

| Case | Error |
|---|---|
| A bad member name, a name used twice in the options, `mimetype` or `lbl-manifest.json`, a bad expected name, or a skip with an empty or blank reason. Checked before anything is written. | `ValidationError` |
| An append note `<path>.append` exists (a previous append was interrupted) | `ValidationError` |
| The file is not a sealed archive (for example a working file: seal it first) | `ValidationError` |
| The archive has no manifest (it was not sealed by this library) | `ValidationError` |
| The archive is final | `ValidationError` |
| A member name is already in the archive | `ValidationError` |
| The archive's format is newer than this library writes | `UnsupportedInVersion` |
| Another process has the file open (Windows) | `IoError` with `transient: true` |

### Recovering an interrupted append

An append writes a note, `<path>.append`, before it writes anything else, and removes it only after the new end records are written and synced. If the process dies or the machine loses power in between, the note stays. **While the note exists, the archive is not used**, whatever the file looks like:

- `open` and `FileArchive::open_path` fail with `Unsealed`, and the detail names `recover_append`.
- `seal` and `append_members` fail with `ValidationError`.
- `unseal` fails with `Unsealed`.

Call `recover_append(path)` before using the file again. It is safe to call at any time; with no note it does nothing.

```rust
use build_log::archive::{recover_append, Recovery};

match recover_append(path)? {
    Recovery::NothingToRecover => {}
    Recovery::Finished => println!("the last append had finished; only its note was left"),
    Recovery::RolledBack => println!("the last append was undone; append its members again"),
}
```

| `Recovery` | What it found and did |
|---|---|
| `NothingToRecover` | No note, or the append had not written a byte. The note, if any, is removed. |
| `Finished` | The append had written everything and only the note was left. The archive is kept as appended. |
| `RolledBack` | The append had not finished. The file is cut back to its length before the append, and the members can be appended again. |

`recover_append` fails with `Corrupt` if the note does not say how long the archive was, if the file is shorter than it was before the append, or if the file is not an archive once it is cut back.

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
- `unseal` refuses to run while a side file exists (`ValidationError`), and while an append note exists (`Unsealed`: call `recover_append` first).
- It also refuses an archive whose HDF5 member does not start at byte 4096, because such an archive was not sealed by this library.

`Detached` also has `sidecar()` (the side file's path) and `member_names()`. The side file keeps the done state, so `to_options()` seals the archive back as final or not final, with the same expectations, as it was.

## Changes to the file while it is open

The offsets of an archive, and everything HDF5 has cached, are only valid for the bytes that were there when the file was opened. `FileArchive` (an `Archive<GuardedFile>`) therefore keeps the file open, and the source read from it is guarded.

| Situation | Windows | Other systems |
|---|---|---|
| A writer opens the file while a reader has it open | Refused. The archive is opened with a sharing mode that allows readers and deletion but not writers. `seal`, `unseal` and `append_members` are refused too, with a transient `IoError`. | Not prevented, but detected (next row). |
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
| `Unsealed` (detail names `recover_append`) | An append was interrupted: the note `<path>.append` exists. | Yes, after `recover_append`. |
| `WrongContainer { found, expected, detail }` | The extension contradicts the content, or the version lives in the other kind of file (a V18-style version in a bare `.h5`, or a bare version inside an `.lbl`). | No. |
| `FileChanged` | The archive changed in place under an open source, or while `check_done` read it. Close the source and open the file again. | Yes, after reopening. |
| `ValidationError` | `seal`, `append_members` or `unseal` refused the request: invalid options, a file in the wrong state (already sealed, not sealed, final, an append note or side file left), or a member name already in the archive. | No, until the cause is fixed. |
| `Corrupt` | A damaged directory, a ZIP file that is not an `.lbl`, a bad manifest (including a skip without a reason), a CRC-32 mismatch reported by `verify`, or an append note that `recover_append` cannot use. `check_done` reports damaged members in its report instead. | No. |
| `UnsupportedInVersion` | A newer archive format, a compressed HDF5 member, an HDF5 member at an offset that HDF5 does not search, or a range read of a compressed member. | No. |
| `BudgetExceeded` | `read_member` or `unseal` would read more than the given limit. | Yes, with a larger limit. |
| `IoError { transient: true, .. }` | On Windows, another process holds the file in a way that excludes this one. | Yes. |

See [Errors](errors.md) for how to handle error kinds in general.

## Pitfalls

- **Do not open a sealed archive for writing with HDF5.** It destroys the archive. Unseal it first.
- **Close every HDF5 handle before `seal`.** That includes the `File` that `create_working_file` returned and any open source.
- **A leftover side file blocks the next unseal.** If `<name>.detached.zip` exists, a previous unseal did not finish. Recover it with `Detached::load`, seal, then `finish`.
- **Do not call `verify` on every query.** It reads the whole member.
- **Do not call `check_done` on every query either.** It reads the whole archive, the HDF5 member too. Call it once, before deleting a local copy.
- **Do not delete a copy on `DoneReport::is_done()` alone.** For a build, use `Opened::check_done()` and `Done::is_done()`, which also need the build to be complete and the path to still name the file that was verified.
- **Do not seal again after an interrupted append.** `seal` is the recovery for an interrupted seal, not for an append, and it refuses while the append note exists. Call `recover_append`.
- **Do not delete the append note by hand.** The file may hold a torn tail; `recover_append` decides whether to keep or cut it.
- **Do not forget the final append.** An archive that is never marked final is never done. `AppendOptions::new().with_final(true)` finishes one without adding anything.
- **Do not append one image at a time.** Every append leaves the old manifest and directory behind as dead bytes.
- **A skip needs a reason.** `skip_member(name, "")` is refused, and a manifest with a blank reason reads as `Corrupt`.
- **Bare files are not watched.** `check_file()` is `None` for them, and nothing stops another process from changing them.
- **Limits are bytes.** Choose the limit for `read_member` and `unseal` so that an unexpectedly large attachment is never read into memory.

## Feature gates

| Item | Gate |
|---|---|
| `build_log::archive` (the whole crate `build-log-archive`), including `Archive::check_done`, `DoneReport`, `Manifest` and `ExpectedMember` | *(feature `archive`)*, which `hdf5` turns on |
| `FileArchive`, `GuardedFile`, `FileState`, `seal`, `unseal`, `pack`, `SealOptions`, `Detached`, `append_members`, `AppendOptions`, `AppendReport`, `recover_append`, `Recovery` | *(feature `archive`)*, and not on `wasm32` |
| `build_log::io::create_working_file`, `Opened::archive`, `Opened::check_file`, `Opened::check_done`, `build_log::Done` | *(feature `hdf5`)* |

## Next

[Errors](errors.md)

## See also

- [The `.lbl` archive](../../../archive.md): the format specification, with the order of every write.
- [Archive reference](../../reference/archive.md): every type and function of `build-log-archive`, including [Appending and recovery](../../reference/archive.md#appending-and-recovery).
- [IO reference](../../reference/io.md): `detect`, `GuardedSource`, `create_working_file`.
- [Facade reference](../../reference/facade.md): `open`, `Opened::container`, `Opened::archive`, `Opened::check_file`, `Opened::check_done` and `Done`.
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `ContainerKind` and the error kinds.
- Sources: [`rust/archive/src/lib.rs`](../../../../rust/archive/src/lib.rs), [`rust/archive/src/seal.rs`](../../../../rust/archive/src/seal.rs), [`rust/archive/src/archive.rs`](../../../../rust/archive/src/archive.rs), [`rust/archive/src/file.rs`](../../../../rust/archive/src/file.rs), [`rust/io/src/container/detect.rs`](../../../../rust/io/src/container/detect.rs), [`rust/io/src/container/done.rs`](../../../../rust/io/src/container/done.rs), the tests [`rust/archive/tests/append.rs`](../../../../rust/archive/tests/append.rs), and the end-to-end example [`rust/io/examples/lbl_check.rs`](../../../../rust/io/examples/lbl_check.rs).
