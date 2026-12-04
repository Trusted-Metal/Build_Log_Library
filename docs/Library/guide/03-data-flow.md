# Data flow

This page follows a build from a path on disk to model values and derived results, stage by stage, and says what each stage reads and when. Read it to predict the cost of a call and to know where an error comes from.

## The whole path

```mermaid
flowchart LR
    Path["Path on disk"] --> Detect["1. Container detection"]
    Detect --> Marker["2. Marker read and registry lookup"]
    Marker --> Adapter["3. Adapter builds a lazy BuildSource"]
    Adapter --> Discovery["4. Discovery: overview, layers, layer_meta, build"]
    Adapter --> Columns["5. Column reads: engine and cache"]
    Columns --> Selection["6. Selection: stride and state filter"]
    Selection --> Processing["7. Processing: raw, physical, corrected, shifted"]
```

| Stage | Crate and module | Result |
|---|---|---|
| 1. Container detection | `build-log-io`, [container](../../../rust/io/src/container) | `ContainerKind` and, for an archive, the open archive |
| 2. Marker and registry | `build-log-io`, [dispatch](../../../rust/io/src/dispatch) | The `VersionKey` and the adapter registered for it |
| 3. Adapter | `build-log-io`, [adapters](../../../rust/io/src/adapters) | A `Box<dyn BuildSource>` inside an `Opened` |
| 4. Discovery | `build-log-model`, [column.rs](../../../rust/model/src/column.rs) | Metadata as model types |
| 5. Column reads | `build-log-io`, [columns](../../../rust/io/src/columns) | `ColumnData` |
| 6. Selection | `build-log-model`, [selection.rs](../../../rust/model/src/selection.rs) | `SelectedColumn` with native indices |
| 7. Processing | `build-log-processing` | Converted, corrected and shifted series, spot size |

Stages 1 to 3 happen inside `open`. Stages 4 to 7 happen when the caller asks.

## Opening a file

`build_log::open(path)` is a thin call to the dispatch core with the production registry ([open.rs](../../../rust/build-log/src/open.rs) calls `dispatch::open` in [dispatch/open.rs](../../../rust/io/src/dispatch/open.rs)).

```mermaid
sequenceDiagram
    participant C as Caller
    participant F as Facade open
    participant D as Dispatch
    participant K as Container detect
    participant H as HDF5
    participant R as Registry
    participant A as Adapter reader

    C->>F: open(path)
    F->>D: dispatch::open(production(), path)
    D->>K: detect(path)
    K-->>D: BareHdf5, or Archive with the open archive
    D->>H: open_file(path), libhdf5 checked first
    H-->>D: file, read-only
    D->>H: list the root, read the marker on each declared mount
    H-->>D: VersionKey, for example "17"
    D->>R: resolve(key)
    R-->>D: AdapterSet
    D->>D: check the container kind and the marker place
    D->>A: reader(mount)
    A->>H: read the build's own level and the layer ids
    A-->>D: Box of dyn BuildSource
    D-->>F: Opened, the source guarded if it came from an archive
    F-->>C: Opened
```

### 1. Container detection

[`detect`](../../../rust/io/src/container/detect.rs) looks at the file's first bytes and its extension:

1. `.lbl` is an archive; `.h5` and `.hdf5` (any case) are bare HDF5; any other extension, or none, lets the content decide.
2. If the extension names one kind and the content is the other, the answer is `WrongContainer`.
3. For an archive, the archive is opened and its central directory read. A working file that has not been sealed is `Unsealed`, and so is an archive with an append note beside it (`<path>.append`, left by an interrupted append) until `recover_append` has run; a damaged archive is `Corrupt`. The archive stays open, so nothing can change under the source.
4. If the content is neither HDF5 nor an archive, detection says nothing and the file is opened as HDF5, which reports what is wrong.

An archive's HDF5 member starts at byte 4096, where a stock libhdf5 looks for a superblock, so the same HDF5 call opens both kinds of file.

### 2. Marker and registry

1. `open_file` checks that the linked libhdf5 is at least `LIBHDF5_MINIMUM` (1.10.8) **before** touching the file, then opens it read-only.
2. Each registered adapter declares where its marker is: a mount group under the root and an attribute on it. The dispatcher looks only at those places; it holds no layout knowledge of its own.
3. The marker becomes a `VersionKey`. An integer of any width, an array of one integer, or a text all give the same key (`17` and `"17"` both give `"17"`). An empty text, a float or an array of several values is `Corrupt`.
4. No marker anywhere is `Unversioned`. Markers on two mounts are `Corrupt`; the dispatcher does not choose (open the mount you want with `open_at`).
5. The key is matched **exactly** in the registry ([registry.rs](../../../rust/io/src/dispatch/registry.rs)). An unknown key is `UnsupportedVersion { found, supported }`.
6. The version's declared container must be the file's kind, otherwise `WrongContainer`. V16 and V17 declare `BareHdf5` and V18 declares `Archive`, so an `.lbl` holding a V17 file is refused, and so is a bare V18 HDF5 file.

### 3. The adapter builds a lazy source

The adapter's reader receives the mount group and reads every path relative to it. That is why `open_at(&group)` gives the same build from a group nested anywhere in a caller's file.

The reader reads **the build's own level and the list of layer ids, and no layer**. Faults at that level are reported by `open`; a fault inside a layer is reported when that layer is read. For a build from an archive, the source is wrapped in a [`GuardedSource`](../../../rust/io/src/container/guarded.rs), which checks before every call whether the file was modified in place and answers `FileChanged` from then on.

### Checking that a file is done

`Opened::check_done()` is not part of opening; a capture calls it before it deletes its local copy. It reads the build's outcome (through `build()`, so every layer the first time), then reads and checks the CRC-32 of every member of the archive (the HDF5 member too, so it costs a full read), and then asks whether the path still names the file that was checked. The result is a [`Done`](../../../rust/io/src/container/done.rs); `Done::is_done()` is true only when the build is `Complete`, the archive is final and whole, and the file is `Unchanged`. A bare HDF5 file is never done. If the archive changes during the check, the answer is `FileChanged`. See [Archives](tasks/archives.md).

## Discovery: what is read when

`BuildSource` methods never take a range or a read context, so none of them can read samples. On a file-backed source they cost this much ([column.rs](../../../rust/model/src/column.rs), [toolkit/meta.rs](../../../rust/io/src/toolkit/meta.rs)):

| Call | What it reads | Kept? |
|---|---|---|
| `open` | The build's own level and the layer ids | yes |
| `overview()`, `layers()` | Nothing more | yes |
| `layer_meta(layer)`, `lasers_in_layer(layer)` | That one layer, the first time | yes, for the life of the source |
| `build()` | Every layer, the first time | yes |
| `validate()`, `availability()`, `channels(laser)` | Every layer (through `build()`), the first time | yes, the reports are made once and shared |
| `revision()` | Nothing; a file open for reading does not grow | not applicable |

A view that wants a quick answer uses the first three rows. `validate()` and `availability()` are functions of the metadata alone (`validate_build`, `availability_of`), so they are the same for every version.

## Reading a column

A column read goes from `ColumnSource::read` through the adapter's locator to the shared column engine ([columns/mod.rs](../../../rust/io/src/columns/mod.rs)). The adapter only says **where** a column is stored; the engine does everything else, the same way for every version.

```mermaid
flowchart TD
    Req["ColumnRequest: layer, laser, channel, range, precision"] --> Tok["Check the cancel token"]
    Tok --> Loc["Locator finds the dataset (reads only that layer's metadata)"]
    Loc -->|"not in the file"| NP["NotPresent"]
    Loc --> Type["Type the result by the stored type"]
    Type -->|"unknown type"| UIV["UnsupportedInVersion"]
    Type -->|"not one-dimensional"| Cor["Corrupt"]
    Type --> Range["Resolve the range against the stored count"]
    Range -->|"past the end"| II["InvalidIndex, with the stored count"]
    Range -->|"time range"| UIV2["UnsupportedInVersion"]
    Range --> Blocks["For each block"]
    Blocks --> Cache{"In the cache?"}
    Cache -->|"hit"| Serve["Serve the shared block"]
    Cache -->|"miss"| Decode["Decode the block, keep it if it fits the budget"]
    Serve --> Prec["Apply the precision"]
    Decode --> Prec
    Prec --> Prog["Report progress, check the token"]
    Prog --> Out["ColumnData"]
    Out --> Sel["Optional: selection (stride, state filter)"]
    Sel --> Stage["Optional: processing stages"]
```

The rules, in order:

1. **The token is checked first**, and again before every block. A cancelled read returns `Cancelled` and no partial column.
2. **The result is typed by what is stored**, not by what the metadata says: `int16` gives `ColumnData::I16`, `float32` gives `ColumnData::F32`, and so on. One exception is a **coded** column: a dataset that names the `delta_zigzag` coding in its `h5path_encoding` attribute stores `uint32` changes that stand for `int32` values, and is read as `ColumnData::I32`. The engine decodes it losslessly from the start of the run (`h5path_delta_restart_points` values) that holds the first row asked for. A coding the engine does not know is refused, never read as its raw values ([hdf5/delta.rs](../../../rust/io/src/hdf5/delta.rs)). V18 may store its coordinates this way.
3. **The range is the dataset's own.** `ColumnRange::All` is every value, `Indices(a..b)` the values `a..b`, and `a..a` an empty column. A range past the stored count is `InvalidIndex` and says the count. A `ColumnRange::Time` range of samples is `UnsupportedInVersion` for files, because no version stores a segment table. V18 records each laser's sample period and the window of each layer, but those are nominal times, not a table of segments. (V18's sensor records, read with `read_events`, do take a time range.)
4. **Blocks are cached** per open file. The unit is a decoded, native block; a hit is served whatever the budget and a range inside one block is a slice of it, with no copy. A miss is kept only if it fits the read's budget; a block that does not fit is not decoded whole, only the rows asked for are. The budget comes from `ReadContext::with_cache_budget(bytes)` and **defaults to 0, which keeps nothing**. Several threads can read at once; a block is decoded once, and the others wait for it. `ColumnSource::cache_stats()` reports hits, misses, evictions and bytes held. A caller that wants to own the values can take the result's buffer back with `ColumnData::into_f64_vec` or `Shared::try_into_vec`, without a copy when nothing else holds it (see [Reading columns](tasks/reading-columns.md)).
5. **Precision** is applied per block: `Precision::Native` returns the stored type; `F32` and `F64` convert, rounding to the nearest.
6. **Every error carries the layer, laser, channel and operation** of the request.

Event columns (`read_events`), image regions (`read_image`) and correction grids (`read_grid`) go through the same engine with the same cancel and progress rules. Frames and grids are not cached.

## Selection

A selection keeps every n-th sample of a laser and, optionally, only the samples where the laser is on or off ([selection.rs](../../../rust/model/src/selection.rs)):

1. **Stride**: keep native indices `0, s, 2s, ...` (`ReadSelection::with_stride`).
2. **Filter**: of the strided rows, keep those whose `LaserState` is `1` (`StateRows::OnOnly`) or not `1` (`StateRows::OffOnly`).
3. **Every channel of the laser is cut the same way**, and each kept value carries its **native index**, its row in the file (`SelectedColumn::native_index`).

The whole column is read and then cut. To read several channels of one laser, choose the rows once with `laser_rows` and cut each channel with `read_rows`; `read_selected` chooses them again on every call.

## Processing stages

[`Stage`](../../../rust/processing/src/stage.rs) names the stages a laser's data goes through, in order. A result names the last stage it reached.

```mermaid
stateDiagram-v2
    Raw --> Physical: bits to millimetres
    Physical --> Corrected: X and Y, scan-field correction (Identity or BitsGrid)
    Corrected --> Shifted: X and Y, time shift by the scanner card offsets
    Physical --> Shifted: Z, time shift (Z has no correction)
```

| Stage | Meaning | How to get there |
|---|---|---|
| `Raw` | As stored in the file, after any selection. | `ColumnSource::read`, `BuildSource::read_selected`, `BuildSource::read_rows` |
| `Physical` | In physical units. For Z: `resolve_z_calibration` gives the field size, offset and bit resolutions with their origins; `ZConverter::new` checks them; `ZConverter::to_mm` converts one code. `bits_to_mm` is the unchecked formula and refuses X and Y with `ZRefusal::AxisNotBuilt`, because X and Y go through the correction. `convert_z` does all of it for a laser's Z series read from a file. | See [z_conversion.rs](../../../rust/processing/src/z_conversion.rs) and [z_access.rs](../../../rust/processing/src/z_access.rs). |
| `Corrected` | X and Y in millimetres on the plate, corrected for the scan field. **It comes before the time shift**: the codes are corrected, then the millimetres are shifted. | `resolve_correction_inputs` gathers the field sizes, offsets, rotation, bit resolutions and flips with their origins; `XyCorrection` corrects codes with `Identity` or `BitsGrid`; `correct_xy` does all of it for a laser read from a file. See [XY correction](../reference/processing/xy-correction.md). |
| `Shifted` | Position series moved in time by the scanner card's timing offsets. Power and state are never shifted. | `resolve_timing` gives the native period and the two offsets in seconds; `timestamps(native_index, origin_s, native_period_s)` gives the time of each kept row; `shift_series` shifts a commanded position by the commanded offset and an actual position by the actual one. See [time_shift.rs](../../../rust/processing/src/time_shift.rs). |

### The accessors

The accessors read from an opened build and return derived values in one call. Each one chooses the rows once, takes the laser's recorded parameters from `overview()` (it does not walk the other layers), reads only the layer it was asked for, and gives an outer `Error` for a failed read but a typed value for what is expected to be missing.

| Accessor | Returns | Last stage |
|---|---|---|
| `correct_xy` | The laser's corrected commanded and actual X and Y, or why it cannot be corrected | `Corrected` |
| `convert_z` | The laser's commanded and actual Z in millimetres, each converted, not asked or absent | `Physical` |
| `laser_position` | X, Y and Z of one laser on the **same rows**, from one selection; it can reuse a `BitsGridLookup` across calls | `Corrected` for X and Y, `Physical` for Z |
| `spot_size` | The spot size of the laser along its path | `Shifted`, or `Physical` where the Z could not be shifted |

The values are converted in the buffers that were read: when the read's buffer has no other holder it is reused, and otherwise it is copied once. `into_parts` on a result moves its vectors out. See [Position accessors](../reference/processing/position-accessors.md).

`build_log::processing::spot_size` runs the whole chain for one laser in one layer: it chooses the rows once, reads the commanded and actual Z, converts them to millimetres, shifts them, resolves the beam and computes the spot size. Its `LaserSpotSize::stage()` is `Shifted`, or `Physical` where the Z could not be shifted. The time shift, the XY correction and the spot size reproduce a reference implementation bit for bit; the arithmetic of the correction is the vendored corrector's (see [Architecture](02-architecture.md)).

The Processing layer reads nothing by itself except through a `BuildSource`, and where the file is silent it uses the caller's explicit answers (`TimingFallbacks`, `BeamAssumptions`, `SpotSizeAssumptions`, `CorrectionAssumptions`) and reports that it did.

## Pitfalls

- **Do not modify a build file while a source of it is open.** A bare HDF5 source does not check; what it has read stays as it was. An archive source answers `FileChanged`, and so does `check_done` if the archive changes while it is checked.
- **`build()` is not free on a large file.** It reads every layer the first time. Use `overview()` and `layer_meta()` for quick views.
- **A cache budget of 0 keeps nothing.** Readers that share a source should share one budget.
- **Selection does not save decoding.** The whole column is decoded and then cut; a coarse stride saves memory in the result, not reading time.

## Next

Continue with [Getting started](04-getting-started.md): add the dependency and open a first build.

## See also

- [Facade](../reference/facade.md)
- [IO](../reference/io.md)
- [Columns and selection](../reference/model/columns-selection.md)
- [Availability and validation](../reference/model/availability-validation.md)
- [Calibration, Z conversion and stages](../reference/processing/calibration-z-stage.md)
- [XY correction](../reference/processing/xy-correction.md)
- [Position accessors](../reference/processing/position-accessors.md)
- [Timing offsets and time shift](../reference/processing/timing-time-shift.md)
- [Beam and spot size](../reference/processing/beam-spot-size.md)
- [IO internals](contributors/io-internals.md)
