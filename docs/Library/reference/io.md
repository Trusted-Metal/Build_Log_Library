# IO: `build-log-io`

The crate `build-log-io` reads HDF5 build files into the Common Data Model. Most of it is internal: a consumer reaches it through the [facade](facade.md), which re-exports the parts listed under [Public surface](#public-surface). This page lists that public surface, then summarises the internal modules for contributors. The V18 adapter, its delta coding and its provisional writer have their own page: [IO: the V18 adapter](io-v18.md).

Source: [`rust/io/src`](../../../rust/io/src). All of this crate needs the facade feature `hdf5`. This page describes version `0.1.0-rc.11`.

## Contents

- [Public surface](#public-surface)
  - [`binding`](#binding)
  - [libhdf5 version](#libhdf5-version)
  - [Module `container`](#module-container)
- [Internal modules](#internal-modules)
  - [`dispatch`](#dispatch)
  - [`adapters`](#adapters)
  - [`columns`](#columns)
  - [`hdf5`](#hdf5)
  - [`toolkit`](#toolkit)

## Public surface

| Item | Reached from the facade as |
|---|---|
| `binding` | `build_log::hdf5` |
| `Libhdf5Version`, `ParseLibhdf5VersionError`, `LIBHDF5_MINIMUM`, `libhdf5_version`, `check_libhdf5`, `check_linked_libhdf5` | `build_log::io::…` |
| `container::create_working_file`, `container::create_working_file_with_minimum` | `build_log::io::…` |
| `container::Done` | `build_log::Done` |
| `container::detect`, `extension_kind`, `Detected`, `GuardedSource` | not re-exported; used by `open` |
| The archive items re-exported by `container` | `build_log::archive::…` |

### `binding`

```rust
pub use ::hdf5 as binding;
```

The HDF5 binding (`hdf5-metno` 0.12, pinned once in the workspace manifest), re-exported so that a caller names the same `Group` and `File` types that `open_at` and `create_working_file` use. Source: [`lib.rs`](../../../rust/io/src/lib.rs).

### libhdf5 version

Source: [`version.rs`](../../../rust/io/src/version.rs).

| Item | Signature | Purpose |
|---|---|---|
| `Libhdf5Version` | `pub struct Libhdf5Version { pub major: u8, pub minor: u8, pub micro: u8 }` | A libhdf5 version. `pub const fn new(major: u8, minor: u8, micro: u8) -> Self`. Ordered by its three numbers. `Display` prints `major.minor.micro`; `FromStr` reads it back. |
| `ParseLibhdf5VersionError` | `pub struct ParseLibhdf5VersionError` | The `FromStr` error: the text is not exactly three plain decimal numbers 0 to 255 separated by dots. Its message names the text. |
| `LIBHDF5_MINIMUM` | `pub const LIBHDF5_MINIMUM: Libhdf5Version` | `1.10.8`. There is no maximum; newer versions are reported, never refused. |
| `libhdf5_version` | `pub fn libhdf5_version() -> Libhdf5Version` | The linked libhdf5. Loads and initialises the library. |
| `check_libhdf5` | `pub fn check_libhdf5(found: Libhdf5Version, minimum: Libhdf5Version) -> Result<(), Error>` | `Ok` if `found >= minimum`, else `UnsupportedInVersion` with `version: "libhdf5 <found>"` and a `feature` naming the minimum. |
| `check_linked_libhdf5` | `pub fn check_linked_libhdf5() -> Result<(), Error>` | Checks the linked libhdf5 against `LIBHDF5_MINIMUM`. Opening any file does this first. |

```rust
assert_eq!("1.10.8".parse::<Libhdf5Version>(), Ok(Libhdf5Version::new(1, 10, 8)));
assert!("1.10".parse::<Libhdf5Version>().is_err());
```

### Module `container`

What kind of file a path is, the guard of a source read from an archive, the done check of a file, and the working file a writer creates. Source: [`container`](../../../rust/io/src/container).

The stock HDF5 library opens an `.lbl` archive by itself, because the HDF5 member starts at byte 4096, an offset where HDF5 looks for its superblock. So reading an archive needs nothing from this module except the kind check and the guard.

#### `detect` and `extension_kind`

```rust
pub fn detect(path: &Path) -> Result<Option<Detected>, Error>
pub fn extension_kind(path: &Path) -> Option<ContainerKind>
```

| Function | Purpose |
|---|---|
| `extension_kind` | The kind the extension names: `.lbl` is `Archive`; `.h5` and `.hdf5`, in any case, are `BareHdf5`; any other extension, or none, gives `None`. |
| `detect` | Looks at the first bytes and the extension. For an archive it opens the file and reads its directory, and keeps it open. `Ok(None)` when it cannot tell (the file cannot be opened or read, or is neither HDF5 nor ZIP nor a working file); the caller then opens it as HDF5, which reports the problem. An extension that names neither kind lets the content decide. |

**Errors of `detect`:** `WrongContainer` when the extension names one kind and the content is the other; `Unsealed` or `Corrupt` from opening the archive; `UnsupportedInVersion` when the archive's HDF5 member does not start at byte 0 or at a power of two from 512, where a stock HDF5 library would find it.

#### `Detected`

```rust
#[derive(Debug, Clone)]
pub struct Detected {
    pub kind: ContainerKind,
    pub archive: Option<Arc<FileArchive>>,
}
```

The kind of file found and, for `ContainerKind::Archive`, the open archive (`Some`), kept open so that nothing changes under the source read from it.

#### `GuardedSource`

```rust
pub struct GuardedSource { /* private */ }
impl GuardedSource {
    pub fn new(inner: Box<dyn BuildSource>, archive: Arc<FileArchive>) -> Self
}
```

Wraps the source of a build read from an archive. Before every call that reads, it asks the archive whether the bytes under the open file changed (`FileArchive::is_modified`). Once they have, that call and every later one fail with `FileChanged`: close the source and open the file again. A file that was only replaced (renamed over) or removed is not an error.

It implements `ColumnSource` and `BuildSource` and delegates every method, including the defaulted ones, to the inner source. `cache_stats` is not guarded.

#### `Done`

```rust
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

What `Opened::check_done` found: whether a capture may delete its local copy of a file. Re-exported by the facade as `build_log::Done`. Source: [`done.rs`](../../../rust/io/src/container/done.rs).

| Field | Meaning |
|---|---|
| `outcome` | How the build ended, from the build's own record (`BuildMeta::quality.outcome`). |
| `archive` | The archive's part (`FileArchive::check_done`): final, every member intact, every expected member present or skipped. `None` for a bare HDF5 file. |
| `file` | What the path names now (`FileArchive::check`), asked **after** the verification. `None` for a bare HDF5 file. |

`is_done` is true only when `outcome` is `Complete`, the archive's `DoneReport::is_done` is true, and `file` is `Some(FileState::Unchanged)`. A bare HDF5 file is never done in this sense.

`check_done` reads the whole archive, the HDF5 member too. It is the final verification, not a check for every query. A file modified in place before or while it is verified is `FileChanged`. Source of the check: [`dispatch/open.rs`](../../../rust/io/src/dispatch/open.rs). See [Archive](archive.md) for `DoneReport`.

#### `create_working_file` and `create_working_file_with_minimum`

```rust
pub fn create_working_file(path: impl AsRef<Path>) -> Result<hdf5::File, Error>
pub fn create_working_file_with_minimum(path: impl AsRef<Path>, minimum: Libhdf5Version) -> Result<hdf5::File, Error>
```

Creates, exclusively, an HDF5 file at `path` with a userblock of `USERBLOCK` (4096) bytes: the working file of a build whose version lives in an archive. The libhdf5 minimum is checked first. Write the build, drop the file, then `seal` it. Source: [`working.rs`](../../../rust/io/src/container/working.rs).

**Errors:** `UnsupportedInVersion` (libhdf5 too old); the mapped HDF5 error if the path exists or cannot be created.

#### Re-exported archive items

`container` re-exports these items of `build-log-archive`, documented in [Archive](archive.md): `append_members`, `pack`, `recover_append`, `seal`, `unseal`, `AppendOptions`, `AppendReport`, `Detached`, `DoneReport`, `ExpectedMember`, `FileArchive`, `FileState`, `Manifest`, `Member`, `MemberSource`, `Recovery`, `SealMember`, `SealOptions`, `SealReport`, `Sniff`, `DEFAULT_PRIMARY`, `MACHINE_CONFIG_MEMBER`, `USERBLOCK`.

`append_members`, `recover_append`, `AppendOptions`, `AppendReport`, `Recovery`, `DoneReport` and `ExpectedMember` add members to a sealed archive, recover an interrupted append, and report the done state; see [Archive: appending and recovery](archive.md#appending-and-recovery).

## Internal modules

The modules below are `#[doc(hidden)]`: they are public only so that the crate's own tests and the facade can reach them. **They are not the consumer contract** and can change in any release. A consumer uses `build_log::open` and the model's `BuildSource` instead. The [IO internals](../guide/contributors/io-internals.md) guide explains how they fit together.

```mermaid
flowchart TD
    F["facade: open"] --> D["dispatch: marker, registry, open"]
    D --> A["adapters: one folder per version"]
    A --> T["toolkit: code shared by versions"]
    A --> C["columns: column engine"]
    T --> C
    T --> H["hdf5: primitives"]
    C --> H
    A --> H
```

### `dispatch`

Reads the version marker, looks the version up in a registry and hands the mount to that version's adapter. It holds no layout knowledge: where a marker is is data each adapter declares. Source: [`dispatch`](../../../rust/io/src/dispatch).

| Item | Purpose |
|---|---|
| `VersionKey`, `Registry` | Re-exported by the facade; see [Facade](facade.md#registry-and-version-keys). |
| `peek_marker(mount: &Location, attributes: &[&str]) -> Result<Option<VersionKey>, Error>` | Reads the marker from the named attributes. `None` if none is there; `Corrupt` if one cannot be a version (empty text, a float, more than one element) or two disagree. An integer of any width gives its decimal text. |
| `production() -> &'static Registry` | The registry of the real versions (V16, V17 and V18), built on first use. The mock version is never in it. |
| `resolve(registry, key) -> Result<&AdapterSet, Error>` | Exact lookup; `UnsupportedVersion { found, supported }` otherwise. |
| `resolve_for_create(registry, key) -> Result<&AdapterSet, Error>` | Lookup for writing; every registered version answers `UnsupportedInVersion` today, since no version has a registered writer. V18 has a writer implementation that is not registered; see [IO: the V18 adapter](io-v18.md#module-write-provisional). |
| `open(registry, path)`, `open_at(registry, mount)` | What the facade's `open_with` and `open_at_with` call. |
| `open_probing(registry, path) -> Result<Opened, Error>` | `open`, and for a file with no marker, adapters that registered a probe may recognise it by structure. Runs only when asked; two matching probes are refused. |
| `Opened` | The dispatch-level result the facade wraps. Same methods as the facade's [`Opened`](facade.md#opened), including `check_done(&self) -> Result<Done, Error>`, except `report(&self, package_version: impl Into<String>) -> VersionReport` takes the package version. |

### `adapters`

One folder per on-disk version, plus the registration unit. Each folder reads every path relative to its mount and never names another version's module. Source: [`adapters`](../../../rust/io/src/adapters).

| Item | Purpose |
|---|---|
| `AdapterSet` | Everything the registry knows about one version: `key()`, `name()`, `marker()`, `container()`, `capabilities()`, `reader()`, `writer()`, `patcher()`, `probe()`. Start one with `AdapterSet::builder(key, name, marker)`. |
| `AdapterSetBuilder` | `container(ContainerKind)` (default `BareHdf5`), `capabilities(..)`, `reader(ReaderFn)`, `without_reader(reason)`, `without_writer(reason)`, `without_patcher(reason)`, `probe(ProbeFn)`, `build()`. `build` returns `ValidationError` listing every problem: an invalid key, an empty name or marker place, an undeclared surface, an empty reason. |
| `MarkerPlace { mount, attribute }` | Where a version's marker is: the mount (a child of the root) and the attribute on it. `MarkerPlace::new(mount, attribute)`. |
| `Surface<T>` | `Provided(T)` or `Unsupported { reason }`; `is_provided()`, `unsupported_reason()`. Writers and patchers are `Surface<Infallible>` today, so they can only be declared unsupported. The V18 writer in `v18::write` is not reached through this surface. |
| `ReaderFn` | `fn(&Group) -> Result<Box<dyn BuildSource>, Error>`: the mount to a source. |
| `ProbeFn` | `fn(&Group) -> bool`: does the structure under a mount look like this version? |
| `v16`, `v17`, `v18` | The V16 adapter (key `"16"`, name `v16`, read-only for good), the V17 adapter (key `"17"`, name `v17`) and the V18 adapter (key `"18"`, name `v18`, `ContainerKind::Archive`). Each has `KEY`, `NAME`, `adapter_set()` and a `layout` module that holds every name of that version. V18 is described in [IO: the V18 adapter](io-v18.md). |
| `mock` | The mock version: `KEY` (`"9001"`), `NAME`, `MOUNT`, `mount_for(key)`, `adapter_set()`, `adapter_set_for(key)` (keys 9000 to 9999), `adapter_set_in(key, container)`, `write_mock_file(mount, build_id, layers)`, `write_mock_file_for(mount, key, build_id, layers)`. The facade's `testing` module wraps these. |

### `columns`

The column engine: turns a request for a column into values, once, for every version. An adapter only says where a column is stored. Source: [`columns`](../../../rust/io/src/columns).

| Item | Purpose |
|---|---|
| `Locator` (trait, `Send + Sync`) | What an adapter provides: `version(&self) -> &str`, `locate(&self, request: &ColumnRequest) -> Result<Located, Error>`, and `locate_grid(&self, request: &GridRequest)` (defaults to `UnsupportedInVersion`). |
| `Located { dataset }` | The dataset a locator found. `Located::new(dataset)`. |
| `Identity { layer, laser, channel }` | Where a column is, as the cache names it. |
| `read_column(request, locator, context) -> Result<ColumnData, Error>` | Reads a column with no cache. |
| `ColumnReader<L: Locator>` | A locator and its block cache: `new(locator)`, `locator()`, `read(request, context)`, `read_grid(request, context)`, `read_dataset(dataset, identity, range, context)`, `stats()`. |
| `Cache` | The decoded-block cache of one source: `new()`, `stats() -> CacheStats`. |
| `can_read(dtype: NumericType) -> bool` | Whether the engine reads a column stored as this type (`int16`, `int32`, `uint64`, `float32`, `float64`, `uint8`). |
| `read_frame(dataset, version, region, context) -> Result<ImageData, Error>` | Reads a rectangle of a two-dimensional dataset as stored. Not cached. |
| `describe_grid(dataset, version)`, `read_grid(dataset, version, context)` | Describes a correction grid without reading it, and reads it whole, as stored. |

The rules a read follows: results are typed by what is stored; ranges are the dataset's own and a range past the stored count is `InvalidIndex`; a time range is `UnsupportedInVersion`; values are read in blocks with cancel and progress checks; a cancelled read returns `Cancelled` and no partial column; an allocation failure is a transient `IoError`, not an abort.

A dataset that declares the delta + zigzag coding (see [`hdf5`](#hdf5)) is stored as `uint32` and read as `int32`: each block is decoded from the start of its run, and the cache keeps decoded blocks. A coded dataset of another stored type, or a coding the engine does not know, is `UnsupportedInVersion`.

**A column a read has just made is the reader's own buffer.** `Shared::new` keeps the vector it is given, with no copy, and the engine builds the result in the vector it decoded or converted into. The caller can take that buffer back with `Shared::try_into_vec` or `ColumnData::into_f64_vec`. The one exception is a range that lies inside one cached block: the result is that block's buffer, shared with the cache, and the caller copies from it. See [Columns and selection](model/columns-selection.md).

### `hdf5`

Layout-free primitives that read every kind of attribute and dataset, together with the encoding it is stored in. No group, attribute or dataset name of any version appears here. Source: [`hdf5`](../../../rust/io/src/hdf5).

| Area | Key items |
|---|---|
| Values and encodings | `Value` (also re-exported as `Held`), `Stored`, `Encoding`, `Class`, `Shape`, `Field`, `ByteOrder`, `Charset`, `Padding`, `TextLength`, `TextForm`, `strict_text` |
| Attributes | `read_attribute(location, name) -> Result<Stored, Error>` (`NotPresent` if absent) |
| Datasets | `describe_dataset`, `describe_shape`, `has_null_dataspace`, `read_name_value_rows`, `read_strings`, `require_unsigned_column(dataset, max_bits, what)` (`Corrupt` unless a one-dimensional dataset of unsigned integers of at most `max_bits`, so a read converts nothing); `DatasetDescriptor`, `DatasetShape`, `DatasetLayout`, `Filter`, `FilterKind`, `Fill`, `FillWhen`, `Allocation`, `NameValue` |
| Ranged reads | `read_blocks`, `block_rows`, `region_shape`; `Region` (`whole`, `rows`, `new`), `Block<T>`, `Element` (implemented for `i16`, `i32`, `u32`, `u64`, `f32`, `f64`, `u8`; `u32` only to read the stored form of a coded column) |
| Delta coding | Module `delta`, the `delta_zigzag` coding of an integer column: `CODING` (`"delta_zigzag"`), `CODING_ATTRIBUTE`, `RESTART_ATTRIBUTE`, `encode`, `decode`, `mark`, `restart_of`, `read_decoded`. See [IO: the V18 adapter](io-v18.md#the-delta--zigzag-coding) |
| Opening files | `open_file(path)`, `open_file_with_minimum(path, minimum)`: libhdf5 minimum first, then a read-only open |
| Errors | `from_binding(what, source) -> Error`: maps a binding failure to `NotPresent`, `IoError`, `Corrupt` or `UnsupportedInVersion` |
| Keeping what is not typed | `extra_attribute`, `unread_attribute`, `keep_other_attributes`, `keep_node`, `keep_other_nodes`, `keep_group_remainder`, `keep_group_remainder_named`, `keep_dataset_remainder`, `MAX_DEPTH` (64) |

### `toolkit`

Code that two or more versions use and that names no attribute, group or version. Adapters pass their own names as data. Source: [`toolkit`](../../../rust/io/src/toolkit).

| Module | Key items |
|---|---|
| `values` | `optional_integer`, `optional_float`, `optional_number`, `optional_text`, `optional_written` and `Written`: read a value in whatever form the file stored it |
| `content` | `is_about_the_content(error)`, `numeric_type(class)` |
| `context` | `ContextTable`, `ContextRow`, `ContextKind`, `read(mount, build, table)`: the build's context from a table of attributes |
| `lasers` | `LaserLayout` (with `lasers_group`: `None` when the layers hold the lasers, as in V16 and V17, `Some(group)` when the lasers hold the layers, as in V18; and `laser_group(mount, layer, laser)`), `ChannelSpec` (an empty `group` means a dataset of the laser's group itself), `PeriodFn`, `channel_dataset`, `LaserCollector` (`new`, `read_layer`, `read_layer_across`, `finish`, `into_layer_parts`): each laser in each layer, for either layout. A channel in the delta coding is described as `int32` |
| `columns` | `locate(layer, mount, layout, request)`: which dataset holds a laser's channel in a layer |
| `grids` | `GridHome`, `locate_grid(overview, mount, home, request)`: which dataset holds a laser's correction grid |
| `meta` | `Walk` (trait), `Meta` (`eager`, `lazy`, `overview`, `build`, `layer`, `stats`), `MetaStats`: metadata read lazily, layer by layer |
| `source` | `SampleSource<L: Locator>` (`new`, `with_meta`, `meta`, `columns`): the source a registry hands to a consumer |

## See also

- [Facade](facade.md): what a consumer actually calls.
- [IO: the V18 adapter](io-v18.md): the V18 reader, the delta coding and the provisional writer.
- [Archive](archive.md): the `.lbl` container that `container` re-exports.
- [IO internals](../guide/contributors/io-internals.md) and [Adding a version](../guide/contributors/adding-a-version.md).
- [Capabilities and errors](model/capabilities-errors.md) for `ContainerKind` and the error kinds.
