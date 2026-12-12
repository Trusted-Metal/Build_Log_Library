# The viewer facade: prepared layers, playback and analysis for every version (plan)

**Status:** plan, 2026-12-11. Nothing in sections 5 to 8 is built. It is for the owner's review before any code.
**Owner:** Richard O'Connell.
**Builds on:** [`raw-contract-and-conversion.md`](raw-contract-and-conversion.md) (the raw contract, and section 9 on choosing the stage), the Processing layer (`rust/processing`), [`archive.md`](archive.md) (following a growing V18 file).
**Consumers it is for:** clearbox_vision (Rust, egui/wgpu), Morphology (Node/TypeScript, web), and later RDT Core.

## 1. What this is for

- **The library is the data provider and the preprocessor.** It reads a Lossless Build Log of any version it supports (V16, V17, V18) and turns stored codes into corrected, physical, time-aligned data ready to draw or analyse. An app does not carry its own copy of that work.
- **One stable facade for viewers.** Vision and Morphology ask the same questions: open a build, get a layer as Vision shows it, play its sensors alongside it, and colour, thin and measure it. They get the same answers, from one tested implementation.
- **Fast by construction.** The facade does the work in parallel, reads each column once, and caches what it prepared. It does the same for a finished file and for one still being written.

## 2. Decisions

| # | Decision | By |
|---|---|---|
| V1 | Multithreaded preprocessing and data preparation for visualization belong in the Build Log Library, not in each app. | Owner, 2026-12-11 |
| V2 | The library normalizes stored bit data into corrected data, and provides optimized utilities for playing sensor data alongside it, for visualization and analysis. | Owner, 2026-12-11 |
| V3 | A stable facade lets apps such as Morphology and clearbox_vision read a lossless build log of V16, V17 or V18 performantly, with no version-specific code in the app. | Owner, 2026-12-11 |
| V4 | **Proposed.** Vision's assumptions (field size 400 mm when absent, the bit resolution fallback, the period rule, the shift sign by protocol, the power line) become a **named, versioned profile** (`Profile::vision()`) that the caller passes. The library still applies nothing silently: the profile is a value the caller chooses, every result says which profile and which values it used, and a caller can override any part. This amends D27-18 ("the library reports and the caller decides") from "every caller supplies every assumption" to "the caller chooses a profile". | Proposed |
| V5 | **Proposed.** Results are immutable values keyed by their request, and are cached by that key. Vision's mutable tiers (`processed`, `smoothed`, spot size), with their invalidation, become "ask for a different request". | Proposed |

## 3. What is true today

### 3a. The library (rc.15, plus `perf/v18-open-and-cache`)

- **Reading.** `open` dispatches by version to V16 (read-only), V17 and V18. `follow` and `refresh` read a growing V18 file. The read is the raw contract: codes, power in volts, state, per layer and laser.
- **Processing.** The processing module holds the stages as separate accessors:
  - `correct_xy`: Identity and BitsGrid, bit-identical to Vision
  - `laser_position`: X, Y and Z on one choice of rows
  - `convert_power`
  - `shift_channel` and `timing_offsets`
  - `spot_size` and `resolve_beam`
  - smoothing and velocity

  Each accessor is serial. A caller composes them itself and repeats Vision's assumptions to do it (about 80 lines in `lbl-read-bench`, and the tests' `vision_adapter`).
- **Caching.** The V17 engine and, with the perf branch, the V18 reader keep decoded columns within the read's budget. The default budget is 0, so a caller that doesn't set one decodes on every read.
- **Not there:** a composite "prepared layer"; any parallelism inside a call; sensor time alignment; classification, statistics or level of detail; a binding for Node.

### 3b. clearbox_vision (`dev`, 4ec860f; 142 commits ahead of `main`)

- **Its own HDF5 loader is still primary** (`crates/infrastructure/src/hdf5`, V16 and V17). The library is behind the `build-log-loader` feature, pinned to v0.1.0-rc.14. Today it supplies only:
  - positions, through `laser_position` (`infrastructure/src/cdm/correction.rs`)
  - power, through `convert_power` (`cdm/power.rs`)
  - spot size, through `spot_size` (`cdm/spot_size.rs`)

  Layers, sensors and images come from the legacy loader. Both open the file at once and contend for HDF5's global lock (`cdm.rs:161–180`).
- **It keeps its own copies** of work the library also has, or should have:
  - `tmscanfieldcorrector` (a crate)
  - `signal_smoothing` (a crate)
  - `spot_size` (a crate)
  - the timing shifter: `application/src/signal_processing/data_shifter.rs`
  - downsampling: `analysis/src/downsample.rs`
  - vector classification: `analysis/src/vector_classify.rs`
  - layer statistics and histograms: `analysis/src/statistics.rs`
  - hatch pitch: `analysis/src/measure_scan.rs`
- **Its model is columnar.** Positions and timestamps are `Vec<f64>`, power `Vec<f32>` and state `Vec<u8>`. A `Laser` carries tiers, each an `Option` filled by a use case on a worker thread: raw, then processed, then smoothed, then spot size, with invalidation of what is downstream.
- **Time.**
  - The legacy loader synthesizes each laser's timestamps as its start plus the native index times the sample period.
  - Sensors are aligned by sample index and stride, not by time (`hdf5/reader/mod.rs:720–832`).
  - Playback assumes a **fixed 10 µs a point** (`presentation/src/app/playback.rs:16`), whatever the file's period.
- **Parallelism.** Commanded and actual positions are corrected in parallel with `rayon::join` (`layer_reader.rs:668`). Statistics run per laser with rayon. The rest is serial.

### 3c. Morphology

- A TypeScript re-implementation of Vision's processing over h5wasm (`@morphology/clearbox`). Its engine then:
  - classifies segments
  - computes speeds
  - sorts for percentiles
  - builds overview paths, the replay track and a grid index
  - rasterises tiles on the server
- The first open of a layer costs about 850 ms, and the read is under 10% of that. The same layer is read and corrected 3–4 times per open.
- It is the live target ClearBox streams to.

### 3d. Measurements this plan rests on

All on local NVMe, Story 14.1.1.1 (894 layers, a median of about 237,000 samples a layer). Details are in `lbl-read-bench` and the Morphology brainstorm.

| | Median | p90 |
|---|---|---|
| Morphology, a processed layer (V17, TypeScript) | ~73 ms | |
| Library, a processed layer, today's calls (V18) | 18.5 ms | 40.6 ms |
| Library, the same with commanded, actual and power on 3 threads (V18), bit-identical | **9.8 ms** | 21.5 ms |
| Library, the same on V17 (HDF5 serializes; threads do not help) | 27–31 ms | 62–65 ms |
| Live: writer commits a layer → a follower on the same machine has it processed | 11.5 ms | 15.6 ms |
| Opening the V18 file (perf branch) | 14 ms | |
| Morphology's engine after the read (classify, speeds, percentiles, paths, track, first tiles) | ~550 ms | |

**What this says.** The read is no longer the cost. The cost is the derived work after it, done serially and more than once, in each app. That work is what moves.

## 4. Who needs what

| Need | Vision | Morphology | In the library today |
|---|---|---|---|
| Open any version, list layers and lasers, layer times | yes | yes | yes |
| X, Y (commanded and actual) corrected, shifted, in mm | yes | yes | stages, serial |
| Z in mm; spot size | yes | later | stages, serial |
| Power in W; state | yes | yes | stages |
| Per-sample time (s), from the file's period | yes (playback assumes 10 µs) | yes | `timestamps` |
| Smoothing, speed, velocity | yes | speeds | smoothing; speed not as a layer product |
| Segments (jump, hatch, contour), runs of state | yes | yes | no |
| Level of detail (stride, min/max per bucket, run-preserving) | yes (`downsample`) | yes (8,000-point paths, tiles) | no |
| Percentiles and histograms (power, speed, spot size) | yes | yes (colour scales) | no |
| Sensors and OPC UA on the laser's time axis; value at time t | yes | yes | `read_events`, no alignment |
| Camera frames by layer and phase, previews | yes | yes | `read_image`; no preview |
| Hatch pitch, layer statistics, duty cycle | yes | figures | no |
| Live: the same for each layer as it lands | later | yes | `follow`, `refresh` |

## 5. The facade (proposal)

One entry point, two levels. **Level 1** is today's raw reads and stages, unchanged and still public. **Level 2** is new: **prepared** data. The second level is built on the first and can be checked against it.

### 5a. Prepared layers

```text
let build = build_log::open(path)?;                 // or follow(path)?
let viewer = build.viewer(Profile::vision())         // the assumptions, as one value (V4)
    .with_cache_budget(512 << 20);                    // decoded columns and prepared layers
let layer = viewer.layer(n, &Prepare::default())?;  // Arc<PreparedLayer>, cached by (layer content, profile, request)
for laser in layer.lasers() {
    laser.time_s();                 // f64, from the file's period and the layer's start
    laser.commanded_xy_mm();        // shifted by the card offset; (x, y) as f32 or f64, per the request
    laser.actual_xy_mm();
    laser.z_mm();                   // when asked for
    laser.power_w();
    laser.state();
    laser.speed_mm_s();             // when asked for, from the smoothed positions
    laser.spot_size_um();           // when asked for
    laser.segments();               // runs: kind (jump, hatch, contour, other), sample range
    laser.provenance();             // profile and version, what was applied, every fallback used, the stage reached
}
```

- **`Prepare`** says what to compute: which streams, Z, smoothing parameters, speed, spot size, segments, the output precision (`f32` for drawing, `f64` for analysis), and a row selection (stride, state filter). It is a value: it compares and hashes, and it keys the cache. It replaces Vision's tiers and invalidation (V5).
- **Parallel inside the call:**
  - lasers in parallel
  - within a laser, the commanded and actual streams and the power each on their own task
  - each column decoded once, through the cache

  One pool is owned by the facade and sized by the caller, so an app with its own pool (rayon in Vision) can share it. The prototype halves V18 (18.5 → 9.8 ms).
- **Zero-copy out:** columns are `Shared<T>` slices of the prepared buffers. Vision's columnar domain can wrap them without copying; a binding hands them to JavaScript as typed arrays.
- **Parity is the contract.** For the `vision` profile the prepared layer equals Vision's own output bit for bit on the parity vectors (`vision_adapter`), and Morphology's on the V17 file (already shown for positions, layer 448).

### 5b. Playback and sensors

```text
let timeline = viewer.timeline(n)?;     // the layer's time axis: every laser's samples, sensor series, OPC UA records, frames
timeline.span();                        // start and end (s)
timeline.sample_at(laser, t);           // index of the sample at time t (binary search on time_s)
timeline.sensors_at(t);                 // each series' value at t (hold the last, or interpolate, per series kind)
timeline.series(name, t0..t1, max_points); // a window, thinned for a plot (min/max per bucket)
timeline.frames();                      // camera frames by phase, with their time where recorded
```

- **Alignment by time, not index.** V17 synchronous sensors are per sample; V17 global, V16 custom and V18 OPC UA records are timestamped. The timeline puts all of them on one axis in seconds, with the rule used for each stated.
- **Playback speed comes from the file's period** (Vision assumes 10 µs).
- `series(.., max_points)` returns a plot-ready window: min/max per bucket, so a spike is never thinned away.

### 5c. Display and analysis utilities

Pure functions over prepared columns, also reachable as `Prepare` options:

| Utility | From | Notes |
|---|---|---|
| Segments: jump, hatch, contour | Vision `vector_classify`, Morphology `classify.ts` | One rule, Vision's; parameters in the profile |
| Level of detail: stride, min/max per bucket, run-preserving thinning, a point budget per view | Vision `downsample`, Morphology `paths()` (8,000 points) | Keeps segment ends; deterministic |
| Percentiles and histograms (power, speed, spot size) | Vision `statistics`, Morphology colour scales | Selection or a histogram, not a full sort (Morphology's p90 is 543 ms today) |
| Layer statistics: timing, duty cycle, motion, power, speed, position | Vision `statistics` | Parallel per laser |
| Hatch pitch | Vision `measure_scan` | Pure geometry |
| A spatial index for hover and picking | Morphology grid index | Optional, per layer |

**What stays in the apps:** GPU buffers and shaders, tile rasterisation and colour maps, the playback cursor and UI state, the 3MF toolpath source (not a build log), mesh analysis and part segmentation (they need a mesh: section 8, item 4).

### 5d. Live

- `follow(path)` gives the same `viewer`. `refresh()` reports new layers, and the viewer can **prepare each one on arrival**, so a client asks for a warm layer.
- Each layer gets a **content key** (the V18 layer record's digest; for V16 and V17, the file's identity, since they don't grow). A consumer's own cache, such as Morphology's disk cache, keys on it and stays valid while the file grows.
- Measured: commit → prepared in 11.5 ms (median) on one machine, polling every 5 ms. No blocking wait API is needed locally; one can be added for convenience.

### 5e. Bindings

| Consumer | How it calls the facade |
|---|---|
| Vision | The crate directly. Its `BuildLoader` port gets a library implementation that returns prepared layers, and the legacy loader retires behind it. |
| Morphology | A **Node native addon** (napi-rs) over the same crate, typed arrays out, in its workers. Later, the same crate in the **central service** that receives ClearBox's members and serves prepared layers over HTTP, with Arrow IPC bodies (see the Morphology brainstorm, options A and B). |
| Others (Python, RDT Core) | Arrow IPC from the service, or a binding later. |

### 5f. Stability

- The facade's types are the semver surface. Adapters and the Processing layer's internals are not. The guard test that keeps adapters out of the facade extends to the viewer module.
- A profile carries a version, and each algorithm one (as `SPOT_SIZE_ALGORITHM_VERSION` does). A result names both, so an app's cache can key on them.
- Each stage's output is checked against Vision's on the parity vectors, in CI, for V16, V17 and V18 miniatures.

## 6. Performance targets

Local NVMe, a layer of about 237,000 samples (the median of the reference build), release build, on the development machine (14 cores, 20 threads; Windows). Recheck on the Linux target.

| | Target (median) | Basis |
|---|---|---|
| Open, V18 | ≤ 15 ms | 14 ms measured |
| A prepared layer: positions, power and state (V18) | ≤ 10 ms | 9.8 ms prototype |
| The same, plus speed, segments and percentiles | ≤ 20 ms | Morphology spends ~400 ms on these in TypeScript |
| The same on V17 | ≤ 35 ms | HDF5's lock bounds it; 27–31 ms measured for positions and power |
| A prepared layer served again (cache hit) | ≤ 0.1 ms | An `Arc` clone |
| Live: commit → prepared, same machine | ≤ 20 ms p90 | 15.6 ms measured |
| Morphology, first open of a layer, end to end | ≤ 200 ms | ~850 ms today |

## 7. Phases

| Phase | Work | Exit |
|---|---|---|
| 0 | This plan, reviewed; V4 and V5 decided; the open items answered. | Reviewed plan |
| 1 | `perf/v18-open-and-cache` merged; the facade's default cache budget decided (a viewer sets one). | Released in rc.16 |
| 2 | `Profile` and `Prepare`; `viewer.layer()` for positions, power, state and time, in parallel; provenance; parity with `vision_adapter` and with Morphology on layer 448. | Prepared layer ≤ 10 ms V18; bit-identical |
| 3 | Smoothing, speed, Z, spot size as `Prepare` options. Vision's `signal_smoothing` and `spot_size` compared with the library's, and one kept. | Vision's tier outputs equal through the facade |
| 4 | Utilities: segments, level of detail, percentiles and histograms, layer statistics, hatch pitch. | Vision's `analysis` tests pass against the library's functions |
| 5 | Timeline: time axis, sensors and OPC UA aligned, windows for plots, frames and previews. | Vision's sensor panel and Morphology's frames read through it |
| 6 | Vision migration: a library `BuildLoader`, the legacy loader behind a feature, then removed. | Vision on the library for V16, V17, V18 |
| 7 | Node addon for Morphology; then the service (with the live ingest contract). | Morphology's `ClearboxLog` replaced |

Phases 2 to 5 can overlap after phase 2's types are fixed. Phase 6 follows phase 3; phase 7 follows phase 2.

## 8. Open items for the owner

1. **V4: the profile.** Is a named, versioned `Profile::vision()` in the library the right reading of "normalizes into corrected data"? The alternative keeps every assumption with the caller, as D27-18 does now.
2. **Where Vision's crates go.** `tmscanfieldcorrector` is already vendored here. For `signal_smoothing` and `spot_size`: does the library absorb Vision's crates, or does Vision drop them for the library's? Which is the reference when they differ?
3. **Output precision.** `f32` for drawing halves memory and transfer; Vision's domain is `f64` today. Should both be offered, with `f64` as the default?
4. **Analysis beyond the layer.** Hatch pitch and statistics are in (section 5c). Part segmentation and mesh analysis need a mesh (3MF). Do they belong to the library, or to a separate analysis crate that depends on it?
5. **Who owns the thread pool.** Is a facade-owned pool, sized by the caller, acceptable to Vision, which uses rayon's global pool?
6. **Vision's `dev` → `main`.** Vision's library integration is on `dev` (pinned rc.14). Should phase 6 target `dev`?
7. **Morphology's binding.** Addon first, then the service, as section 5e says?

## 9. Risks

- **Bit parity across refactors.** Vision's and Morphology's outputs are the reference. Every stage moved needs vectors from both before Vision's copy is removed.
- **HDF5's global lock** caps parallel V16 and V17 reads. Prepared data for those versions gains from caching and from parallel arithmetic only.
- **Windows serializes reads on one file handle.** Production is Linux. On Windows dev machines, parallel gains come from decoding and arithmetic, not from I/O.
- **Memory.** A prepared layer is roughly 2–3 times its decoded columns. The cache budget must bound both, and evict prepared layers before decoded columns.
- **Scope.** The facade must not grow into a renderer. Anything that needs a GPU, a canvas or UI state stays in the apps (section 5c).
