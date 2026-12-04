# Columns and selection

This page covers how samples are read: the request for a column, the typed and shared result, cancellation and progress, the two source traits (`ColumnSource` for bulk data, `BuildSource` for discovery), the in-memory source, and the read selection that keeps every n-th sample or only the samples where the laser is on or off. All items are in `build-log-model` and re-exported at the root of `build_log`. See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

## Contents

- [Module `column`](#module-column)
  - Results: [`Shared`](#shared), [`ColumnData`](#columndata)
  - Requests: [`ColumnRequest`](#columnrequest), [`ColumnRange`](#columnrange), [`Precision`](#precision)
  - Cancellation and progress: [`ReadContext`](#readcontext), [`CancelToken`](#canceltoken), [`ProgressSink`](#progresssink), [`CANCEL_CHECK_INTERVAL`](#cancel_check_interval)
  - Sources: [`ColumnSource`](#columnsource), [`BuildSource`](#buildsource), [`Revision`](#revision), [`CacheStats`](#cachestats), [`InMemorySource`](#inmemorysource)
- [Module `selection`](#module-selection): [`ReadSelection`](#readselection), [`StateRows`](#staterows), [`NativeIndex`](#nativeindex), [`SelectedColumn`](#selectedcolumn), [`LaserRows`](#laserrows), [`select_rows`](#select_rows)

---

## Module `column`

Source: [column.rs](../../../../rust/model/src/column.rs)

Bulk data is reached only through this module. The rules:

- **Bulk data is never part of the metadata.** A descriptor says what a column is; a `ColumnSource` hands its values over when asked, for the range asked.
- **A read is synchronous and can be stopped.** The caller passes a `ReadContext` with a `CancelToken` and an optional `ProgressSink`. A source doing long work checks the token and reports progress at least every `CANCEL_CHECK_INTERVAL` values. A caller that does not care passes `ReadContext::new()`.
- **A result is typed, immutable and shared.** `ColumnData` holds a `Shared` buffer; a slice points into the same allocation, so a cached column serves several callers without copying.
- **A request names a range of indices or a range of time.** A time range is resolved through the laser's segment table (itself a column); the gaps between segments are skipped.
- **Precision is the caller's choice and never silent.** `Native` returns what is stored; `F32` and `F64` convert, rounding to nearest where a value cannot be exact.
- **Discovery reads no samples.** `BuildSource` says what a build holds and carries a `Revision` that changes when a live source grows. Its surface is frozen: additions are logged, and changing what it already offers needs a recorded decision.

```mermaid
sequenceDiagram
    participant C as Caller
    participant S as BuildSource
    C->>S: overview() and layers()
    S-->>C: BuildOverview and layer ids
    C->>S: layer_meta(layer)
    S-->>C: LayerDetail with lasers and channels
    C->>S: read(ColumnRequest, ReadContext)
    S-->>C: ColumnData
```

### `Shared`

```rust
#[non_exhaustive]
pub struct Shared<T> { /* private: Arc<Vec<T>>, start, len */ }
```

A run of values in a buffer that many readers share. Immutable, cheap to clone, and `Send + Sync` when the values are. Equality compares the values. It keeps the `Vec` it was made from, so the only holder can take it back without a copy (`try_into_vec`).

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(values: Vec<T>) -> Self` | A buffer that owns these values. Moves the `Vec` in and copies nothing. |
| `as_slice` | `fn as_slice(&self) -> &[T]` | The values. |
| `len`, `is_empty` | `fn len(&self) -> usize` | How many values. |
| `slice` | `fn slice(&self, range: Range<usize>) -> Option<Shared<T>>` | The values `range`, in the same allocation (no copy). `None` if the range is outside. |
| `holders` | `fn holders(&self) -> usize` | How many `Shared` values hold this allocation, this one included. |
| `try_into_vec` | `fn try_into_vec(self) -> Result<Vec<T>, Shared<T>>` | The values as a `Vec`, taken back without a copy. `Ok` only when this is the only holder and covers the whole buffer. Otherwise `Err` gives the `Shared` back unchanged, for the caller to copy from. |

**`try_into_vec`:** a column that a read has just made, with no cache and no slice of it alive, comes back as `Ok`. A column that a cache keeps, a clone that is still alive, or a slice of a larger buffer comes back as `Err`. A buffer that something else holds is never changed.

**Constructed by:** library. `non_exhaustive`. A bulk container.

### `ColumnData`

```rust
#[non_exhaustive]
pub enum ColumnData {
    I8(Shared<i8>), I16(Shared<i16>), I32(Shared<i32>), I64(Shared<i64>),
    U8(Shared<u8>), U16(Shared<u16>), U32(Shared<u32>), U64(Shared<u64>),
    F32(Shared<f32>), F64(Shared<f64>),
    Bool(Shared<bool>),
    Text(Shared<String>),
    Segments(Shared<Segment>),
}
```

The values of a column, typed. The variant follows the stored type, unless a precision was asked for. `Segments` holds the rows of a segment table ([`Segment`](channels-units-time.md#segment)), which is a column like any other.

| Method | Signature | Purpose |
|---|---|---|
| `len`, `is_empty` | `fn len(&self) -> usize` | How many values. |
| `slice` | `fn slice(&self, range: Range<usize>) -> Option<ColumnData>` | The values `range`, sharing the allocation. `None` if outside. |
| `as_i32`, `as_f32`, `as_f64` | `fn as_f32(&self) -> Option<&[f32]>` | The values, if the column is of that type. |
| `into_f64_vec` | `fn into_f64_vec(self) -> Option<Vec<f64>>` | The `f64` values as a `Vec` the caller may change: the column's own buffer without a copy when no one else holds it (`Shared::try_into_vec`), and a copy when something else does (a cached column, a slice). `None` if the column is not `F64`; it does not convert. |
| `as_segments` | `fn as_segments(&self) -> Option<&[Segment]>` | The segments, if the column is a segment table. |
| `with_precision` | `fn with_precision(self, precision: Precision) -> Result<ColumnData, Error>` | The column at the precision asked for. |

**`with_precision`:** `Native`, and a number already of the asked type, are returned as they are (sharing the buffer). Any other number is converted to `F32` or `F64`, rounded to nearest where it cannot be exact. A `Bool`, `Text` or `Segments` column with `F32` or `F64` is an `ErrorKind::InvalidIndex` error.

`non_exhaustive`. A bulk container.

```rust
let data = source.read(&request, &ReadContext::new())?;
if let Some(power) = data.as_f32() {
    println!("{} samples, first {}", power.len(), power[0]);
}
```

### `ColumnRequest`

```rust
#[non_exhaustive]
pub struct ColumnRequest {
    pub layer: LayerId,
    pub laser: Option<LaserKey>,
    pub channel: ChannelKey,
    pub range: ColumnRange,
    pub precision: Precision,
}
```

A request for one column.

| Field | Meaning |
|---|---|
| `layer` | The [`LayerId`](identity-meta-context.md#layerid). |
| `laser` | The laser, or `None` for a build-level channel such as a sensor. |
| `channel` | The [`ChannelKey`](identity-meta-context.md#channelkey). |
| `range` | Which values: [`ColumnRange`](#columnrange). |
| `precision` | The numbers wanted: [`Precision`](#precision). |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(layer: LayerId, laser: Option<LaserKey>, channel: ChannelKey) -> Self` | The whole column, as stored. |
| `with_range` | `fn with_range(self, range: ColumnRange) -> Self` | Builder: sets the range. |
| `with_precision` | `fn with_precision(self, precision: Precision) -> Self` | Builder: sets the precision. |
| `location` | `fn location(&self) -> Location` | Where the request points, for an error: layer, laser if any, channel and operation `read` ([`Location`](capabilities-errors.md#location)). |

**Constructed by:** caller-options. `non_exhaustive`, so build it with `new` and the builders.

```rust
let request = ColumnRequest::new(LayerId(1), Some(LaserKey::new("1", 1)), ChannelKey::new(["Laser_Power"]))
    .with_range(ColumnRange::Indices(0..10_000))
    .with_precision(Precision::F64);
```

### `ColumnRange`

```rust
#[non_exhaustive]
pub enum ColumnRange {
    All,
    Indices(Range<u64>),
    Time { from: TimeValue, to: TimeValue },
}
```

Which values of a column a request wants. `Default` is `All`.

| Variant | Meaning |
|---|---|
| `All` | Every value. |
| `Indices(range)` | The values at these sample indices (half-open). |
| `Time { from, to }` | The values whose time lies in this range, both ends included, in the clock of the segment table. Resolved through that table (see [`index_range`](channels-units-time.md#index_range)); the gaps between segments have no values. Needs a laser. |

`non_exhaustive`.

### `Precision`

The numbers a caller wants a column in. `Default` is `Native`. `non_exhaustive`, `Copy`.

| Variant | Meaning |
|---|---|
| `Native` | As stored. The only way to get the exact stored value. |
| `F32` | Converted to `f32`. |
| `F64` | Converted to `f64`. |

### `ReadContext`

```rust
#[non_exhaustive]
pub struct ReadContext {
    pub cancel: CancelToken,
    pub progress: Option<Arc<dyn ProgressSink>>,
    /* private: cache_budget */
}
```

What a read is given besides the request: the token that can stop it, where to report progress, and how much memory the source may keep for later reads.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | Never cancels, reports nowhere, cache budget 0. Same as `Default`. |
| `with_cancel` | `fn with_cancel(self, cancel: CancelToken) -> Self` | Builder: sets the token. |
| `with_progress` | `fn with_progress(self, progress: Arc<dyn ProgressSink>) -> Self` | Builder: sets the progress sink. |
| `with_cache_budget` | `fn with_cache_budget(self, bytes: u64) -> Self` | Builder: how many bytes of decoded columns the source may keep after this read. |
| `cache_budget` | `fn cache_budget(&self) -> u64` | The budget; `0` (the default) keeps nothing. |
| `check_cancelled` | `fn check_cancelled(&self) -> Result<(), Error>` | `Err` with `ErrorKind::Cancelled` if the token was cancelled. |
| `report` | `fn report(&self, done: u64, total: u64)` | Reports progress to the sink, if any. |

**The cache budget** bounds what is *retained*, not what is returned: a read is served in full whatever the budget. A source with no cache ignores it. A source applies the budget of each read as that read finishes, so readers that share a source should share a budget. A library that is not told how much memory it may hold holds none.

**Constructed by:** caller-options. `non_exhaustive`. `Debug` prints "a sink" in place of the progress sink.

```rust
let cancel = CancelToken::new();
let context = ReadContext::new()
    .with_cancel(cancel.clone())
    .with_progress(Arc::new(|done: u64, total: u64| eprintln!("{done}/{total}")))
    .with_cache_budget(64 * 1024 * 1024);
```

### `CancelToken`

```rust
#[non_exhaustive]
pub struct CancelToken { /* private: Option<Arc<AtomicBool>> */ }
```

A way for a caller to stop a long read. Clones share one flag: the caller keeps one and passes the other.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | A token that can be cancelled. |
| `never` | `fn never() -> Self` | A token that is never cancelled; `cancel` does nothing to it. Also the `Default`. |
| `cancel` | `fn cancel(&self)` | Cancels this token and every clone. |
| `is_cancelled` | `fn is_cancelled(&self) -> bool` | Whether it was cancelled. |

**Constructed by:** library. `non_exhaustive`.

### `ProgressSink`

```rust
pub trait ProgressSink: Send + Sync {
    fn report(&self, done: u64, total: u64);
}
impl<F> ProgressSink for F where F: Fn(u64, u64) + Send + Sync;
```

Where a long read reports how far it has come: `done` values of `total`. It is called from the reading thread and must be quick. Any `Fn(u64, u64) + Send + Sync` closure is a sink. `report` is required (for closures it is provided by the blanket implementation).

### `CANCEL_CHECK_INTERVAL`

```rust
pub const CANCEL_CHECK_INTERVAL: usize = 10_000;
```

A long read checks its cancel token, and reports its progress, at least every 10,000 values.

### `ColumnSource`

```rust
pub trait ColumnSource: Send + Sync {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error>;
    fn read_events(&self, request: &EventRequest, context: &ReadContext) -> Result<EventColumns, Error>;   // provided
    fn read_image(&self, request: &ImageRequest, context: &ReadContext) -> Result<ImageData, Error>;      // provided
    fn read_grid(&self, request: &GridRequest, context: &ReadContext) -> Result<GridData, Error>;         // provided
    fn cache_stats(&self) -> Option<CacheStats>;                                                          // provided
}
```

Something that serves columns: a file, a live capture, memory. A source is `Send + Sync` and is used through a shared reference, so many threads can read at once; a source that cannot (an HDF5 handle behind a lock) serialises inside. Every error a method returns carries a [`Location`](capabilities-errors.md#location).

| Method | Required or provided | Purpose | Errors | Location |
|---|---|---|---|---|
| `read` | **required** | Reads the column a request names, for its range and precision. | `NotPresent` (no such column), `InvalidIndex` (range outside the column, or a precision it cannot give), `Cancelled` | layer, laser, channel, operation |
| `read_events` | provided: returns `UnsupportedInVersion` | Reads the columns of one place of an OPC UA event series ([`EventRequest`](events-images-grids.md#eventrequest) → [`EventColumns`](events-images-grids.md#eventcolumns)). A source that has them overrides it and declares `Feature::EventColumns`. | `NotPresent` (series or place), `InvalidIndex` (range outside the records), `UnsupportedInVersion` (a time range), `Cancelled` | layer, the series as a channel, operation `read_events` |
| `read_image` | provided: returns `UnsupportedInVersion` | Reads the pixels of a region of one camera frame, as stored, row-major ([`ImageRequest`](events-images-grids.md#imagerequest) → [`ImageData`](events-images-grids.md#imagedata)); the whole frame if the request names no region. Overriders declare `Feature::ImageRegions`. | `NotPresent` (phase or layer with no frame), `InvalidIndex` (region outside the frame; the message gives the frame's dimensions), `Cancelled` | layer, the phase as a channel, operation `read_image` |
| `read_grid` | provided: returns `UnsupportedInVersion` | Reads one correction grid of a laser, whole, in the type the file holds and row-major in the extents the file stores ([`GridRequest`](events-images-grids.md#gridrequest) → [`GridData`](events-images-grids.md#griddata)). Not interpreted. Overriders declare `Feature::CorrectionGrids`. | `NotPresent` (laser or grid), `Cancelled` | laser, the grid as a channel, operation `read_grid` |
| `cache_stats` | provided: returns `None` | What the source's cache of decoded columns has done so far, or `None` if it has no cache. Read it before and after to see whether a budget helps. | none | none |

The defaulted readers exist so that a source written before events, frames or grids were readable still compiles and says it cannot read them. See [`Feature`](capabilities-errors.md#feature).

### `BuildSource`

```rust
pub trait BuildSource: ColumnSource {
    fn build(&self) -> Result<Arc<BuildMeta>, Error>;
    fn revision(&self) -> Result<Revision, Error>;
    // every other method is provided
}
```

Discovery: what a build holds, without reading a sample. Every file adapter and `InMemorySource` implement it. It extends `ColumnSource`, because a source that can be discovered can also be read. An implementation needs only `build` and `revision`; the rest are derived from the metadata. The discovery methods take no range and no context, so they cannot read samples.

| Method | Required or provided | Returns | Errors |
|---|---|---|---|
| `build()` | **required** | The metadata as of now: a shared, immutable [`BuildMeta`](identity-meta-context.md#buildmeta) snapshot. | source-specific |
| `revision()` | **required** | The [`Revision`](#revision) as of now; it differs from an earlier one if the source has grown. | source-specific |
| `layers()` | provided | The layer ids, in order (gaps allowed). | from `build` |
| `lasers_in_layer(layer: LayerId)` | provided | `Vec<LaserKey>`: the lasers with an entry in the layer, in numeric order. | `InvalidIndex` for a layer the build does not hold (operation `discover`) |
| `validate()` | provided | `Arc<ValidationReport>`: [`validate_build`](availability-validation.md#validate_build) of the metadata. A source may cache it. | from `build` |
| `availability()` | provided | `Arc<AvailabilityReport>`: [`availability_of`](availability-validation.md#availability_of) with nothing unsupported. **The default says everything can be read**; a source that cannot read some kind of channel overrides it. | from `build` and `validate` |
| `channels(laser: &LaserKey)` | provided | `Vec<ChannelDescriptor>` of the laser. | `InvalidIndex` for a laser the build does not have (operation `discover`) |
| `read_selected(request, selection, context)` | provided | [`SelectedColumn`](#selectedcolumn): the column cut by a [`ReadSelection`](#readselection). | see below |
| `laser_rows(layer, laser, selection, context)` | provided | [`LaserRows`](#laserrows): the rows a selection keeps of one laser in one layer, chosen once. | see below |
| `read_rows(request, rows, context)` | provided | `SelectedColumn`: the column cut with rows chosen by `laser_rows`. | see below |
| `overview()` | provided | `Arc<BuildOverview>`: the build's own level and its layer ids. Default: [`BuildOverview::from_build`](identity-meta-context.md#buildoverview). | from `build` |
| `layer_meta(layer: LayerId)` | provided | `Arc<LayerDetail>`: one layer's metadata. Default: [`LayerDetail::from_build`](identity-meta-context.md#layerdetail). | `InvalidIndex` for a layer the build does not hold (operation `discover`) |

**What costs what.** A file-backed source reads lazily:

| Cost | Methods |
|---|---|
| Free once the source is open | `overview`, `layers` |
| Reads one layer, once, then keeps it | `layer_meta`, `lasers_in_layer` |
| Reads every layer the first time, once | `build`, `validate`, `availability`, `channels` |

A view that wants a quick answer asks for the first four. **A build file must not be modified while a source of it is open**; a source does not check.

**The selection methods.** The full rules are in [Module `selection`](#module-selection).

| Method | Signature | Errors (operation in the location) |
|---|---|---|
| `read_selected` | `fn read_selected(&self, request: &ColumnRequest, selection: &ReadSelection, context: &ReadContext) -> Result<SelectedColumn, Error>` | `InvalidIndex` for a request with a range or no laser; `NotPresent` for a filter on a laser with no state channel in the layer; `Corrupt` for a state that is not whole numbers or flags; what `read` gives. (`read_selected`) |
| `laser_rows` | `fn laser_rows(&self, layer: LayerId, laser: &LaserKey, selection: &ReadSelection, context: &ReadContext) -> Result<LaserRows, Error>` | `NotPresent` (no state channel), `InvalidIndex` (layer not held), `Corrupt` (state type), `Cancelled`. (`laser_rows`) |
| `read_rows` | `fn read_rows(&self, request: &ColumnRequest, rows: &LaserRows, context: &ReadContext) -> Result<SelectedColumn, Error>` | `InvalidIndex` for a request with a range, no laser, or another laser or layer than the rows; what `read` gives. (`read_rows`) |

`read_selected` is provided over `read` and `layer_meta` (which finds the laser's state channel in that one layer), so every source has it; an adapter that can cut while it decodes may override it. It chooses the rows again on every call. **To read several channels of one laser, call `laser_rows` once and `read_rows` per channel.**

```rust
let selection = ReadSelection::new().with_stride(10).with_rows(StateRows::OnOnly);
let rows = source.laser_rows(layer, &laser, &selection, &ReadContext::new())?;
for channel in source.channels(&laser)? {
    let request = ColumnRequest::new(layer, Some(laser.clone()), channel.key.clone());
    let column = source.read_rows(&request, &rows, &ReadContext::new())?;
    println!("{}: {} kept", channel.key, column.len());
}
```

### `Revision`

```rust
#[non_exhaustive]
pub struct Revision(/* private: u64 */);
impl Revision {
    pub fn new(value: u64) -> Self;
    pub fn value(&self) -> u64;
    pub fn next(&self) -> Revision;
}
```

A token that changes when a source grows. Two equal tokens mean nothing was added in between, and a later token is never smaller. A live capture bumps it as each layer is committed, so a viewer can ask "has anything changed?" without reading the metadata again. `next()` is the token after one more change (saturating). `Default` is 0; ordered and hashable. **Constructed by:** library. `non_exhaustive`.

### `CacheStats`

```rust
#[non_exhaustive]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub bytes_held: u64,
    pub budget: u64,
}
```

What a source's cache of decoded columns has done since the source was opened, and what it holds now.

| Field | Meaning |
|---|---|
| `hits` | Blocks that a read found in the cache. |
| `misses` | Blocks that a read looked for and did not find. |
| `evictions` | Blocks dropped to make room for another. |
| `bytes_held` | Bytes of decoded values held now. |
| `budget` | The budget of the read that last changed the cache. |

**Constructed by:** library. `non_exhaustive`. `Copy`, `Default`.

### `InMemorySource`

```rust
#[non_exhaustive]
pub struct InMemorySource { /* private */ }
```

A source whose columns and metadata are in memory. Reads copy in blocks and check the token and report progress exactly as a file-backed source does, so it is the reference that file-backed sources are tested against, and the way tests and non-file sources work. It implements `ColumnSource` (including `read_events`, `read_image` and `read_grid`) and `BuildSource`.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | An empty source (same as `Default`). |
| `set_build` | `fn set_build(&mut self, build: BuildMeta)` | Sets the metadata that discovery reports. |
| `insert` | `fn insert(&mut self, layer: LayerId, laser: Option<LaserKey>, channel: ChannelKey, data: ColumnData) -> Option<ColumnData>` | Adds a column; returns the one it replaced. |
| `set_segment_table` | `fn set_segment_table(&mut self, layer: LayerId, laser: LaserKey, channel: ChannelKey)` | Says which channel of this laser in this layer holds its segment table (add the column with `insert`). |
| `insert_events` | `fn insert_events(&mut self, kind: EventKind, path: Vec<String>, place: EventPlace, columns: EventColumns) -> Option<EventColumns>` | Adds the columns of one place of an event series. |
| `insert_image` | `fn insert_image(&mut self, layer: LayerId, channel: ChannelKey, frame: ImageData) -> Option<ImageData>` | Adds the whole frame of a phase in a layer (`frame.region` is the whole frame from row and column 0). A region is cropped from it. |
| `insert_grid` | `fn insert_grid(&mut self, laser: LaserKey, name: impl Into<String>, data: GridData) -> Option<GridData>` | Adds a laser's correction grid, by the name the file spells. |

Every mutating method advances the revision.

**Behaviour of its reads:**

- `build()` with no metadata set is `NotPresent` (operation `discover`).
- `read` with `ColumnRange::Time` needs a laser (`InvalidIndex` otherwise), a segment table set for that laser and layer (`NotPresent` otherwise), and a table column that holds segments (`Corrupt` otherwise). A range wholly in a gap gives an empty column.
- `read_events` supports `All` and `Indices`; a time range is `UnsupportedInVersion`.
- `cache_stats` is `None`.

**Constructed by:** library. `non_exhaustive`.

```rust
let mut source = InMemorySource::new();
source.set_build(build);
source.insert(LayerId(1), Some(laser.clone()), key.clone(), ColumnData::F32(Shared::new(vec![0.0, 1.5, 3.0])));
let data = source.read(&ColumnRequest::new(LayerId(1), Some(laser), key), &ReadContext::new())?;
```

---

## Module `selection`

Source: [selection.rs](../../../../rust/model/src/selection.rs)

Which samples of a laser a read keeps, and the native index of each sample it kept.

**What a selection is:** a stride on the native grid, then a filter on the strided rows by the laser's state, applied to every channel of the laser alike.

1. **The stride.** Keep native indices `0, s, 2s, ...`. A stride of `0` is a stride of `1`. A stride beyond the length keeps the one sample at index `0`.
2. **The filter.** `StateRows::OnOnly` keeps the strided rows whose state is `1`; `StateRows::OffOnly` keeps the others. **A state above `1` counts as off.** The filter sees only the strided rows: with a stride of 2, a laser-on row at an odd index is never seen.
3. **Every channel of a laser is cut the same way**, so they stay the same length, and each kept value comes with its **native sample index**, the row it had in the file. The sample's place in time is native index × the laser's sample period.

The default selection keeps everything and is the plain `read`.

```mermaid
flowchart LR
    A["native rows 0..n"] -->|"stride s"| B["rows 0, s, 2s, ..."]
    B -->|"StateRows::All"| D["kept rows (NativeIndex::Strided)"]
    B -->|"OnOnly / OffOnly: compare state"| C["kept rows (NativeIndex::Listed)"]
    C --> E["cut every channel of the laser"]
    D --> E
```

**The answers at the edges:**

| Case | Answer |
|---|---|
| no rows in the column | no rows kept |
| a stride beyond the length | one row, at native index `0` |
| a filter that no strided row passes | no rows kept (not an error; the caller decides whether to skip the laser) |
| a filter, and the laser has no state channel in the layer | `NotPresent`, naming the state |
| a filter, and the state channel is empty | no rows kept |
| the state is shorter than the column | rows past the state's end have no state and are not kept |
| the state is longer than the column | its extra rows are ignored |
| the state is stored as text, a time or a segment table | `Corrupt` |
| a request for a range, a time range, or a build-level channel | `InvalidIndex`: a selection is about the whole stream of a laser |

**Cost.** A selection reads the whole column and then cuts it: a file-backed source decodes the chunks that hold the column either way, and the cut keeps only the asked rows, so a coarse stride returns a small column from a large read. A filter adds one read of the state, one pass over it, and one copy of the kept values per channel. With `read_selected` the first two are paid for every channel; with `laser_rows` once per laser. The cut is made on the stored values, and only the kept values are converted to the requested precision.

### `ReadSelection`

```rust
#[non_exhaustive]
pub struct ReadSelection { /* private: stride, rows */ }
```

What a read keeps of a laser: a stride and a filter by state. The default keeps every sample.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | Stride 1, every row. Same as `Default`. |
| `with_stride` | `fn with_stride(self, stride: u64) -> Self` | Keep native indices `0, stride, 2*stride, ...`. `0` becomes `1`. |
| `with_rows` | `fn with_rows(self, rows: StateRows) -> Self` | Keep only the strided rows the state selects. |
| `stride` | `fn stride(&self) -> u64` | The stride, never below 1. |
| `rows` | `fn rows(&self) -> StateRows` | The filter. |

**Constructed by:** caller-options. `non_exhaustive`. `Copy`, `Eq`, `Hash`.

### `StateRows`

Which of the strided rows of a laser a read keeps. `Default` is `All`. `non_exhaustive`, `Copy`.

| Variant | Meaning |
|---|---|
| `All` | Every strided row. Needs no state. |
| `OnOnly` | The rows whose state is `1`. |
| `OffOnly` | The rows whose state is not `1` (a state above `1` is off). |

### `NativeIndex`

```rust
#[non_exhaustive]
pub enum NativeIndex {
    Strided { step: u64, len: u64 },
    Listed(Shared<u64>),
}
```

The native sample index of each kept row, in order. A selection that filters nothing is a stride and needs no list.

| Variant | Meaning |
|---|---|
| `Strided { step, len }` | The rows `0, step, 2*step, ...`: `len` of them. |
| `Listed(list)` | The indices a state filter kept, ascending. |

| Method | Signature | Purpose |
|---|---|---|
| `len`, `is_empty` | `fn len(&self) -> usize` | How many rows were kept. |
| `get` | `fn get(&self, i: usize) -> Option<u64>` | The native index of the `i`-th kept row, or `None` past the last. |
| `iter` | `fn iter(&self) -> impl Iterator<Item = u64> + '_` | The native indices, in order. |
| `to_vec` | `fn to_vec(&self) -> Vec<u64>` | The native indices as a list (a copy). |

`non_exhaustive`. A bulk container.

### `SelectedColumn`

```rust
#[non_exhaustive]
pub struct SelectedColumn {
    pub values: ColumnData,
    pub native_index: NativeIndex,
}
```

The values a selection kept of one column, with the native index of each. `values` are in the precision the request asked for; `native_index` has one index per value.

Methods: `new(values: ColumnData, native_index: NativeIndex) -> Self`, `len() -> usize` and `is_empty() -> bool` (of the values). **Constructed by:** library. `non_exhaustive`. A bulk container.

### `LaserRows`

```rust
#[non_exhaustive]
pub struct LaserRows { /* private: layer, laser, selection, listed rows, state */ }
```

The rows a selection keeps of one laser in one layer, **chosen once** so that each channel of the laser is cut with the same rows. Made by [`BuildSource::laser_rows`](#buildsource) and used by `BuildSource::read_rows`.

- It remembers the layer and the laser it was chosen for, and `read_rows` refuses a request for another.
- It holds the state it read, so a request for the state channel itself does not read it again.
- The rows are shared, not copied: every channel's `NativeIndex` points into the one list. **A channel shorter than the state gets the rows that exist in it** (a prefix of the list), so channels stay aligned with their native indices.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(layer: LayerId, laser: LaserKey, selection: ReadSelection, listed: Option<Shared<u64>>, state: Option<(ChannelKey, ColumnData)>) -> Self` | For a source that overrides `laser_rows`: `listed` are the rows a filter chose (ascending), `state` the channel they were chosen from and its values. Both `None` for a stride alone. |
| `layer`, `laser`, `selection` | `fn layer(&self) -> LayerId` | What the rows were chosen for. |
| `native_index` | `fn native_index(&self, len: usize) -> NativeIndex` | The rows kept of a column of `len` native rows: the strided rows below `len`, or the listed rows below `len` (sharing the list's buffer). |

**Constructed by:** library. `non_exhaustive`. A bulk container.

### `select_rows`

```rust
pub fn select_rows(
    selection: &ReadSelection,
    len: usize,
    state: Option<&ColumnData>,
) -> Result<NativeIndex, Error>;
```

The whole selection rule, with no source and no I/O: the rows `selection` keeps of a column of `len` native rows, given the laser's state (`None` when it has none).

- **Returns** `NativeIndex::Strided` when the filter is `StateRows::All` (the state is not needed), otherwise `NativeIndex::Listed`.
- **Errors:** `NotPresent` for a filter with no state; `Corrupt` for a state that is not whole numbers (any integer type) or flags (`Bool`).

```rust
let state = ColumnData::U8(Shared::new(vec![0, 1, 1, 0, 1, 2]));
let rows = select_rows(&ReadSelection::new().with_rows(StateRows::OnOnly), 6, Some(&state))?;
assert_eq!(rows.to_vec(), vec![1, 2, 4]); // the 2 counts as off
```

## See also

- [Channels, units and time](channels-units-time.md)
- [Events, images and grids](events-images-grids.md)
- [Capabilities and errors](capabilities-errors.md)
- [Reading columns](../../guide/tasks/reading-columns.md)
- [Selecting samples](../../guide/tasks/selecting-samples.md)
