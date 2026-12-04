# Opening a build

This page shows how to open a build file, or a group inside a file you already hold, and what you get back. It also covers what the open reads straight away, what it leaves for later, and the errors it can return.

## The idea

You never choose a file version yourself. Every build file carries a **version marker**. `open` reads that marker, looks up the adapter registered for that exact version, and hands you the build as the Common Data Model's own types. Your code holds nothing that depends on a version, so a new version needs no change in it.

The functions in this page are in the facade crate `build_log` and need the feature *(feature `hdf5`)*, which is on by default.

| Function | Use it when |
|---|---|
| `open(path)` | You have a path to a build file: a bare HDF5 file (`.h5`, `.hdf5`) or an `.lbl` archive. |
| `open_at(&mount)` | You hold an HDF5 file open yourself, and the build's data sits in one of its groups. |
| `open_with(&registry, path)` | As `open`, with a registry you built. A consumer's tests use it to open the mock version. |
| `open_at_with(&registry, &mount)` | As `open_at`, with a registry you built. |
| `supported_versions()` | You want the list of versions this library can open, without a file. |
| `library_versions()` | You want the Common Data Model version, the package version and the supported versions, without a file. |

## What `open` does

```mermaid
flowchart TD
    A["open(path)"] --> B["Look at the first bytes and the extension"]
    B -->|"bare HDF5"| D["Open the HDF5 data read-only"]
    B -->|".lbl archive"| C["Open the archive, read its directory, keep it open"]
    C --> D
    D --> E["Find the mount among the root's groups and read the version marker"]
    E --> F["Look up the adapter for that exact version"]
    F --> G["Check the file is the kind of container that version lives in"]
    G --> H["Adapter reads the build's own level and the list of layers"]
    H --> I["Opened"]
```

1. **The kind of file comes first.** The library looks at the file's first bytes and its extension. A file whose extension names one kind and whose content is the other is refused. An extension that names neither (a temporary name, a download in progress) lets the content decide.
2. **The HDF5 data is opened read-only.** Before the file is touched, the linked libhdf5 is checked against the minimum (1.10.8). An archive is opened through its HDF5 member, which a stock libhdf5 reads in place.
3. **The marker is read.** The places to look are the ones that the registered adapters declare. A version is a short text such as `"17"`, matched exactly: there is no range and no "at least".
4. **The adapter is chosen** by that exact key. The file is never upgraded or downgraded.
5. **The container is checked.** A version lives in exactly one kind of file: V16 and V17 in a bare HDF5 file, V18 and later in an `.lbl` archive.
6. **The adapter reads the build's own level and lists the layers.** It reads no layer yet (see [What is read when](#what-is-read-when)).

`open_at` skips steps 1, 2 and 5: the file is yours, so the library does not look at it. The mount can be anywhere in the file and have any name. The build you get is the same as from a standalone file.

## Steps

### Open a file by its path

```rust
use build_log::{open, BuildSource, Error};

fn summary(path: &std::path::Path) -> Result<(), Error> {
    let opened = open(path)?;
    println!("{}", opened.report()); // schema 17, CDM 0.1.0-rc.11, package 0.1.0-rc.11, adapter v17

    let source: &dyn BuildSource = opened.source();
    let overview = source.overview()?; // cheap: no layer is read
    println!("{} layers", overview.layers.len());
    Ok(())
}
```

### Open a group of a file you already hold

The mount is a `Group` of the very binding the library uses, re-exported as `build_log::hdf5`, so that the types match.

```rust
use build_log::{hdf5, open_at};

let file = hdf5::File::open("container.h5").expect("the file opens");
let mount = file.group("projects/run_42").expect("the group exists");
let opened = open_at(&mount)?;
```

### Keep the source and drop the rest

`Opened::into_source` hands over the source as a `Box<dyn BuildSource>`. A source is `Send + Sync`, so you can put it in an `Arc` and read from several threads at once.

```rust
use std::sync::Arc;
use build_log::{open, BuildSource};

let source: Arc<dyn BuildSource> = Arc::from(open(path)?.into_source());
```

For a build read from an archive, the source keeps the archive open, and guarded, for as long as it lives.

### Ask what the library can open, without a file

```rust
let versions = build_log::library_versions();
println!("CDM {}, package {}", versions.cdm_version, versions.package_version);
println!("opens: {}", versions.supported_versions.join(", ")); // "16, 17, 18"
```

`supported_versions()` is derived from the keys of the production registry, in version order (`16`, `17`, `18`, `100`: by length, then by text). Today it is `["16", "17", "18"]`. A file of any other version is refused with `UnsupportedVersion`, which lists these versions.

### Open a V18 archive

A V18 build log is an `.lbl` archive, and it opens with the same `open`. V16 and V17 build logs are bare HDF5 files.

```rust
use build_log::{open, ContainerKind};

let opened = open("build_0042.lbl")?;
assert_eq!(opened.key().as_str(), "18");
assert_eq!(opened.container(), ContainerKind::Archive);
let members = opened.archive().expect("an archive").members().len();
```

The images, the machine configuration and the logs are members of the archive, not data of the build; reach them through `archive()` (see [Archives](archives.md)). What the V18 adapter reads is in [IO: the V18 adapter](../../reference/io-v18.md).

### Check that a file is done

`Opened::check_done` is the final verification before a capture deletes its local copy of a file. It reads the whole archive, the HDF5 member too, so call it once, not for every query.

```rust
pub fn check_done(&self) -> Result<Done, Error>
```

`Done` (`build_log::Done`, `#[non_exhaustive]`) has three public fields and one method:

| Item | Meaning |
|---|---|
| `outcome: Outcome` | How the build ended, from its own record: `Complete`, `InProgress`, `NotRecorded`, … |
| `archive: Option<DoneReport>` | The archive's part: whether it is final, which members are damaged, which expected members are missing or skipped. `None` for a bare HDF5 file. |
| `file: Option<FileState>` | What the path names now, asked after the verification. `None` for a bare HDF5 file. |
| `is_done()` | `true` only when `outcome` is `Complete`, the archive is done (final, every member intact, every expected member present or recorded as skipped), and `file` is `Some(FileState::Unchanged)`. |

```rust
use build_log::open;

let opened = open(&path)?;
let done = opened.check_done()?;
if done.is_done() {
    drop(opened);
    std::fs::remove_file(&path)?; // the copy elsewhere is verified
} else {
    eprintln!("not done: {:?}", done);
}
```

- A bare HDF5 file is never done in this sense: it has no archive.
- A build that says it did not finish (`InProgress`) is not done, however complete its archive is.
- A file replaced or deleted after it was opened was verified, but it is not the one at the path: `file` says `Superseded` or `Removed`, and it is not done.
- A file modified in place before or during the check is `FileChanged`.

Appending the members that make an archive final, and recovering an interrupted append, are archive operations: see [Archive: appending and recovery](../../reference/archive.md#appending-and-recovery).

## What `Opened` tells you

| Method | Returns | Meaning |
|---|---|---|
| `source()` | `&dyn BuildSource` | The build: its metadata and its columns. |
| `into_source()` | `Box<dyn BuildSource>` | The same, handed over. |
| `key()` | `&VersionKey` | The version of the file, which is the key of the adapter that reads it. `VersionKey::as_str` gives it as text. |
| `adapter()` | `&str` | The adapter in use, by name (`"v17"`). |
| `capabilities()` | `&Capabilities` | What this version can read and write, by `Feature` and `Direction`. Ask `supports(Direction::Read, Feature::Events)` before you try. |
| `report()` | `VersionReport` | Three version numbers and the adapter: `schema_version` (the file's version key), `cdm_version`, `package_version`, `adapter`. Its `Display` prints all four on one line. |
| `container()` | `ContainerKind` | `BareHdf5` or `Archive`. For `open_at` it is the kind the version declares, because your file is not looked at. |
| `archive()` | `Option<&archive::FileArchive>` | For an `.lbl`, the archive with its members and manifest (machine configuration, logs, images that travel with the build and that this library keeps but does not read). `None` for a bare HDF5 file. See [Archives](archives.md). |
| `check_file()` | `Option<archive::FileState>` | For an archive, whether the file is still the one that was opened. `None` for a bare HDF5 file, which is not watched. |
| `check_done()` | `Result<Done, Error>` | Whether the build ended cleanly and the archive is final and whole, and the path still names it. Reads the whole archive. See [Check that a file is done](#check-that-a-file-is-done). |

The capabilities of the three versions that exist today:

| Version | File | Reads |
|---|---|---|
| `16` (read-only) | bare HDF5 | `Samples`, `CorrectionGrids` |
| `17` | bare HDF5 | `Outcomes`, `Images`, `Events`, `Samples`, `EventColumns`, `ImageRegions`, `CorrectionGrids` |
| `18` | `.lbl` archive | `Outcomes`, `Events`, `Samples`, `EventColumns` |

No version has a registered writer yet. V18 has a writer implementation inside the IO crate, which is not registered and not part of the facade; see [IO: the V18 adapter](../../reference/io-v18.md#module-write-provisional). What is planned is in [Status and roadmap](../contributors/status-and-roadmap.md).

## What is read when

The open is cheap on purpose. It reads the build's own level and the list of layers, and **no layer**. Each method of the source then reads only what it needs, once, and keeps it for as long as the source lives.

| Call | What it reads the first time |
|---|---|
| `open`, `overview()`, `layers()` | Nothing more: the open already read it. |
| `layer_meta(layer)`, `lasers_in_layer(layer)` | That one layer. |
| A column read | The layer it names, if not read yet, then the samples it asks for. |
| `build()`, `channels(laser)`, `validate()`, `availability()` | Every layer, once. |

So a fault inside a layer is reported when that layer, or the whole build, is read, and not by `open`. A view that must answer quickly asks for the overview and single layers first.

## The file must not change while it is open

**Do not modify a build file while a source of it is open.** A source does not check a bare HDF5 file: what it has read stays as it was, and later reads may mix two versions of the file.

An archive is watched:

| `check_file()` | Meaning | What to do |
|---|---|---|
| `Unchanged` | The path names the file that was opened, as it was. | Nothing. |
| `Superseded` | A new file was put at the path (renamed over it). The source still reads the consistent file it opened. | Open the path again when you want the new one. |
| `Removed` | No file is at the path any more. The source still reads what it opened. | Nothing, or tell the user. |
| `Modified` | The bytes under the open file changed in place. Every call of the source now fails with `FileChanged`. | Drop the source and open the file again. |

On Windows an open archive keeps writers out, so `Modified` cannot happen there.

## Errors

| `ErrorKind` | When | Retryable |
|---|---|---|
| `Unversioned { detail }` | No marker was found in any of the places the registered versions use. `detail` lists the places. | No |
| `UnsupportedVersion { found, supported }` | The marker names a version that has no adapter. `supported` lists the versions that do. | No |
| `WrongContainer { found, expected, detail }` | The extension names one kind of file and the content is the other, or the version lives in the other kind (a V17 build inside an `.lbl`, a V18 build in a bare HDF5 file). | No |
| `Unsealed { detail }` | The `.lbl` is a working file that has not been sealed yet, or whose sealing was interrupted. | Yes, once it is sealed |
| `FileChanged { detail }` | An open archive was modified in place. Returned by every later call of the source, and by `check_done`, not by `open`. | Yes, by opening again |
| `Corrupt { detail }` | The file is not HDF5 or is truncated; a marker cannot be a version (empty, a float, several values); two markers disagree; markers sit on two mounts (open the one you want with `open_at`); the archive is damaged. | No |
| `IoError { os_code, .. }` | The operating system failed, for example the file does not exist. | Only if the cause can pass |
| `UnsupportedInVersion { .. }` | The linked libhdf5 is older than 1.10.8, or an archive's HDF5 member starts where a stock libhdf5 cannot find it. | No |

[Errors](errors.md) explains the whole taxonomy and how to handle each class.

## Pitfalls

- **Expecting `open` to catch every fault.** A damaged layer is reported when it is read. Check `validate()` or `availability()` if you need to know up front (see [Availability and validation](availability-validation.md)).
- **Probing the structure yourself.** Never decide the version from group names. A file with no marker is `Unversioned`, and that is the answer.
- **Reading `container()` after `open_at`.** It is the version's kind, not something the library observed.
- **Keeping a source after `FileChanged`.** It stays failed. Drop it and open the file again.
- **Opening a V18 working file.** Until it is sealed, an `.lbl` is `Unsealed`. Seal it first (see [Archives](archives.md)).
- **Treating `check_file()` as the done check.** It only says whether the file is unchanged. Use `check_done()` before deleting anything.

## Next

[Reading metadata](reading-metadata.md): the build, its layers, lasers, parameters and context.

## See also

- [Facade reference](../../reference/facade.md): `open`, `open_at`, `open_with`, `open_at_with`, `Opened`, `LibraryVersions`.
- [IO reference](../../reference/io.md#done): `Done`.
- [IO: the V18 adapter](../../reference/io-v18.md): what a V18 file holds and what is read from it.
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `Capabilities`, `Feature`, `Direction`, `ContainerKind`, `VersionReport`, `ErrorKind`.
- [IO reference](../../reference/io.md): the libhdf5 check and the container helpers.
- [Archive reference](../../reference/archive.md): `FileArchive` and `FileState`.
- Source: [open.rs](../../../../rust/build-log/src/open.rs), [dispatch](../../../../rust/io/src/dispatch), [container](../../../../rust/io/src/container).
