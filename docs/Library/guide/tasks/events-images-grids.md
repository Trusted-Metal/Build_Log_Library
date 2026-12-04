# Events, images and grids

This page shows how to read the three kinds of bulk data that are not laser sample columns: the OPC UA event series of a build, regions of its camera frames, and the correction grids of its lasers.

## The idea

All three follow the same pattern as sample columns:

1. **The metadata describes it.** You find what exists, and where, without reading any bulk data.
2. **One method reads it**, with a request and a `ReadContext` (cancel token and progress sink, see [Reading columns](reading-columns.md)).
3. **The values come back as stored.** Nothing is converted, scaled, repaired or interpolated.

| Data | Described in | Request | Read with | Result | Capability |
|---|---|---|---|---|---|
| OPC UA events | `BuildMeta::events` (`EventSeries`) | `EventRequest` | `read_events` | `EventColumns` | `Feature::EventColumns` |
| Camera frames | `BuildMeta::sensors` (image channels) | `ImageRequest` | `read_image` | `ImageData` | `Feature::ImageRegions` |
| Correction grids | `LaserParameters::grids` (`CorrectionGrid`) | `GridRequest` | `read_grid` | `GridData` | `Feature::CorrectionGrids` |

The three read methods are on `ColumnSource`, so you call them on the source from `Opened::source()`. A source that does not hold a kind of data answers `UnsupportedInVersion`. Ask `Opened::capabilities()` first:

| Version | `EventColumns` | `ImageRegions` | `CorrectionGrids` |
|---|---|---|---|
| `16` | no | no | yes |
| `17` | yes | yes | yes |
| `18` | yes | no | no |

V18 declares `Events` and `EventColumns`, and not `Images`, `ImageRegions` or `CorrectionGrids`. Its camera images are members of the `.lbl` archive, not data of the HDF5 file, so they are reached through `Opened::archive()` (see [Archives](archives.md)). Its correction grids are kept in `extra` and not read yet.

```mermaid
flowchart LR
    M["Metadata: build() or layer_meta()"] --> R1["EventRequest"] --> E["read_events"] --> EC["EventColumns"]
    M --> R2["ImageRequest"] --> I["read_image"] --> ID["ImageData"]
    M --> R3["GridRequest"] --> G["read_grid"] --> GD["GridData"]
```

## OPC UA events

### What a series is

An `EventSeries` is one signal the capture listened to. `BuildMeta::events` lists them, in kind and path order.

| Field | Meaning |
|---|---|
| `kind` | `EventKind::Sensor` (a value when it changed), `Task` (a command and its state; each record has a start, a stop and a height), `Run` (the run state), or `Other(name)`. `name()` gives the kind as a word. |
| `path` | The name the server gave the signal, in parts, from the outermost. With `kind`, it is the key of the series. |
| `data_type` | `Some(EventDataType::Double)`, `Some(Boolean)`, `Some(Other(text))`, or `None` when the series declares none. |
| `interval` | Whether each record has a start and a stop. |
| `layers` | `ByLayer<EventPart>`: where it was recorded inside layers. |
| `no_layer` | `Option<EventPart>`: the bucket that no layer owns (before the build, between layers, after it). |

An `EventPart` has `records` (how many records in that place), `height` (a task's, if given) and `origins`. `EventSeries::records()` sums every place. Nothing is read to describe a series.

### Reading a place

A request names one series and one **place**: `EventPlace::Layer(id)` or `EventPlace::NoLayer`.

```rust
use build_log::{BuildSource, Error, EventPlace, EventRequest, ReadContext, TypedValues};

fn print_series(source: &dyn BuildSource) -> Result<(), Error> {
    let build = source.build()?;
    for series in &build.events {
        for (layer, part) in series.layers.iter() {
            let request = EventRequest::new(series.kind.clone(), series.path.clone(), EventPlace::Layer(layer));
            let columns = source.read_events(&request, &ReadContext::new())?;
            assert_eq!(columns.len() as u64, part.records);

            if let Some(TypedValues::Doubles { values, valid }) = &columns.typed {
                for ((t, v), ok) in columns.timestamps.as_slice().iter()
                    .zip(values.as_slice()).zip(valid.as_slice())
                {
                    if *ok { println!("{t} ns: {v}"); }
                }
            }
            if !columns.is_aligned() {
                eprintln!("{} records have no value", columns.values_missing());
            }
        }
    }
    Ok(())
}
```

`with_range(ColumnRange::Indices(a..b))` reads only records `a..b`. V17 does not support a time range for events; V18 does (see below).

### V18 sensor records

In V18 every sensor is an OPC UA event log, and each sensor's records are **one set of columns for the whole build**, sorted by source time, with a layer label on each record. The library hides that layout behind the same request, with these differences:

| | V17 | V18 |
|---|---|---|
| Series | Kinds `Sensor`, `Task`, `Run`, … | Always `EventKind::Sensor`; the path is the sensor's one name |
| `data_type` | Declared by the file | `None`: no type is declared, so `typed` is always `None` |
| Places | Where the series was recorded | One `Layer(id)` for each layer label, and `NoLayer` for label 0 (before the build) |
| `records` of a place | As the file describes the place | The sensor's layer index's `Count`; no record is read |
| `ColumnRange::Time { from, to }` | `UnsupportedInVersion` | **Supported**: the records whose source time is in `from..=to`. Both bounds must be in nanoseconds and `to` not before `from`, else `InvalidIndex` |
| A place the file does not have | `NotPresent` from the metadata | `NotPresent` from the file |

- **The place is the records that carry the layer's label.** A record that arrived late can sit among another layer's rows; the library keeps only the rows whose label matches.
- **Records come back in time order**, then by row. An index range counts in that order.
- **Values are text, as stored.** A record that had no value is the empty text; `values` is always present.
- **Layer index or labels.** A sensor of a build that ended has a layer index that says where each label's rows are. A capture that was interrupted leaves records and no index; the library then derives the places from the records' labels, and the records read the same way.
- **A label that is not a layer of the build** (no laser recorded that layer) is still a place of the series. Layer 0 is never a layer.
- **A sensor that cannot be read** (a column missing, or stored as a type that would have to be converted) is reported on the build and left out; the build still opens.

```rust
use build_log::{ColumnRange, EventKind, EventPlace, EventRequest, ReadContext, TimeValue};

let request = EventRequest::new(EventKind::Sensor, vec!["Chamber_Oxygen_Sensor_OPCUA".into()], EventPlace::Layer(layer))
    .with_range(ColumnRange::Time {
        from: TimeValue::from_file(from_ns, Some("ns")),
        to: TimeValue::from_file(to_ns, Some("ns")),
    });
let columns = source.read_events(&request, &ReadContext::new())?;
```

### The result: `EventColumns`

| Field | Meaning |
|---|---|
| `timestamps` | `Shared<u64>`: the source time of each record, in nanoseconds since the epoch, as stored. Always there. |
| `values` | `Option<Shared<String>>`: the values **as stored, as text**. `None` for a place with no values column (a task). |
| `typed` | `Option<TypedValues>`: a typed view of `values`, when the series declares `Double` or `Boolean`. |
| `start`, `stop` | `Option<Shared<u64>>`: a task's interval, in nanoseconds. |

| Method | Purpose |
|---|---|
| `len()`, `is_empty()` | The number of records (the length of `timestamps`). |
| `values_missing()` | How many records have no value because the values column ends early. `0` when there is no values column at all. |
| `is_aligned()` | Whether every present column is as long as the timestamps. |
| `range(r)` | Records `r`, sharing the buffers. |

**A short column is reported, never padded.** A writer can store fewer values than timestamps. The values that exist are the first ones, and `values_missing()` tells you how many are absent.

### `TypedValues`

| Variant | Parses |
|---|---|
| `Doubles { values, valid }` | Each text as a Rust decimal: `0.013`, `-1e3`, `inf` and `NaN` parse; an empty text, a text with a space, or a word do not. |
| `Booleans { values, valid }` | `True`, `False`, `true`, `false`. Nothing else (not `1`, not `yes`). |

**`valid[i]` says whether record `i` parsed.** Where it did not, `values[i]` is meaningless: `NaN` for a number and `false` for a flag. It is never a zero, and must not be used as a reading. `TypedValues::of(&declared, &texts)` builds the view yourself; `len()`, `valid()` and `slice()` are also available.

Nothing here puts an event on a laser's sample grid. That is processing, not reading.

### Errors

Every error carries the layer (for a layer place), the series as a channel (its kind, then its path) and the operation `read_events`.

| `ErrorKind` | When |
|---|---|
| `NotPresent` | The metadata has no such series, or not in that place. The file is not touched. In V18 the file answers: the sensor, or the place's label, is not in it. |
| `Corrupt` | The metadata says the series is recorded there and the file does not hold it; in V18, a layer index that names rows the sensor does not have. |
| `InvalidIndex` | The index range is outside the records; in V18, a time range not in nanoseconds or that ends before it starts. |
| `UnsupportedInVersion` | A time range on V17; or a source with no event columns. |
| `Cancelled` | The token fired. |

## Camera images

### Finding the frames

Each image phase (for example before and after the exposure) is a **build-level channel** in `BuildMeta::sensors`, with `kind == ChannelKind::Image` and `dtype == ChannelDType::Image(format)`. The `ImageFormat` gives `rows`, `columns` and the `pixel` type; the channel's `presence` says which layers have a frame. The channel's key is the phase's name.

### Reading a region

```rust
use build_log::{ChannelDType, ChannelKind, ImageRegion, ImageRequest, ReadContext};

let build = source.build()?;
for channel in build.sensors.iter().filter(|c| c.kind == ChannelKind::Image) {
    let ChannelDType::Image(format) = &channel.dtype else { continue };
    for (layer, _) in channel.presence.iter() {
        // the top-left 64 x 64 pixels, clipped to the frame
        let region = ImageRegion::new(0..format.rows.min(64), 0..format.columns.min(64));
        let request = ImageRequest::new(layer, channel.key.clone()).with_region(region);
        let image = source.read_image(&request, &ReadContext::new())?;
        println!("{} x {} pixels", image.rows(), image.columns());
    }
}
```

Without `with_region`, the request reads the whole frame.

### Regions and pixels

- **A region is rows then columns**, each a `Range<u64>` with the end excluded, counted from the **top left of the frame as the file stores it**. Rows are the dataset's first dimension, columns its second. A region of a frame that is not square is not the region of its transpose.
- A region with no rows or no columns is empty, and is not an error.
- `ImageRegion` has `new(rows, columns)`, `whole(rows, columns)`, `row_count()`, `column_count()`, `pixels()`, `is_inside(rows, columns)` and `contains(&other)`.

`ImageData` has `region` (what the pixels cover) and `pixels: ColumnData`: **row-major** (the region's rows, and the columns of each), **in the type the file stores**. Nothing is converted, scaled or registered to the plate. `rows()`, `columns()` and `crop(&region)` (a copy of a sub-region) help you work with it. `ImageData::new(region, pixels)` checks that the pixel count matches. There is no pyramid and no downsampling, and frames are not cached.

### Errors

Every error carries the layer, the phase as a channel and the operation `read_image`.

| `ErrorKind` | When |
|---|---|
| `NotPresent` | The build has no such channel, it is not an image, or the layer has no frame of it. |
| `Corrupt` | The metadata says a frame is recorded and the file does not hold it. |
| `InvalidIndex` | The region is outside the frame; the message gives the frame's dimensions. |
| `UnsupportedInVersion` | A source with no image regions (V16, V18). |
| `Cancelled` | The token fired. |

## Correction grids

### What the metadata says

A laser's `LaserParameters::grids` lists its grids, in the order the file names them. Each `CorrectionGrid` has:

| Field | Meaning |
|---|---|
| `name` | The name the file spells. It is also the key of a request. |
| `role` | `Some(GridRole::Forward)`, `Some(GridRole::Inverse)`, or `None` when the name says neither. |
| `stored_as` | The `NumericType` the values are stored and returned in. |
| `extents` | `Dims`, in the order the file stores them. |
| `interpretation` | `GridInterpretation::Unrecorded`: no file states the grid's domain (bits or millimetres) or the order of its axes. |

`len()` is the product of the extents; `is_empty()` is true for an extent of zero.

The two versions store different shapes, and the descriptor does not choose between them: V17 has two grids (forward and inverse), each `F64` of 257 × 257 × 2; V16's single grid is `I32` of 2 × 257 × 257.

### Reading a grid

```rust
use build_log::{GridRequest, ReadContext};

let build = source.build()?;
for laser in build.lasers() {
    let Some(params) = &laser.parameters else { continue };
    for grid in &params.grids {
        let data = source.read_grid(&GridRequest::new(laser.key.clone(), grid.name.clone()), &ReadContext::new())?;
        let nan = data.values.as_f64().map_or(0, |v| v.iter().filter(|x| x.is_nan()).count());
        println!("laser {} {}: {:?}, {} values, {nan} NaN", laser.key, grid.name, data.extents.as_slice(), data.len());
    }
}
```

`GridData` has `extents` and `values: ColumnData`, **row-major in the stored extents, the last index running fastest**, in the stored type. A grid is read whole (about a megabyte): there is no range, and it is not cached. `GridData::new(extents, values)` checks that the count matches.

**The library does not interpret a grid.** A value that is not a number comes back as it is: most of a V17 grid is `NaN` (the area outside the calibrated field), and that is what the file holds. Which way the axes run, and the units, are for your corrector to decide.

### Errors

Every error carries the laser, the grid name as a channel and the operation `read_grid`.

| `ErrorKind` | When |
|---|---|
| `NotPresent` | The source has no such laser or grid. |
| `UnsupportedInVersion` | A source with no grids (V18). |
| `Cancelled` | The token fired. |

## Your own sources

`InMemorySource` holds all three for tests or non-file data: `insert_events(kind, path, place, columns)`, `insert_image(layer, channel, whole_frame)` (regions are cropped from it) and `insert_grid(laser, name, data)`. A source of your own that implements `ColumnSource` gets the `UnsupportedInVersion` defaults until it overrides `read_events`, `read_image` or `read_grid`.

## Pitfalls

- **Reading a typed value without its `valid` flag.** An invalid number is `NaN` and an invalid flag is `false`; neither is a reading.
- **Padding event columns yourself.** Use `values_missing()` and `is_aligned()`, and treat the missing records as having no value.
- **Asking for V17 events by time.** Use index ranges. V18 events accept a time range in nanoseconds.
- **Expecting a typed view of V18 values.** V18 declares no type; parse the text yourself, and treat the empty text as no value.
- **Looking for V18 images in the HDF5 file.** They are archive members.
- **Swapping rows and columns.** Rows are the first stored dimension.
- **Assuming grid axes or units.** The library states none; `interpretation` is `Unrecorded`.
- **Replacing `NaN` in a grid.** It is what the file holds; the corrector decides.

## Next

[Availability and validation](availability-validation.md): what is usable and what is wrong in a build.

## See also

- [Events, images and grids reference](../../reference/model/events-images-grids.md): `EventSeries`, `EventKind`, `EventRequest`, `EventPlace`, `EventColumns`, `TypedValues`, `ImageRequest`, `ImageRegion`, `ImageData`, `CorrectionGrid`, `GridRole`, `GridInterpretation`, `GridRequest`, `GridData`.
- [Parameters and overrides](../../reference/model/params-overrides.md): `LaserParameters::grids`.
- [Channels, units and time](../../reference/model/channels-units-time.md): `ChannelDescriptor`, `ImageFormat`, `NumericType`.
- [IO: the V18 adapter](../../reference/io-v18.md#sensors): how V18 sensors are stored and read.
- Source: [events.rs](../../../../rust/model/src/events.rs), [event_columns.rs](../../../../rust/model/src/event_columns.rs), [image_regions.rs](../../../../rust/model/src/image_regions.rs), [grids.rs](../../../../rust/model/src/grids.rs).
