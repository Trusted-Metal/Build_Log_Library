# The `.lbl` archive

How a Build Log of **File_Version 18 and later** is stored, read and written: **container version 2**, an archive that grows while the build runs. Written 2026-12-07 (Phase 2f of the
live data feed), when container version 1 was removed (last section). What V18 puts in the archive is in [`layouts/v18-members.md`](layouts/v18-members.md); this document is about the
container, which knows nothing of any version's layout.

## What it is, and which version lives where

An `.lbl` file is a **ZIP archive whose members are stored, never compressed**, so byte `n` of a member is byte `data_offset + n` of the file and reading a range reads nothing else.
The build is in members of its own (for V18, per-layer Parquet members and JSON records); the others are whatever travels with the build: the machine configuration, logs, images. This
library reads and writes the build's members and **treats the others as opaque bytes**: it never opens the machine configuration (boundary rule M1, see the README), it only keeps it,
lists it and hands out its bytes. Any ZIP tool lists and extracts every member.

| File_Version | Lives in | Extension | Adapter says |
|---|---|---|---|
| 17 and earlier | a bare HDF5 file, never in an archive | `.h5`, `.hdf5` | `ContainerKind::BareHdf5` (the default) |
| 18 and later | an `.lbl` archive, never as a bare file | `.lbl` | `ContainerKind::Archive` |

**The rule is data, not code.** Versions are matched exactly, with no ordering, so the dispatcher holds no "18 or higher": each version's `AdapterSet` declares the container it lives
in (`AdapterSetBuilder::container`), and a test, `production_versions_live_in_the_container_their_number_says`, holds the production list to the table above. A file of the other kind
is refused with `ErrorKind::WrongContainer`, which names both kinds. The extension is checked too: a bare HDF5 file named `.lbl`, and an archive named `.h5` or `.hdf5`, are
`WrongContainer`. Any other extension (a download in progress, a temporary name) lets the content decide. **An archive's version is in its header** (`file_version`), not in an HDF5
marker: the dispatcher hands the archive to the version's archive reader (`AdapterSetBuilder::archive_reader`).

## Layout

```text
byte 0     mimetype              "application/vnd.lbl+zip" (stored, no extra field, so a tool can sniff it at byte 38)
           lbl-header.json       the header: lbl_container_version (2), file_version, build_id, created_utc, writer, and any keys of the version's
           ...                   the version's members and the attachments, each appended whole, in the order they were written; never changed
           lbl-manifest.json     at the end: what the archive says about itself (below)
           central directory, ZIP64 end record, ZIP64 locator, end record
```

* **Members are appended whole and never changed.** A member's local header carries its size and its CRC-32 (never a data descriptor), so a reader that walks the local headers
  from the start knows where every whole member is **before the central directory exists**. There is no alignment padding. A member of 4 GiB or more, and a header at 4 GiB or more,
  use the ZIP64 fields; ZIP64 end records are always written, so a reader has one path for every size.
* **The header** (`lbl-header.json`, second) says what the file is: `lbl_container_version` 2, the `file_version` of the build, and keys of the version's (V18 names its build
  member and its machine configuration). A reader refuses an archive without one, and a container version above the one it reads.
* **The manifest** (`lbl-manifest.json`, after the version's last member) has `lbl_container_version`, `schema_version`, `machine_config`, `index` (the member a version reads first
  in a finished file), `attachments`, `created_by` and `created_utc`, and the **done state** (decision F41): `final` and `expected`, a list of `{name, status: "present" | "skipped",
  reason}`, where a name that ends in `/` stands for any member under that folder. A reader ignores keys it does not know.

## The life of an archive

1. **Create.** `GrowingArchive::create(path, &header)` creates the file exclusively (an existing path is an error) with `mimetype` and the header, and syncs it.
2. **Append.** `GrowingArchive::append` (bytes) and `append_file` (a file, copied in) write a member's local header and its data after the last member. At every moment the file is
   **a valid prefix**: whole members, then perhaps the start of one being written. `GrowingArchive::sync` makes what was appended durable (an `fsync`); a process that is killed loses
   nothing the operating system was handed, and a power cut loses what was not synced. A name is never written twice.
3. **Follow.** A reader of a growing file walks its local headers (`Walker`, which continues from where it stopped) through a `LiveFile`, which sees the file grow. Which members are
   complete is the version's to say (V18: a layer is complete when its layer record is whole; `dispatch::follow`). A finished file can be followed too.
4. **Finish.** `GrowingArchive::finish(&manifest)` appends the manifest, then the central directory and the end records, and syncs. **There is no seal pass**: nothing is read back
   or rewritten. From then any ZIP tool reads the file, and `FileArchive::open_path` opens it from its central directory alone, at the same cost for a megabyte and a terabyte.
5. **Recover.** A file whose writer was interrupted has no end records. `GrowingArchive::recover` walks it, keeps the prefix the caller's format calls complete, cuts the rest, and
   hands back a writer that continues from there, so the version can append what it needs and finish (V18: `adapters::v18::write::recover`).
6. **Read.** Members are read by range (`Archive::read_member_at`), and `Archive::verify` checks a member's CRC-32 when asked (it reads the whole member).
7. **Append after the end, and finish.** Images and logs that are known only after the build ended are added by `append_members(path, &AppendOptions)`: new members, a new
   manifest and a new central directory **after the end of the file**, so nothing already written moves. A member is never replaced, and a name must not be in the archive.
   `AppendOptions::expect_member` and `skip_member` update the manifest's expectations (a skipped member records why: **the reason must be text that says something**, and an empty or
   blank one is refused when it is written and read as `Corrupt`), and `with_final(true)` on the last append says that nothing more will come: **a final archive refuses further
   appends**.
8. **Done.** `Archive::check_done()` reads every member once, checks each against its CRC-32 and compares the manifest's expectations with what the archive holds;
   `DoneReport::is_done()` is true when the archive is final, nothing is damaged and every expected member is present or recorded as skipped. For a build, `Opened::check_done()` adds
   how the build ended and **the version's check of the content** (`Done::content`: V18 recomputes every leaf of the content digest from the decoded values and matches the root),
   and `Done::is_done()` needs all of them. **This is the check a capture runs before it deletes its local copy.** The verdict also covers **the file itself**: the check refuses to
   answer (`FileChanged`) if the file changed while it was read, and `Done::file` records whether the path still names the file that was verified (`Unchanged`).

### Appending after the end: order, interruption and what it leaves

The order is what makes an interruption recoverable: (1) a note, `<name>.append`, is written and synced, saying how long the archive was; (2) the new members, the new manifest and the
new central directory are written, **the end records last**, so until they are complete the old directory is still the archive's; (3) the file is synced and the note removed. If the
process dies in between, the file is not to be used: **whenever the note exists**, `open` says that an append was interrupted, and `append_members` refuses until
`recover_append(path)` runs. It cuts the file back to its length before the append (`RolledBack`), or, if the append had finished and only the note was left, keeps it (`Finished`). An
append that fails while the process is alive puts the file back by itself.

Each append leaves the previous manifest and central directory in the file as unused bytes (`AppendReport::dead_bytes`): a ZIP reader never sees them, but they are not reclaimed.
Append after the end in a few large steps, not one image at a time; images that arrive **during** the build are appended by the version's writer as they come (V18:
`BuildWriter::attach`), which leaves nothing unused.

## Modification while a source is open

A source caches what it has parsed; a file changed in place under it gives results that mix two versions.

| Situation | Windows | Other systems (Linux, the production platform) |
|---|---|---|
| A writer opens a **finished** file while a source has it open | refused: `GuardedFile` opens with a sharing mode that excludes writers | not prevented; detected (next row) |
| A finished source is opened while a writer has the file | `IoError` with `transient: true` (a sharing violation), so it can be retried | not prevented |
| The bytes under an open finished file change | cannot happen | the source answers `FileChanged` from then on |
| A **growing** file is followed while its writer appends | allowed: `LiveFile` shares read, write and delete | allowed; what the writer wrote is visible on the same machine when its `write` returns |
| A followed file becomes shorter (cut by a recovery, written over) | the follower answers `FileChanged` | the same |
| A new version is renamed over the file | allowed; the source keeps reading the file it opened. `check_file()` says `Superseded` | the same |
| The file is deleted | allowed; the source keeps reading. `check_file()` says `Removed` | the same |

The check before every call is one query of the open handle (`GuardedFile::is_modified`); `check_file()` also compares the path and is meant to be asked now and then. A network file
system (NFS, SMB) can show a follower a length or bytes late, depending on how it is mounted: follow a file on the machine that writes it. **A bare HDF5 file (V17 and earlier) is not
watched**: that is how it has always been.

## Where it is in the code

| What | Where |
|---|---|
| The archive format: the growing writer, the walker, reading, appending after the end, the done check, the file guards | [`rust/archive`](../rust/archive) (`build-log-archive`): no HDF5, builds for `wasm32` without its file part |
| Which kind of file a path is; the guarded source; the done report | [`rust/io/src/container`](../rust/io/src/container) |
| Following a growing file; the live source | [`rust/io/src/dispatch/follow.rs`](../rust/io/src/dispatch/follow.rs), [`rust/io/src/live.rs`](../rust/io/src/live.rs) |
| The container of a version, its archive reader, its follower and its content check | `AdapterSetBuilder`, read by `dispatch::open` and `dispatch::follow` |
| `ContainerKind`, `WrongContainer`, `FileChanged` | [`rust/model`](../rust/model), see [the Model's changes](models/cdm.md#changes) |
| For a consumer: `build_log::open`, `build_log::follow`, `Opened::container`, `Opened::archive`, `Opened::check_file`, `Opened::check_done`, `build_log::archive`, `build_log::digest` | [`rust/build-log`](../rust/build-log) |

## What is not here

* **Reading the machine configuration.** Out of scope for this library by rule; the Machine Config Library reads the member's bytes.
* **Compressed members.** A member that is compressed is listed and cannot be read by range; a version's members must be stored.

## Container version 1 (removed)

Until Phase 2f (2026-12-07) an `.lbl` archive held the build as **one HDF5 member** whose data started at byte 4096, so that a stock HDF5 library opened the archive itself (the bytes
before it were the HDF5 userblock). The writer wrote an HDF5 *working file* at the final path and **sealed** it at the end (a pass that read the whole HDF5 member for its CRC-32 and
wrote the ZIP headers into the userblock); changing the HDF5 member of a sealed archive needed an *unseal*. It could not be read while it was written, which is why V18 was redefined
before release. The library no longer reads or writes it: an archive without `lbl-header.json` is refused. Its description is in this file's history.