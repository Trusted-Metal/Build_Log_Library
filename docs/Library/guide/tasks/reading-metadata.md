# Reading metadata

This page shows how to read what a build holds without reading a sample: its identity and context, its layers, its lasers and their channels, their parameters, and how the library tells you where a value came from.

## The idea

Metadata is a skeleton of plain values. It never holds samples: samples are read through a column request (see [Reading columns](reading-columns.md)). Every value is **as the file gave it**:

- **Absent is absent.** Optional values are `Option`. A missing value is `None`, never a zero or a guess.
- **Numbers keep their unit only if the file states one.** A `Quantity` has a `value`, a `unit` and a `unit_source`. When the file has no unit attribute, the unit is unknown.
- **Nothing is dropped.** What an adapter does not type is kept in the node's `Extra`.
- **How a value came to be is on the side.** A node's `Origins` lists only the values that did not simply come from the file.

All the methods below are on the `BuildSource` trait. You get one from `Opened::source()` (see [Opening a build](opening-a-build.md)).

## Three levels of detail

A file-backed source reads lazily. Pick the cheapest call that answers your question.

```mermaid
flowchart LR
    O["overview()<br/>build level and layer ids<br/>(no layer read)"] --> L["layer_meta(layer)<br/>one layer and the lasers in it<br/>(that layer read once)"]
    L --> B["build()<br/>the whole build<br/>(every layer read once)"]
```

| Method | Returns | Cost on a file |
|---|---|---|
| `overview()` | `Arc<BuildOverview>` | Free after the open. |
| `layers()` | `Vec<LayerId>`, in order, gaps allowed | Free after the open. |
| `layer_meta(layer)` | `Arc<LayerDetail>` | Reads that layer once. |
| `lasers_in_layer(layer)` | `Vec<LaserKey>`, in numeric order | Reads that layer once. |
| `build()` | `Arc<BuildMeta>` | Reads every layer once, then shares the snapshot. |
| `channels(&laser)` | `Vec<ChannelDescriptor>` | Needs the whole build. |
| `revision()` | `Revision` | Free. |

`layer_meta`, `lasers_in_layer` and `channels` answer `InvalidIndex` for a layer or a laser the build does not hold, with the location in the error.

## The shape of a build

```mermaid
flowchart TD
    BM["BuildMeta"] --> ID["identity: BuildIdentity"]
    BM --> CX["context: BuildContext (with plate: BuildPlate)"]
    BM --> LY["layers: one LayerMeta per layer"]
    BM --> LS["lasers(): LaserMeta, in numeric order"]
    BM --> SN["sensors: ChannelDescriptor list"]
    BM --> EV["events: EventSeries list"]
    BM --> QP["quality, provenance, origins, extra"]
    LS --> CH["channels: ChannelDescriptor list"]
    LS --> LL["layers: one LaserLayerMeta per layer"]
    LS --> PA["parameters: LaserParameters, if any"]
```

### Identity and keys

| Type | What it is |
|---|---|
| `LayerId(u32)` | A layer, by the file's own id. Ids need not start at 1 and may have gaps (1, 2, 2110). |
| `LaserKey { key, number }` | A laser: `key` is the file's own name, `number` is the display number. Lasers sort by number, so laser 10 comes after laser 2. |
| `ChannelKey { segments }` | A channel, as a path of whole names. `name()` is the last segment; `Display` joins with `/` for messages only. |
| `ByLayer<T>` | A value for some layers, by id, visited in id order. A missing layer means "not recorded", not zero. Methods: `get`, `contains`, `len`, `iter`, `ids`. |

### `BuildIdentity`

Every field is `Option`, exactly as written: `build_id`, `date` (the string the file gave; never parsed), `username`, `alloy`, `part_count`, `project_id`, `source_mcf_name` and `source_mcf_hash` (the machine configuration's name and hash, kept as opaque text). An empty text is `Some("")`, which is a value.

### `BuildMeta`

| Field or method | Meaning |
|---|---|
| `identity` | `BuildIdentity`. |
| `layers_declared` | The number of layers the file *declares*. Never computed. |
| `layers_present()` | The number of layers the file *holds*. Compare it with `layers_declared`; they often differ. |
| `layer_thickness` | The build's layer thickness, where given. |
| `layers` | `ByLayer<LayerMeta>`. |
| `lasers()`, `laser(&key)` | The lasers in numeric order, or one by key. |
| `sensors` | Build-level channels: sensors and camera images. |
| `events` | OPC UA event series, described (see [Events, images and grids](events-images-grids.md)). |
| `quality.outcome` | `Outcome::Complete`, `InProgress`, `NotRecorded` or `Other(text)`. Never worked out: a file with no status is `NotRecorded`. |
| `provenance` | `opcua_join_status` (`JoinStatus::Complete` or `Other`) and `opcua_join_version`, as written. `None` means no join is recorded. |
| `context` | `BuildContext`. |
| `origins`, `extra` | See [Origins](#origins-where-a-value-came-from) and [Extra](#extra-what-was-not-typed). |

### `LayerMeta`

`id`, `start` and `end` (a `TimeValue`: the integer as written, with a unit only if the file states one), `actual_thickness` and `commanded_thickness` (two separate facts, never derived from each other), `origins` and `extra`.

A thickness that the version's writer uses as a placeholder (`1.0` in V16, `0.0` in V17) is **not** a thickness. The field stays `None`, and `origins` records `PlaceholderDropped { raw }` under `actual_thickness` or `commanded_thickness`.

### `LaserMeta` and `LaserLayerMeta`

A `LaserMeta` has its `key`, its `channels` (each described once, with a presence per layer), its `layers` (`ByLayer<LaserLayerMeta>`), its `parameters`, `origins` and `extra`.

A `LaserLayerMeta` is one laser in one layer:

| Field | Meaning |
|---|---|
| `presence` | A `Presence` (below). |
| `time_axis` | The stream's `TimeAxis`: accuracy, window, stored samples, period, segment summary. See [Reading columns](reading-columns.md). |
| `complete` | The file's own `complete` flag: `Some(true)`, `Some(false)` or `None` when the file has no flag. Never derived from a count. |
| `origins`, `extra` | As for every node. `channel_origin(name)` gives the origin recorded for one channel. |

### `ChannelDescriptor`

`key`, `kind` (`ChannelKind::LaserPower`, `LaserState`, `ActualPosition { axis }`, `CommandedPosition { axis }`, `Sensor`, `Image` or `Other`), `clock_class`, `dtype` (the type stored), `unit` and `unit_source`, `captured_width`, `renderability`, and `presence: ByLayer<Presence>`.

### `BuildOverview` and `LayerDetail`

`BuildOverview` is the build's own level: `identity`, `layers_declared`, `layer_thickness`, `layers` (the ids), `lasers` (a `Vec<LaserOverview>`, each with `key`, `parameters` and `origins`), `quality`, `provenance`, `context`, `origins`, and `extra` (attributes only).

The lasers of the overview are the ones the build's **calibration** names. The lasers **recorded in a layer** are in `LayerDetail`, and the exact set of lasers of the build is in `BuildMeta`.

`LayerDetail` is the slice of the build that belongs to one layer: `layer` (its `LayerMeta`) and `lasers` (a `Vec<LaserInLayer>`, each with `key`, `entry: LaserLayerMeta` and the `channels` recorded in that layer). `laser(&key)` finds one.

## Presence, Availability and ByLayer

"Not there" has several meanings, and none of them is zero or an error.

| Type | Says | Values |
|---|---|---|
| `Presence` | What the **file** holds for a stream. | `Recorded { samples }` (never zero), `RecordedEmpty` (in the file, no samples), `NotRecorded` (nothing in the file). `samples()` gives `Some(n)`, `Some(0)` or `None`. |
| `Availability` | What a **read** can do with an item. | `Present`, `NotRecorded`, `Degraded { issues }`, `Unreadable { error }`, `Unsupported { feature }`. `is_readable()` is true for the first and the third. |
| `ByLayer<T>` | A value per layer. | A missing layer is "not recorded for this layer". |

`Availability` is computed by the availability report; see [Availability and validation](availability-validation.md).

## Steps

### List the layers and the lasers in each, cheaply

```rust
use build_log::{BuildSource, Error};

fn list(source: &dyn BuildSource) -> Result<(), Error> {
    let overview = source.overview()?;
    println!("build {:?}, {} layers held, {:?} declared",
        overview.identity.build_id, overview.layers.len(), overview.layers_declared);

    for layer in source.layers()? {
        let detail = source.layer_meta(layer)?; // reads this layer only
        for laser in &detail.lasers {
            println!("layer {layer} laser {}: {:?} samples, complete = {:?}",
                laser.key, laser.entry.presence.samples(), laser.entry.complete);
        }
    }
    Ok(())
}
```

### Find a channel by what it records

```rust
use build_log::{ChannelKind, LaserKey};

let channels = source.channels(&laser)?;
let power = channels.iter().find(|c| c.kind == ChannelKind::LaserPower);
```

`channels` needs the whole build. Inside one layer, `layer_meta(layer)?.laser(&laser)` gives the same descriptors, each with that layer alone in its presence.

### Read the build context

`BuildContext` holds `machine_serial`, `scanner_id`, `material_parameter_id`, `recoater_blade`, `gas_flow_direction`, `recoat_direction`, `starting_height` and `plate: BuildPlate`. Use `values()` to list every value that is set, by name, in name order:

```rust
let build = source.build()?;
for (name, value) in build.context.values() {
    println!("{name} = {value:?}"); // ParameterValue::Text or ::Quantity
}
```

The plate comes in two vocabularies, and neither is converted into the other:

| Vocabulary | Fields |
|---|---|
| Older | `shape`, `dimension` (one value, unit unknown) |
| Current | `x`, `y`, `z`, `corner_radius`, each with the unit its file states |
| Both | `thickness`, `weight` (unit unknown) |

The build's `origins` under `BuildContext::origin_name("plate")` (that is, `context.plate`) is `Origin::Other` with the text `PLATE_AS_DIMENSION`, `PLATE_AS_AXES`, or both joined by `; `, so you know which vocabulary the file used. A context value that was a placeholder is absent, with `PlaceholderDropped` under `context.<name>`.

### Read a laser's parameters

`LaserMeta::parameters` (or `LaserOverview::parameters`) is `None` for a laser with no calibration in the file. A `LaserParameters` groups the values of one optical train:

| Field | Type | Holds |
|---|---|---|
| `optical_train_number` | `Option<u32>` | The train the values come from, as a label. |
| `optics` | `OpticalTrainParameters` | Beam waist, M², Rayleigh lengths, focal lengths, thermal-lensing test, ... |
| `scanner` | `ScannerParameters` | Model, serial, field size, offsets, rotation, scaling. |
| `galvo_x`, `galvo_y`, `galvo_z` | `GalvoParameters` | Bit resolutions, `protocol` (`GalvoProtocol::Xy2100`, `Sl2100`, `Other`), range of motion, smoothing, tuning. |
| `scanner_card` | `ScannerCardParameters` | Position timing offsets (whole numbers, unit not stated) and sample period. |
| `light_source` | `LightSourceParameters` | Model, serial, wavelength, power limits, and `volts_to_watts: Option<Equation>`. |
| `grids` | `Vec<CorrectionGrid>` | The correction grids, described (see [Events, images and grids](events-images-grids.md)). |
| `origins`, `extra` | | As for every node. |

`values()` lists every value that is set as `(name, ParameterValue)` pairs in name order (`"scanner.offset_x"`, `"galvo_x.protocol"`, ...). The equation is not in that list.

An `Equation` has a `kind` (`EquationKind::Linear`, `Polynomial` or `Other`) and named constants. **Match on the name, never on the position**: a line has `b` (intercept) and `a` (slope); a polynomial has `c0`, `c1`, and so on.

```rust
if let Some(params) = &laser.parameters {
    if let Some(eq) = &params.light_source.volts_to_watts {
        let (a, b) = (eq.constant("a"), eq.constant("b"));
        println!("{:?}: W = {a:?}·V + {b:?}", eq.kind);
    }
    for (name, value) in params.values() {
        println!("{name}: {value:?}");
    }
}
```

`ParameterValue` is one of `Quantity`, `Plain(f64)`, `Whole(i64)`, `Flag(bool)`, `Text(String)` or `Protocol(GalvoProtocol)`.

The snapshot is never changed by processing. To use another value for one request, pass an **override** with the request: `TimingOverride`, `ZCalibrationOverride`, `SpotSizeOverride`, or `CorrectionOverride` for the scanner's X and Y field sizes, offsets, rotation, bit resolutions and flips (the files carry no flip). See [Parameters and overrides](../../reference/model/params-overrides.md#module-overrides) and [Processing: XY correction](processing-xy-correction.md#step-3-overrides-and-flips).

## Origins: where a value came from

Every node (build, layer, laser, laser in a layer, parameters) has `origins: Origins`, a side table keyed by field name. It is empty for a node read exactly as the file has it. `get(field)` returns `None` for a value that is plainly from the file; `iter()` lists the rest in name order.

| `Origin` | Meaning |
|---|---|
| `PlaceholderDropped { raw }` | The file held a "don't know" value; the field is absent. `raw` is the value as spelt. |
| `NotRead { cause, reason }` | Something in the file was not read. `cause` is `NotReadCause::Fault` (the file is at fault) or `Unsupported` (the library does not read it). The build still opens. |
| `NullDataspace` | A channel's dataset is recorded and empty because its dataspace is null. |
| `LongestChannel` | A stream's sample count is that of its longest channel, because the channels differ and no length is stated. |
| `Inferred` | A reasoned guess, not a fact of the file (for example a layer built from its lasers). |
| `DeclaredByAdapter` | Supplied from the documented conventions of the version. |
| `Reinterpreted` | Stored in a form that had to be read another way. |
| `Defaulted`, `Overridden`, `CallerSupplied` | A default, a caller's replacement, or a value the caller supplied. |
| `Other(text)` | Anything else, in words, such as the plate vocabulary or `SCAN_HEAD_OFFSET_SIGN_OPPOSITE` and `BIT_RESOLUTION_GLOBAL` on parameters. |

An origin never changes a value. To ask about one channel of a laser in a layer, use `LaserLayerMeta::channel_origin(name)` with the channel's own name; never build the key text yourself.

## Extra: what was not typed

`Extra` keeps every attribute and node that the adapter did not map to a field, so nothing in the file is lost.

| Method | Returns |
|---|---|
| `attributes()` | `(name, &ExtraAttribute)` pairs in name order. An `ExtraAttribute` has `value: AttrValue` (`Signed`, `Unsigned`, `Float`, `Text` or `Bytes`), `stored_as: StoredAs` (class, bits, signedness, shape, text form) and `issue` (why the value is incomplete, if it is). |
| `attribute(name)` | One attribute. |
| `nodes()`, `node(path)` | Unmapped groups and datasets (`UnknownNode`): path, kind, extents (`Dims`) and element type. **Their samples are never read.** |
| `is_empty()`, `len()` | Whether anything is kept, and how much. |

An attribute larger than `MAX_ATTRIBUTE_BYTES` (64 KiB) is not kept as metadata.

## Pitfalls

- **Treating `layers_declared` as a count.** It is what the file says. A file that was not closed can declare zero. Use `layers_present()` or `layers.len()`.
- **Iterating layer ids as `1..=n`.** Ids have gaps. Iterate `layers()` or `ByLayer::iter`.
- **Sorting lasers by `key`.** Sort by `LaserKey` itself (it orders by number).
- **Reading a missing value as zero.** `None` and `Presence::NotRecorded` mean "the file does not say".
- **Calling `build()` to draw a first screen.** It reads every layer. Use `overview()` and `layer_meta()`.
- **Assuming a unit.** Check `unit_source`; many values (layer and laser times, the starting height) have no unit in any file.
- **Holding on to old metadata of a growing source.** Compare `revision()` tokens: equal tokens mean nothing was added. A file opened for reading never grows.

## Next

[Reading columns](reading-columns.md): sample columns by index or time range.

## See also

- [Identity, metadata and context](../../reference/model/identity-meta-context.md): `BuildMeta`, `BuildIdentity`, `BuildContext`, `BuildPlate`, `LayerMeta`, `LaserMeta`, `LaserLayerMeta`, `BuildOverview`, `LayerDetail`, `Presence`, `Availability`, `ByLayer`.
- [Channels, units and time](../../reference/model/channels-units-time.md): `ChannelDescriptor`, `Quantity`, `TimeValue`, `TimeAxis`.
- [Parameters and overrides](../../reference/model/params-overrides.md): `LaserParameters`, `Equation`, `ParameterValue`, and the overrides (`CorrectionOverride` among them).
- [Provenance, quality and extras](../../reference/model/provenance-quality-extra.md): `Origin`, `Origins`, `Provenance`, `QualityRecord`, `Extra`.
- Source: [meta.rs](../../../../rust/model/src/meta.rs), [identity.rs](../../../../rust/model/src/identity.rs), [overview.rs](../../../../rust/model/src/overview.rs), [context.rs](../../../../rust/model/src/context.rs), [params.rs](../../../../rust/model/src/params.rs), [provenance.rs](../../../../rust/model/src/provenance.rs), [extra.rs](../../../../rust/model/src/extra.rs).
