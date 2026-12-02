# Identity, metadata and context

This page covers the keys that name layers, lasers and channels, the metadata tree of a build (`BuildMeta` and its nodes), the build context (machine, material and build plate), and the cheap overview of a build and of one layer. All of these types are plain data with no I/O. They live in the crate `build-log-model` and are re-exported at the root of `build_log`.

**Who constructs a type.** Each struct carries a marker in the source:

| Marker | Meaning |
|---|---|
| producer | The code that fills the model (an adapter, a test) builds it with a full struct literal, so that a new field forces a decision. |
| library | The library builds it, with a constructor; a new field gets a default. Such structs are `#[non_exhaustive]`, so outside the crate you use the constructor. |
| caller-options | The caller builds it to ask for something. |

## Contents

- [Module `identity`](#module-identity): [`LayerId`](#layerid), [`LaserKey`](#laserkey), [`ChannelKey`](#channelkey), [`ByLayer`](#bylayer), [`Presence`](#presence), [`Availability`](#availability)
- [Module `meta`](#module-meta): [`BuildIdentity`](#buildidentity), [`BuildMeta`](#buildmeta), [`LayerMeta`](#layermeta), [`LaserMeta`](#lasermeta), [`LaserLayerMeta`](#laserlayermeta)
- [Module `context`](#module-context): [`BuildContext`](#buildcontext), [`BuildPlate`](#buildplate), [`PLATE_AS_DIMENSION` and `PLATE_AS_AXES`](#plate_as_dimension-and-plate_as_axes)
- [Module `overview`](#module-overview): [`BuildOverview`](#buildoverview), [`LaserOverview`](#laseroverview), [`LayerDetail`](#layerdetail), [`LaserInLayer`](#laserinlayer)

```mermaid
flowchart TD
    BM["BuildMeta"] --> BI["BuildIdentity"]
    BM --> CTX["BuildContext"]
    CTX --> BP["BuildPlate"]
    BM --> LY["layers: ByLayer of LayerMeta"]
    BM --> LS["lasers: Vec of LaserMeta"]
    LS --> CH["channels: Vec of ChannelDescriptor"]
    LS --> LL["layers: ByLayer of LaserLayerMeta"]
    LL --> TA["time_axis: TimeAxis"]
    LL --> PR["presence: Presence"]
```

---

## Module `identity`

Source: [identity.rs](../../../../rust/model/src/identity.rs)

The keys of layers, lasers and channels, and the two enums that say "not there". Three rules hold:

- **A layer is its file's own id, and ids have gaps.** A file can hold layers 1, 2 and 2110 and nothing in between. Nothing here counts layers or fills a gap.
- **Lasers order by number, never by text.** As text `"10"` sorts before `"2"`; a `LaserKey` orders by its display number.
- **"Not there" is never zero and never an error.** `Presence` says what the *file* holds; `Availability` says what a *read* found.

### `LayerId`

```rust
pub struct LayerId(pub u32);
```

A layer, by the id its file gives it. Ids need not be contiguous and need not start at 1.

- **Constructed by:** producer. Not `non_exhaustive`.
- **Derives:** `Debug`, `Clone`, `Copy`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash`.
- **Display:** the number, for example `2110`.

### `LaserKey`

```rust
pub struct LaserKey {
    pub key: String,
    pub number: u32,
}
impl LaserKey {
    pub fn new(key: impl Into<String>, number: u32) -> Self;
}
```

A laser, by a stable key and the number it is shown with.

| Field | Type | Meaning |
|---|---|---|
| `key` | `String` | The stable key: the file's own name for the laser. Never compared as a number. |
| `number` | `u32` | The number the laser is shown with (1, 2, 10). Numbers need not be contiguous. |

- **Ordering:** by `number`, then by `key`. Laser 10 comes after laser 2; two lasers with the same number are told apart by their keys.
- **Display:** the number only (`10`).
- **Constructed by:** producer. Not `non_exhaustive`.

### `ChannelKey`

```rust
pub struct ChannelKey {
    pub segments: Vec<String>,
}
impl ChannelKey {
    pub fn new<I, S>(segments: I) -> Self where I: IntoIterator<Item = S>, S: Into<String>;
    pub fn name(&self) -> Option<&str>;
    pub fn parent(&self) -> Option<ChannelKey>;
}
```

A channel, by a hierarchical path of segments. A segment is a whole name and may hold any character, including `/`, so the path is a list and never a string to split.

| Method | Returns |
|---|---|
| `new(segments)` | A key from any iterator of segments, for example `ChannelKey::new(["position", "actual", "x"])`. |
| `name()` | The last segment, or `None` for an empty path. |
| `parent()` | The path without its last segment, or `None` for a path of one segment or none. |

- **Display:** the segments joined by `/` (`position/actual/x`). For messages only: a segment may itself hold a slash.
- **Constructed by:** producer. Not `non_exhaustive`. Ordered and hashable.

### `ByLayer`

```rust
#[non_exhaustive]
pub struct ByLayer<T> { /* private: a BTreeMap<LayerId, T> */ }
```

A value for some of the layers of a build, by layer id. A layer that is missing is a layer the value was not recorded for: a gap is meaningful and is not a zero. Layers are visited in id order.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | An empty map. `Default` gives the same. |
| `insert` | `fn insert(&mut self, id: LayerId, value: T) -> Option<T>` | Sets the value of a layer; returns the value it replaced. |
| `get`, `get_mut` | `fn get(&self, id: LayerId) -> Option<&T>` | The value of a layer, if it has one. |
| `contains` | `fn contains(&self, id: LayerId) -> bool` | Whether the layer has a value. |
| `len`, `is_empty` | `fn len(&self) -> usize` | How many layers hold a value: the number present, never the number a file declares. |
| `iter` | `fn iter(&self) -> impl Iterator<Item = (LayerId, &T)>` | The layers and values, in id order. |
| `ids` | `fn ids(&self) -> impl Iterator<Item = LayerId> + '_` | The layer ids, in id order. |

- Implements `FromIterator<(LayerId, T)>`, so `collect()` builds one.
- **Constructed by:** library. `non_exhaustive`.

```rust
let layers: ByLayer<&str> = [(1, "a"), (2, "b"), (2110, "d")]
    .into_iter()
    .map(|(id, v)| (LayerId(id), v))
    .collect();
assert_eq!(layers.len(), 3);
assert!(!layers.contains(LayerId(3)));
```

### `Presence`

```rust
#[non_exhaustive]
pub enum Presence {
    Recorded { samples: NonZeroU64 },
    RecordedEmpty,
    NotRecorded,
}
impl Presence {
    pub fn from_count(samples: u64) -> Presence;
    pub fn samples(&self) -> Option<u64>;
}
```

What a file holds for one stream (a laser in a layer, or a channel). It describes the file, not a read.

| Variant | Meaning |
|---|---|
| `Recorded { samples }` | Recorded, with this many stored samples. Never zero. |
| `RecordedEmpty` | The stream is in the file and holds no samples (V16 keeps an empty second laser in every layer). |
| `NotRecorded` | The file has nothing for it. Not an empty stream and not a zero. |

| Method | Returns |
|---|---|
| `from_count(samples)` | `Recorded` for a count above zero, `RecordedEmpty` for zero. |
| `samples()` | `Some(n)` for `Recorded`, `Some(0)` for `RecordedEmpty`, `None` for `NotRecorded`. |

`non_exhaustive`. `Copy`, `Eq`, `Hash`.

### `Availability`

```rust
#[non_exhaustive]
pub enum Availability {
    Present,
    NotRecorded,
    Degraded { issues: Vec<Violation> },
    Unreadable { error: Box<Error> },
    Unsupported { feature: String },
}
impl Availability {
    pub fn is_readable(&self) -> bool;
}
```

What a read found for one item (a laser, a channel, a sensor). One item failing does not fail the others: the outcome is reported on the result.

| Variant | Meaning |
|---|---|
| `Present` | The item was read. |
| `NotRecorded` | The file does not hold it. An outcome, not an error. |
| `Degraded { issues }` | The item was read, with these issues ([`Violation`](capabilities-errors.md#violation)). |
| `Unreadable { error }` | The item is in the file and could not be read ([`Error`](capabilities-errors.md#error)). |
| `Unsupported { feature }` | The version or the library does not offer this item; the feature is named. |

`is_readable()` is `true` for `Present` and `Degraded`. `non_exhaustive`.

Do not confuse this enum with the [availability report](availability-validation.md#module-availability), which lists what can be read for a whole build.

---

## Module `meta`

Source: [meta.rs](../../../../rust/model/src/meta.rs)

The aggregates: build identity, and the metadata of the build, its layers, its lasers and each laser in each layer. The rules:

- **It is a skeleton and holds no samples.** Samples are read through the column accessors ([`ColumnSource`](columns-selection.md#columnsource)).
- **The layout is neutral.** Whether a version nests layers in lasers or lasers in layers is the adapter's concern; a layer stored only as part of its lasers is built from them ([`BuildMeta::synthesise_missing_layers`](#buildmeta)).
- **Declared is not present.** `layers_declared` is what the file says; `layers_present()` is what it holds. Neither is derived from the other.
- **The build date is the string the file gave.** It is never parsed.
- **Absent is absent.** Optional fields are `Option`. A placeholder value that a writer uses when it does not know (such as a thickness of `0.0`) is dropped, and the node's [`Origins`](provenance-quality-extra.md#origins) say so.
- **Nothing is dropped.** Every node except the channel carries an [`Extra`](provenance-quality-extra.md#extra) with what the adapter did not type.

### `BuildIdentity`

```rust
pub struct BuildIdentity {
    pub build_id: Option<String>,
    pub date: Option<String>,
    pub username: Option<String>,
    pub alloy: Option<String>,
    pub part_count: Option<i64>,
    pub project_id: Option<String>,
    pub source_mcf_name: Option<String>,
    pub source_mcf_hash: Option<String>,
}
```

Who and what a build is, as its producer states it.

| Field | Meaning |
|---|---|
| `build_id` | The id the file gives the build, exactly as written. `None` if the file records none (not an error). An empty text is a value, `Some("")`. |
| `date` | The build date exactly as the file gave it. Never parsed. |
| `username`, `alloy`, `project_id` | Texts as written. |
| `part_count` | The part count, as written. |
| `source_mcf_name` | The name of the machine configuration the build was made from: an opaque string, never resolved. |
| `source_mcf_hash` | The hash of that configuration, as an opaque string. |

- **Constructed by:** producer, with a full struct literal. Not `non_exhaustive`. `PartialEq`, `Eq`.

### `BuildMeta`

```rust
#[non_exhaustive]
pub struct BuildMeta {
    pub identity: BuildIdentity,
    pub layers_declared: Option<i64>,
    pub layer_thickness: Option<Quantity>,
    pub layers: ByLayer<LayerMeta>,
    pub sensors: Vec<ChannelDescriptor>,
    pub events: Vec<EventSeries>,
    pub quality: QualityRecord,
    pub provenance: Provenance,
    pub context: BuildContext,
    pub origins: Origins,
    pub extra: Extra,
    /* private: lasers */
}
```

The metadata of a build: identity, layers, lasers and sensors. No samples.

| Field | Type | Meaning |
|---|---|---|
| `identity` | [`BuildIdentity`](#buildidentity) | Who and what the build is. |
| `layers_declared` | `Option<i64>` | The number of layers the file *declares* (`Layer_Quantity`). Never computed from the layers present. |
| `layer_thickness` | `Option<`[`Quantity`](channels-units-time.md#quantity)`>` | The layer thickness of the build, where the file gives one. |
| `layers` | `ByLayer<`[`LayerMeta`](#layermeta)`>` | The layers the file holds, by the file's own ids. Gaps are allowed. |
| `sensors` | `Vec<`[`ChannelDescriptor`](channels-units-time.md#channeldescriptor)`>` | Build-level channels: sensors and camera images. Provisional. |
| `events` | `Vec<`[`EventSeries`](events-images-grids.md#eventseries)`>` | The OPC UA event series, described, in kind and path order. |
| `quality` | [`QualityRecord`](provenance-quality-extra.md#qualityrecord) | How the build ended. `NotRecorded` for a file with no status. |
| `provenance` | [`Provenance`](provenance-quality-extra.md#provenance) | What was done to the data after capture (the OPC UA join). |
| `context` | [`BuildContext`](#buildcontext) | Machine, material, starting height and build plate. |
| `origins` | [`Origins`](provenance-quality-extra.md#origins) | How build-level values came to be what they are. |
| `extra` | [`Extra`](provenance-quality-extra.md#extra) | What the adapter did not type of the build. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(identity: BuildIdentity) -> Self` | A build with this identity and nothing else. |
| `lasers` | `fn lasers(&self) -> &[LaserMeta]` | The lasers, in numeric order of their keys. |
| `laser`, `laser_mut` | `fn laser(&self, key: &LaserKey) -> Option<&LaserMeta>` | The laser of this key. |
| `add_laser` | `fn add_laser(&mut self, laser: LaserMeta) -> Option<LaserMeta>` | Adds a laser, keeping numeric order. A laser with the same key replaces the old one, which is returned. |
| `set_context_quantity_from_file` | `fn set_context_quantity_from_file(&mut self, name: &str, value: f64, unit: Option<&str>, placeholders: &[f64]) -> Result<(), Error>` | Sets a quantity of the context from a file value. See below. |
| `layers_present` | `fn layers_present(&self) -> usize` | How many layers the file holds. |
| `synthesise_missing_layers` | `fn synthesise_missing_layers(&mut self) -> usize` | Adds a `LayerMeta` for each layer id that a laser has and the build does not. Returns how many were added. |

**`set_context_quantity_from_file`** applies the placeholder rule of the layer thickness to the context:

1. If `name` is not a quantity of the context ([`BuildContext::is_a_quantity`](#buildcontext)), it returns `Err` with `ErrorKind::ValidationError` and changes nothing.
2. If `value` is one of `placeholders` (what that version's writer writes when it does not know), the field stays absent and `origins` records `Origin::PlaceholderDropped { raw }` under [`BuildContext::origin_name(name)`](#buildcontext), for example `context.plate.thickness`.
3. Otherwise the field is set to `Quantity::from_file(value, unit)`.

**`synthesise_missing_layers`** serves a version that stores layers only under its lasers. Each added layer has its id and nothing else, and its origins record `Origin::Inferred` under `layer`. A second call adds nothing.

- **Constructed by:** library. `non_exhaustive`.

### `LayerMeta`

```rust
#[non_exhaustive]
pub struct LayerMeta {
    pub id: LayerId,
    pub start: Option<TimeValue>,
    pub end: Option<TimeValue>,
    pub actual_thickness: Option<Quantity>,
    pub commanded_thickness: Option<Quantity>,
    pub origins: Origins,
    pub extra: Extra,
}
```

A layer of the build: its id, its times as written and its two thicknesses.

| Field | Meaning |
|---|---|
| `id` | The file's own id. |
| `start`, `end` | The start and end of the layer as the file gave them ([`TimeValue`](channels-units-time.md#timevalue)), with a unit only if the file records one. |
| `actual_thickness` | The thickness the file says was laid, where it gives a real one. |
| `commanded_thickness` | The thickness the file says was commanded, where it gives a real one. A different quantity from the actual one; neither is derived from the other. |
| `origins` | Placeholders dropped, and other notes on the values. |
| `extra` | What the adapter did not type of this layer. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(id: LayerId) -> Self` | A layer with only its id. |
| `set_actual_thickness_from_file` | `fn set_actual_thickness_from_file(&mut self, value: f64, unit: Option<&str>, placeholders: &[f64])` | Sets `actual_thickness`, or drops a placeholder. |
| `set_commanded_thickness_from_file` | same parameters | Sets `commanded_thickness`, or drops a placeholder. |

The placeholders are passed by the adapter, because they depend on the version (`1.0` in V16, `0.0` in V17). A dropped value leaves the field `None` and records `Origin::PlaceholderDropped { raw: "0.0" }` under `actual_thickness` or `commanded_thickness`. The two thicknesses are handled separately: one can be a placeholder while the other is real.

- **Constructed by:** library. `non_exhaustive`.

### `LaserMeta`

```rust
#[non_exhaustive]
pub struct LaserMeta {
    pub key: LaserKey,
    pub channels: Vec<ChannelDescriptor>,
    pub layers: ByLayer<LaserLayerMeta>,
    pub parameters: Option<LaserParameters>,
    pub origins: Origins,
    pub extra: Extra,
}
impl LaserMeta {
    pub fn new(key: LaserKey) -> Self;
}
```

A laser of the build: its key, its channels (described once, each with its per-layer presence) and what it did in each layer.

| Field | Meaning |
|---|---|
| `key` | The [`LaserKey`](#laserkey). |
| `channels` | The channel descriptors of the laser. |
| `layers` | One [`LaserLayerMeta`](#laserlayermeta) per layer the laser has an entry in. |
| `parameters` | The parameters of the laser as its file holds them ([`LaserParameters`](params-overrides.md#laserparameters)); `None` for a laser with no calibration in the file. |
| `origins`, `extra` | Notes on the values; untyped content. |

- **Constructed by:** library. `non_exhaustive`.

### `LaserLayerMeta`

```rust
#[non_exhaustive]
pub struct LaserLayerMeta {
    pub presence: Presence,
    pub time_axis: TimeAxis,
    pub complete: Option<bool>,
    pub origins: Origins,
    pub extra: Extra,
}
```

One laser in one layer: whether it recorded anything, and the time axis of what it recorded.

| Field | Meaning |
|---|---|
| `presence` | The [`Presence`](#presence) of the stream. |
| `time_axis` | The [`TimeAxis`](channels-units-time.md#timeaxis) of the stream; its window is the stream's window. |
| `complete` | The `complete` flag as written: `Some(true)` for 1, `Some(false)` for 0, `None` if the file has no flag (which is not false). Never derived from a sample count. The writer sets it true when the laser received any point in the layer. |
| `origins`, `extra` | Notes on the values, including per-channel origins; untyped content. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(presence: Presence) -> Self` | An entry with an empty time axis and no flag. |
| `with_time_axis` | `fn with_time_axis(self, time_axis: TimeAxis) -> Self` | Builder: sets the time axis. |
| `with_complete` | `fn with_complete(self, flag: Option<bool>) -> Self` | Builder: sets the `complete` flag. |
| `channel_origin` | `fn channel_origin(&self, channel: &str) -> Option<&Origin>` | The origin recorded for a channel of this laser in this layer, or `None` when the channel was read as the file has it. |
| `record_channel_origin` | `fn record_channel_origin(&mut self, channel: &str, origin: Origin) -> Option<Origin>` | For adapters: records a channel's origin; returns the one it replaced. |

`channel` is the channel's own name, the name of its dataset (for example `Laser_Power`). Use `channel_origin` instead of building the internal text key yourself. The origins a channel can have are [`Origin::NullDataspace`](provenance-quality-extra.md#origin) (recorded and empty because its dataspace is null) and `Origin::NotRead` (in the file and not read, with cause and reason).

- **Constructed by:** library. `non_exhaustive`.

---

## Module `context`

Source: [context.rs](../../../../rust/model/src/context.rs)

What a build carries beyond its identity: the machine, the material, the starting height and the build plate. The rules:

- **Every value is as the file gave it.** Texts are as written. A quantity keeps its number and has a unit only if the file states one: the plate's three dimensions and its corner radius carry `mm`; the starting height, the thickness, the weight and the older single dimension have no unit in any file, so their unit is unknown.
- **An absent value is absent.** Every value is an `Option`.
- **A placeholder is not a value.** See [`BuildMeta::set_context_quantity_from_file`](#buildmeta).
- **The plate has two vocabularies, and neither is converted.** An older capture gives one dimension and a shape; current output gives three dimensions and a corner radius. The build's origin for `context.plate` says which one the file used.

### `BuildContext`

```rust
#[non_exhaustive]
#[derive(Default)]
pub struct BuildContext {
    pub machine_serial: Option<String>,
    pub scanner_id: Option<String>,
    pub material_parameter_id: Option<String>,
    pub recoater_blade: Option<String>,
    pub gas_flow_direction: Option<String>,
    pub recoat_direction: Option<String>,
    pub starting_height: Option<Quantity>,
    pub plate: BuildPlate,
}
```

| Field | Meaning |
|---|---|
| `machine_serial`, `scanner_id`, `material_parameter_id`, `recoater_blade` | Texts as written. |
| `gas_flow_direction` | The direction of the gas flow, as written (`Y+`). |
| `recoat_direction` | The direction of the recoater's travel, as written (`X+`). |
| `starting_height` | The height the build starts at. Unit unknown. |
| `plate` | The [`BuildPlate`](#buildplate). |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | An empty context (same as `Default`). |
| `is_empty` | `fn is_empty(&self) -> bool` | Whether no value is set. |
| `origin_name` | `fn origin_name(name: &str) -> String` | The origins key for a value: `context.<name>`, such as `context.plate.thickness`. The single place that spells it. |
| `is_a_quantity` | `fn is_a_quantity(name: &str) -> bool` | Whether `name` is a quantity (not a text). |
| `values` | `fn values(&self) -> Vec<(String, ParameterValue)>` | Every value that is set, by name, sorted by name. |
| `set` | `fn set(&mut self, name: &str, value: ParameterValue) -> Result<(), Error>` | Sets a value by name: the inverse of `values`. |

The names used by `values`, `set` and `is_a_quantity`:

| Name | Kind |
|---|---|
| `machine_serial`, `scanner_id`, `material_parameter_id`, `recoater_blade`, `gas_flow_direction`, `recoat_direction`, `plate.shape` | text (`ParameterValue::Text`) |
| `starting_height`, `plate.dimension`, `plate.x`, `plate.y`, `plate.z`, `plate.corner_radius`, `plate.thickness`, `plate.weight` | quantity (`ParameterValue::Quantity`) |

**Errors of `set`:** `ErrorKind::ValidationError` if the name is not a value of the context, or if the [`ParameterValue`](params-overrides.md#parametervalue) is of the wrong kind for the name.

- **Constructed by:** library, with `Default`. `non_exhaustive`.

### `BuildPlate`

```rust
#[non_exhaustive]
#[derive(Default)]
pub struct BuildPlate {
    pub shape: Option<String>,
    pub dimension: Option<Quantity>,
    pub x: Option<Quantity>,
    pub y: Option<Quantity>,
    pub z: Option<Quantity>,
    pub corner_radius: Option<Quantity>,
    pub thickness: Option<Quantity>,
    pub weight: Option<Quantity>,
}
```

The build plate, in the vocabularies of the files that carry it.

| Field | Vocabulary | Meaning |
|---|---|---|
| `shape` | older | The shape of the plate, as written (`Square`). |
| `dimension` | older | The plate's one dimension. Unit unknown. Never split into X and Y. |
| `x`, `y`, `z`, `corner_radius` | current | The three dimensions and the corner radius, each with the unit its file states. |
| `thickness`, `weight` | both | Unit unknown. |

- **Constructed by:** library, with `Default`. `non_exhaustive`.

### `PLATE_AS_DIMENSION` and `PLATE_AS_AXES`

```rust
pub const PLATE_AS_DIMENSION: &str = "plate: one dimension and a shape";
pub const PLATE_AS_AXES: &str = "plate: three dimensions and a corner radius";
```

The texts that the build's origin for the plate holds, to say which vocabulary the file used: the older one (one dimension and a shape) or the current one (three dimensions and a corner radius).

---

## Module `overview`

Source: [overview.rs](../../../../rust/model/src/overview.rs)

The overview of a build and the detail of one layer: what a source can say without walking every layer.

- **The overview reads no layer.** It holds the build's own level (identity, declared layer count, thickness, outcome, provenance, context), the ids of the layers, and the lasers that the build's calibration names, with their parameters.
- **A layer's detail is the slice of the whole build that belongs to one layer.** A source that reads one layer at a time gives the same result as cutting it from a `BuildMeta`. The one difference is a file that stores a channel as different types in different layers, which only a walk of every layer can notice.
- **A source that holds a whole `BuildMeta` derives both from it**, with `from_build`.

### `BuildOverview`

```rust
#[non_exhaustive]
pub struct BuildOverview {
    pub identity: BuildIdentity,
    pub layers_declared: Option<i64>,
    pub layer_thickness: Option<Quantity>,
    pub layers: Vec<LayerId>,
    pub lasers: Vec<LaserOverview>,
    pub quality: QualityRecord,
    pub provenance: Provenance,
    pub context: BuildContext,
    pub origins: Origins,
    pub extra: Extra,
}
```

| Field | Meaning |
|---|---|
| `identity`, `layers_declared`, `layer_thickness`, `quality`, `provenance`, `context`, `origins` | As on [`BuildMeta`](#buildmeta). |
| `layers` | The ids of the layers the build holds, in order. Gaps are allowed. |
| `lasers` | The lasers the build's calibration names, in numeric order, with their parameters. **Not** the lasers recorded in the layers: those are in [`LayerDetail`](#layerdetail) and `BuildMeta`. |
| `extra` | The build-level *attributes* no typed field holds, as written. The untyped groups and datasets of the build are only in `BuildMeta::extra`. |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(identity: BuildIdentity) -> Self` | An overview with this identity and nothing else. |
| `from_level` | `fn from_level(level: &BuildMeta, layers: Vec<LayerId>) -> BuildOverview` | The overview from a `BuildMeta` that holds only the build level and the calibration's lasers, plus the layer ids. Keeps only the attributes of `extra`. |
| `from_build` | `fn from_build(build: &BuildMeta) -> BuildOverview` | The overview of a whole build: `from_level` with the build's layer ids. |

- **Constructed by:** library. `non_exhaustive`.

### `LaserOverview`

```rust
#[non_exhaustive]
pub struct LaserOverview {
    pub key: LaserKey,
    pub parameters: Option<LaserParameters>,
    pub origins: Origins,
}
impl LaserOverview {
    pub fn new(key: LaserKey) -> Self;
}
```

A laser as the build's own level names it. `parameters` is `None` for a laser with no calibration in the file; `origins` says how the parameters came to be (not read, and why). `new` gives a laser with no parameters. **Constructed by:** library. `non_exhaustive`.

### `LayerDetail`

```rust
#[non_exhaustive]
pub struct LayerDetail {
    pub layer: LayerMeta,
    pub lasers: Vec<LaserInLayer>,
}
```

One layer's own metadata: the layer and the lasers recorded in it, in numeric order.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(layer: LayerMeta, lasers: Vec<LaserInLayer>) -> Self` | A detail from its parts. |
| `laser` | `fn laser(&self, key: &LaserKey) -> Option<&LaserInLayer>` | The laser `key` as the layer records it. |
| `from_build` | `fn from_build(build: &BuildMeta, id: LayerId) -> Option<LayerDetail>` | The slice of a whole build for layer `id`; `None` if the build does not hold the layer. A laser is in the slice only if it has an entry in the layer, and a channel only if it is recorded in the layer. |

- **Constructed by:** library. `non_exhaustive`.

### `LaserInLayer`

```rust
#[non_exhaustive]
pub struct LaserInLayer {
    pub key: LaserKey,
    pub entry: LaserLayerMeta,
    pub channels: Vec<ChannelDescriptor>,
}
impl LaserInLayer {
    pub fn new(key: LaserKey, entry: LaserLayerMeta, channels: Vec<ChannelDescriptor>) -> Self;
}
```

A laser in one layer. `entry` is what the laser did in the layer (presence, time axis, completeness, extras). `channels` are the channels recorded in the layer, in layout order; the `presence` of each holds this layer and only this layer. **Constructed by:** library. `non_exhaustive`.

---

The module `json` is reserved for canonical metadata JSON and is empty: it exports nothing.

## See also

- [Channels, units and time](channels-units-time.md)
- [Provenance, quality and extras](provenance-quality-extra.md)
- [Reading metadata](../../guide/tasks/reading-metadata.md)
