# IO: the V18 adapter

The V18 adapter reads build logs of file version 18. A V18 build log is an **`.lbl` archive** whose HDF5 member holds the build; the images, the logs and the machine configuration are other members of the archive. This page lists what the adapter declares, how it reads each part of the file, the delta + zigzag coding of the positions, and the provisional writer that lives in the same folder.

Source: [`rust/io/src/adapters/v18`](../../../rust/io/src/adapters/v18). The file layout is described in [V18 build log: file structure](../../layouts/v18.md), which is authoritative for the format. All of this needs the facade feature `hdf5`.

**V18 is being established.** It is amended in place: there will be no V19 for changes made while it is settled. The layout below follows the fixture and the decisions of the V18 format notes as of `0.1.0-rc.11`.

## Contents

- [Reach](#reach)
- [Registration](#registration)
- [The layout](#the-layout)
- [Lasers and layers](#lasers-and-layers)
- [Samples](#samples)
- [Sensors](#sensors)
- [What is kept in `extra`](#what-is-kept-in-extra)
- [Archive members the adapter does not read](#archive-members-the-adapter-does-not-read)
- [The delta + zigzag coding](#the-delta--zigzag-coding)
- [Module `write` (provisional)](#module-write-provisional)

## Reach

A consumer opens a V18 file with the facade's `open`, like any other version, and reads it through `BuildSource`. Nothing in this folder is part of the consumer contract.

| Item | Reached as | In rustdoc |
|---|---|---|
| Reading a V18 file | `build_log::open(path)` | yes, through the facade |
| The adapter folder, all its modules | `build_log_io::adapters::v18::…` only | no: `adapters` is `#[doc(hidden)]` |
| The writer, `write` | `build_log_io::adapters::v18::write::…` only | no |
| The delta coding, `hdf5::delta` | `build_log_io::hdf5::delta::…` only | no: `hdf5` is `#[doc(hidden)]` |
| The working file a writer starts with | `build_log::io::create_working_file` | yes |

The facade re-exports neither the adapter nor the writer. `event_columns`, `events` and `walk` are private modules of the folder.

## Registration

```rust
pub const KEY: &str = "18";
pub const NAME: &str = "v18";
pub fn adapter_set() -> AdapterSet
```

The registration unit of V18, registered once in `build_production` ([`registry.rs`](../../../rust/io/src/dispatch/registry.rs)). Source: [`mod.rs`](../../../rust/io/src/adapters/v18/mod.rs).

| Part | Value |
|---|---|
| Key | `"18"` |
| Name | `"v18"` |
| Marker place | Mount `Build`, attribute `File_Version` |
| Container | `ContainerKind::Archive`. A bare HDF5 file that says 18 is refused with `WrongContainer` |
| Capabilities | Read: `Outcomes`, `Events`, `Samples`, `EventColumns` |
| Not declared | `Images`, `ImageRegions`, `CorrectionGrids`. `read_image` and `read_grid` answer `UnsupportedInVersion` |
| Reader | Provided: opens lazily (below) |
| Writer | Unsupported: `"the V18 writer arrives with IP-08"`. `resolve_for_create` answers `UnsupportedInVersion` with this reason |
| Patcher | Unsupported: `"the V18 patcher arrives with IP-11"` |

The reader reads the build's own level and lists the layers, and **no layer**. A layer is read the first time it is asked for; the whole build the first time `build()` is called.

## The layout

[`layout.rs`](../../../rust/io/src/adapters/v18/layout.rs) holds every group, dataset and attribute name of V18, as public constants, and no other file of the folder spells one. Every path is relative to the mount.

```text
/Build                                   the mount: File_Version = 18, Build_ID, …, Sample_Period, Build_Complete
  /Lasers/Laser_N                        the laser's own attributes, kept as they are
    /Corrections                         Correction_File, Inverse_Correction_Data, Power_Calibration/ (kept as they are)
    /Monitoring_Data/Layer_M             Start_Laser_Time, End_Laser_Time (microseconds)
        Actual_X Actual_Y Actual_Z Commanded_X Commanded_Y Commanded_Z
        Power  State
  /Sensors/<name>                        one group for each OPC UA signal, a flat name
    /Calibration_Data                    Output_units, … (optional)
    /Monitoring_Data                     one set of columns for the whole build, sorted by Source_Ts
        Source_Ts  Value  Layer_Id  Ts_Index
        /Layer_Index                     Label  First_Row  Last_Row  Count
```

What is different from V17:

| | V17 | V18 |
|---|---|---|
| Container | Bare HDF5 | `.lbl` archive |
| Mount | `Built_Part` | `Build` |
| Lasers and layers | A layer holds its lasers | **A laser holds its layers**: `Lasers/Laser_N/Monitoring_Data/Layer_M` |
| Channels | Datasets in groups under the laser | Datasets of the laser's layer group itself |
| Positions | `int32` | `int32`, or `uint32` in the delta coding; only the axes the machine has |
| Sample period | Per laser | One `Sample_Period` on the mount, in seconds |
| Sensors | Records under each layer | **One set of columns for the whole build**, sorted by time, with a per-record layer `Label` |
| Images | Datasets in the file | Archive members; not in the HDF5 file |
| Completeness | Per laser | `Build_Complete` on the mount (0 or 1) |

### Public constants

| Group | Constants |
|---|---|
| Marker | `MOUNT` (`"Build"`), `MARKER` (`"File_Version"`) |
| Build level | `BUILD_ID`, `DATE`, `USERNAME`, `ALLOY`, `PROJECT_ID`, `NUMBER_OF_PARTS`, `LAYER_QUANTITY`, `SAMPLE_PERIOD`, `LAYER_THICKNESS`, `LAYER_THICKNESS_UNITS`, `SOURCE_MCF_NAME`, `SOURCE_MCF_HASH`, `BUILD_COMPLETE`, `CAPTURE_SOFTWARE_NAME`, `CAPTURE_SOFTWARE_VERSION`, `CAPTURE_SOFTWARE` |
| Lists | `TYPED_ON_THE_MOUNT: [&str; 14]` (the mount's typed attributes), `READ_ON_THE_MOUNT: [&str; 2]` (`Lasers`, `Sensors`) |
| Lasers | `LASERS`, `LASER_PREFIX`, `MONITORING_DATA`, `LAYER_PREFIX`, `START_LASER_TIME`, `END_LASER_TIME`, `TYPED_ON_A_LASER: [&str; 2]`, `CORRECTIONS`, `CORRECTION_FILE`, `INVERSE_CORRECTION_DATA`, `POWER_CALIBRATION`, `DERIVATION_EQUATION_CONSTANTS` |
| Channels | `ACTUAL_X`, `ACTUAL_Y`, `ACTUAL_Z`, `COMMANDED_X`, `COMMANDED_Y`, `COMMANDED_Z`, `POWER`, `STATE`, `POSITIONS: [&str; 6]` (in the order they are written) |
| Sensors | `SENSORS`, `CALIBRATION_DATA`, `OUTPUT_UNITS`, `SENSOR_RECORDS`, `SOURCE_TS`, `VALUE`, `LAYER` (`"Layer_Id"`), `TS_INDEX`, `LAYER_INDEX`, `LABEL`, `FIRST_ROW`, `LAST_ROW`, `COUNT`, `NO_LAYER: u32` (`0`), `READ_IN_SENSOR_RECORDS: [&str; 5]`, `READ_IN_LAYER_INDEX: [&str; 4]` |

`Capture_Software_*` are not in `TYPED_ON_THE_MOUNT`: the model has no place for them yet, so they are kept in `extra`.

#### `channel_specs`

```rust
pub fn channel_specs() -> Vec<ChannelSpec>
```

The channels of a laser, in the order they are listed: `Power` (`LaserPower`, unit `V`), `State` (`LaserState`, no unit), then the six positions (`ActualPosition` and `CommandedPosition` for X, Y, Z, unit `bits`). Each spec has an empty `group`: the channel is a dataset of the laser's layer group itself.

## Lasers and layers

```mermaid
flowchart LR
    M["/Build"] --> L["Lasers"]
    L --> L1["Laser_1"]
    L1 --> MD["Monitoring_Data"]
    MD --> Y1["Layer_1: Power, State, Actual_X, …"]
    MD --> Y2["Layer_2: …"]
    L1 --> C["Corrections (kept)"]
    M --> S["Sensors"]
    S --> S1["Chamber_Oxygen_Sensor_OPCUA"]
    S1 --> R["Monitoring_Data: Source_Ts, Value, Layer_Id, Ts_Index, Layer_Index"]
```

### Module `lasers`

```rust
pub fn collector(mount: &Group) -> LaserCollector
```

The lasers of the build under `mount`, collected layer by layer by the toolkit's `LaserCollector`. The folder passes the toolkit a `LaserLayout` with `lasers_group: Some("Lasers")`, which says the lasers hold the layers, the reverse of V17. Source: [`lasers.rs`](../../../rust/io/src/adapters/v18/lasers.rs).

| Fact | V18 |
|---|---|
| Sample period | `Sample_Period` on the mount, in seconds, given to every laser as a `Quantity` with unit `s`. A file without it gives no period. |
| Time axis accuracy | `Nominal` when there is a period, `Unknown` when there is none. |
| Window | `Start_Laser_Time` and `End_Laser_Time` on the laser's layer group: the times of the laser's **first and last stored sample**, microseconds UTC on ClearBox's computer clock. They are read as written, with no unit. A laser with no stored samples in a layer has neither attribute. |
| Sample time | Every sample between the bookends is stored, so a sample's time is `Start_Laser_Time + index × Sample_Period`. |
| Completeness flag | None. A layer that was not recorded is a layer with no group. |

The window and the period give **nominal** times. They are not a segment table and not per-sample timestamps, so a column read with `ColumnRange::Time` is still `UnsupportedInVersion`. The fixture's window is the whole capture of a layer, idle time included; that older meaning is not V18's.

### Module `layers`

```rust
pub fn layer_ids(mount: &Group) -> Result<BTreeSet<LayerId>, Error>
pub fn read_layer_detail(mount: &Group, id: LayerId) -> Result<LayerDetail, Error>
pub fn read_layers(mount: &Group, build: &mut BuildMeta) -> Result<(), Error>
```

Source: [`layers.rs`](../../../rust/io/src/adapters/v18/layers.rs).

| Function | Purpose |
|---|---|
| `layer_ids` | The layers of the build: every `Layer_M` that any laser recorded. One listing of each laser's layers; no layer is opened. |
| `read_layer_detail` | One layer: its lasers, read by the toolkit from the laser groups that name it. |
| `read_layers` | Every layer with its lasers, into `build`. Two groups named for the same layer are `Corrupt`. |

- **A layer is an id, and ids may have gaps.** A group name is a layer only if it is `Layer_` followed by the id's digits with no leading zero. `Layer_00001` is not a layer; it is kept as it is.
- **Layer 0 is not a layer.** It is the label of the sensor records of before the build.
- **A layer has no times of its own** in the file yet. Its `start` and `end` stay empty rather than take one laser's window.
- A name under `Lasers` is a laser only if it is `Laser_` followed by digits. `Laser_Summary` is kept as it is.
- A build of sensors alone has no `Lasers` group and no layers.

### Module `read`

```rust
pub fn read_overview(mount: &Group, layers: Vec<LayerId>) -> Result<BuildOverview, Error>
pub fn read_build(mount: &Group) -> Result<BuildMeta, Error>
```

Source: [`read.rs`](../../../rust/io/src/adapters/v18/read.rs).

| Function | Reads |
|---|---|
| `read_overview` | The build's own level, the ids of its layers and the lasers it names. No layer. |
| `read_build` | The build's own level, every layer, laser, channel and sensor, and keeps the rest in `extra`. |

The build level gives the identity (`Build_ID`, `Date`, `Username`, `Alloy`, `Number_of_Parts`, `Project_ID`, `Source_MCF_Name`, `Source_MCF_Configuration_Hash`), `layers_declared` from `Layer_Quantity`, and `layer_thickness` with its unit. The outcome comes from `Build_Complete`:

| `Build_Complete` | `Outcome` |
|---|---|
| absent | `NotRecorded` |
| `1` | `Complete` |
| `0` | `InProgress`: a build that was never finished never reads as complete |
| any other integer | `Other(text)` |

A laser that the file declares and that holds no layer is still a laser of the build.

## Samples

### Module `columns`

```rust
pub struct V18Locator { /* private */ }
impl V18Locator {
    pub fn new(build: Arc<BuildMeta>, mount: Group) -> Self
    pub fn with_meta(meta: Arc<Meta>, mount: Group) -> Self
}
impl Locator for V18Locator
```

The locator the column engine asks. `locate` asks the shared `Meta` for the one layer the request names, then calls the toolkit's `locate` with V18's `LaserLayout`. It does not override `locate_grid`, so a grid request is `UnsupportedInVersion`. `version()` is `"18"`. Source: [`columns.rs`](../../../rust/io/src/adapters/v18/columns.rs).

A position column in the delta coding is stored as `uint32` and read as the `int32` it stands for. The engine decodes it; the caller sees `ColumnData::I32` and the cache keeps decoded blocks. See [The delta + zigzag coding](#the-delta--zigzag-coding).

A layer holds only the position channels the machine has. A machine with X and Y only has no Z dataset, and a request for a Z channel in that layer is `NotPresent`, never an empty column.

### Module `source`

```rust
pub struct V18Source { /* private */ }
impl V18Source {
    pub fn new(build: BuildMeta, mount: Group) -> Self
    pub fn open(mount: &Group) -> Result<Self, Error>
    pub fn with_meta(meta: Arc<Meta>, mount: Group) -> Self
    pub fn meta(&self) -> &Arc<Meta>
}
impl ColumnSource for V18Source
impl BuildSource for V18Source
```

The source a V18 file opens as. It wraps the toolkit's `SampleSource<V18Locator>` for metadata, samples and reports, and answers `read_events` itself from the sensors' columns. Source: [`source.rs`](../../../rust/io/src/adapters/v18/source.rs).

| Function | Purpose |
|---|---|
| `new` | A source of a build that is already whole. |
| `open` | Lists the layers once, reads the overview (the build's own level and the layer ids) through `Meta::lazy`, and reads no layer. A fault in the build level or the listing is reported here. |
| `with_meta` | A source whose locator shares `meta`. |
| `meta` | The metadata, with what has been read of it. |

When the file is opened through `open`, the dispatcher wraps the source in a `GuardedSource`, because a V18 file is always an archive. Images are archive members, so this source does not answer `read_image`.

## Sensors

The sensors are read by two private modules, [`events.rs`](../../../rust/io/src/adapters/v18/events.rs) (describing) and [`event_columns.rs`](../../../rust/io/src/adapters/v18/event_columns.rs) (reading). From V18 on every sensor is an OPC UA event log on the PLC's clock.

### Description

- **A series is a sensor's group** under `Sensors`, named for the signal. Its kind is `EventKind::Sensor` and its path is that one name. A group with no `Monitoring_Data` is not a sensor; a sensor with no records is not a series.
- **No type is declared.** `data_type` is `None` and the typed view is not offered.
- **A series is recorded in places**, as the sensor's `Layer_Index` says: one `EventPart` for each layer label, and `no_layer` for label 0. Each part's `records` is the index's `Count`. No record is read to describe a series.
- **Interrupted captures.** The writer makes `Layer_Index` when the build ends, and flushes records as they come. A sensor with records and no index has its index derived from its `Layer_Id` column: for each label, the first row, the last row and the count. Only the rows that `Layer_Id`, `Source_Ts` and `Value` all hold are counted.
- **A sensor that cannot be read is reported on the build and left out**, with an origin under `events`. The build still opens. A column of `Layer_Index` or of the records that is missing, or stored as another type than unsigned integers of the expected width, is such a fault: the reader never converts it.

### Reading a place

A request names the sensor's name as a one-part path, `EventKind::Sensor`, and a place: `EventPlace::Layer(id)` or `EventPlace::NoLayer`.

1. The layer index gives the first and last row of the place's label.
2. The labels and times of the rows between are read. **Rows between the first and the last can carry another label** (a record that arrived late), so only the rows whose label matches are kept.
3. The kept rows are put in time order, then by row. A build that ended is already sorted; an interrupted capture is in arrival order, and this makes it read alike.
4. The range is applied, then the values of the chosen rows are read.

| `ColumnRange` | V18 reads |
|---|---|
| `All` | Every record of the place. |
| `Indices(a..b)` | Records `a..b` of the place, in time order. Outside the place is `InvalidIndex`. |
| `Time { from, to }` | **Supported**: the records whose `Source_Ts` lies in `from..=to`. Both bounds must be in nanoseconds and `to` must not be before `from`, else `InvalidIndex`. |

The result has `timestamps` (`Source_Ts`, `u64` nanoseconds) and `values` as text, exactly as stored. A record with no value is the empty text. `typed` is `None`; `start` and `stop` are absent.

**The file answers.** A sensor or a place that the file does not hold is `NotPresent`, found in the file, not in the metadata. A layer index that names rows past the end of the records is `Corrupt`.

## What is kept in `extra`

Nothing the file holds is dropped. What the reader does not type is kept, untyped, in the build's `extra`:

| In the file | Why it is not typed |
|---|---|
| A laser's `Corrections` group: `Correction_File`, `Inverse_Correction_Data`, `Power_Calibration` | The correction grids and the power calibration are not read yet. |
| A laser's own attributes, and any other node in a laser's group | The model has no place for them yet. |
| What `Monitoring_Data` of a laser holds besides its layers, including a group not spelled as a layer | Not a layer. |
| A node under `Lasers` that is not a laser | Not a laser. |
| A sensor's `Calibration_Data` (for example `Output_units`) and any other node in a sensor | Not read yet. |
| What a sensor's records and `Layer_Index` hold besides the columns that are read, and attributes on those columns | Not part of the records. |
| A node under `Sensors` that is not a sensor | Not a sensor. |
| `Capture_Software`, `Capture_Software_Name`, `Capture_Software_Version`, and every other attribute or group of the mount that is not typed (the clock readings, the loss events) | The model has no place for them yet. |

The names are kept as they are. See [Provenance, quality and extras](model/provenance-quality-extra.md) for `Extra`.

## Archive members the adapter does not read

The adapter reads the HDF5 member only. The archive's other members are reached through `Opened::archive()` and the [Archive](archive.md) crate, which keeps them but does not interpret them.

| Member | What it is |
|---|---|
| `images/<camera>/layer_<NNNNN>/<phase>.png` | A camera image. Images live in the archive only; the HDF5 file has no image group. |
| `machine_configuration/machine_config.h5` | The machine configuration, found through the manifest's `machine_config` key. |
| `logs/clearbox/capture.log.gz` | This capture's log, gzipped. |
| `logs/clearbox/daemon/<build>/<file>.gz` | The daemon's OPC UA payload logs for this build, gzipped. |
| `logs/fpga/<segment>.log.gz` | FPGA debug log segments, one per segment, when enabled. |
| `extensions/<extension>/…` | Bulk data of an extension. |

The full list and the rules are in [V18 build log: file structure, section 2](../../layouts/v18.md#2-the-archive).

## The delta + zigzag coding

*(internal: `build_log_io::hdf5::delta`, `#[doc(hidden)]`)*

A column stored in this coding holds `uint32` values that stand for `int32` ones. Each value is stored as its change from the one before, zigzagged into an unsigned number. The first value of every run of `restart` values is stored on its own, so a run decodes without reading any other. HDF5's shuffle and deflate then compress the small numbers well. Source: [`delta.rs`](../../../rust/io/src/hdf5/delta.rs).

```text
positions            -43276  -43276  -43275  -43277  -43276     (run starts at the first)
changes                  -       0      +1      -2      +1
stored (zigzag)      86551       0       2       3       2
```

The dataset declares the coding itself, with two attributes:

| Attribute | Written as | Meaning |
|---|---|---|
| `h5path_encoding` | fixed ASCII of 16 | The name of the coding: `delta_zigzag`. A name stored in a string of another length is read too. |
| `h5path_delta_restart_points` | `uint64` | How many values are in a run. A positive signed integer is accepted when read. |

### Items

```rust
pub const CODING: &str = "delta_zigzag";
pub const CODING_ATTRIBUTE: &str = "h5path_encoding";
pub const RESTART_ATTRIBUTE: &str = "h5path_delta_restart_points";
pub fn encode(values: &[i32], restart: usize, out: &mut Vec<u32>) -> Result<(), Error>
pub fn decode(stored: &[u32], restart: usize, out: &mut Vec<i32>)
pub fn mark(dataset: &Dataset, restart: usize) -> Result<(), Error>
pub fn restart_of(dataset: &Dataset) -> Result<Option<usize>, Error>
pub fn read_decoded(dataset: &Dataset, rows: Range<usize>, restart: usize) -> Result<Vec<i32>, Error>
```

| Item | Purpose |
|---|---|
| `encode` | Encodes `values` in runs of `restart` and appends to `out`. A change that does not fit 32 bits is `Corrupt`; it never wraps. |
| `decode` | Decodes `stored`, which must start at the start of a run, and appends to `out`. |
| `mark` | Writes the two attributes on `dataset`. |
| `restart_of` | The run length if the dataset is coded, `None` if it has no `h5path_encoding`. |
| `read_decoded` | The rows `rows`, decoded. It reads from the start of the run that holds `rows.start` and drops the rows before it, so it returns exactly the rows asked for. |

**Errors of `restart_of`:** `UnsupportedInVersion` when the dataset names another coding (it is refused, never read as plain values); `Corrupt` when `h5path_delta_restart_points` is missing, not a single integer, or not positive. A float run length is refused, never truncated.

### How a read uses it

The column engine ([`engine.rs`](../../../rust/io/src/columns/engine.rs)) calls `restart_of` on every dataset it reads.

```mermaid
flowchart TD
    A["read_dataset"] --> B{"restart_of(dataset)"}
    B -->|"None"| C["stored type as usual"]
    B -->|"Some(run)"| D{"stored as uint32?"}
    D -->|"no"| X1["UnsupportedInVersion"]
    D -->|"yes"| E["typed as int32"]
    B -->|"unknown coding"| X1
    B -->|"bad run length"| X2["Corrupt"]
    E --> F["each block: read_decoded from the start of its run"]
    F --> G["ColumnData::I32, cached decoded"]
```

- `uint32` stored is `int32` decoded. A coded dataset of any other stored type is `UnsupportedInVersion`.
- Each block of the walk is decoded with `read_decoded`, so a block that starts inside a run reads back to the start of that run first.
- The cache keeps decoded blocks. A conversion to `F32` or `F64` is made from the decoded values.
- The toolkit's laser reader describes a coded channel as `NumericType::I32`. A coded channel not stored as `uint32` is `Corrupt`, and the channel is left out of that layer with an origin.
- A plain `int32` dataset, with no attributes, is read as it is. The coding is optional.

## Module `write` (provisional)

*(internal: `build_log_io::adapters::v18::write`, `#[doc(hidden)]`)*

> **Unregistered and provisional.** This is the adapter's own writer. The registry declares the V18 writer unsupported (`"the V18 writer arrives with IP-08"`), so `resolve_for_create` refuses V18 and nothing in the facade reaches this module. IP-08 will wrap it. Every item below can change in any release and is **not part of the stable contract**.

Source: [`write.rs`](../../../rust/io/src/adapters/v18/write.rs).

The writer writes a build as it is captured into the working file of an `.lbl` archive. `finish` returns the path of that file, which is then sealed with `archive::seal`.

```mermaid
sequenceDiagram
    participant C as Capture
    participant W as BuildWriter
    participant F as Working file
    C->>W: create(path, info, options)
    W->>F: /Build, attributes, Lasers, Sensors, Build_Complete = 0
    loop each layer
        C->>W: begin_layer(layer)
        loop as samples arrive
            C->>W: append_laser(laser, block)
            W->>F: whole chunks only
            C->>W: record(sensor record)
        end
        C->>W: discard_trailing(laser, n) (optional)
        C->>W: end_layer_windows(layer, windows)
        W->>F: last partial chunk, windows
        C->>W: flush()
    end
    C->>W: finish(complete)
    W->>F: sort sensors, Layer_Index, Layer_Quantity, Build_Complete
    W-->>C: path of the working file
```

### What it does

- **Laser data is written in whole chunks.** A laser's samples wait in memory until a chunk is full. The last partial chunk of a layer is written once, when the layer ends.
- **Position channels are delta + zigzag coded** (when `Options::encode`), with the run restarting at every chunk, then shuffled and deflated. `Power` and `State` are deflated without shuffle. Every dataset of a laser carries a Fletcher-32 checksum.
- **Only the machine's position channels are created.** `PositionChannels` says which of the six exist for each laser.
- **Each sensor is one set of columns for the whole build**, created at its first record: `Source_Ts`, `Value` (text), `Layer_Id` and `Ts_Index` (the first `Source_Ts` of each chunk). Records are appended as they arrive. At `finish`, only the sensors that received a record out of order are sorted by source time (a stable sort), and every sensor gets its `Layer_Index`.
- **A record's layer is a label, kept as given.** 0 means before the build.
- **A value is stored as text**, in one fixed form for one value (see `RecordValue`).
- **`flush` is needed for a crash to be survivable.** A file killed without one may not open; with one it opens and holds everything up to it. Call it at least once a layer.

### `BuildWriter`

```rust
pub struct BuildWriter { /* private */ }
impl BuildWriter {
    pub fn create(path: impl AsRef<Path>, info: &BuildInfo, options: Options) -> Result<Self, Error>
    pub fn begin_layer(&mut self, layer: u32) -> Result<(), Error>
    pub fn discard_trailing(&mut self, laser: u32, n: usize) -> Result<(), Error>
    pub fn append_laser(&mut self, laser: u32, block: &LaserBlock<'_>) -> Result<(), Error>
    pub fn end_layer(&mut self, layer: u32, start_us: i64, end_us: i64) -> Result<(), Error>
    pub fn end_layer_windows(&mut self, layer: u32, windows: &[LaserWindow]) -> Result<(), Error>
    pub fn declare_sensor(&mut self, name: &str, calibration: Calibration) -> Result<(), Error>
    pub fn record(&mut self, r: &SensorRecord<'_>) -> Result<(), Error>
    pub fn flush(&mut self) -> Result<(), Error>
    pub fn finish(mut self, complete: bool) -> Result<PathBuf, Error>
}
```

The writer of one build. Every refusal below is a `ValidationError` with one violation, unless it says otherwise; a failure of the binding is mapped by `from_binding`.

| Method | Purpose | Refuses |
|---|---|---|
| `create` | Creates the working file at `path` (which must not exist) with `create_working_file`, and writes the mount: the marker `18`, the build's attributes, `Capture_Software` as `"<name> v<version>"`, `Sample_Period`, `Build_Complete = 0`, each laser's group with its attributes and `Corrections`, and an empty `Sensors`. | A chunk length of 0. `UnsupportedInVersion` if libhdf5 is too old; the mapped HDF5 error if the path exists. |
| `begin_layer` | Starts a layer: makes the datasets of every laser in it. | Layer 0; a layer already open. |
| `append_laser` | Samples of one laser in the open layer, written in whole chunks as they accumulate. | No open layer; an unknown laser; a laser already trimmed in this layer; channels of different lengths; samples for a channel the laser does not have, or none for one it has. |
| `discard_trailing` | Drops the last `n` samples of one laser in the open layer, from its buffer first and then from its datasets, and **ends that laser's samples for the layer**. The samples that remain decode as they did. | No open layer; an unknown laser; a laser already trimmed; `n` larger than what the laser holds. |
| `end_layer` | Ends the open layer with the same window for every laser that stored samples. Calls `end_layer_windows`. | As `end_layer_windows`. |
| `end_layer_windows` | Ends the open layer: writes each laser's last partial chunk and its own window as `Start_Laser_Time` and `End_Laser_Time`. A laser that stored no samples needs no window. All checks run **before anything is written**. | `layer` is not the open layer; a window for a laser the build does not have; two windows for one laser; a window that ends before it starts; a laser with stored samples and no window. |
| `declare_sensor` | Gives a sensor a `Calibration_Data` group with `Output_units`, before its first record. A sensor never declared has none. | A bad sensor name; a sensor that already has records. |
| `record` | One OPC UA record, kept until a chunk of its sensor is full. The first record of a sensor creates its columns. | A bad sensor name; a value with a character that cannot be stored. |
| `flush` | Writes every sensor's partial chunk and flushes the file. A laser's partial chunk waits for the end of its layer. | |
| `finish` | Ends the build: flushes, sorts the sensors that need it, writes each `Layer_Index`, `Layer_Quantity` (the number of layers ended) and `Build_Complete` (`1` if `complete`). Returns the path of the working file. | A layer still open. |

A sensor name is one name of the group: not empty, no `/`, and not `.` or `..`.

**Sample time.** Every sample between a laser's bookends is stored, so a reader places sample `i` at `start + i × Sample_Period`. The idle run at the end of a layer is only known to be trailing when the layer ends: write samples as they come, then call `discard_trailing`, then give the window of the samples that remain.

### `BuildInfo`

```rust
#[derive(Debug, Clone, Default)]
pub struct BuildInfo {
    pub build_id: String,
    pub date: String,
    pub username: String,
    pub alloy: String,
    pub project_id: String,
    pub number_of_parts: i32,
    pub layer_thickness: f32,
    pub layer_thickness_units: String,
    pub source_mcf_name: String,
    pub source_mcf_hash: String,
    pub software_name: String,
    pub software_version: String,
    pub sample_period_s: f64,
    pub lasers: Vec<LaserInfo>,
}
```

What a build says about itself, written once by `create`. `sample_period_s` is the sample period of every laser, in seconds.

### `LaserInfo` and `PositionChannels`

```rust
#[derive(Debug, Clone)]
pub struct LaserInfo {
    pub number: u32,
    pub channels: PositionChannels,
    pub attributes: Vec<(String, Attr)>,
    pub corrections: Option<CorrectionSet>,
}
impl LaserInfo {
    pub fn new(number: u32, channels: PositionChannels) -> Self
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionChannels {
    pub actual: [bool; 3],
    pub commanded: [bool; 3],
}
impl PositionChannels {
    pub const XY: PositionChannels = PositionChannels {
        actual: [true, true, false],
        commanded: [true, true, false],
    };
    pub const XYZ: PositionChannels = PositionChannels {
        actual: [true; 3],
        commanded: [true; 3],
    };
    pub fn has(&self, k: usize) -> bool
}
```

`LaserInfo` is one laser: its number, its position channels, its own attributes (written as they are) and its corrections. `LaserInfo::new` gives no attributes and no corrections.

`PositionChannels` says which position channels a laser has, in dataset order: actual X, Y, Z, then commanded X, Y, Z. `XY` is a scanner with an f-theta lens and no Z axis; `XYZ` has all six. `has(k)` is true for channel `k` (0 to 2 actual, 3 to 5 commanded). The caller decides from the scanner configuration; the library does not read the machine configuration.

### `CorrectionSet`, `PowerCalibration` and `Attr`

```rust
#[derive(Debug, Clone, Default)]
pub struct CorrectionSet {
    pub file: Vec<u8>,
    pub file_attributes: Vec<(String, Attr)>,
    pub inverse: Vec<f64>,
    pub inverse_shape: [usize; 3],
    pub power: Option<PowerCalibration>,
}

#[derive(Debug, Clone, Default)]
pub struct PowerCalibration {
    pub attributes: Vec<(String, Attr)>,
    pub constants: Vec<(String, f64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Attr {
    Int(i32),
    Float(f64),
    Text(String),
}
```

What a laser was calibrated with, written under its `Corrections`: the correction file byte for byte as `Correction_File` (`uint8`) with its attributes, the inverse grid as `Inverse_Correction_Data` (`float64` of `inverse_shape`, row-major; not written when empty), and the power calibration as `Power_Calibration` with its attributes and a compound `Derivation_Equation_Constants` of name and value. An `inverse` that does not fill `inverse_shape`, or a constant name that is not ASCII of 64 bytes or fewer, is refused.

`Attr` is an attribute the caller names and the writer writes as it is: `Int` as `int32`, `Float` as `float64`, `Text` as variable-length UTF-8.

### `Options`

```rust
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub laser_chunk: usize,
    pub sensor_chunk: usize,
    pub gzip: u8,
    pub encode: bool,
}
```

| Field | Default | Meaning |
|---|---|---|
| `laser_chunk` | `10_000` | Samples in a chunk of a laser's channel, and the run length of the delta coding. |
| `sensor_chunk` | `4_096` | Records in a chunk of a sensor's columns. |
| `gzip` | `3` | The deflate level. `0` writes no deflate. |
| `encode` | `true` | Write the position channels in the delta coding. With `false` they are plain `int32`. |

### `LaserBlock` and `LaserWindow`

```rust
#[derive(Debug, Clone, Copy)]
pub struct LaserBlock<'a> {
    pub positions: [Option<&'a [i32]>; 6],
    pub power: &'a [f32],
    pub state: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaserWindow {
    pub laser: u32,
    pub start_us: i64,
    pub end_us: i64,
}
```

`LaserBlock` is some samples of one laser in one layer, all of one length. `positions` is actual X, Y, Z, then commanded X, Y, Z, `Some` for exactly the channels the laser has. `LaserWindow` is one laser's window in one layer: the times of its first and last stored sample, microseconds UTC on ClearBox's computer clock.

### `SensorRecord`, `RecordValue` and `Calibration`

```rust
#[derive(Debug, Clone, Copy)]
pub struct SensorRecord<'a> {
    pub sensor: &'a str,
    pub layer: u32,
    pub source_ts_ns: u64,
    pub value: RecordValue<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecordValue<'a> {
    Null,
    F64(f64),
    I64(i64),
    Bool(bool),
    Str(&'a str),
    Bytes(&'a [u8]),
}

#[derive(Debug, Clone, Default)]
pub struct Calibration {
    pub output_units: String,
}
```

`SensorRecord` is one OPC UA record: the sensor's name, the layer label (0 for before the build), the source time in nanoseconds and the value. `Calibration` is what `declare_sensor` writes.

The text stored for a `RecordValue` is fixed, because the live feed's digest covers the same text:

| Value | Stored text |
|---|---|
| `Null` | empty |
| `Bool(true)`, `Bool(false)` | `True`, `False` |
| `I64` | decimal |
| `F64` | `NaN`, `inf`, `-inf`, `-0`, or the shortest decimal that reads back as the same number, with no exponent (`1e21` is `1000000000000000000000`) |
| `Str` | itself |
| `Bytes` | lowercase hexadecimal |

## See also

- [V18 build log: file structure](../../layouts/v18.md): the authoritative description of the format.
- [IO](io.md): the crate's public surface and the other internal modules.
- [IO internals](../guide/contributors/io-internals.md) and [Adding a version](../guide/contributors/adding-a-version.md).
- [Archive](archive.md): sealing the working file, and the archive's members.
- [Opening a build](../guide/tasks/opening-a-build.md) and [Events, images and grids](../guide/tasks/events-images-grids.md).
