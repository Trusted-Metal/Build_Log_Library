# Channels, units and time

This page covers how a stream of samples is described (the channel descriptor and its kind, clock class and data type), how a number carries its unit, and how the times of a stream are kept exactly as the file wrote them. These are plain data types in `build-log-model`, re-exported at the root of `build_log`. See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

## Contents

- [Module `channel`](#module-channel): [`ChannelDescriptor`](#channeldescriptor), [`ChannelKind`](#channelkind), [`Axis`](#axis), [`ClockClass`](#clockclass), [`ChannelDType`](#channeldtype), [`NumericType`](#numerictype), [`EnumLabels`](#enumlabels), [`EnumLabel`](#enumlabel), [`ImageFormat`](#imageformat), [`CapturedWidth`](#capturedwidth), [`CapturedEncoding`](#capturedencoding), [`Renderability`](#renderability)
- [Module `units`](#module-units): [`Quantity`](#quantity), [`Unit`](#unit), [`UnitSource`](#unitsource), [`Dimension`](#dimension), [`parse_embedded`](#parse_embedded), [the unit vocabulary](#the-unit-vocabulary)
- [Module `time`](#module-time): [`TimeValue`](#timevalue), [`TimeWindow`](#timewindow), [`Instant`](#instant), [`Segment`](#segment), [`TimeAnchor`](#timeanchor), [`Accuracy`](#accuracy), [`StartMeaning`](#startmeaning), [`TimeAxisSummary`](#timeaxissummary), [`TimeAxis`](#timeaxis), [`check_segments`](#check_segments), [`index_range`](#index_range)

---

## Module `channel`

Source: [channel.rs](../../../../rust/model/src/channel.rs)

Channel descriptors. The rules:

- **A descriptor describes a stream and holds none of it.** Samples are bulk data, read through a [`ColumnSource`](columns-selection.md#columnsource).
- **The kind is open.** A kind the library does not know is carried as `ChannelKind::Other` and is marked as not drawable, with a reason. That is a description, not an error.
- **The stored type and the captured width are two facts.** A 16-bit offset-binary commanded position can be stored in an `i32`; the width the hardware delivered is [`CapturedWidth`](#capturedwidth) and is never read off the storage type. No file records it yet, so it is optional.
- **A unit says where it came from.** The stored unit of a raw channel is declared by the adapter of the version (laser power in volts, positions in bits); anything nobody states is unknown.
- **Sensors are minimal and provisional:** a kind, a clock class and a type, nothing more.

### `ChannelDescriptor`

```rust
pub struct ChannelDescriptor {
    pub key: ChannelKey,
    pub kind: ChannelKind,
    pub clock_class: ClockClass,
    pub dtype: ChannelDType,
    pub unit: Unit,
    pub unit_source: UnitSource,
    pub captured_width: Option<CapturedWidth>,
    pub renderability: Renderability,
    pub presence: ByLayer<Presence>,
}
```

A stream of samples, described: what it is, how it is clocked, what it is stored as and in what unit, and in which layers it was recorded.

| Field | Type | Meaning |
|---|---|---|
| `key` | [`ChannelKey`](identity-meta-context.md#channelkey) | The channel's path. |
| `kind` | [`ChannelKind`](#channelkind) | What it records. |
| `clock_class` | [`ClockClass`](#clockclass) | What its samples are tied to. |
| `dtype` | [`ChannelDType`](#channeldtype) | The type of its values. |
| `unit` | [`Unit`](#unit) | The unit of the stored values, when anyone says; unknown otherwise. |
| `unit_source` | [`UnitSource`](#unitsource) | Where the unit came from. |
| `captured_width` | `Option<CapturedWidth>` | The width the hardware delivered, where the file records it (none does yet). |
| `renderability` | [`Renderability`](#renderability) | Whether a viewer can draw it. |
| `presence` | `ByLayer<`[`Presence`](identity-meta-context.md#presence)`>` | In which layers it was recorded, and with how many samples. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(key: ChannelKey, kind: ChannelKind, clock_class: ClockClass, dtype: ChannelDType) -> Self` | A descriptor with an unknown unit, no captured width and no layers. Renderability follows from the kind ([`Renderability::for_kind`](#renderability)). |
| `laser_state` | `fn laser_state(key: ChannelKey, labels: EnumLabels) -> Self` | The laser state: kind `LaserState`, clock `LaserSynchronous`, dtype `Enum { labels }`. Pass `EnumLabels::Unknown` where the file does not declare its states. |
| `image` | `fn image(key: ChannelKey, format: ImageFormat) -> Self` | A camera channel: kind `Image`, clock `Image`, dtype `Image(format)`. |
| `with_unit` | `fn with_unit(self, unit: Unit, source: UnitSource) -> Self` | Builder: sets unit and its source. |
| `with_captured_width` | `fn with_captured_width(self, width: CapturedWidth) -> Self` | Builder: sets the captured width. |
| `with_presence` | `fn with_presence(self, presence: ByLayer<Presence>) -> Self` | Builder: sets the per-layer presence. |
| `check` | `fn check(&self) -> Result<(), Error>` | Checks the descriptor and reports every violation. |

**`check` errors:** `ErrorKind::ValidationError` listing every violation of these rules:

1. A `LaserState` channel must have an `Enum` dtype, not a bare number.
2. A captured width must be between 1 and 64 bits. Leave it unset (`None`) when it is not known; never use 0.
3. A captured width must fit an integer storage type (for example, 20 bits cannot be stored in an `i16`). A float storage type has no such limit.

- **Constructed by:** producer. Not `non_exhaustive`.

```rust
let power = ChannelDescriptor::new(
    ChannelKey::new(["power"]),
    ChannelKind::LaserPower,
    ClockClass::LaserSynchronous,
    ChannelDType::Numeric(NumericType::F32),
)
.with_unit(Unit::parse("V"), UnitSource::DeclaredByAdapter);
power.check()?;
```

### `ChannelKind`

```rust
#[non_exhaustive]
pub enum ChannelKind {
    LaserPower,
    LaserState,
    ActualPosition { axis: Axis },
    CommandedPosition { axis: Axis },
    Sensor,
    Image,
    Other(String),
}
```

What a channel records. An open domain: new kinds from files or consumers are carried as `Other`.

| Variant | Meaning |
|---|---|
| `LaserPower` | The power of the laser. |
| `LaserState` | Whether the laser is on. An enum with declared labels where they are known. |
| `ActualPosition { axis }` | Where the scanner is, as measured. |
| `CommandedPosition { axis }` | Where the scanner was told to be. |
| `Sensor` | A sampled sensor of any other kind. Provisional. |
| `Image` | A camera image. |
| `Other(name)` | A kind this library does not know, by the name the file gives it. Not drawable. |

`non_exhaustive`.

### `Axis`

```rust
pub enum Axis { X, Y, Z }
```

An axis of the scanner. `Z` is the focus axis, not the height of the build. **Closed** (not `non_exhaustive`): a laser scans in X and Y and focuses along Z, and these physical axes do not grow.

### `ClockClass`

How a channel is clocked: what its samples are tied to. `non_exhaustive`, `Copy`.

| Variant | Meaning |
|---|---|
| `LaserSynchronous` | One sample for each sample of the laser stream. |
| `Timestamped` | Each sample carries its own time. |
| `Event` | Values that happen at moments, not at a rate. |
| `Static` | A value that does not change over the layer. |
| `Image` | An image, taken once, before or after the exposure. |

### `ChannelDType`

```rust
#[non_exhaustive]
pub enum ChannelDType {
    Numeric(NumericType),
    Bool,
    Enum { labels: EnumLabels },
    Text,
    Image(ImageFormat),
}
impl ChannelDType {
    pub fn labels(&self) -> Option<&[EnumLabel]>;
}
```

The type of a channel's values.

| Variant | Meaning |
|---|---|
| `Numeric(t)` | Numbers of [`NumericType`](#numerictype) `t`. |
| `Bool` | Booleans. |
| `Enum { labels }` | Discrete states, with their labels where they are declared. |
| `Text` | Text. |
| `Image(format)` | A camera frame: each sample is one image of this [`ImageFormat`](#imageformat). |

`labels()` returns the declared labels of an enum channel, or `None` for a channel that is not an enum or whose labels are not declared. `non_exhaustive`.

### `NumericType`

The number type a channel is stored in: `I8`, `I16`, `I32`, `I64`, `U8`, `U16`, `U32`, `U64`, `F32`, `F64`. `non_exhaustive`, `Copy`.

### `EnumLabels`

```rust
#[non_exhaustive]
pub enum EnumLabels {
    Declared(Vec<EnumLabel>),
    Unknown,
}
```

The states of an enum channel, declared or not. A file that does not say what its values mean gets `Unknown`: nothing is guessed. `non_exhaustive`.

### `EnumLabel`

```rust
pub struct EnumLabel {
    pub value: i64,
    pub name: String,
}
```

One declared state of an enum channel: the stored number and its name. **Constructed by:** producer.

### `ImageFormat`

```rust
#[non_exhaustive]
pub struct ImageFormat {
    pub rows: u64,
    pub columns: u64,
    pub pixel: NumericType,
}
impl ImageFormat {
    pub fn new(rows: u64, columns: u64, pixel: NumericType) -> Self;
}
```

The format of one frame of a camera channel: rows, columns and the type of each pixel, so that a consumer can allocate for it and draw it. Only two-dimensional frames with one value per pixel are described; a colour frame would add a field. **Constructed by:** library. `non_exhaustive`.

### `CapturedWidth`

```rust
pub struct CapturedWidth {
    pub bits: u8,
    pub encoding: CapturedEncoding,
}
```

The width and encoding of a value as the hardware delivered it, which is not the type it is stored in. `bits` must be 1 to 64 (see [`ChannelDescriptor::check`](#channeldescriptor)). **Constructed by:** producer. `Copy`.

### `CapturedEncoding`

How the bits of a captured value are read. `non_exhaustive`, `Copy`.

| Variant | Meaning |
|---|---|
| `Unsigned` | Plain unsigned. |
| `TwosComplement` | Signed, two's complement. |
| `OffsetBinary` | The zero sits in the middle of the range (a 16-bit commanded position on one protocol). |
| `Unknown` | The width is known and the encoding is not. |

### `Renderability`

```rust
#[non_exhaustive]
pub enum Renderability {
    Renderable,
    Unrenderable { reason: String },
}
impl Renderability {
    pub fn for_kind(kind: &ChannelKind) -> Renderability;
}
```

Whether a channel can be drawn. `Unrenderable` describes the channel and is not an error. `for_kind` returns `Renderable` for every kind the library knows, and `Unrenderable` with the reason "the channel kind `<name>` is not known to this library" for `ChannelKind::Other`. `non_exhaustive`.

---

## Module `units`

Source: [units.rs](../../../../rust/model/src/units.rs)

Units and quantities. The rules:

- **A unit is reported when the file records one**, in whatever form its dialect uses: an attribute (such as `_unit` or `_units`), or a unit written into the value (`'10us'`). Otherwise the unit is **unknown**. An empty unit, a spelling not in the vocabulary (`'10ums'`) and a bare number (`5.0`) all stay unknown, and the spelling is kept.
- **The vocabulary normalises spellings, never values.** `V` and `Volts` are one unit; the micro sign (U+00B5), the Greek mu (U+03BC) and ASCII `u` are one prefix. Nothing here converts a value: `10` microseconds stays `10` microseconds.
- **A unit that did not come from the file says so**, in [`UnitSource`](#unitsource).

### `Quantity`

```rust
pub struct Quantity {
    pub value: f64,
    pub unit: Unit,
    pub unit_source: UnitSource,
}
impl Quantity {
    pub fn from_file(value: f64, unit: Option<&str>) -> Self;
}
```

A number with its unit, and where the unit came from.

`from_file(value, unit)` reads a value as a file gave it. `unit` is the text of the unit attribute, or `None` if the file has none:

| `unit` | Result |
|---|---|
| `None` | `Unit::unknown()`, `UnitSource::Unknown` |
| a spelling in the vocabulary | the unit with its id, `UnitSource::FromFile` |
| empty, or not in the vocabulary | the spelling kept with no id, `UnitSource::Unknown` |

The value is never changed. **Constructed by:** producer.

### `Unit`

```rust
pub struct Unit {
    pub id: Option<String>,
    pub spelling: Option<String>,
}
```

A unit: the normalised id from the vocabulary (it drives comparison) and the spelling the file used (so a file written again keeps `Volts` as `Volts`).

| Field | Meaning |
|---|---|
| `id` | The id in the vocabulary (`V`), or `None` when the unit is not known. |
| `spelling` | The spelling as written (an empty string for an empty unit), or `None` when the file wrote none. |

| Method | Signature | Purpose |
|---|---|---|
| `unknown` | `fn unknown() -> Self` | A unit the file did not write: both fields `None`. |
| `parse` | `fn parse(text: &str) -> Self` | Reads a unit as written. A spelling in the vocabulary gets its id; any other is unknown and kept. |
| `is_known` | `fn is_known(&self) -> bool` | Whether the unit is in the vocabulary. |
| `dimension` | `fn dimension(&self) -> Option<Dimension>` | What the unit measures, when known. |
| `is_same_unit` | `fn is_same_unit(&self, other: &Unit) -> bool` | Both are the same known unit, whatever the spelling. An unknown unit is not the same as anything, not even another unknown unit. |

**Constructed by:** producer.

### `UnitSource`

Where the unit of a quantity came from. `non_exhaustive`, `Copy`.

| Variant | Meaning |
|---|---|
| `FromFile` | The file records the unit. |
| `DeclaredByAdapter` | The file does not, and the format documents it for this version (for example epoch units and the stored units of raw channels). |
| `Inferred` | Neither, and the unit is a reasoned guess. |
| `Unknown` | No unit, an empty one, or one not in the vocabulary. |

### `Dimension`

```rust
#[non_exhaustive]
pub enum Dimension {
    Time, Length, Angle, ElectricPotential, ElectricCurrent, Power,
    Ratio, RawCounts, Information, Other(String),
}
impl Dimension {
    pub fn canonical_unit_id(&self) -> Option<&'static str>;
}
```

The kind of thing a unit measures. A unit can be converted only to another unit of the same dimension. `Ratio` is dimensionless (ppm); `RawCounts` are counts of a converter or encoder (a position in `bits`), not information; `Information` is stored information (`bytes`); `Other(name)` is a dimension the vocabulary does not know. An open domain, `non_exhaustive`.

`canonical_unit_id()` returns the id of the one canonical unit of the dimension (the unit values are compared in), or `None` if the vocabulary has none. No value is converted to it on read.

### `parse_embedded`

```rust
pub fn parse_embedded(text: &str) -> Option<Quantity>;
```

Reads a number with its unit written into one string, such as a sample period of `'10us'`. Returns `None` if the text does not start with a number (an optional sign, digits with an optional fraction, an optional exponent). The rest of the text, trimmed, is read as by `Quantity::from_file`: `"5.0"` has an unknown unit, and `"10ums"` keeps the spelling `ums` with an unknown unit. Neither is guessed. The value is never changed.

```rust
let period = parse_embedded("10us").unwrap();
assert_eq!(period.value, 10.0);
assert_eq!(period.unit.id.as_deref(), Some("us"));
```

### The unit vocabulary

The controlled vocabulary is a private table; adding a unit means adding a row. Matching is exact and case-sensitive (`mW` is not `MW`), after trimming and after reading the micro sign and the Greek mu as `u`.

| Id | Dimension | Canonical | Spellings |
|---|---|---|---|
| `s` | Time | yes | `s`, `sec`, `second`, `seconds` |
| `ms` | Time | | `ms` |
| `us` | Time | | `us`, `usec` |
| `ns` | Time | | `ns` |
| `mm` | Length | yes | `mm` |
| `um` | Length | | `um` |
| `nm` | Length | | `nm` |
| `deg` | Angle | yes | `deg`, `degree`, `degrees` |
| `V` | ElectricPotential | yes | `V`, `Volt`, `Volts`, `volt`, `volts` |
| `A` | ElectricCurrent | yes | `A` |
| `mA` | ElectricCurrent | | `mA` |
| `W` | Power | yes | `W`, `Watt`, `Watts`, `watt`, `watts` |
| `mW` | Power | | `mW` |
| `ppm` | Ratio | yes | `ppm` |
| `bits` | RawCounts | yes | `bits`, `bit` |
| `bytes` | Information | yes | `bytes`, `byte` |

---

## Module `time`

Source: [time.rs](../../../../rust/model/src/time.rs)

Times exactly as a file gave them, and the time axis of a stream. The rules:

- **A time is kept as the file gave it**: the integer as written, a unit only if the file records one, and where the unit came from. No file records the unit of a layer time or a laser time, so in every current file that unit is unknown, and nothing guesses it.
- **Nothing is derived.** There is no conversion from a `TimeValue` to an `Instant`, no spacing between samples, and no verdict on how much of a window holds samples. The window and the sample period are kept as written.
- **Segments are runs of consecutive stored samples.** A segment table can hold 10^5 rows, so it is a column, not metadata. The axis keeps a summary and the key of that column. [`check_segments`](#check_segments) and [`index_range`](#index_range) work on the rows once read.

```mermaid
flowchart LR
    TA["TimeAxis"] --> W["window: TimeWindow"]
    TA --> P["period: Quantity"]
    TA --> S["summary: TimeAxisSummary"]
    TA --> K["segment_table: ChannelKey"]
    K -->|"read as a column"| SEG["Vec of Segment"]
    SEG --> CS["check_segments"]
    SEG --> IR["index_range"]
```

### `TimeValue`

```rust
pub struct TimeValue {
    pub value: i64,
    pub unit: Unit,
    pub unit_source: UnitSource,
}
```

A time exactly as a file gave it. It is an integer, not a [`Quantity`](#quantity), so that a value above 2^53 (a nanosecond since 1970 is about 1.8 × 10^18) is kept exactly. Never rescaled.

| Method | Signature | Purpose |
|---|---|---|
| `from_file` | `fn from_file(value: i64, unit: Option<&str>) -> Self` | A time as written. The unit is read as by `Quantity::from_file`. |
| `from_file_unsigned` | `fn from_file_unsigned(value: u64, unit: Option<&str>) -> Result<Self, Error>` | The same for a file that stores `u64`. A value above `i64::MAX` is an `ErrorKind::OutOfWidth` error, never wrapped or clamped. |
| `is_comparable_to` | `fn is_comparable_to(&self, other: &TimeValue) -> bool` | True for the same known unit, and for two unknown units (taken to be the one clock of one file). False when one is known and the other is not, or both are known and differ. |

**Constructed by:** producer.

### `TimeWindow`

```rust
pub struct TimeWindow {
    pub start: TimeValue,
    pub end: TimeValue,
}
```

The span of time a stream was being recorded, as written. It is longer than the time the stored samples cover when the capture was gated. **Constructed by:** producer.

### `Instant`

```rust
pub struct Instant(pub i64);
```

A moment on the capture clock, in nanoseconds since the Unix epoch. It is the result type of a clock helper that is not built yet (for example a parsed build date). Nothing converts a layer or laser time to it. **Constructed by:** producer. `Copy`, `Ord`.

### `Segment`

```rust
pub struct Segment {
    pub first_sample: u64,
    pub samples: u64,
    pub start: TimeValue,
    pub end: TimeValue,
}
```

A run of consecutive stored samples: indices `first_sample` to `first_sample + samples - 1`, captured without a gap, and the times of its first and last sample (inclusive), as written. Inside a segment the samples are evenly spaced between `start` and `end`; between segments there is a gap. **Constructed by:** producer.

### `TimeAnchor`

```rust
pub struct TimeAnchor {
    pub sample: u64,
    pub at: TimeValue,
}
```

A stored sample tied to a time, written once per batch by a capture that has such a clock. Optional; no current file carries one. **Constructed by:** producer.

### `Accuracy`

How well the times of a stream are known. `non_exhaustive`, `Copy`, `Default` is `Unknown`.

| Variant | Meaning |
|---|---|
| `Measured` | The file records the times of the segments, or of each sample, from the capture clock. |
| `Nominal` | The file declares a sample period and the times follow from it; nothing was measured. A spacing worked out from a window and a count is not `Nominal`. |
| `Unknown` | The file records only a window and a count, or nothing. The axis claims no spacing. |

### `StartMeaning`

What the start of a stream's window means. `non_exhaustive`, `Copy`, `Default` is `Unknown`.

| Variant | Meaning |
|---|---|
| `RecordingBegan` | The capture was recording from this time; samples may begin later (a gated capture stores nothing until its trigger). |
| `FirstStoredSample` | This is the time of the first stored sample. |
| `Unknown` | The file does not say. |

### `TimeAxisSummary`

```rust
#[non_exhaustive]
pub struct TimeAxisSummary {
    pub segment_count: u64,
    pub first_start: Option<TimeValue>,
    pub last_end: Option<TimeValue>,
    pub covered_samples: u64,
}
impl TimeAxisSummary {
    pub fn of(segments: &[Segment]) -> Self;
}
```

A small description of the segment table, enough to know its extent without reading it.

| Field | Meaning |
|---|---|
| `segment_count` | How many segments. Zero when the file has no segment table. |
| `first_start` | The start of the first segment, if any. |
| `last_end` | The end of the last segment, if any. |
| `covered_samples` | How many samples the segments cover in all. |

`of(segments)` summarises a table that has been read, taking segments in the given order. **Constructed by:** library (also `Default`). `non_exhaustive`.

### `TimeAxis`

```rust
#[non_exhaustive]
pub struct TimeAxis {
    pub accuracy: Accuracy,
    pub start_meaning: StartMeaning,
    pub window: Option<TimeWindow>,
    pub stored_samples: Option<u64>,
    pub period: Option<Quantity>,
    pub summary: TimeAxisSummary,
    pub segment_table: Option<ChannelKey>,
}
```

The times of one stream (a laser in a layer) as the file gives them, with nothing derived. Every part is optional or has a "not known" value, so an axis says exactly as much as the file does: one version has a window and a count and no period (accuracy `Unknown`); V16 has a period with a unit (`Nominal`); a gated V17 capture has a window, a count and a period whose unit is not written.

| Field | Meaning |
|---|---|
| `accuracy` | [`Accuracy`](#accuracy). |
| `start_meaning` | [`StartMeaning`](#startmeaning). |
| `window` | The span the stream was recorded, as written. |
| `stored_samples` | How many samples the stream stores. |
| `period` | The sample period as written (`'10us'` has its unit; `10.0` does not). |
| `summary` | The [`TimeAxisSummary`](#timeaxissummary). |
| `segment_table` | The key of the column holding the segment table, if the file has one. |

Methods: `new()` (same as `Default`) and the builders `with_accuracy`, `with_start_meaning`, `with_window`, `with_stored_samples`, `with_period`, `with_summary` and `with_segment_table`. Each takes `self` and the field's value (unwrapped for the optional fields) and returns `Self`.

**Constructed by:** library. `non_exhaustive`.

### `check_segments`

```rust
pub fn check_segments(segments: &[Segment]) -> Result<(), Error>;
```

Checks a segment table that has been read and reports **every** violation as one `ErrorKind::ValidationError`:

- a segment with no samples, or one that runs past the largest sample index;
- a segment that starts and ends in units that cannot be compared, or ends before it starts;
- two consecutive segments that overlap in sample indices (or are out of order), are in different units, or overlap in time.

### `index_range`

```rust
pub fn index_range(
    segments: &[Segment],
    from: &TimeValue,
    to: &TimeValue,
) -> Result<Option<Range<u64>>, Error>;
```

The sample indices inside the time range `from` to `to` (both inclusive, in the clock of the segments), for a table that passes `check_segments`: from the first sample at or after `from` to the last sample at or before `to`.

- **Returns** `Ok(Some(range))` (half-open), or `Ok(None)` when the range lies wholly in a gap, before the first segment or after the last.
- **Errors:** `ErrorKind::InvalidIndex` if `to` is before `from`, if `from` and `to` cannot be compared, or if the range's unit cannot be compared with the segments'. `ErrorKind::OutOfWidth` if an intermediate position overflows a 128-bit integer.
- Inside a segment the samples are taken as evenly spaced between its bounds; the arithmetic is exact integer arithmetic (rounding up for the first sample and down for the last).

## See also

- [Identity, metadata and context](identity-meta-context.md)
- [Columns and selection](columns-selection.md)
- [Reading metadata](../../guide/tasks/reading-metadata.md)
- [Reading columns](../../guide/tasks/reading-columns.md)
