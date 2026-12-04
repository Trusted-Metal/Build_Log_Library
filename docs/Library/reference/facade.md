# Facade: `build-log`

The crate `build-log` (imported as `build_log`) is the one crate a consumer depends on. This page lists its whole public surface: the crate root, the functions that open a build, the `io` and `testing` modules, the re-exported crates and the features.

Source: [`rust/build-log/src`](../../../rust/build-log/src) ([`lib.rs`](../../../rust/build-log/src/lib.rs), [`open.rs`](../../../rust/build-log/src/open.rs), [`testing.rs`](../../../rust/build-log/src/testing.rs)).

## Contents

- [Crate root](#crate-root)
- [Opening a build](#opening-a-build)
- [Registry and version keys](#registry-and-version-keys)
- [Module `io`](#module-io)
- [Module `testing`](#module-testing)
- [Features](#features)

## Crate root

### Model re-export

```rust
pub use build_log_model::*;
```

Every public item of `build-log-model` is available at the crate root, with no feature: `build_log::BuildSource`, `build_log::ColumnRequest`, `build_log::Error`, `build_log::ErrorKind` and so on. The model items are documented on the model pages, starting with [Identity, metadata and context](model/identity-meta-context.md).

With `--no-default-features` the crate is the model only.

### `PACKAGE_VERSION`

```rust
pub const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");
```

The version of this package, which is the version an application depends on (`0.1.0-rc.11` for this workspace). It is the third number of a `VersionReport`, next to the file's version and `CDM_VERSION`.

### `hdf5` (re-export)

*(feature `hdf5`)*

```rust
pub use build_log_io::binding as hdf5;
```

The HDF5 binding the library is built on (the crate `hdf5-metno` 0.12). A consumer that opens a group of its own file and passes it to [`open_at`](#open-and-open_at) must name the binding's types through this path, so that its `hdf5::Group` is the very same type the library takes.

### `archive` (re-export)

*(feature `archive`, implied by `hdf5`)*

```rust
pub use build_log_archive as archive;
```

The `.lbl` archive crate: reading the members of an archive by range, checking their CRC-32, sealing a working file, appending members to a sealed archive and marking it final, recovering an interrupted append, the done check (`Archive::check_done`, `DoneReport`), unsealing an archive and packing a bare HDF5 file. It contains no HDF5. Every item is listed in [Archive](archive.md); appending is in [Appending and recovery](archive.md#appending-and-recovery). The file-system part (`FileArchive`, `seal`, `pack`, `unseal`, `append_members`, `recover_append` and their types) is not available on `wasm32`.

### `processing` (re-export)

*(feature `processing`)*

```rust
pub use build_log_processing as processing;
```

The Processing layer: derived computation over model values (Z conversion, timing offsets and time shift, beam model and spot size, XY correction, and the position accessors that read a laser's position from a build). See [Calibration, Z conversion and stages](processing/calibration-z-stage.md), [Timing offsets and time shift](processing/timing-time-shift.md), [Beam and spot size](processing/beam-spot-size.md), [XY correction](processing/xy-correction.md) and [Position accessors](processing/position-accessors.md).

## Opening a build

All items in this section need the feature `hdf5`. Every function here is a single call into the IO layer's dispatch core with either the production registry or a registry the caller supplies. The library picks the adapter from the version marker inside the file, so the caller writes no code that depends on the version.

```mermaid
flowchart TD
    A["open(path)"] --> B{"What kind of file?"}
    B -->|"bare HDF5 or .lbl archive"| C["Open read-only, libhdf5 minimum checked first"]
    C --> D["Find the mount and read its version marker"]
    D --> E{"Version registered?"}
    E -->|"no"| F["UnsupportedVersion"]
    E -->|"yes"| G{"Container matches the version?"}
    G -->|"no"| H["WrongContainer"]
    G -->|"yes"| I["Adapter reads the build: Opened"]
```

### `open` and `open_at`

```rust
pub fn open(path: impl AsRef<Path>) -> Result<Opened, Error>
pub fn open_at(mount: &hdf5::Group) -> Result<Opened, Error>
```

| Function | Purpose |
|---|---|
| `open` | Opens the file at `path`, read-only, and reads it with the adapter registered for the version the file declares. `path` can be a bare HDF5 file (`.h5`, `.hdf5`) or an `.lbl` archive; the kind is told from the content. |
| `open_at` | Opens the build whose data is under `mount`, a group of a file the caller already holds open. The mount can sit anywhere in the file and have any name; the build read from it is the same as from a standalone file. The caller's file is not inspected, so its container kind is not checked and the source is not guarded against changes. |

**Returns** an [`Opened`](#opened).

**What the open reads.** The open reads the build's own level and lists the layers, but no layer. A layer's metadata is read when it is asked for (`BuildSource::layer_meta`), and the whole build the first time `BuildSource::build`, `validate` or `availability` is called. A fault inside a layer is therefore reported at that later call, not by `open`.

**Errors** (`ErrorKind` variants):

| Error | When |
|---|---|
| `UnsupportedInVersion` | The linked libhdf5 is older than `io::LIBHDF5_MINIMUM`; the HDF5 member of an archive does not start where a stock HDF5 library looks for it; the version has no reader. |
| `WrongContainer` | The extension names one kind of file and the content is the other, or the file's kind is not the one its version lives in. |
| `Unsealed` | The path is an archive's working file, or a seal that was interrupted, or an archive whose append was interrupted (an append note `<path>.append` exists: call `archive::recover_append`). |
| `Corrupt` | The file is damaged; a marker cannot be a version; two markers disagree; markers are on two mounts (use `open_at` on the one you want); the marker is not where its version keeps it. |
| `Unversioned` | No marker that any registered version uses is present. |
| `UnsupportedVersion` | The marker names a version that no adapter reads. It carries `found` and `supported`. |
| `IoError`, `NotPresent` | The file cannot be opened or read. |

**Pitfall.** Do not modify a bare HDF5 build file while a source of it is open: the source does not check, and what it has already read stays as it was. An archive is guarded instead, see [`Opened::check_file`](#opened).

```rust
let opened = build_log::open("build.h5")?;
let build = opened.source().build()?;
println!("{}", opened.report());
```

### `open_with` and `open_at_with`

```rust
pub fn open_with(registry: &Registry, path: impl AsRef<Path>) -> Result<Opened, Error>
pub fn open_at_with(registry: &Registry, mount: &hdf5::Group) -> Result<Opened, Error>
```

The same as `open` and `open_at`, with a [`Registry`](#registry) chosen by the caller instead of the production one. This is how a consumer's tests open the mock versions of the [`testing`](#module-testing) module. Errors are as for `open`; an empty registry answers `UnsupportedVersion` with an empty `supported` list.

```rust
let registry = build_log::testing::mock_registry(&["9001"])?;
build_log::testing::write_mock_file(&path, "9001", "a test build", 3)?;
let opened = build_log::open_with(&registry, &path)?;
```

### `Opened`

```rust
#[derive(Debug)]
pub struct Opened { /* private */ }
```

A build that was opened: the source of its metadata and columns, the version of the file, the adapter that reads it and what that version can do.

| Method | Returns | Purpose |
|---|---|---|
| `source(&self)` | `&dyn BuildSource` | The build, as the model's source of metadata and columns. |
| `into_source(self)` | `Box<dyn BuildSource>` | The same, handed over. For an archive, the source keeps the archive open and guarded for as long as it lives. |
| `key(&self)` | `&VersionKey` | The version of the file: the key of the adapter that reads it. The file is never upgraded or downgraded. |
| `adapter(&self)` | `&str` | The name of the adapter in use (for example `v17`). |
| `capabilities(&self)` | `&Capabilities` | What this version can read and write. |
| `report(&self)` | `VersionReport` | The file's version (`schema_version`), the `cdm_version`, the `package_version` and the `adapter`. |
| `container(&self)` | `ContainerKind` | `BareHdf5` or `Archive`. For `open_at` it is the kind the version declares, since the caller's file is not looked at. |
| `archive(&self)` | `Option<&archive::FileArchive>` | The archive the build was read from, with its members and manifest (machine configuration, logs, images, which this library does not read). `None` for a bare HDF5 file. |
| `check_file(&self)` | `Option<archive::FileState>` | Whether the archive is still the file that was opened. `None` for a bare HDF5 file, which is not watched. |
| `check_done(&self)` | `Result<Done, Error>` | The **done** check: how the build ended, and whether the archive is final, intact and holds every expected member. **Reads the whole archive**, the HDF5 member too. See [`Done`](#done). |

`check_file` answers one of:

| `FileState` | Meaning |
|---|---|
| `Unchanged` | The path names the file that was opened, unchanged. |
| `Superseded` | A new file was put in its place. This build still reads the consistent file it opened. |
| `Removed` | No file is at the path any more. The open handle still reads what it read. |
| `Modified` | The file was changed in place. The source answers `FileChanged` from now on; open the file again. On Windows an open archive keeps writers out, so this cannot happen there. |

### `Done`

*(feature `hdf5`)*

```rust
pub use build_log_io::container::Done;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Done {
    pub outcome: Outcome,
    pub archive: Option<DoneReport>,
    pub file: Option<FileState>,
}

impl Done {
    pub fn is_done(&self) -> bool
}
```

`Outcome` is `build_log::Outcome`; `DoneReport` and `FileState` are `build_log::archive::DoneReport` and `build_log::archive::FileState`.

What [`Opened::check_done`](#opened) found (decision F41): the answer a capture needs before it deletes its local copy of a build. Constructed by the library only. Source: [`done.rs`](../../../rust/io/src/container/done.rs), [`open.rs`](../../../rust/build-log/src/open.rs).

| Field | Meaning |
|---|---|
| `outcome` | How the build ended, from the build's own record (`Outcome::Complete`, `InProgress`, `NotRecorded` or `Other`) |
| `archive` | The archive's part, from [`Archive::check_done`](archive.md#archivecheck_done). `None` for a bare HDF5 file |
| `file` | What the path names now, compared with the file that was verified, asked **after** the reads. `None` for a bare HDF5 file. Only `Unchanged` means the file at the path is the one that was checked |

`is_done` is `true` only when `outcome` is `Outcome::Complete`, `archive` is a `DoneReport` whose `is_done()` is true (final, nothing damaged, nothing missing), and `file` is `Some(FileState::Unchanged)`. A bare HDF5 file is therefore never done in this sense, and neither is an archive that was replaced or removed after it was opened.

**`Opened::check_done` errors:** the errors of reading the whole build (`BuildSource::build`); `FileChanged` if the archive was modified in place before or while it was read; `UnsupportedInVersion` if a member is compressed; `IoError`. A damaged member is not an error: it is listed in `DoneReport::damaged`.

**Cost.** It reads every byte of the archive to check the CRC-32 of each member. Call it once, as the final verification, never on every query.

```rust
let opened = build_log::open("build.lbl")?;
let done = opened.check_done()?;
if done.is_done() {
    // safe to delete the capture's local copy
} else if let Some(report) = &done.archive {
    println!("final: {:?}, damaged: {:?}, missing: {:?}", report.final_state, report.damaged, report.missing);
}
```

### `supported_versions` and `library_versions`

```rust
pub fn supported_versions() -> Vec<String>
pub fn library_versions() -> LibraryVersions
```

| Function | Returns |
|---|---|
| `supported_versions` | The file versions the production registry can open, in version order (currently `["16", "17", "18"]`). |
| `library_versions` | The library's own versions and what it can open, without a file. |

Neither needs a file or fails.

### `LibraryVersions`

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LibraryVersions {
    pub cdm_version: String,
    pub package_version: String,
    pub supported_versions: Vec<String>,
}
```

| Field | Meaning |
|---|---|
| `cdm_version` | The version of the Common Data Model (`CDM_VERSION`). |
| `package_version` | The version of this package ([`PACKAGE_VERSION`](#package_version)). |
| `supported_versions` | The same list as `supported_versions()`. |

The struct is `#[non_exhaustive]`: read its fields, do not construct it.

## Registry and version keys

Both types are re-exported from the IO layer's dispatch core *(feature `hdf5`)*. Source: [`registry.rs`](../../../rust/io/src/dispatch/registry.rs), [`marker.rs`](../../../rust/io/src/dispatch/marker.rs).

### `Registry`

```rust
#[derive(Debug, Clone, Default)]
pub struct Registry { /* private */ }
```

A map from version to the registration unit of an adapter. Production uses a registry built once on first use; tests build their own. A consumer normally gets one from [`testing::mock_registry`](#module-testing), because the registration units (`AdapterSet`) are not part of the facade.

| Method | Returns | Purpose |
|---|---|---|
| `new()` | `Registry` | An empty registry. |
| `register(&mut self, set: AdapterSet)` | `Result<(), Error>` | Adds a version. A key that is already registered is `ValidationError`. |
| `with(self, set: AdapterSet)` | `Result<Registry, Error>` | The same, for building in one expression. |
| `get(&self, key: &VersionKey)` | `Option<&AdapterSet>` | The set registered for `key`. |
| `sets(&self)` | `impl Iterator<Item = &AdapterSet>` | The registered sets, in version order. |
| `len(&self)`, `is_empty(&self)` | `usize`, `bool` | How many versions are registered. |
| `supported_versions(&self)` | `Vec<String>` | The registered keys, in version order. Derived from the keys, never from a separate list. |
| `marker_places(&self)` | `Vec<MarkerPlace>` | Where the registered adapters keep their marker, each place once. |

Matching is exact: there are no version ranges and no "at least".

### `VersionKey`

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VersionKey(/* private */);
```

The version of a file, as adapters are keyed: a short text such as `17`. An integer marker in the file gives its decimal text; a text marker gives its text.

| Item | Purpose |
|---|---|
| `new(text: &str) -> Result<VersionKey, Error>` | A key from text, trimmed of spaces and zero bytes. Empty text, or text with a control character, is `Corrupt`. |
| `as_str(&self) -> &str` | The key as text. |
| `Display` | Prints the key as text. |
| `Ord`, `PartialOrd` | Sorted by length, then by text, so digit keys sort as numbers: `16`, `17`, `18`, `100`, `9001`. |

## Module `io`

*(feature `hdf5`)*

The part of the IO layer a consumer sees: which libhdf5 is linked and whether it is new enough, and the working file that a writer of an archive-based version starts with. Source: [`version.rs`](../../../rust/io/src/version.rs), [`working.rs`](../../../rust/io/src/container/working.rs). The same items are described from the IO crate's side in [IO](io.md).

### `create_working_file` and `create_working_file_with_minimum`

```rust
pub fn create_working_file(path: impl AsRef<Path>) -> Result<hdf5::File, Error>
pub fn create_working_file_with_minimum(path: impl AsRef<Path>, minimum: Libhdf5Version) -> Result<hdf5::File, Error>
```

Creates the working file of a build whose version lives in an `.lbl` archive: an HDF5 file at `path` (the final path of the archive) with a userblock of `archive::USERBLOCK` (4096) bytes, where the archive's headers go when it is sealed. The writer writes the build into the returned file, drops it when the build is done, then calls `archive::seal` on the same path.

- The file is created exclusively: an existing path is an error and nothing is overwritten.
- The libhdf5 minimum is checked first (`LIBHDF5_MINIMUM`, or `minimum` for the second form, which exists for tests).

**Errors:** `UnsupportedInVersion` if libhdf5 is too old; the mapped HDF5 error (`IoError` and the like) if the file cannot be created.

### libhdf5 version checks

| Item | Signature | Purpose |
|---|---|---|
| `Libhdf5Version` | `pub struct Libhdf5Version { pub major: u8, pub minor: u8, pub micro: u8 }` | A libhdf5 version. `const fn new(major, minor, micro)`. Ordered by the three numbers; prints and parses as `major.minor.micro` (`FromStr`). Derives `Debug`, `Clone`, `Copy`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash`. |
| `ParseLibhdf5VersionError` | `pub struct ParseLibhdf5VersionError` | Text that is not exactly three decimal numbers 0 to 255 separated by dots (`"1.10"`, `" 1.10.8"`, `"v1.10.8"` and `"256.0.0"` all fail). Implements `Display` and `std::error::Error`. |
| `LIBHDF5_MINIMUM` | `pub const LIBHDF5_MINIMUM: Libhdf5Version` | 1.10.8, the oldest libhdf5 the library works with. There is no maximum. |
| `libhdf5_version` | `pub fn libhdf5_version() -> Libhdf5Version` | The libhdf5 linked into this build. Calling it loads and initialises the library. |
| `check_libhdf5` | `pub fn check_libhdf5(found: Libhdf5Version, minimum: Libhdf5Version) -> Result<(), Error>` | `UnsupportedInVersion` naming both versions if `found < minimum`. |
| `check_linked_libhdf5` | `pub fn check_linked_libhdf5() -> Result<(), Error>` | `check_libhdf5(libhdf5_version(), LIBHDF5_MINIMUM)`. Every open does this first. |

```rust
use build_log::io::{check_linked_libhdf5, libhdf5_version, Libhdf5Version};

let found = libhdf5_version();
check_linked_libhdf5()?;
let wanted: Libhdf5Version = "1.14.0".parse()?;
```

## Module `testing`

*(feature `hdf5`)*

Support for a consumer's own tests. Source: [`testing.rs`](../../../rust/build-log/src/testing.rs).

The **mock version** exists so that a consumer can be written and tried against a file of a version that is not real. Its keys are `9000` to `9999`, a range reserved for such versions. It is never in the production registry: a test builds a registry that holds it, writes a mock file and opens it with [`open_with`](#open_with-and-open_at_with) or `open_at_with`. A second mock key stands for a version the consumer has never seen, which shows that a new version needs no change in the consumer.

| Function | Signature | Purpose |
|---|---|---|
| `mock_registry` | `pub fn mock_registry(keys: &[&str]) -> Result<Registry, Error>` | A registry holding the mock versions `keys` (such as `"9001"`) and nothing else. `ValidationError` for a key outside 9000 to 9999 or a key given twice. |
| `mount_for` | `pub fn mount_for(key: &str) -> String` | The name of the mount group of mock version `key` in a standalone file: `Mock_Mount` for `9001`, `Mock_Mount_<key>` otherwise. |
| `write_mock_group` | `pub fn write_mock_group(mount: &hdf5::Group, key: &str, build_id: &str, layers: i32) -> Result<(), Error>` | Writes a mock build of version `key` into `mount`, a group anywhere in a file: the marker, the build id and a number of layers. |
| `write_mock_file` | `pub fn write_mock_file(path: impl AsRef<Path>, key: &str, build_id: &str, layers: i32) -> Result<(), Error>` | Creates a standalone file at `path` holding a mock build of version `key`. An existing file is replaced. |
| `miniature_dir` | `pub fn miniature_dir() -> PathBuf` | The folder of the library's committed miniatures (`<repository>/testdata`), found from where the facade's source lives, independent of the working directory. It exists only in a checkout of the repository (a path or git dependency). |
| `miniature_path` | `pub fn miniature_path(name: &str) -> PathBuf` | `miniature_dir().join(name)`. A path, not a check: the file may be absent. |

### `testing::miniature`

Names of the committed miniatures: small real files of each version and flavour. Pass them to `miniature_path`.

| Constant | File | Content |
|---|---|---|
| `V16` | `v16.h5` | V16, a 15-layer trimmed copy of a 200-layer build. |
| `V17_MARCH` | `v17_march.h5` | V17 of March 2026, a 15-layer trimmed copy of a 2,110-layer real build. |
| `V17_MOCK` | `v17_mock.h5` | V17 as the current production writer writes it (a capture of 2026-10-16). |
| `V17_OCT15` | `v17_oct15.h5` | V17 of 2026-10-15, a real machine build with an empty `Laser_2`. |
| `V17_TRIGGERED_2026_10_19` | `v17_triggered_2026_10_19.h5` | V17 of 2026-10-19 with OPC UA join output: one layer, both lasers recorded, no `Synchronous_*` samples. |
| `V17_2026_08_18_IMAGES` | `v17_2026_08_18_images.h5` | V17 of 2026-08-18, the fullest: three layers with camera images and OPC UA events in each layer. |
| `V17_SPECIAL_LAYERS` | `special_layers_v17.h5` | Layers 1964 to 1967 and 2006 to 2008 of the 2,110-layer original: gaps in layer ids, a long pause and a laser that did not fire. |
| `V18` | `v18.h5` | V18, provisional. The library does not open it yet. |
| `ALL` | `[&str; 8]` | Every miniature above, in a stable order. The library opens every one except `V18`. |

```rust
use build_log::testing::{miniature, miniature_path};

for name in miniature::ALL.iter().filter(|n| **n != miniature::V18) {
    let opened = build_log::open(miniature_path(name))?;
    assert!(!opened.source().layers()?.is_empty());
}
```

## Features

No feature changes the on-disk format: a feature adds or removes code, never what a file means or contains.

| Feature | Default | Adds | Implies |
|---|---|---|---|
| `hdf5` | yes | `open`, `open_at`, `open_with`, `open_at_with`, `Opened`, `Done`, `Registry`, `VersionKey`, `supported_versions`, `library_versions`, `LibraryVersions`, the `hdf5` binding, the `io` and `testing` modules | `archive` |
| `archive` | through `hdf5` | The `archive` module. No HDF5; builds for `wasm32` without its file-system part | |
| `processing` | no | The `processing` module | |
| `static-hdf5` | no | Compiles libhdf5 from source instead of linking the system library (needs CMake and a C compiler) | `hdf5` |
| `jobs`, `specta` | no | Placeholders that add nothing yet; see [Status and roadmap](../guide/contributors/status-and-roadmap.md) | `jobs` implies `hdf5` |

With `--no-default-features` the crate is the model only and builds for `wasm32`.

## See also

- [Opening a build](../guide/tasks/opening-a-build.md) and [Getting started](../guide/04-getting-started.md)
- [Testing a consumer](../guide/tasks/testing-a-consumer.md)
- [Archive](archive.md) and [IO](io.md)
- [Capabilities and errors](model/capabilities-errors.md)
