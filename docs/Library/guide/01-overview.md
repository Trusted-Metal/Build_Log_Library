# Overview

This page explains what the Build Log Library is for, names the things it works with, and states the principles that shape its API. Read it before the other guide pages: every later page uses the words defined here.

## What the library is

A laser powder bed fusion (LPBF) machine builds a part layer by layer. In each layer one or more lasers scan the powder, and the machine records what each laser did: its power, whether it was on, and where its scanner was told to be and actually was. These recordings, together with the build's calibration and context, form the **build record**, or **build log**.

The Build Log Library reads these records. It is a Rust workspace whose public entry point is the crate `build-log` (imported as `build_log`).

| Question | Answer |
|---|---|
| What is stored on disk? | An HDF5 file per build. From V18 on, the HDF5 file travels inside an `.lbl` archive together with other files (machine configuration, logs, images). |
| Which format versions exist? | V16 (an earlier writer, read-only), V17 (the current writer) and V18 (the next one, still provisional and amended in place). |
| Which versions can the library open today? | V16, V17 and V18. `build_log::supported_versions()` returns `["16", "17", "18"]`. V18 is read in part: its samples, outcome and sensor records, but not yet its correction grids or images. See [Status and roadmap](contributors/status-and-roadmap.md). |
| What does the caller get? | The build as the **Common Data Model** (CDM): plain Rust types that are the same for every version. |
| What else does it compute? | Derived values in the Processing layer: Z in millimetres, X and Y corrected with the laser's scan-field correction, positions shifted in time, the beam model and spot size. |

A consumer application opens a file with one call, [`open`](../../../rust/build-log/src/open.rs), and then works only with model types. It never names a version, a group or an attribute of the file.

## The entities

The diagram shows how the main entities relate. The glossary below defines each one.

```mermaid
flowchart TD
    Build["Build (BuildMeta)"] --> Layer["Layer (LayerId)"]
    Build --> Laser["Laser (LaserKey)"]
    Build --> Context["Context (BuildContext)"]
    Build --> Events["Event series (EventSeries)"]
    Laser --> Params["Parameters (LaserParameters)"]
    Params --> Grid["Correction grid (CorrectionGrid)"]
    Laser --> Channel["Channel (ChannelDescriptor)"]
    Layer --> LaserInLayer["Laser in a layer"]
    LaserInLayer --> Column["Samples of a channel (column)"]
    Channel --> Column
    Build --> Images["Image channels (frames per layer)"]
```

## Glossary

Names in `monospace` are types re-exported from `build_log`.

### Build data

| Term | Meaning |
|---|---|
| **Build** | One build record: its identity (`BuildIdentity`, whose `build_id` is optional), the number of layers it declares, its layer thickness, its layers, lasers, sensors, event series, quality outcome, provenance, context, origins and `extra`. The whole build is `BuildMeta`. A cheaper summary that reads no layer is `BuildOverview`. Source: [meta.rs](../../../rust/model/src/meta.rs), [overview.rs](../../../rust/model/src/overview.rs). |
| **Layer** | One layer of the build, named by the file's own id, `LayerId(u32)`. Ids can have gaps (a file can hold layers 1, 2 and 2110 only), and the number of layers a file *declares* need not be the number it *holds*. One layer's metadata is `LayerDetail`. Source: [identity.rs](../../../rust/model/src/identity.rs). |
| **Laser** | One laser of the machine, named by `LaserKey { key, number }`: `key` is the file's name for it (such as `Laser_1`) and `number` is the number it is shown with. Lasers sort by number, so laser 10 comes after laser 2. `LaserMeta` holds a laser's channels, its layers and its parameters. |
| **Channel** | One recorded stream of a laser (or a build-level sensor), described by a `ChannelDescriptor`: its key (`ChannelKey`, a path of segments), its kind (`ChannelKind`: `LaserPower`, `LaserState`, `CommandedPosition { axis }`, `ActualPosition { axis }`, `Sensor`, `Image` or `Other`), its clock class, stored type, unit and, per layer, its `Presence`. A descriptor holds no samples. Source: [channel.rs](../../../rust/model/src/channel.rs). |
| **Sample / column** | The values of one channel of one laser in one layer. They are **bulk data** and are read on request through `ColumnSource::read` as a `ColumnData` (typed by what the file stores, held in a shared `Shared<T>` buffer). Source: [column.rs](../../../rust/model/src/column.rs). |
| **Event series** | An OPC UA signal that the capture listened to: a sensor, a task (each record an interval with a start, a stop and a height) or the run state (`EventSeries`). A series is recorded in *places*: inside layers, and in a bucket that no layer owns. Its times and values are read with `ColumnSource::read_events`. V17 and V18 (in V18 every sensor is one set of columns for the whole build). Source: [events.rs](../../../rust/model/src/events.rs), [event_columns.rs](../../../rust/model/src/event_columns.rs). |
| **Image** | A camera frame of a layer, for a given phase. The build's image channels describe the phases, layers and frame format; pixels of a rectangle (`ImageRegion`) are read with `ColumnSource::read_image`. V17 only: V18 keeps its images as archive members, which are not read yet. Source: [image_regions.rs](../../../rust/model/src/image_regions.rs). |
| **Correction grid** | A laser's scan-field correction table. The laser's parameters list each grid (`CorrectionGrid`: name as the file spells it, element type, extents); the values are read whole with `ColumnSource::read_grid`. The model holds a grid as stored; the Processing layer uses a laser's BitsGrid to correct its X and Y (see **Corrected stage** below). Source: [grids.rs](../../../rust/model/src/grids.rs). |
| **Parameters** | The calibration snapshot of a laser's optical train (`LaserParameters`): scanner, galvos, scanner card, light source (with its volts-to-watts equation), optics, and the grid descriptors. Held per laser. Source: [params.rs](../../../rust/model/src/params.rs). |
| **Context** | The build as a whole beyond its identity (`BuildContext`): machine, material, starting height and build plate (`BuildPlate`), each value exactly as the file gave it. Source: [context.rs](../../../rust/model/src/context.rs). |
| **Overrides** | The caller's settings for one request (`TimingOverride`, `ZCalibrationOverride`, `CorrectionOverride`, `SpotSizeOverride`). A set value replaces the file's value; `None` leaves the file's value. The X and Y flips of `CorrectionOverride` are off unless set, because no file records them. Source: [overrides.rs](../../../rust/model/src/overrides.rs). |

### Derived values

| Term | Meaning |
|---|---|
| **Stage** | How far a laser's data has been processed (`build_log::processing::Stage`), in order: `Raw` (as stored), `Physical` (bits converted to millimetres), `Corrected` (X and Y corrected for the scan field, before any shift) and `Shifted` (moved in time by the scanner card's offsets). Z has no correction and goes from `Physical` to `Shifted`. A result names the last stage it reached. Source: [stage.rs](../../../rust/processing/src/stage.rs). |
| **Corrected stage** | X and Y converted from scanner bits to millimetres on the build plate, with the laser's correction: `Identity` (the scanner's field size, offset, rotation, bit resolutions and flips) or `BitsGrid` (through the laser's correction grid). `Grid` and `Geometric` are named but refused as not supported. A correction that cannot be made is refused with a typed reason, never replaced by another kind. See [XY correction](../reference/processing/xy-correction.md). |
| **Accessor** | A processing function that reads a laser's data from an opened build and returns derived values: `correct_xy`, `convert_z`, `laser_position` and `spot_size`. It takes the laser's recorded parameters from the build's overview and reads only the layer it is asked for. See [Position accessors](../reference/processing/position-accessors.md). |

### How values are qualified

| Term | Meaning |
|---|---|
| **Presence** | What the *file* holds for a stream: `Recorded { samples }`, `RecordedEmpty` or `NotRecorded`. "Not recorded" is never a zero and never an error. |
| **Origin / provenance** | Where a value came from, kept in a side table (`Origins`) of `Origin` values: `Defaulted`, `Overridden`, `CallerSupplied`, `Inferred`, `Reinterpreted`, `DeclaredByAdapter`, `PlaceholderDropped`, `LongestChannel`, or `NotRead` with the typed cause. `Provenance` records facts about how the file was produced, such as the OPC UA join status. Source: [provenance.rs](../../../rust/model/src/provenance.rs). |
| **Extra** | Everything a file holds that the model has no typed field for, kept verbatim with how it was stored (`Extra`, `ExtraAttribute`, `UnknownNode`). Nothing a file holds is dropped. Source: [extra.rs](../../../rust/model/src/extra.rs). |
| **Validation** | What is wrong or odd about a build, found from its metadata **without reading a sample**: a `ValidationReport` of `Finding`s, each with a code, a `Severity` (`Note`, `Warning`, `Fault`) and the item it is about. Source: [validation.rs](../../../rust/model/src/validation.rs). |
| **Availability** | What a caller can do with each layer, each laser in a layer and each channel in a layer: one of five states (`Present`, `NotRecorded`, `Degraded`, `Unreadable`, `Unsupported`), with counts per kind of item, in an `AvailabilityReport`. It is derived from presence, read failures, validation warnings and what the source can read. Source: [availability.rs](../../../rust/model/src/availability.rs). |

### How a file is opened

| Term | Meaning |
|---|---|
| **Container** | The kind of file a build lives in, `ContainerKind`: `BareHdf5` (`.h5`, `.hdf5`; V17 and earlier) or `Archive` (`.lbl`; V18 and later). Source: [capabilities.rs](../../../rust/model/src/capabilities.rs). |
| **Version key** | The version of a file, read from its version marker: a short text such as `"17"` (`VersionKey`). Keys match exactly; there is no "at least". Source: [marker.rs](../../../rust/io/src/dispatch/marker.rs). |
| **Adapter** | The code that reads one on-disk version and fills the model. Each version has one (`v16`, `v17`, `v18`), registered with its key, the place of its marker, its container kind and its capabilities. Adapters are internal: a consumer never calls one. |
| **Registry** | The map from version key to adapter (`Registry`). The production registry holds V16, V17 and V18; a test can build its own (for example with the mock version, see `build_log::testing`). Source: [registry.rs](../../../rust/io/src/dispatch/registry.rs). |
| **Capabilities** | What a version can do, per direction and feature (`Capabilities`, `Direction`, `Feature`). V17 reads samples, events, event columns, images, image regions, outcomes and correction grids; V18 reads samples, events, event columns and outcomes; V16 reads samples and correction grids. No version declares a writer yet. |
| **Source** | An opened build: a `BuildSource` (discovery: metadata, layers, lasers, channels, validation, availability) that is also a `ColumnSource` (bulk reads). Every adapter and the in-memory `InMemorySource` implement both. |
| **Version report** | `VersionReport`: the file's version (`schema_version`), the CDM version, the package version and the adapter name, from `Opened::report()`. |

### Archives

| Term | Meaning |
|---|---|
| **Archive** | An `.lbl` file: a ZIP whose members are stored uncompressed. One member is the build's HDF5 file (`build.h5`, its data at byte 4096); the others are the machine configuration, logs, images and a manifest, kept as opaque bytes. A sealed archive can take more members later (it is **appended to**) until it is **final**. See [Archives](tasks/archives.md) and the format document [docs/archive.md](../../archive.md). |
| **Expected and skipped members** | The manifest can list the members an archive should hold. Each is either expected to be present, or **skipped** with a recorded reason. A skipped member does not make the archive incomplete. |
| **Append note** | A file `<path>.append` that an append writes while it works. If an append is interrupted, the note remains, and the archive is refused as `Unsealed` until `recover_append` finishes or rolls back the append. |
| **Done** | A file whose capture may be deleted locally: the build ended `Complete`, the archive is final, every member's CRC-32 checks, every expected member is present or skipped, and the path still names the file that was checked. `Opened::check_done()` answers this with a `Done`. A bare HDF5 file is never done. |

## Core principles

These rules hold everywhere in the library. Each is stated in the source code and most are checked by tests.

1. **The model is version-neutral.** No model type names a group, dataset or attribute of any file, and the consumer holds no code that depends on a version. A new version needs a new adapter and no change in a consumer. See [lib.rs of the model](../../../rust/model/src/lib.rs).
2. **Bulk data is never part of the metadata.** A descriptor says what a column, event series, frame or grid is; its values come only from a `ColumnSource` method, for the range asked, when asked.
3. **Reads are lazy.** Opening a file reads the build's own level and the list of layers, and no layer. A layer is read when it is asked for; the whole build is read the first time something needs every layer. Discovery never reads samples. See [Data flow](03-data-flow.md).
4. **The library reports and the caller decides.** An absent value is reported as absent, with its origin; nothing is silently defaulted. Where processing needs a value the file does not hold, the caller supplies it explicitly (for example `TimingFallbacks` or `BeamAssumptions`), and the result says it was caller-supplied.
5. **No feature changes the on-disk format.** A Cargo feature adds or removes code, never what a file means or contains. See [rust/build-log/Cargo.toml](../../../rust/build-log/Cargo.toml).
6. **No machine configuration is loaded.** The library never reads a machine configuration and does not depend on the library that does. An archive may carry one as a member; the library keeps it as opaque bytes. A value the caller takes from such a configuration is passed in and marked `Origin::CallerSupplied`.

Two further rules follow from these:

- **Files are read as recorded.** A file is never upgraded or downgraded, a column's type is the stored type, and a unit is reported only if the file records one.
- **Errors are values.** One taxonomy (`Error`, `ErrorKind`) covers the whole library, and every read error says which layer, laser, channel and operation it was about. See [Errors](tasks/errors.md).

## Next

Continue with [Architecture](02-architecture.md): the crates, the layers and the features.

## See also

- [Identity, metadata and context](../reference/model/identity-meta-context.md)
- [Channels, units and time](../reference/model/channels-units-time.md)
- [Columns and selection](../reference/model/columns-selection.md)
- [Events, images and grids](../reference/model/events-images-grids.md)
- [Parameters and overrides](../reference/model/params-overrides.md)
- [Provenance, quality and extras](../reference/model/provenance-quality-extra.md)
- [Availability and validation](../reference/model/availability-validation.md)
- [Capabilities and errors](../reference/model/capabilities-errors.md)
- [XY correction](../reference/processing/xy-correction.md)
- [Position accessors](../reference/processing/position-accessors.md)
