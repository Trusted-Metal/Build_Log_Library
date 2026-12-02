# Events, images and grids

This page covers the three kinds of non-sample data a build can hold: OPC UA event series (described in the metadata and read as columns), camera frames (read as rectangular regions), and laser correction grids (read whole). Each follows the same pattern: the metadata *describes* the item, a request names it, and a [`ColumnSource`](columns-selection.md#columnsource) method returns its bulk data. All items are in `build-log-model` and re-exported at the root of `build_log`. See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

| Item | Described by | Requested with | Read by | Returned as |
|---|---|---|---|---|
| Event series | [`EventSeries`](#eventseries) in `BuildMeta::events` | [`EventRequest`](#eventrequest) | `ColumnSource::read_events` | [`EventColumns`](#eventcolumns) |
| Camera frame | an image [`ChannelDescriptor`](channels-units-time.md#channeldescriptor) in `BuildMeta::sensors` | [`ImageRequest`](#imagerequest) | `ColumnSource::read_image` | [`ImageData`](#imagedata) |
| Correction grid | [`CorrectionGrid`](#correctiongrid) in `LaserParameters::grids` | [`GridRequest`](#gridrequest) | `ColumnSource::read_grid` | [`GridData`](#griddata) |

## Contents

- [Module `events`](#module-events): [`EventSeries`](#eventseries), [`EventPart`](#eventpart), [`EventKind`](#eventkind), [`EventDataType`](#eventdatatype)
- [Module `event_columns`](#module-event_columns): [`EventRequest`](#eventrequest), [`EventPlace`](#eventplace), [`EventColumns`](#eventcolumns), [`TypedValues`](#typedvalues)
- [Module `image_regions`](#module-image_regions): [`ImageRegion`](#imageregion), [`ImageRequest`](#imagerequest), [`ImageData`](#imagedata)
- [Module `grids`](#module-grids): [`CorrectionGrid`](#correctiongrid), [`GridRole`](#gridrole), [`GridInterpretation`](#gridinterpretation), [`GridRequest`](#gridrequest), [`GridData`](#griddata)

---

## Module `events`

Source: [events.rs](../../../../rust/model/src/events.rs)

OPC UA event series, described. A **series** is one signal the capture listened to: a sensor (a value now and then), a task (a command and its state, each record an interval with a start, a stop and a height), or the state of the run. It is named by the path the OPC UA server gave it, in parts. A series is **recorded in places**: inside layers, and in the bucket that no layer owns (before the build, between layers and after it).

The series is described here; its records are not. Values and timestamps are columns, read with `ColumnSource::read_events`. Nothing here decodes a value: a V17 file holds values as text and the library keeps them so.

### `EventSeries`

```rust
#[non_exhaustive]
pub struct EventSeries {
    pub kind: EventKind,
    pub path: Vec<String>,
    pub data_type: Option<EventDataType>,
    pub interval: bool,
    pub layers: ByLayer<EventPart>,
    pub no_layer: Option<EventPart>,
}
```

One signal of the capture, described.

| Field | Meaning |
|---|---|
| `kind` | What it records: [`EventKind`](#eventkind). |
| `path` | The name the server gave the signal, in parts from the outermost (a category, a node, a variable). The key of the series. |
| `data_type` | The type the series declares for its values; `None` when it declares none (the run state). |
| `interval` | Whether each record has a start and a stop (a task), not only a time. |
| `layers` | Where it was recorded inside layers ([`ByLayer`](identity-meta-context.md#bylayer) of [`EventPart`](#eventpart)). |
| `no_layer` | Where it was recorded in the bucket no layer owns. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(kind: EventKind, path: Vec<String>) -> Self` | A series with no data type, no interval and no places. |
| `with_data_type` | `fn with_data_type(self, data_type: EventDataType) -> Self` | Builder. |
| `with_interval` | `fn with_interval(self, interval: bool) -> Self` | Builder. |
| `records` | `fn records(&self) -> u64` | How many records the series holds in every place together. |

**Constructed by:** library. `non_exhaustive`.

### `EventPart`

```rust
#[non_exhaustive]
pub struct EventPart {
    pub records: u64,
    pub height: Option<Quantity>,
    pub origins: Origins,
}
```

A place where a series was recorded. `records` is how many records it holds there (the length of the series' timestamps; nothing is read to say so). `height` is the height the file gives for a task in this place, with a unit only if the file states one. `origins` notes how a value came to be, when that is not simply "the file said so".

Methods: `new(records: u64) -> Self` and the builder `with_height(self, height: Quantity) -> Self`. **Constructed by:** library. `non_exhaustive`.

### `EventKind`

```rust
#[non_exhaustive]
pub enum EventKind { Sensor, Task, Run, Other(String) }
impl EventKind {
    pub fn name(&self) -> &str;
}
```

| Variant | Meaning | `name()` |
|---|---|---|
| `Sensor` | A signal sampled when it changed: a value and the time it was taken. | `sensor` |
| `Task` | A command and its state: each record has a start, a stop and a height. | `task` |
| `Run` | The state of the run (started, finished). | `run` |
| `Other(name)` | A kind this library has no name for, as the file names it. | the file's name |

`name()` names the series in an error. Ordered and hashable. An open domain, `non_exhaustive`.

### `EventDataType`

```rust
#[non_exhaustive]
pub enum EventDataType { Double, Boolean, Other(String) }
impl EventDataType {
    pub fn from_declared(declared: &str) -> Self;
}
```

The type a series declares for its values, which the file holds as text. `from_declared` matches `"Double"` and `"Boolean"` exactly (case-sensitive); any other text is kept as written in `Other`. An open domain, `non_exhaustive`.

---

## Module `event_columns`

Source: [event_columns.rs](../../../../rust/model/src/event_columns.rs)

The columns of one place of one event series, as `ColumnSource::read_events` returns them. The rules:

- **A request names one place** of a series (a layer, or the no-layer bucket) and which records it wants.
- **The values are text, as stored, always.** Beside the text, a typed view is given when the series declares `Double` or `Boolean`: the numbers or flags, each with a validity flag. **A value that does not parse is invalid, never zero.** What the typed view holds in its place (NaN, or `false`) is meaningless and must not be used as a reading.
- **A column shorter than the timestamps is reported and never padded.** A writer can write fewer values than timestamps; the result holds the values that exist and says how many records have none.
- **Nothing here puts an event on a laser's sample grid.** That is processing, not reading.

### `EventRequest`

```rust
#[non_exhaustive]
pub struct EventRequest {
    pub kind: EventKind,
    pub path: Vec<String>,
    pub place: EventPlace,
    pub range: ColumnRange,
}
```

A request for the columns of one place of a series. `kind` and `path` name the series as in `BuildMeta::events`. `range` is `ColumnRange::All` or `ColumnRange::Indices` of records; **a time range is not read from events** in the current files.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(kind: EventKind, path: Vec<String>, place: EventPlace) -> Self` | Every record of the series in a place. |
| `with_range` | `fn with_range(self, range: ColumnRange) -> Self` | Builder. |
| `location` | `fn location(&self) -> Location` | For an error: the layer (if the place is one), the series as a channel key (its kind name, then its path) and operation `read_events`. |

**Constructed by:** caller-options. `non_exhaustive`.

```rust
let request = EventRequest::new(EventKind::Sensor, series.path.clone(), EventPlace::Layer(LayerId(3)));
let columns = source.read_events(&request, &ReadContext::new())?;
if !columns.is_aligned() {
    eprintln!("{} records have no value", columns.values_missing());
}
```

### `EventPlace`

```rust
#[non_exhaustive]
pub enum EventPlace { Layer(LayerId), NoLayer }
```

Where a series is read: inside a layer, or in the bucket no layer owns (before the build, between layers and after it). `Copy`, ordered. `non_exhaustive`.

### `EventColumns`

```rust
#[non_exhaustive]
pub struct EventColumns {
    pub timestamps: Shared<u64>,
    pub values: Option<Shared<String>>,
    pub typed: Option<TypedValues>,
    pub start: Option<Shared<u64>>,
    pub stop: Option<Shared<u64>>,
}
```

The columns of one place of a series, for the records asked for. Every column is index-aligned with the timestamps from the first record of the range; a column that ends early is shorter, is reported, and is never padded.

| Field | Meaning |
|---|---|
| `timestamps` | The times the source stamped each record with, in nanoseconds since the epoch, as stored. Always present. |
| `values` | The values as stored (text), or `None` when the place holds no values column (a task). |
| `typed` | The values parsed by the declared type ([`TypedValues`](#typedvalues)); `None` for no type or one the library does not name. |
| `start`, `stop` | When each record of a task started and stopped, in nanoseconds; `None` for a place with no interval. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(timestamps: Shared<u64>) -> Self` | Timestamps only. |
| `with_values` | `fn with_values(self, values: Shared<String>, declared: Option<&EventDataType>) -> Self` | Adds the text values and, when `declared` is a named type, their typed view. |
| `with_interval` | `fn with_interval(self, start: Shared<u64>, stop: Shared<u64>) -> Self` | Adds a task's interval. |
| `len`, `is_empty` | `fn len(&self) -> usize` | How many records (the timestamps). |
| `values_missing` | `fn values_missing(&self) -> u64` | How many records have no value because `values` ends early. 0 when every record has one, and also when there is no values column at all (a task, which is not a shortfall). |
| `is_aligned` | `fn is_aligned(&self) -> bool` | Whether every present column is as long as the timestamps. |
| `range` | `fn range(&self, range: Range<usize>) -> Option<EventColumns>` | The records `range`, sharing allocations. A shorter column is cut where it ends; nothing is padded. `None` if the range is outside the timestamps. |

**Constructed by:** library. `non_exhaustive`. A bulk container.

### `TypedValues`

```rust
#[non_exhaustive]
pub enum TypedValues {
    Doubles { values: Shared<f64>, valid: Shared<bool> },
    Booleans { values: Shared<bool>, valid: Shared<bool> },
}
```

The typed view of the values of a series that declares a named type. The text is always in `EventColumns::values`; this is beside it. **`valid[i]` says whether the text of record `i` parsed.** Where it did not, `values[i]` is NaN or `false` and means nothing.

| Variant | Parsing rule |
|---|---|
| `Doubles` | As Rust parses a decimal `f64`: `0.013`, `-1e3`, `inf` and `NaN` parse; an empty text, a text with a space, or a word do not. |
| `Booleans` | `True`, `False`, `true`, `false` only. Not `1`, not `yes`. |

| Method | Signature | Purpose |
|---|---|---|
| `of` | `fn of(declared: &EventDataType, texts: &[String]) -> Option<TypedValues>` | The view of `texts`, or `None` for `EventDataType::Other`. |
| `len`, `is_empty` | `fn len(&self) -> usize` | How many values (= texts). |
| `valid` | `fn valid(&self) -> &[bool]` | The validity flags. |
| `slice` | `fn slice(&self, range: Range<usize>) -> Option<TypedValues>` | The values `range`, sharing allocations. |

Equality compares the flags and the values **where valid** (doubles by their bits). `non_exhaustive`. A bulk container.

---

## Module `image_regions`

Source: [image_regions.rs](../../../../rust/model/src/image_regions.rs)

Rectangles of camera frames. The rules:

- **The frame is described by the metadata** (an image channel: which phases, in which layers, the [`ImageFormat`](channels-units-time.md#imageformat)) and its pixels are read with `ColumnSource::read_image`. A request names a layer, a phase (the channel's key) and a region; no region means the whole frame.
- **A region is rows then columns**, counted from the top left of the frame as the file stores it. Rows are the first dimension of the stored dataset, columns the second; a region of a non-square frame is not the region of its transpose. A region with no rows or no columns is empty and is not an error.
- **The pixels are as stored**, row-major, in the stored type: nothing is converted, scaled or registered to the plate. There is no pyramid and no downsampling.
- **A region outside the frame is `InvalidIndex`**, and the error gives the frame's dimensions.

### `ImageRegion`

```rust
#[non_exhaustive]
pub struct ImageRegion {
    pub rows: Range<u64>,
    pub columns: Range<u64>,
}
```

A rectangle of a frame: half-open ranges of rows (from the top) and columns (from the left).

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(rows: Range<u64>, columns: Range<u64>) -> Self` | A region. |
| `whole` | `fn whole(rows: u64, columns: u64) -> Self` | The whole of a frame of `rows` by `columns`. |
| `row_count`, `column_count` | `fn row_count(&self) -> u64` | How many rows or columns (0 for a reversed range). |
| `pixels` | `fn pixels(&self) -> u64` | How many pixels (saturating). |
| `is_inside` | `fn is_inside(&self, rows: u64, columns: u64) -> bool` | Whether each range starts no later than it ends and ends within the frame. |
| `contains` | `fn contains(&self, other: &ImageRegion) -> bool` | Whether `other` (a well-formed region) lies inside this one. |

**Constructed by:** caller-options. `non_exhaustive`.

### `ImageRequest`

```rust
#[non_exhaustive]
pub struct ImageRequest {
    pub layer: LayerId,
    pub channel: ChannelKey,
    pub region: Option<ImageRegion>,
}
```

A request for the pixels of a region of one frame. `channel` is the key of the build's image channel and names the phase (before or after the exposure). `region` is `None` for the whole frame.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(layer: LayerId, channel: ChannelKey) -> Self` | The whole frame of a phase in a layer. |
| `with_region` | `fn with_region(self, region: ImageRegion) -> Self` | Builder. |
| `location` | `fn location(&self) -> Location` | For an error: layer, channel and operation `read_image`. |

**Constructed by:** caller-options. `non_exhaustive`.

```rust
let request = ImageRequest::new(LayerId(5), image_channel.key.clone())
    .with_region(ImageRegion::new(100..200, 0..64));
let frame = source.read_image(&request, &ReadContext::new())?;
assert_eq!(frame.pixels.len() as u64, frame.region.pixels());
```

### `ImageData`

```rust
#[non_exhaustive]
pub struct ImageData {
    pub region: ImageRegion,
    pub pixels: ColumnData,
}
```

The pixels of a region, row-major, as stored. `region` is the rectangle covered (the one asked for, or the whole frame); `pixels` holds exactly that many pixels as a [`ColumnData`](columns-selection.md#columndata) of the stored type.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(region: ImageRegion, pixels: ColumnData) -> Result<ImageData, Error>` | Checks that `pixels` holds exactly `region.pixels()` values; otherwise `ErrorKind::InvalidIndex`. |
| `rows`, `columns` | `fn rows(&self) -> u64` | The dimensions of the region. |
| `crop` | `fn crop(&self, region: &ImageRegion) -> Option<ImageData>` | A copy of the pixels of `region` (in frame coordinates); `None` unless it lies inside this data's region. |

**Constructed by:** library. `non_exhaustive`. A bulk container.

---

## Module `grids`

Source: [grids.rs](../../../../rust/model/src/grids.rs)

The correction grids of a laser, as recorded. The rules:

- **A grid is described by the metadata** (a laser's parameters list its grids in [`LaserParameters::grids`](params-overrides.md#laserparameters)) and read whole with `ColumnSource::read_grid`, by **the name the file spells**. A grid is about a megabyte, so there is no range and nothing is cached.
- **The values are as stored**: in the stored type (`float64`, `int32`, ...) and row-major in the stored extents, the last index running fastest. Nothing is converted, scaled, repaired or interpolated. **A value that is not a number is returned as it is**: V17 grids are about 85% NaN (outside the calibrated field).
- **The library does not interpret a grid.** No file states the direction of its axes or whether its values are bits or millimetres, so the descriptor says `GridInterpretation::Unrecorded` and the consumer's corrector decides. **Which grid it is** comes from the file's own name.
- **Versions use different shapes, and the descriptor does not choose:** V17 grids are `float64` of 257 × 257 × 2, the V16 grid is `int32` of 2 × 257 × 257. Both are an element type and a list of extents.

### `CorrectionGrid`

```rust
#[non_exhaustive]
pub struct CorrectionGrid {
    pub name: String,
    pub role: Option<GridRole>,
    pub stored_as: NumericType,
    pub extents: Dims,
    pub interpretation: GridInterpretation,
}
```

A correction grid of a laser, as the metadata describes it.

| Field | Meaning |
|---|---|
| `name` | The name the file spells; also the key of a request. |
| `role` | Which grid the name says it is, if it says ([`GridRole`](#gridrole)). `None` for a name that says neither (the V16 grid). |
| `stored_as` | The [`NumericType`](channels-units-time.md#numerictype) the values are stored and returned in. |
| `extents` | The extents, in stored order ([`Dims`](provenance-quality-extra.md#dims)). |
| `interpretation` | What the file records of the grid's meaning: [`GridInterpretation`](#gridinterpretation). |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(name: impl Into<String>, role: Option<GridRole>, stored_as: NumericType, extents: Dims) -> Self` | A grid with `interpretation` `Unrecorded`. |
| `len` | `fn len(&self) -> u64` | The product of the extents (saturating). |
| `is_empty` | `fn is_empty(&self) -> bool` | Whether an extent is zero. |

**Constructed by:** library. `non_exhaustive`.

### `GridRole`

Which grid a file's own name says a grid is. `Copy`, ordered. `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Forward` | The grid the file names without saying "inverse" (V17's `Correction_Data`). |
| `Inverse` | The grid the file names as the inverse (V17's `Inverse_Correction_Data`). |

### `GridInterpretation`

What a file records about a grid's meaning (its domain and the order of its axes). One variant: `Unrecorded`, since no file states it; the corrector that uses the grid decides. `non_exhaustive`.

### `GridRequest`

```rust
#[non_exhaustive]
pub struct GridRequest {
    pub laser: LaserKey,
    pub grid: String,
}
```

A request for the values of one grid: the laser, and the grid's `name` as its descriptor gives it.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(laser: LaserKey, grid: impl Into<String>) -> Self` | A request. |
| `location` | `fn location(&self) -> Location` | For an error: the laser, the grid name as a one-segment channel key, operation `read_grid`. |

**Constructed by:** caller-options. `non_exhaustive`.

```rust
for grid in &parameters.grids {
    let data = source.read_grid(&GridRequest::new(laser.clone(), grid.name.clone()), &ReadContext::new())?;
    assert_eq!(data.len() as u64, grid.len());
}
```

### `GridData`

```rust
#[non_exhaustive]
pub struct GridData {
    pub extents: Dims,
    pub values: ColumnData,
}
```

The values of a grid, as stored: row-major in the stored extents, in the stored type, the last index running fastest.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(extents: Dims, values: ColumnData) -> Result<GridData, Error>` | Checks that `values` holds exactly the product of `extents`; otherwise `ErrorKind::InvalidIndex`. |
| `len`, `is_empty` | `fn len(&self) -> usize` | How many values. |

**Constructed by:** library. `non_exhaustive`. A bulk container.

## See also

- [Columns and selection](columns-selection.md)
- [Parameters and overrides](params-overrides.md)
- [Events, images and grids (guide)](../../guide/tasks/events-images-grids.md)
