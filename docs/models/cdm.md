# The Common Data Model

What the Model crate (`rust/model`, package `build-log-model`) holds, where each concept lives, and the rules for changing it. It replaces `derivation.md`, which mapped one V18 reference file to the pre-cleanup types; those types are gone (see **Changes** below).

**What the CDM is.** Plain Rust types for a build, its layers, lasers and channels, and the *requests* that reach their samples. It is **version-neutral**: the adapter of each file version fills it, and no type names a group, dataset or attribute of any file. It has **no HDF5** and builds for `wasm32`. It holds what a file *says*, as recorded: a value the file spells in its own way keeps that spelling, and where a value needs a note (a placeholder dropped, a channel not read) the note is an **origin** on a side table, not a change to the value.

**Bulk data is never in a metadata type.** Samples, event values, images and correction grids are reached through a column accessor (`ColumnSource` and the requests in `column`, `event_columns`, `image_regions`, `grids` and `selection`), so a build of 89 GB is never held whole.

## The modules

Every file of `rust/model/src` is a module of this table, and every public type is re-exported from the crate root (and from the `build-log` facade), so a consumer never names a module.

| Module | Holds | Main types |
|---|---|---|
| `identity` | The keys of layers, lasers and channels, and what "not there" means | `LayerId`, `LaserKey`, `ChannelKey`, `ByLayer`, `Presence`, `Availability` |
| `meta` | The build, its layers, its lasers, and each laser in each layer | `BuildIdentity`, `BuildMeta`, `LayerMeta`, `LaserMeta`, `LaserLayerMeta` |
| `context` | The build as a whole beyond its identity: the machine, the material, the starting height and the build plate | `BuildContext`, `BuildPlate` |
| `channel` | What a channel is: kind, clock class, data type, unit, captured width | `ChannelDescriptor`, `ChannelKind`, `ChannelDType`, `NumericType`, `ClockClass` |
| `time` | A time exactly as a file gave it, and the time axis with its accuracy | `TimeValue`, `TimeAxis`, `TimeWindow`, `Segment`, `Instant` |
| `units` | A number with its unit, the unit vocabulary and the as-written spelling | `Quantity`, `Unit`, `Dimension`, `UnitSource`, `parse_embedded` |
| `params` | The parameter snapshot: per-laser, per-optical-train values, equations as a kind plus named constants | `LaserParameters`, `OpticalTrainParameters`, `ScannerParameters`, `Equation`, `ParameterValue` |
| `overrides` | What the user set for a request: the timing offsets, the Z calibration and the spot-size beam, as immutable value objects that are hashable by their bits and listable by name (IP-27 phase 27D) | `TimingOverride`, `ZCalibrationOverride`, `SpotSizeOverride` |
| `quality` | The outcome of a build, with "none available" expressible | `Outcome`, `QualityRecord` |
| `provenance` | Where a value came from: the side table of origins and the build's provenance | `Origin`, `Origins`, `NotReadCause`, `Provenance`, `JoinStatus` |
| `events` | OPC UA event series, described (their records are columns) | `EventSeries`, `EventKind`, `EventDataType`, `EventPart` |
| `event_columns` | The times and values of one place of one series | `EventRequest`, `EventPlace`, `EventColumns`, `TypedValues` |
| `image_regions` | A rectangle of a camera frame and the pixels that come back | `ImageRequest`, `ImageRegion`, `ImageData` |
| `grids` | A laser's correction grid: the descriptor in its parameters (name, which grid the name says it is, stored type, extents, that the meaning is unrecorded) and its values, whole and as stored (IP-24 phase 24B) | `CorrectionGrid`, `GridRole`, `GridInterpretation`, `GridRequest`, `GridData` |
| `column` | Column access: requests, typed shared results, cancellation and progress, the traits a reader implements | `ColumnSource`, `BuildSource`, `ColumnRequest`, `ColumnData`, `CancelToken`, `InMemorySource` |
| `selection` | Which samples of a laser a read keeps: a stride on the native grid, then a filter on the strided rows by the laser's state, with the native index of each kept sample (IP-27 phase 27C) | `ReadSelection`, `StateRows`, `NativeIndex`, `SelectedColumn`, `LaserRows`, `select_rows`, and the provided `BuildSource::read_selected`, `laser_rows` and `read_rows` |
| `raw` | What a version holds of one laser in one layer **as captured**, in one shape for every version: the scanner's axes (X, Y, Z, Focus, only those recorded) with an actual and a commanded stream each (positions widened to `i32`, each with the width it was captured in) and the axis's smoothing, the power in volts and the state, the window and the period. `BuildSource::read_raw_laser` provides it for every source from the channel descriptors, by kind and not by name; a writer builds the same types. |
| `availability` | What a consumer can do with each layer, laser and channel | `AvailabilityReport`, `Item`, `AvailabilityCounts`, `availability_of` |
| `validation` | What is wrong or odd about a build, found without reading a sample | `ValidationReport`, `Finding`, `FindingCode`, `Severity`, `validate_build` |
| `extra` | Unknown attributes and groups, kept so they round-trip verbatim | `Extra`, `ExtraAttribute`, `AttrValue`, `UnknownNode` |
| `capabilities` | What a file version can do, and which versions are in play, and which kind of file a version lives in | `Capabilities`, `Feature`, `Direction`, `ContainerKind`, `VersionReport`, `CDM_VERSION` |
| `error` | The error taxonomy: kinds, classes, locations and violations | `Error`, `ErrorKind`, `ErrorClass`, `Location`, `Violation` |
| `json` | Canonical metadata JSON and the JSON Schema export (reserved; nothing in it yet) | |

## The rules the guards keep

`rust/model/tests/policy_guards.rs` reads the source of every module and fails the build when one of these breaks.

1. Every enum is `#[non_exhaustive]`, or says `// closed: <reason>`.
2. Every public struct says who builds it (`// constructed-by: producer`, `library` or `caller-options`). A producer's struct is plain, so a new field is a compile error that makes the producer decide; a library's or a caller's is `#[non_exhaustive]` and has `Default` or `new`.
3. No metadata struct holds bulk data: no `Vec`, boxed or shared slice or reference to a slice of numbers, unless the type says `// bulk-container: <reason>`.
4. An enum for an open domain says `// open-domain: <reason>` and has an `Other(…)` variant that carries what it could not name.
5. No HDF5 path or group name appears in the Model.
6. Every source file is a module of the table above, and the pre-cleanup types do not come back (`old_vec_bearing_types_are_gone`).

## Changing the CDM (the evolution checklist)

Before a change to a type, answer these in the change itself.

1. **Optional or required?** A new optional field is safe. A new required field only if every existing adapter can supply a default.
2. **New concept or replacement?** For every added field, decide whether it is a new, orthogonal concept or a replacement of one the model already has. **If it is a replacement, the old field is removed in the same change**, so a consumer reading only the old one never silently gets empty data.
3. **Removing or renaming** a field is a breaking change: it needs a review of the consumers and an entry under **Changes** below (the CDM is 0.x, so a break is allowed, and each one is listed).
4. **Where does it come from?** Name the home of the field in each file version that carries it, or say why a version does not; a field no version supplies and no consumer asks for is not added.
5. **Does it have a guard?** A new module is added to the table and to the guards' list of modules; a new enum or struct carries the markers of the rules above.
6. **Is it checked independently?** The expectation files of the miniatures, and the conformance checks that read them, are extended first; then the adapter.
7. **Is it re-exported?** From the crate root, and so from the facade.

## Changes

| When | Change | Why |
|---|---|---|
| 2026-12-10 (raw contract, phase 1) | **Added the `raw` module** and the provided method `BuildSource::read_raw_laser`: `RawLaser`, `RawAxis`, `RawStream` and `Smoothing`, and `LaserParameters::galvo_focus` with `LaserParameters::galvo(axis)`. Additive: no adapter changed, and the Model's existing fields are untouched. A stream's captured width comes from the channel descriptor, else from the axis's recorded bit resolution with the encoding `Unknown`. | The stable interface across versions needs one raw payload that every adapter serves the same way and that a writer and a converter can reuse (decisions C2 to C4 of `raw-contract-and-conversion.md`). Checklist: optional everywhere; a new concept, nothing replaced; home of each field named in the V16, V17 and V18 adapters by the existing descriptors and parameters; guards and the module table updated; conformance to follow (phase 1d). |
| 2026-12-10 (raw contract, phase 1) | **`Axis` gained `Focus` and is `#[non_exhaustive]`** (it was a closed X, Y, Z enum), and its documentation now says what the axes are: Z moves the focus along the beam path in place of an f-theta lens (it is not the height of the build), and Focus changes the beam waist's diameter. A match on `Axis` outside the Model needs a wildcard arm; none in this workspace did. It stays `Copy`. | A scanner can have a fourth axis, and the stable interface must not hard-wire three (decisions C3 and C16 of `raw-contract-and-conversion.md`). Checklist: optional (a file lists only the axes it records); a new variant, nothing replaced; no file we hold records Focus yet, and a later capture brings it; the guards hold. |
| 2026-11-17 (IP-27 phase 27D) | **Added the `overrides` module:** `TimingOverride` (offsets in sample-period steps), `ZCalibrationOverride` (the Z field size and the two Z bit resolutions; **no offset**, as Vision has none) and `SpotSizeOverride` (the beam in Vision's units, the angles and the scanner rotation). Each is a caller-built, immutable value object whose every field is an `Option`; equal means equal bits (so they are hashable and a `NaN` equals itself), and `values()` lists what is set by name for a serializer to read. Additive: nothing existing changed. | BL-PR-03 asks for immutable, hashable parameter objects scoped to the request. Their use (the calibration and the Z conversion) is in the processing crate. The library keeps no hidden overrides: a request carries them. |
| 2026-11-16 (IP-27 phase 27C) | **Added the `selection` module** and the provided methods `BuildSource::read_selected`, `laser_rows` and `read_rows`: `ReadSelection` (a stride and `StateRows`, default = everything), `SelectedColumn` (the kept values and a `NativeIndex`, a run when nothing is filtered and a list when the state chose the rows) and the pure rule `select_rows`. Provided over `ColumnSource::read` and `BuildSource::layer_meta`, so no adapter and no existing method changed; a request that names a range or no laser is `InvalidIndex`, a filter on a laser with no state channel is `NotPresent`. **To read a laser, its rows are chosen once** (`laser_rows` gives a `LaserRows`, `read_rows` cuts each channel with it, and each channel's `NativeIndex` shares one list; decision D27-17): measured at +25% over the plain read where one call per channel was +88%. | The laser's stride and state filter were Vision's (`RowMask`), and spot size needs them (decision D27-4). Held to Vision's vectors, bit for bit, by `rust/io/tests/read_selection_vectors.rs`. |
| 2026-11-04 | **Added `ContainerKind`** (`BareHdf5`, `Archive`) to `capabilities`, and three `ErrorKind` variants: `WrongContainer` (validation, not retryable), `Unsealed` (validation, retryable) and `FileChanged` (I/O, retryable). Additive; both enums are `non_exhaustive`. | A build of V18 or later is an `.lbl` archive and an earlier one a bare HDF5 file; an adapter declares which, and a file of the wrong kind, an archive that was never sealed and an archive that changed under a reader each need an answer a caller can tell apart (`docs/archive.md`). |
| 2026-11-03 (IP-24 phase 24B) | **Added the `grids` module** and `Feature::CorrectionGrids`: `CorrectionGrid` (name, role, stored type, extents, `GridInterpretation::Unrecorded`) in `LaserParameters::grids`, and `GridRequest` and `GridData` with the defaulted method `ColumnSource::read_grid`. A grid is a bulk container (`GridData`) read whole, as stored and row-major in the extents the file gives; a value that is not a number comes back bit for bit. | Vision's grid correction needs the V17 grids (F1); the owner asked for V16 too (Q24-6). The library says nothing of the grid's domain or axis order, because no file does (decision D24-11). |
| 2026-11-02 (IP-02 phase 2T) | **Removed the pre-cleanup types** that held whole `Vec`s and mirrored one V18 reference file: `Build`, `Laser`, `LaserMonitoringLayer`, `Sensor`, `SensorKind`, `SensorCalibration`, `OpcUaReading`, `EventRecord`, `ImagePair`, `GrayscaleImage`, `Corrections`, `CorrectionFile`, `InverseCorrectionGrid`, `CalibrationCurve`, `EquationConstant` and `LegacyByLayer`. **Breaking for anyone who named them.** Use `BuildMeta` with `BuildIdentity` and `BuildContext` for `Build`; `LaserMeta`, `LaserLayerMeta` and `LaserParameters` for `Laser`; `ColumnSource` and `ColumnRequest` for the sample vectors; `ChannelDescriptor` and `ChannelKind` for `Sensor`; `EventSeries` and `EventRequest` for the OPC UA records; `ImageRegion` and `ImageRequest` for the frames; `Equation` and `NamedConstant` for the calibration curve; `ByLayer` (keyed by `LayerId`) for `LegacyByLayer`. The correction grid and the correction document have no replacement yet: their descriptors are planned. | The new types are the CDM; the old ones were shaped like one file, held bulk data in metadata, and duplicated what the new types hold (the replacement rule above). The first adapter (V17) landed on 2026-10-23, and nothing but the Model's own guards and the facade's re-export test named them. |
