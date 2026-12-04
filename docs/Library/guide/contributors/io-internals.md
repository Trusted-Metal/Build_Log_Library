# IO internals

This page is for contributors who work on the `build-log-io` crate in [`rust/io`](../../../../rust/io). It explains how a file is matched to a version adapter, how an adapter is built, how the shared column engine reads samples, and which HDF5 primitives sit underneath.

## The parts of the crate

| Module | Visibility | Role |
|---|---|---|
| [`dispatch`](../../../../rust/io/src/dispatch) | hidden | Reads the version marker, looks the version up in a registry, hands the file to the adapter. Holds no layout knowledge. |
| [`adapters`](../../../../rust/io/src/adapters) | hidden | One folder per on-disk version (`v16/`, `v17/`, `v18/`, and the test-only `mock/`), plus `set.rs`, the registration unit of a version. |
| [`toolkit`](../../../../rust/io/src/toolkit) | hidden | Code that two or more versions share. Names no attribute, no group and no version. |
| [`columns`](../../../../rust/io/src/columns) | hidden | The column engine: turns a request for a column, a frame region or a grid into values. Layout-free. |
| [`hdf5`](../../../../rust/io/src/hdf5) | hidden | The HDF5 primitives: read values with their stored encoding, read datasets in blocks, decode the delta coding, map the binding's errors. Layout-free. |
| [`container`](../../../../rust/io/src/container) | public | Which kind of file a path is (bare HDF5 or `.lbl` archive), the guard for a source read from an archive, the done check, and the working file a writer starts with. |
| [`version.rs`](../../../../rust/io/src/version.rs) | public items | Which libhdf5 is linked, and the minimum. |

"Hidden" means `#[doc(hidden)] pub mod`: public so that the crate's integration tests can use it, but not part of any contract. A consumer reaches all of it through the facade's `open` and the model's `ColumnSource` and `BuildSource` traits.

```mermaid
flowchart TD
    facade["facade: open, open_at"]
    subgraph io["build-log-io"]
        dispatch["dispatch: marker, registry, open"]
        container["container: detect, GuardedSource, Done, working file"]
        adapters["adapters: set, v16, v17, v18, mock"]
        toolkit["toolkit: values, context, lasers, columns, grids, meta, source"]
        columns["columns: engine, blocks, cache, convert, frames, grids"]
        hdf5["hdf5: value, attr, dataset, range, delta, error, extra, file"]
        version["version.rs: libhdf5 check"]
    end
    archive["build-log-archive"]
    model["build-log-model"]
    facade --> dispatch
    dispatch --> container
    dispatch --> adapters
    dispatch --> hdf5
    container --> archive
    adapters --> toolkit
    adapters --> columns
    adapters --> hdf5
    toolkit --> columns
    toolkit --> hdf5
    columns --> hdf5
    hdf5 --> version
    container --> version
```

Every part also uses the model's types (`build-log-model`), which the diagram leaves out.

Three rules keep this shape, each with a guard test:

| Rule | Guard |
|---|---|
| `dispatch`, `columns`, `toolkit` and `hdf5` contain no group, dataset or attribute name of any version. | [`primitives_layout_guard.rs`](../../../../rust/io/tests/primitives_layout_guard.rs) |
| An adapter folder never names another version's module or borrows its files; only the registry names a version outside `adapters/`; every folder is registered exactly once; a layout name appears only in that folder's `layout.rs`; the toolkit names no version and holds only what two versions use. | [`adapter_isolation.rs`](../../../../rust/io/tests/adapter_isolation.rs) |
| An adapter records a failed read as a typed origin (`Origin::not_read(&error)`), never as a sentence. | [`typed_origins_guard.rs`](../../../../rust/io/tests/typed_origins_guard.rs) |

## Dispatch

Dispatch is three files in [`rust/io/src/dispatch`](../../../../rust/io/src/dispatch): `marker.rs`, `registry.rs` and `open.rs`. Its principle is **peek, then dispatch**: read only the marker, find the adapter, hand over.

### The version key and the marker

[`marker.rs`](../../../../rust/io/src/dispatch/marker.rs) defines `VersionKey`, the version of a file as a short string such as `17`.

- A key is text, trimmed of spaces and zero bytes, non-empty and with no control character (`VersionKey::new`).
- Keys are **matched exactly**. There is no range and no "at least".
- Keys **sort by length, then by text**, so numeric keys sort as numbers: `16`, `17`, `18`, `100`, `9001`.

`peek_marker(mount, attributes)` reads the marker. The attribute names are an argument, because the place of the marker is the adapters' data. It accepts every form the files use:

| Stored as | Key |
|---|---|
| An integer of any width, as a scalar or an array of one | its decimal text (`17`) |
| Text, variable or fixed length, one value | the text, trimmed |
| Several attributes that agree | that key |
| None of the attributes | `Ok(None)` |
| A float, empty text, more than one element, or two attributes that disagree | `Corrupt` |

### The registry

[`registry.rs`](../../../../rust/io/src/dispatch/registry.rs) defines `Registry`, a map from `VersionKey` to `AdapterSet`.

| Item | Behaviour |
|---|---|
| `Registry::new()`, `register(set)`, `with(set)` | Build a registry. Registering a key twice is a `ValidationError`. |
| `supported_versions()` | Derived from the keys, in key order. There is no separate list to keep in step. |
| `marker_places()` | Every `MarkerPlace` the registered sets declare, sorted and deduplicated. The dispatcher looks only at these. |
| `production()` | The registry of the real versions, built once on first use by `build_production`. It holds V16, V17 and V18. The mock version is never in it. |
| `resolve(registry, key)` | The set for a key, or `UnsupportedVersion { found, supported }`. |
| `resolve_for_create(registry, key)` | The same, and then `UnsupportedInVersion` with the version's reason, because no version registers a writer yet. V18 has a writer implementation in its folder ([`v18/write.rs`](../../../../rust/io/src/adapters/v18/write.rs)), but its set declares the writer unsupported until IP-08. |

Every function takes `&Registry`, so a test builds its own registry and injects fake versions without touching global state.

### Opening a file

[`open.rs`](../../../../rust/io/src/dispatch/open.rs) has three entry points. All of them return `Opened`, which holds the source, the key, the adapter's name, the capabilities, the container kind and, for an archive, the open `FileArchive`. `Opened::check_done` combines the build's outcome with the archive's done report and `FileArchive::check` into a `container::Done`.

| Function | Use |
|---|---|
| `open(registry, path)` | Open a file by path. The normal entry point. |
| `open_at(registry, mount)` | Open the build under a group the caller already holds, wherever it sits and whatever it is called. The caller's file is not inspected for its container kind, and the source is not guarded. |
| `open_probing(registry, path)` | Like `open`, but if no marker is found, an adapter that registered a probe may recognise its version by structure. A probe never runs for a file that has a marker. No production adapter registers a probe yet. |

What `open` does, in order:

1. **Detect the container** (`container::detect`). A file whose extension and content disagree is `WrongContainer`; an unsealed archive is `Unsealed`. An archive stays open from here on.
2. **Open the file** with `hdf5::open_file`, which checks the libhdf5 minimum first and opens read-only.
3. If the registry is empty, answer `UnsupportedVersion` with an empty list.
4. **Find the mount.** For each mount name in `marker_places()` that is a child of the root, call `peek_marker` with the attributes declared for that mount.
5. **Decide.** No marked mount: try the probes (only with `open_probing`), else `Unversioned`. Two marked mounts: `Corrupt`; the dispatcher does not choose, and the caller can use `open_at`. One marked mount: hand over.
6. **Hand over** (`hand_over`):
   1. resolve the key in the registry (`UnsupportedVersion` if unknown);
   2. check that the file's container kind is the one the version declares (`WrongContainer`);
   3. check that the marker that was found is the one this version keeps (`Corrupt` if not);
   4. take the reader, or answer `UnsupportedInVersion` with the version's reason;
   5. call the reader with the mount, and wrap the result in a `GuardedSource` if the file is an archive.

```mermaid
flowchart TD
    A["open(registry, path)"] --> B["container::detect"]
    B -->|"wrong kind or unsealed"| X1["WrongContainer / Unsealed"]
    B --> C["hdf5::open_file: libhdf5 minimum, then open"]
    C --> D["for each registered mount: peek_marker"]
    D -->|"no marker"| P{"probing?"}
    P -->|"no"| X2["Unversioned"]
    P -->|"yes, one probe matches"| H
    D -->|"markers on two mounts"| X3["Corrupt"]
    D -->|"one marker"| H["hand_over"]
    H --> R["registry::resolve"]
    R -->|"unknown key"| X4["UnsupportedVersion"]
    R --> K["container kind matches the set?"]
    K -->|"no"| X1
    K --> M["marker is the version's own?"]
    M -->|"no"| X3
    M --> RD["reader(mount)"]
    RD --> G["GuardedSource if archive"]
    G --> O["Opened"]
```

The facade's `open` and `open_at` call these with `production()`; its `open_with` and `open_at_with` take the registry from the caller.

## The adapter set

[`adapters/set.rs`](../../../../rust/io/src/adapters/set.rs) defines the registration unit of one version. Everything the registry needs is in one value, so the parts cannot drift apart.

| Part | Type | Notes |
|---|---|---|
| Key | `VersionKey` | The version, for example `"17"`. |
| Name | `String` | The adapter's name in a version report, for example `"v17"`. |
| Marker place | `MarkerPlace { mount, attribute }` | The group under the root that is the mount, and the attribute on it. This is layout knowledge, so it is the adapter's data. |
| Container | `ContainerKind` | `BareHdf5` by default. A version that lives in an `.lbl` archive says `ContainerKind::Archive`. |
| Capabilities | `Capabilities` | What the reader actually returns. Nothing is declared that the reader does not return. |
| Reader | `Surface<ReaderFn>` | `ReaderFn = fn(&Group) -> Result<Box<dyn BuildSource>, Error>`. Every path it reads is relative to the mount. |
| Writer, patcher | `Surface<Infallible>` | Can only be declared unsupported for now: `Infallible` has no value. The V18 writer exists as a module of the V18 folder, outside this surface. |
| Probe | `Option<ProbeFn>` | `ProbeFn = fn(&Group) -> bool`. Optional. |

A `Surface<T>` is `Provided(T)` or `Unsupported { reason }`. `AdapterSet::builder(key, name, marker)` returns an `AdapterSetBuilder`, and `build()` refuses with a `ValidationError` that lists **every** problem: an invalid key, an empty name, an incomplete marker place, a surface left undeclared, or an `Unsupported` reason that is blank.

This is how V16 registers, in [`adapters/v16/mod.rs`](../../../../rust/io/src/adapters/v16/mod.rs):

```rust
pub fn adapter_set() -> AdapterSet {
    AdapterSet::builder(KEY, NAME, MarkerPlace::new(layout::MOUNT, layout::MARKER))
        .capabilities(
            Capabilities::new()
                .with(Direction::Read, Feature::Samples)
                .with(Direction::Read, Feature::CorrectionGrids),
        )
        .reader(reader)
        .without_writer("V16 is read-only: the library never writes it")
        .without_patcher("V16 is read-only: the library never patches it")
        .build()
        .expect("the V16 adapter set is whole")
}
```

The reason strings are what a caller sees inside `UnsupportedInVersion` when it asks for that surface.

## The V16, V17 and V18 adapters

Each version is one folder. V16 and V17 read their marker from the same place: the mount `Built_Part` and the attribute `File_Version`. `marker_places()` deduplicates the place, and the marker's value (`16` or `17`) picks the adapter. V18 reads `File_Version` on the mount `Build`, and lives in an `.lbl` archive. Its layout, its delta coding and its writer are described in [IO: the V18 adapter](../../reference/io-v18.md).

| File | V16 | V17 | V18 | What it holds |
|---|---|---|---|---|
| `mod.rs` | yes | yes | yes | `KEY`, `NAME`, `adapter_set()` and the private `reader`. |
| `layout.rs` | yes | yes | yes | **Every** group, dataset and attribute name of the version, as constants, relative to the mount. V16 and V17 also hold the context table (`CONTEXT_TABLE`) and the placeholder values. No other file of the folder spells a name. |
| `walk.rs` | yes | yes | yes | `V16Walk` / `V17Walk` / `V18Walk`: implements the toolkit's `Walk` trait (overview, one layer, the whole build) by calling `read` and `layers`. Lists the layer groups once when the file is opened. |
| `read.rs` | yes | yes | yes | Builds the model's types for the build level: identity, declared layer count, context (V16, V17) or outcome (V18); keeps everything else in `extra`. |
| `layers.rs` | yes | yes | yes | The layers: id from the group name (ids may have gaps). V16 and V17: times as written with no unit, two thicknesses, and a placeholder thickness (`1.0` in V16, `0.0` in V17) is not a value: the field stays empty and the origin keeps the raw value. V18: the layers are those any laser recorded, and a layer has no times of its own. |
| `lasers.rs` | yes | yes | yes | `laser_layout()`: the `LaserLayout` value that tells the toolkit's laser reader where the version's lasers and channels are. V18's says the lasers hold the layers (`lasers_group`). |
| `parameters.rs` | yes | yes | no | Each laser's calibration into `LaserParameters`. V16: `Laser_Calibration_N` belongs to laser N and there is no optical train. V17: laser N uses optical train N, and the snapshot's origin says the pairing is by number. |
| `columns.rs` | yes | yes | yes | `V16Locator` / `V17Locator` / `V18Locator`: implements the engine's `Locator` by calling the toolkit's `locate` (and `locate_grid`, not in V18). |
| `grids.rs` | yes | yes | no | `GRID_HOME`: the group that holds a laser's correction grids. |
| `events.rs` | no | yes | yes | Describes the OPC UA event series (kind, path, places, record counts). V18's come from each sensor's layer index. |
| `event_columns.rs` | no | yes | yes | Reads the records of one place of one series. V17 through the column reader; V18 from the sensor's build-wide columns, by layer label or by time. |
| `images.rs` | no | yes | no | Describes the camera frames (`Pre_Exposure`, `Post_Exposure`) as image channels. No pixel is read. |
| `image_regions.rs` | no | yes | no | Reads a rectangle of a frame through `columns::read_frame`. |
| `source.rs` | no | yes | yes | `V17Source` / `V18Source`: wraps the toolkit's `SampleSource` and answers `read_events` (and, in V17, `read_image`) itself. |
| `write.rs` | no | no | yes | The provisional V18 writer, `BuildWriter`. Not registered. |

What each version declares:

| | V16 | V17 | V18 |
|---|---|---|---|
| Container | `BareHdf5` | `BareHdf5` | `Archive` |
| Capabilities (read) | `Samples`, `CorrectionGrids` | `Outcomes`, `Images`, `Events`, `Samples`, `EventColumns`, `ImageRegions`, `CorrectionGrids` | `Outcomes`, `Events`, `Samples`, `EventColumns` |
| Writer and patcher | unsupported for good: V16 is read-only | unsupported until the writer and patcher are built | unsupported in the registry: the writer arrives with IP-08, the patcher with IP-11 |
| Source | `SampleSource<V16Locator>` | `V17Source` | `V18Source` |

### How a reader opens lazily

All three readers do the same three steps:

```rust
fn reader(mount: &Group) -> Result<Box<dyn BuildSource>, Error> {
    let walk = walk::V16Walk::open(mount)?;          // list the layer groups, open none
    let meta = Meta::lazy(Arc::new(walk))?;           // read the overview now
    let locator = V16Locator::with_meta(Arc::clone(&meta), mount.clone());
    Ok(Box::new(SampleSource::with_meta(meta, locator)))
}
```

So opening a file reads only the build's own level and the list of layers. A fault there is reported at open time. A layer is read the first time it is asked for, once, and kept. The whole build is read the first time `build()` is called, once, and kept. The source holds the mount, so the file stays open as long as the source lives. V18 does the same steps inside `V18Source::open`, with its own source around the `SampleSource`.

## The toolkit

[`rust/io/src/toolkit`](../../../../rust/io/src/toolkit) holds code that more than one version uses. **The rule of admission:** a thing moves here when two or more versions use it and it names nothing. Code that only one version needs stays in that version's folder. A guard (`the_toolkit_holds_only_what_two_versions_use`) checks that every public function of the toolkit is used by at least two adapters, or by other toolkit code.

| Module | What it does | What the adapter passes it |
|---|---|---|
| `values` | Reads one value in whichever form a file stored it: a scalar or an array of one, any integer width, `float32` or `float64`, variable or fixed text. Absent is `None`; several values where one belongs is `Corrupt`. | attribute names |
| `content` | Says what a file's own content says about a failure and about a type. | |
| `context` | Reads `BuildContext` from the mount's attributes. A placeholder is not a value; an unreadable attribute is reported on itself and kept in `extra`. | a `ContextTable` |
| `lasers` | Reads each laser in each layer: presence, time axis, channels. A laser's stream is as long as its longest channel; a null dataspace is a recorded, empty channel. `LaserCollector::read_layer` reads a layout whose layers hold the lasers (V16, V17); `read_layer_across` reads one whose lasers hold the layers (V18, `LaserLayout::lasers_group`). A channel spec with an empty `group` is a dataset of the laser's group itself. A channel in the delta coding is described as `int32`. | a `LaserLayout` |
| `columns` | `locate`: which dataset holds a laser's channel in a layer, through `LaserLayout::laser_group`, for either layout. The metadata answers first: a channel it does not have is `NotPresent` without touching the file. | a `LaserLayout` |
| `grids` | `locate_grid`: which dataset holds a laser's correction grid. | a `GridHome` |
| `meta` | `Walk` (how a version reads its metadata) and `Meta` (when: `Meta::lazy` or `Meta::eager`). `Meta::stats` counts full walks and layers read. | a `Walk` |
| `source` | `SampleSource<L: Locator>`: the `BuildSource` and `ColumnSource` that the registry hands out. Makes the validation and availability reports once and shares them. | a `Locator` |

## The column engine

[`rust/io/src/columns`](../../../../rust/io/src/columns) is the code every adapter uses to read samples. **An adapter only says where a column is stored**; the engine does everything else, once, for every version.

### The locator

An adapter implements one trait:

```rust
pub trait Locator: Send + Sync {
    /// The key of the version, for errors that name it (`17`).
    fn version(&self) -> &str;
    /// The dataset that holds the column a request names, or `NotPresent`.
    fn locate(&self, request: &ColumnRequest) -> Result<Located, Error>;
    /// The dataset that holds a correction grid. Defaults to `UnsupportedInVersion`.
    fn locate_grid(&self, request: &GridRequest) -> Result<Located, Error> { /* ... */ }
}
```

A locator does not read values and does not keep a dataset handle: the handle is resolved for each read, and many threads may call it at once.

### Entry points

| Function or type | File | What it does |
|---|---|---|
| `read_column(request, locator, context)` | `mod.rs` | One read with no cache. |
| `ColumnReader<L>` | `mod.rs` | A locator plus one `Cache` per open file. `read`, `read_grid`, `read_dataset` (for a column no request names, such as the times of an event series, with an `Identity` that the caller makes unique) and `stats`. |
| `can_read(NumericType)` | `engine.rs` | Whether the engine reads a column stored as this type. The availability report uses the same list. |
| `read_frame` | `frames.rs` | A rectangle of a two-dimensional frame, as stored, row-major. Not cached. |
| `describe_grid`, `read_grid` | `grids.rs` | A whole grid of one to three dimensions, as stored, row-major in its extents. A NaN comes back bit for bit. Not cached. |

### What a read does

1. **Check the token**, then ask the locator for the dataset.
2. **Type the result by what is stored**, never by what the metadata says. The engine reads `int16`, `int32`, `uint64`, `float32`, `float64` and `uint8`. That list is written once, in the `stored_types!` macro in [`engine.rs`](../../../../rust/io/src/columns/engine.rs); another type is `UnsupportedInVersion` naming the type and the version. A dataset that is not one-dimensional is `Corrupt`. **A dataset in the delta coding** (`hdf5::delta::restart_of` finds its attributes) is stored as `uint32` and typed `int32`; a coded dataset of another stored type, or an unknown coding, is `UnsupportedInVersion`.
3. **Resolve the range** against the dataset's own length. `All` is every value; `Indices(a..b)` is those values, and `a..a` is an empty column. A range past the end is `InvalidIndex` and says the stored count. A `Time` range is `UnsupportedInVersion`, because these files store no segment table; V18's window and sample period are nominal times, not a segment table, so V18 answers the same. A null dataspace reads as an empty column of the stored type.
4. **Read in blocks** (`blocks.rs`). The token is checked before each block and progress is reported after it. A cancelled read returns `Cancelled` and no partial column. A coded block is decoded with `delta::read_decoded`, which reads back to the start of the run that holds the block's first row.
5. **Apply the precision block by block** (`convert.rs`). `Native` keeps the stored type; `F32` and `F64` convert the way `ColumnData::with_precision` does. A conversion is made from the native block and is never cached.
6. **Allocate safely.** A result that cannot be allocated is a typed `IoError`, not an abort.
7. **Locate every error.** `ColumnReader::read` adds the request's location (layer, laser, channel, operation) to any error.

### Blocks and the cache

The **block** is the unit of reading and of caching: a whole number of chunks of the dataset, never less than one chunk. A dataset stored as one chunk is one block.

The cache ([`cache.rs`](../../../../rust/io/src/columns/cache.rs)) keeps decoded, native blocks as `Shared` buffers:

- **Key:** layer, laser, channel, block index, and a generation (`0` for a file opened for reading, which does not change).
- **Budget:** set per read with `ReadContext::with_cache_budget(bytes)`. The default is `0`: keep nothing. The budget bounds what is kept, not what is returned.
- **Hit:** served whatever the budget, and made most recent. A range inside one cached block is a slice of that block's buffer, with no copy.
- **Miss:** if the block fits the budget it is decoded whole, kept, and the requested rows are a slice of it. If it does not fit, **only the requested rows are decoded** and nothing is kept, so a read with no budget decodes exactly what it returns.
- **Eviction:** least recently used, by bytes. A block larger than the budget is never inserted.
- **Concurrency:** one mutex guards the index and is never held while a block is read from the file. A block is decoded once: the first reader registers a fill, others wait for it. A waiter that is cancelled returns `Cancelled` and the fill goes on; a filler that is cancelled, fails or panics hands the fill to a waiter.
- **Statistics:** `ColumnSource::cache_stats` returns `Some(CacheStats)` for a file-backed source: `hits`, `misses`, `evictions`, `bytes_held` and `budget`.

How the blocks become one result (`Gathered` in `blocks.rs`):

| Blocks of the range | Result |
|---|---|
| One, from the cache | That block's buffer, a `Shared` slice, with no copy. It is shared with the cache. |
| One, decoded for this read alone | The vector it was decoded into. |
| Several | The first block's vector, if it was decoded for this read alone, is **reused** as the result and the later blocks are appended to it; a first block from the cache is copied into a new vector first. |
| Converted to `F32` or `F64` | A new vector of the converted type, filled block by block. |

`Shared::new` keeps the vector it is given (`Arc<Vec<T>>`), so in every case but the first the result is the read's own buffer, and a caller can **take it back** without a copy with `Shared::try_into_vec` or `ColumnData::into_f64_vec`. A buffer that the cache, or another `Shared`, still holds is never taken. [`column_take_back.rs`](../../../../rust/build-log/tests/column_take_back.rs) checks this through a real file, with and without a cache.

```mermaid
sequenceDiagram
    participant C as Caller
    participant S as SampleSource
    participant R as ColumnReader
    participant L as Locator (V16/V17/V18)
    participant E as engine
    participant K as Cache
    participant H as hdf5 range reader
    C->>S: read(request, context)
    S->>R: read(request, context)
    R->>E: read(request, locator, cache, context)
    E->>L: locate(request)
    L-->>E: Located dataset (or NotPresent)
    E->>E: stored type, length, resolve range
    loop each block of the range
        E->>K: get(key with block index)
        alt hit
            K-->>E: Shared block
        else miss and fits budget
            E->>H: read_blocks(whole block)
            H-->>E: values
            E->>K: insert(block)
        else miss and does not fit
            E->>H: read_blocks(requested rows only)
            H-->>E: values
        end
        E->>E: convert to precision, report progress
    end
    E-->>R: ColumnData
    R-->>S: ColumnData (errors get the request's location)
    S-->>C: ColumnData
```

## The HDF5 primitives

[`rust/io/src/hdf5`](../../../../rust/io/src/hdf5) reads values **together with the encoding they are stored in**, so nothing is narrowed, decoded or rewritten silently. What a value means is the adapter's business.

| Module | Main items | What it does |
|---|---|---|
| `value` | `Stored`, `Value`, `Encoding`, `Class`, `Padding` | The vocabulary. A value and its encoding travel together. A fixed-length string comes back as raw bytes, padding included. |
| `attr` | `read_attribute(location, name)` | Reads an attribute exactly: an integer keeps its width and sign, a scalar stays a scalar. A missing attribute is `NotPresent`; a class it does not read is `UnsupportedInVersion`. |
| `dataset` | `describe_dataset`, `describe_shape`, `has_null_dataspace`, `read_strings`, `read_name_value_rows`, `require_unsigned_column` | Describes a dataset (class, shape, layout, chunks, filters, fill) without reading samples; reads string datasets and compound name/value rows. `require_unsigned_column` refuses, as `Corrupt`, a column that is not one-dimensional unsigned integers of at most the given width, so a read into that type converts nothing. |
| `range` | `read_blocks`, `block_rows`, `region_shape`, `Region`, `Block` | Reads a region of a numeric dataset of one to three dimensions in blocks and hands each block to the caller. No conversion: the requested type must equal the stored type. A range outside the dataset is `InvalidIndex` before any block is read. `Element` is implemented for `u32` only to read the stored form of a coded column. |
| `delta` | `encode`, `decode`, `mark`, `restart_of`, `read_decoded`, `CODING`, `CODING_ATTRIBUTE`, `RESTART_ATTRIBUTE` | The delta + zigzag coding (`delta_zigzag`) of an integer column: `uint32` stored, `int32` decoded, restarting every run. The dataset declares the coding in two attributes (`h5path_encoding`, `h5path_delta_restart_points`); a coding it does not know is refused, never read as plain values. The attributes name a coding, not a version's layout, so they may appear here. See [IO: the V18 adapter](../../reference/io-v18.md#the-delta--zigzag-coding). |
| `error` | `from_binding(what, error)` | Maps the binding's errors into the library's taxonomy (below). |
| `extra` | `keep_other_attributes`, `keep_node`, `keep_group_remainder`, `extra_attribute`, `unread_attribute`, `MAX_DEPTH` | Keeps what an adapter does not type, in the model's `Extra`: attributes with their stored form, groups and datasets as described nodes. An unreadable attribute is kept with a note. The walk stops at `MAX_DEPTH`. |
| `file` | `open_file`, `open_file_with_minimum` | Checks the libhdf5 minimum, then opens read-only. |

### Error mapping

`from_binding` reads the whole libhdf5 error stack, not just its top frame, because the cause is in the innermost frames. It checks for a damaged file before a failed read.

| The binding reports | The library says |
|---|---|
| An object that is not there, or not of the kind asked for | `NotPresent` |
| An operating-system error, with its `errno` | `IoError { os_code }`, retryable or not by cause |
| A file that is not HDF5, is truncated, or fails a check | `Corrupt` |
| A request the binding cannot honour | `UnsupportedInVersion`, naming it |
| Anything else | `Corrupt`, with libhdf5's text |

Nothing in the primitives panics on the content of a file.

## The container

[`rust/io/src/container`](../../../../rust/io/src/container) handles the kind of file a build lives in. The archive format itself is in `build-log-archive`, which this module re-exports (`seal`, `unseal`, `pack`, `append_members`, `recover_append`, `FileArchive`, `FileState`, `DoneReport` and others).

| Item | File | What it does |
|---|---|---|
| `detect(path)` | `detect.rs` | Sniffs the first bytes. HDF5 content named `.lbl`, or archive content named `.h5`/`.hdf5`, is `WrongContainer`. Any other extension lets the content decide. An archive is opened and kept (`Detected::archive`); an unsealed one is `Unsealed`; one whose HDF5 member does not start where stock HDF5 looks is `UnsupportedInVersion`. Content it cannot classify gives `None`, and HDF5 then reports the problem. |
| `extension_kind(path)` | `detect.rs` | `.lbl` is an archive; `.h5` and `.hdf5`, in any case, are bare HDF5; anything else names nothing. |
| `GuardedSource` | `guarded.rs` | Wraps a source read from an archive. Before **every** call (including the defaulted trait methods, which it delegates explicitly) it asks the archive whether the file was modified in place; if so, that call and every later one fail with `FileChanged`. A file that was replaced or removed is not an error. |
| `create_working_file(path)` | `working.rs` | Creates an HDF5 file exclusively at the archive's final path, with a userblock of `USERBLOCK` bytes for the archive headers. Checks the libhdf5 minimum first. The V18 writer starts with it. |
| `Done` | `done.rs` | What `Opened::check_done` found: the build's `outcome`, the archive's `DoneReport` and the `FileState` after the verification. `is_done` needs all three to be good. Re-exported by the facade as `build_log::Done`. |

## The libhdf5 version

[`version.rs`](../../../../rust/io/src/version.rs) has `Libhdf5Version` (ordered, printable, parsed from `major.minor.micro`), `libhdf5_version()`, the constant `LIBHDF5_MINIMUM` (1.10.8), `check_libhdf5(found, minimum)` and `check_linked_libhdf5()`. An older libhdf5 is `UnsupportedInVersion`. There is no maximum. The facade re-exports these in `build_log::io`. See [Repository and build](repository-and-build.md) for how CI uses them.

## Pitfalls

- **Spelling a layout name outside `layout.rs`** fails `layout_names_appear_only_in_the_layout_module`. Add a constant and use it.
- **Moving one version's code into the toolkit** before a second version uses it fails the sharing guard. Wait for the second user.
- **Calling `build()` inside a column path** walks every layer of a lazy source. Ask `Meta::layer` for the one layer the request names, as the locators do.
- **Holding the cache mutex during a read** would serialise all readers. Decode outside the lock, then insert.
- **Two columns with the same cache `Identity`** would share blocks. A reader of a column that no request names must make its identity unique.
- **Converting in the primitives.** `read_blocks` refuses a type that is not the stored one; conversion belongs to the engine.
- **Reading a coded column as plain values.** A `uint32` dataset with `h5path_encoding` is not the positions. Always go through the engine, or `delta::read_decoded`.
- **Taking a buffer that is shared.** Use `Shared::try_into_vec`, which gives a shared buffer back unchanged; never mutate through a cached block.

## Next

[Adding a version](adding-a-version.md): the steps to support a new file version.

## See also

- [IO reference](../../reference/io.md)
- [IO: the V18 adapter](../../reference/io-v18.md)
- [Archive reference](../../reference/archive.md)
- [Columns and selection](../../reference/model/columns-selection.md)
- [Capabilities and errors](../../reference/model/capabilities-errors.md)
- [Data flow](../03-data-flow.md)
