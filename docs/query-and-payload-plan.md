# Queries and the normalized payload (plan)

**Status:** plan, 2026-12-11; revised the same day after the owner's review. Nothing in sections 5 to 9 is built. It is for the owner's review before any code.
**Owner:** Richard O'Connell.
**Builds on:**
- [`raw-contract-and-conversion.md`](raw-contract-and-conversion.md): the raw contract; section 1, "the library is a query and preprocessing engine"; section 9, choosing the stage
- the Processing layer (`rust/processing`)
- [`archive.md`](archive.md): following a growing V18 file

**Consumers:** clearbox_vision and Morphology now, RDT Core later.

## 1. What this is for

This is **not a new facade.** It refines two things the reader already has:

1. **How the reader is called.** A caller asks a **query**: which layers, lasers and quantities, which rows (filters that cut the work before it is done), which processing stage, and in which shape. The reader does only the work the query needs.
2. **What the reader returns.** A **normalized data artifact**: one stable, versioned, columnar shape for V16, V17 and V18 alike, in physical units, with what was applied recorded in it.

A viewer or an analysis tool takes that artifact and renders it or processes it further. The library does the preprocessing: corrections, conversions, the time shift, smoothing and derived quantities. **clearbox_vision becomes a renderer that imports the library**, and Morphology stops carrying its own copy of the processing. The shape is tuned for **web viewers**: small payloads, cheap to produce and to decode.

## 2. Decisions

| # | Decision | By |
|---|---|---|
| Q1 | Multithreaded preprocessing, and preparing data for visualization and analysis, belong to the library. | Owner, 2026-12-11 |
| Q2 | This refines the reader's stable output shape, and the way the reader is called, for payload optimization for web viewers. It is not a new facade. | Owner, 2026-12-11 |
| Q3 | The library handles smoothing. Smoothing is removed from Vision later; Vision becomes a renderer that imports the library. | Owner, 2026-12-11 |
| Q4 | Part segmentation and mesh analysis (Vision's crates today) belong to the library. | Owner, 2026-12-11 (to confirm the crate boundary: section 9, item 3) |
| Q5 | The caller does not size a thread pool. Parallelism is dynamic (section 7). | Owner, 2026-12-11 |
| Q6 | Vision's migration to the library is done on a new branch from Vision's `dev`. | Owner, 2026-12-11 |
| Q7 | Positions, power and derived values are **`f32`** in the artifact; **time is `f64`** seconds from the layer's start. On the wire to a browser, positions can additionally be quantized and delta-encoded (section 6). | Owner, 2026-12-11 (f32 positions, f64 time) |
| Q8 | Vision's assumptions (field size 400 mm when absent, the bit-resolution fallback, the period rule, the shift sign by protocol, the power line) become a named, versioned **profile** the query names. Every artifact records which profile it used and every fallback it applied. This amends D27-18 from "every caller supplies every assumption" to "the caller chooses a profile". | Owner, 2026-12-11 |
| Q9 | **A V18 writer records how its correction grid is to be read** (section 5a). Readers no longer guess, and no longer need the forward grid. | Owner, 2026-12-11 |

## 3. What is true today

### 3a. The library (rc.15, plus `perf/v18-open-and-cache`)

- **Reading.**
  - `open` reads V16 (read-only), V17 and V18.
  - `follow` and `refresh` read a growing V18 file.
  - Reads are per column (`ColumnRequest`), with a row selection (`ReadSelection`: stride and state filter). They return the raw contract: codes, volts, state.
- **Processing.**
  - The stages are separate, serial accessors: `correct_xy`, `laser_position`, `convert_power`, `shift_channel` with `timing_offsets`, `spot_size`, and smoothing.
  - A caller composes them and repeats Vision's assumptions to do it: about 80 lines in `lbl-read-bench`, and the tests' `vision_adapter`.
- **Caching.** Decoded columns are cached within a read's budget: V17 always, V18 with the perf branch. The default budget is 0.
- **Not there:**
  - a query spanning several quantities
  - a single normalized result
  - parallelism inside a call
  - time alignment of sensors
  - derived quantities (speed, segments, statistics)
  - level of detail
  - any web encoding

### 3b. clearbox_vision (`dev`, 4ec860f)

- **Its own HDF5 loader is still primary** for V16 and V17. The library (rc.14, the `build-log-loader` feature) supplies only:
  - positions (`laser_position`)
  - power (`convert_power`)
  - spot size

  Both open the file at once and contend for HDF5's lock (`infrastructure/src/cdm.rs:161–180`).
- **Its own copies of library work:**
  - `tmscanfieldcorrector`
  - `signal_smoothing`
  - `spot_size`
  - the timing shifter (`application/src/signal_processing/data_shifter.rs`)
  - downsampling (`analysis/src/downsample.rs`)
  - classification (`analysis/src/vector_classify.rs`)
  - statistics (`analysis/src/statistics.rs`)
  - hatch pitch (`analysis/src/measure_scan.rs`)
  - part segmentation (`crates/part_segmentation`)
  - mesh analysis (`crates/mesh_analysis`)
- **Columnar `f64`** positions and timestamps, `f32` power, `u8` state. Derived tiers (processed, smoothed, spot size) fill `Option` slots, with invalidation downstream.
- **Time.**
  - Sensors are aligned by sample index and stride, not by time (`hdf5/reader/mod.rs:720–832`).
  - Playback assumes a fixed 10 µs a point (`presentation/src/app/playback.rs:16`).
- **Parallelism.** Commanded and actual are corrected with `rayon::join`, and statistics run per laser. The rest is serial.

### 3c. Morphology

- **The engine.** `ClearboxLog.laser()` re-implements Vision's processing in TypeScript over h5wasm, and returns `Float64Array` positions and watts (`packages/clearbox/src/log.ts:58–63`). The engine then converts everything to `Float32Array`, time included: its `ScanLayer` (`scanlog.ts:44–52`). The replay track sent to the browser is `f32` positions, power and speed, with `f64` segment times (`track.ts:49–59`).
- **Cost.** The first open of a layer costs about 850 ms, and the read is under 10% of it. The same layer is read and corrected 3–4 times per open.
- **The browser** gets server-rasterised PNG tiles and the replay track.
- **Its `sectioning` package** cuts and marks part meshes (CAD prep). It is not build-log analysis.

## 4. The query

A query is a value: it compares and hashes, so it keys caches. It has five parts. **Filters are applied as early as they can be**, so work that is filtered out is never done.

| Part | What it says | Where it cuts the work |
|---|---|---|
| **Scope** | Layers (a set or a range), lasers | Which members or datasets are opened at all |
| **Quantities** | Any of: positions (commanded and actual X/Y), Z, power, state, time, speed, spot size, segments, sensor series, frames | Which columns are decoded; which stages run |
| **Rows** | A time window in the layer; a state filter (laser on, or a list of states); a stride; segment kinds (hatch, contour, jump) | A time window is a **row range** (time = start + index × period), so the rows outside it are never corrected, shifted or encoded. A V18 laser member is written as one row group today, so the window does not yet save decoding. Smaller row groups (or page indexes) would let it, at some cost in file size, to be measured. A state filter is cut after reading state and before correction. Segment kinds are cut after classification. |
| **Region and detail** | A spatial region (a box on the plate); a point budget for a view (min/max per bucket, preserving runs and segment ends) | After correction: a region keeps the runs that cross it. The budget is the last step, before the payload is built. |
| **Stage and profile** | The stage to stop at (raw, physical, corrected, shifted, smoothed); the profile (Q8) and any override; smoothing parameters | Which stages run |

Plus the **shape** (section 6): precision, time representation, encoding.

What exists already: scope, the column read, `ReadSelection` (stride, state), and the stage choice (raw-contract plan, section 9). What is new: one query over several quantities, time windows as row ranges, region and detail, the profile, and the shape.

## 5. The normalized artifact

- **One shape for every version.** Per layer, per laser, columns of equal length:
  - `x`, `y` (commanded and actual), `z`, in mm (`f32`)
  - `power` in W
  - `state`
  - `speed` in mm/s
  - `spot` in µm
  - `segment` (kind and run index)

  Plus:
  - `time` (`f64` seconds from the layer's start; Q7), with the sample period and the layer's absolute start
  - the native index of each row, when rows were filtered, so a value can always be traced back
  - sensor series on the layer's time axis
  - frames by phase

  A quantity a version doesn't store is absent, with the reason. It is never invented.
- **Provenance in the artifact.** The library version, the profile and its version, each algorithm's version, the stage reached, every fallback applied, and the query that produced it.
- **Content key.** V18: the layer record's digest. V16 and V17: the file's identity. Combined with the query's hash, it keys any cache: the library's own, or Morphology's disk cache, which then stays valid while a V18 file grows.
- **Versioned schema.** The artifact's layout carries a version. A field is added only in a minor version, and nothing is removed or changes meaning without a major one.
- **Sensors on the time axis.**
  - V17 synchronous sensors are per sample. V17 global sensors, V16 custom sensors and V18 OPC UA records are timestamped. All are put on the layer's time axis in seconds, and the rule is stated per series: hold the last value, or interpolate.
  - A series can be asked for as a window with a point budget (min/max per bucket, so a spike is never thinned away).
  - Playback speed comes from the file's period, not a fixed 10 µs.

## 5a. The correction grid's meaning is recorded (Q9)

**Why.** Vision reads a laser's grids in one of two conventions, and no file says which:

| | "Bits" convention | "Millimetre" convention |
|---|---|---|
| The forward grid (`Correction_Data`) holds | galvo commands, in codes (±~5×10⁵ at 20 bits) | displacements in mm (well under 1 mm) |
| The inverse grid's nodes | evenly over the codes, `±(2^n − 1)/2` | over the field, in mm |
| The inverse grid's values | the beam's absolute position, in mm | a displacement, in mm |
| What corrects the positions | the inverse grid: code → mm on the plate, bilinear | the forward grid, as a displacement field |

- **Vision's guess.** Vision tells them apart by the **forward** grid's largest finite value. Above 4 × the larger field size, it cannot be millimetres, so the grids are in the bits convention (`build_reader.rs`, `read_correction_data_from_3d_dataset`). The library mirrors this as `GridValueDomain::GuessLikeVision`.
- **The gap.** V18 stores only the inverse grid, so the guess cannot be made, and the profile assumes the bits convention.
- **Where the grids come from.** Both grids come from the machine configuration (the MCF's ClearBox extension, `Correction_Data` and `Inverse_Correction_Data` per optical train), which records only their shape and values. A capture seals the MCF into its archive, so the forward grid is there when the capture had an MCF. It is not read by this library, and it is absent from conversions of V17, which never carried an MCF.

**Measured.**
- Every real V17 file and V17 miniature is in the bits convention:
  - the forward grid spans ±2.7×10⁵ to ±3.8×10⁵ codes, against a threshold of 2,400
  - the inverse grid spans −220 to +220 mm
- The V16 miniature's single grid is all NaN.

**The decision.** The writer applies Vision's rule **once, while it has the forward grid**, and records the answer with the inverse grid:
- tauri applies it from the MCF it loaded
- a conversion applies it from the V17 file

What it records (names to be settled in `layouts/v18-members.md`):

| Field | Values | Notes |
|---|---|---|
| `nodes` | `galvo_codes` or `plate_mm` | what the grid's axes run over |
| `bits` | an integer | the code range of the nodes, when they are codes: `±(2^bits − 1)/2` |
| `values` | `absolute_mm` or `displacement_mm` | |
| `axes` | `file_axis_0_is_x` | |
| `decided_by` | `vision_guess` (with the forward grid's largest value and the threshold) or `supplied` | the provenance |

**Reading.**
- The model's `GridInterpretation` (today only `Unrecorded`, D24-11) gains a variant that carries this record. The V18 reader fills it.
- The profile uses it: a recorded bits convention is `GridValueDomain::Bits` with the recorded `bits`; a recorded millimetre convention is served as `NotInBitsDomain`, as today.
- A file without the record (V18 written before this, the provisional miniature) keeps today's assumption, with its note.
- V16 and V17 are unchanged: their forward grid is there, and the guess is made.

**Work** (phase 2 of this plan, before V18 is final). **Done 2026-12-12:**
1. **The library** (`feat/grid-interpretation`, `1bae85a`): the layout (`Inverse_Correction_Data/Meaning`, `layouts/v18-members.md` §3.2), `GridInterpretation::Recorded(GridMeaning)`, `GridMeaning::guess_like_vision`, `CorrectionSpec::inverse_meaning`, the V18 reader and writer, and the profile. A V17 miniature converted with its meaning reads back to its V17 positions, bit for bit.
2. **tauri's sink** (`feat/lbl-grid-meaning`, `d57476f`): it holds the forward grid that `WriteCorrectionData` brings and records the meaning.
3. **The converter**: it decides from V17's forward grid.
4. **The reference conversion was regenerated**: `DONE`. Both lasers record galvo codes of 20 bits to absolute mm, decided from forward maxima of 376,323 and 377,411 against 2,400. The query's positions equal the composed stages, bit for bit, on 100 of 100 lasers.

The `Decided_By` word for a meaning that was not guessed is `supplied` (the adapter's guard keeps layout words unique in the adapter, and "given" is common prose there).

## 6. Shape and payload size (measured)

Measured with `lbl-read-bench payload` on 100 layers of Story 14.1.1.1 (a median of 237,068 samples a layer). Each payload is one laser's commanded and actual X and Y, power, state and time, columnar.

| Shape | Bytes/sample | Raw | zstd level 1 | gzip level 6 |
|---|---|---|---|---|
| `f64` everything (as computed) | 49 | 11.08 MiB | 5.88 MiB | 5.78 MiB |
| `f32` positions, power and time | 25 | 5.65 MiB | 3.39 MiB | 3.05 MiB |
| `f32`, time implied by the index | 21 | 4.75 MiB | 2.73 MiB | 2.51 MiB |
| Positions as `i32` in 0.1 µm, delta from the previous sample; `f32` power; time implied | 21 | 4.75 MiB | **0.78 MiB** | **0.69 MiB** |

**What `f32` costs:**
- Converting a layer from `f64` takes 1.3 ms.
- It loses at most **1.0 nm** of position. One code of a 20-bit galvo over a 400 mm field is about 380 nm, so `f64` carries detail the data doesn't have.
- **Time is the exception.** As `f32` seconds from the layer's start it lost 0.24 µs on these layers. But `f32`'s step at 64 s is 7.6 µs, close to the 10 µs sample period, so a long layer would blur its samples. Time is therefore implied by the index, which is exact and costs nothing. When rows are filtered, the native index is sent (`u32`).

**What the compression costs:**
- zstd level 1 takes 7.9 ms a layer.
- gzip level 6 takes **175 ms**, too slow to run per request. It is for payloads compressed once and cached.

**The quantized, delta-encoded form** is 7.5 times smaller than compressed `f64`, because galvo motion is smooth and successive differences are small.
- 0.1 µm is about a quarter of one galvo code. The rounding (at most 0.05 µm) is far below what the data resolves.
- It needs one pass to encode on the server, and one to decode in the browser. Decoding is a running sum, cheaper than parsing.

**Decided (Q7):**
- **In memory** (Vision, Morphology's server and its add-on): `f32` positions, power and derived values; **`f64` time**, seconds from the layer's start (exact for any layer length; 8 bytes a sample, so 29 bytes a sample for the columns above); a `u32` native index when rows were filtered. `f64` positions stay available on request for analysis that wants them.
- **On the wire to a browser** (Morphology's M4): the quantized delta form for positions, compressed with zstd. Chrome and Edge (123+) and Firefox (126+) accept `zstd` as a content encoding; Safari is to be checked, with brotli or gzip on cached payloads as the fallback. Time may be sent as the period and start when rows are unfiltered.
- **Arrow IPC** for other languages: the same columns.

## 7. Parallelism (measured)

Measured with `lbl-read-bench scaling`: 100 layers read cold, on a rayon pool of N threads. The work is split into tasks: one per column decode, correction in chunks of at least 8,192 samples, one per shift. The output is identical, bit for bit, at every N.

| Threads | 1 | 2 | 4 | 6 | 8 | 12 | 16 | 20 |
|---|---|---|---|---|---|---|---|---|
| Median ms per layer | 19.9 | 12.9 | 10.0 | **7.5** | 7.5 | 7.8 | 7.7 | 8.0 |
| Speed-up | 1.00× | 1.54× | 1.99× | **2.67×** | 2.65× | 2.55× | 2.60× | 2.50× |

- **One layer stops gaining at about 6 threads.** It holds only so many independent tasks (5 decodes, 2 streams, 4 shifts), and Windows serializes reads on one handle. Past that it loses a few percent, as the owner expected. That is coordination cost, but it is small.
- **So the caller sizes nothing (Q5).**
  - The library expresses its work as tasks on **rayon's work-stealing pool**: the caller's, if the caller installs one (`ThreadPool::install`), otherwise the global pool sized to the machine.
  - Each split has a minimum grain, so a small layer isn't cut into pieces that cost more than they save.
  - Idle threads steal work, so the same code uses 2 cores or 20.
- **The cores past six serve more layers, not one layer faster.** They prepare a viewer's neighbouring layers ahead, serve several clients, and prepare live layers as they land. That is throughput, and it is untested yet.
- **V16 and V17:** HDF5's global lock serializes their reads, so they gain from parallel arithmetic only (27–31 ms measured earlier).

## 8. Who does what

| Work | Today | After |
|---|---|---|
| Reading V16, V17, V18 | Library; Vision's own loader; Morphology's h5wasm | Library |
| Correction, Z, power, time shift | Library stages; Vision copies; Morphology copy | Library, in the query |
| Smoothing, speed, velocity | Library smoothing; Vision `signal_smoothing` | Library (Q3) |
| Spot size | Library; Vision `spot_size` | Library |
| Segments (jump, hatch, contour) | Vision; Morphology | Library |
| Level of detail | Vision `downsample`; Morphology `paths()` | Library (the query's point budget) |
| Statistics, histograms, percentiles, hatch pitch | Vision; Morphology (colour scales) | Library |
| Sensor alignment, playback timing | Vision (by index, fixed 10 µs) | Library (by time, from the file) |
| Part segmentation, mesh analysis | Vision crates | Library (Q4) |
| Rendering: GPU buffers, shaders, tiles, colour maps, playback cursor, UI | Apps | Apps |

## 9. Open items for the owner

1. **Q4, the crate boundary:** part segmentation and mesh analysis need a mesh (3MF). Should they be a crate of this workspace (`build-log-analysis`, depending on the reader) rather than the reader itself? That keeps mesh dependencies out of every consumer that only reads.
2. **Smoothing's reference:** where Vision's `signal_smoothing` and the library's smoothing differ, which one is right?

## 10. Phases

| Phase | Work | Exit |
|---|---|---|
| 0 | This plan reviewed; Q7 and Q8 decided (done, 2026-12-11). | Reviewed plan |
| 1 | `fix/v18-json-doubles-exact` and `perf/v18-open-and-cache` merged; rc.16. | Released |
| 2 | The query (scope, quantities, rows with time windows, stage, profile) and the artifact for positions, power, state and time, built in parallel on rayon; provenance; content key. Parity with Vision's output and with Morphology's (layer 448 already matches). | V18 ≤ 10 ms median; V17 ≤ 35 ms; bit-identical to the stages |
| 3 | Smoothing, speed, Z and spot size in the query; one smoothing kept (section 9, item 2). | Vision's processed, smoothed and spot-size tiers equal through the query |
| 4 | Segments, region, point budget; statistics, percentiles, hatch pitch. | Vision's `analysis` tests pass on the library |
| 5 | Sensors and OPC UA on the time axis; frames and previews. | Vision's sensor panel reads through it |
| 6 | The wire shape: the quantized delta form, zstd, Arrow IPC. | A browser decodes a layer; sizes as in section 6 |
| 7 | Vision: a new branch from `dev`. A library `BuildLoader` returns artifacts; the legacy loader, the copies in section 3b, and the tiers retire. | Vision renders V16, V17, V18 from the library |
| 8 | Part segmentation and mesh analysis (section 9, item 1). | Vision's tests pass on the library's crate |

Morphology's integration runs alongside from phase 2: see Morphology's `docs/build-log-library.md` (the roadmap, M1 to M6).

## 11. Risks

- **Bit parity across the moves.** Vision's and Morphology's outputs are the references. Every stage that moves needs vectors from both before a copy is removed.
- **HDF5's global lock** caps V16 and V17. They gain from caching and from parallel arithmetic only.
- **Windows serializes reads on one handle.** Production is Linux; the scaling in section 7 was measured on Windows and should be rechecked on Linux.
- **Memory.** A filtered, `f32` artifact is about half the decoded columns. The cache budget bounds both, and evicts artifacts before decoded columns.
- **Scope.** Nothing that needs a GPU, a canvas or UI state enters the library.
