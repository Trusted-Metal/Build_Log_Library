# Status and roadmap

This page lists what the library does today, at workspace version `0.1.0-rc.11`, and what is not built yet. Everything here is taken from the code: its module documentation, its placeholders and the errors it returns for what is missing. No dates are given, because the code states none.

## At a glance

```mermaid
flowchart LR
    subgraph built["Built"]
        m["Model: 22 modules with types, read surface frozen"]
        a["Archive: read, seal, unseal, pack, append, recover, done check"]
        r16["V16 adapter, read-only"]
        r17["V17 adapter, read"]
        r18["V18 adapter, read in part (provisional)"]
        w18["V18 writer, not registered (provisional)"]
        eng["Column engine, cache, delta-zigzag decoding"]
        p["Processing: Z, XY correction (Identity, BitsGrid), timing, time shift, beam, spot size, accessors"]
        mock["Mock version for tests"]
    end
    subgraph notyet["Not built yet"]
        v18rest["V18 grids, power calibration, sensor calibration, images"]
        w["Registered writers and patchers"]
        mig["Migrations and conversion"]
        jobs["Jobs layer"]
        spec["Schema and specification"]
        ts["TypeScript generation"]
        q["Query tier"]
        more["Grid and Geometric corrections, sensors, decimation"]
    end
```

## What exists

### Model

| Part | Status |
|---|---|
| The Common Data Model | 23 modules, 22 with types. Every public type is re-exported from the root and from the facade. |
| The read surface | Frozen: the names, types, errors and request shapes used to read V16 and V17, including `BuildSource`. V18 is read through the same surface. See [Model rules](model-rules.md). |
| Overrides | `TimingOverride`, `ZCalibrationOverride`, `SpotSizeOverride` and `CorrectionOverride` (field sizes, offsets, rotation, bit resolutions and the X and Y flips). |
| Column buffers | `Shared::try_into_vec` and `ColumnData::into_f64_vec` take a read's buffer back without a copy when nothing else holds it. |
| Policy guards | All six rules and the module rules are enforced. |
| `json` module | Reserved for canonical metadata JSON and the JSON Schema export. It holds nothing yet. |
| `quality` | Holds `Outcome` and `QualityRecord` with the build's outcome. Layer outcomes, telemetry counts, gating statistics and sequence integrity arrive with the versions that record them. |
| `provenance` | Holds `Origin`, `Origins` and `Provenance` with the OPC UA join status. The producer information, parameter source, storage stage and decode and sign conventions arrive with the versions that need them. |

### Archive

`build-log-archive` is complete for its current scope: open an `.lbl` archive and read its members by range, verify a member's CRC-32, seal a working file into an archive, unseal an archive to change its HDF5 member, pack a bare HDF5 file into an archive, and tell whether an open file was replaced, removed or modified. It also keeps the **done state** (decision F41): a seal can record the members it expects or skips (with a reason) and whether the archive is final; `append_members` adds members to a sealed archive that is not final, never replacing one; `recover_append` finishes or rolls back an interrupted append; and `Archive::check_done` checks every member and reports a `DoneReport`. The facade's `Opened::check_done` adds the build's outcome and the file's identity. See the [archive reference](../../reference/archive.md).

### IO

| Part | Status |
|---|---|
| Dispatch | Marker reading, the registry with exact matching, `open`, `open_at` and `open_probing`, with typed outcomes. |
| V16 adapter | **Read-only, for good.** Metadata, context, layers, lasers, parameters, samples and correction grids. Declares `Samples` and `CorrectionGrids`. Its writer and patcher are declared unsupported permanently. |
| V17 adapter | **Read.** One reader for every flavour of V17. Metadata, context, layers, lasers, parameters, outcomes, OPC UA events and their records, camera images and their regions, samples and correction grids. |
| V18 adapter | **Read in part, provisional** (V18 is amended in place; there is no V19). Lives in an `.lbl` archive. Metadata, layers, lasers with their channels, the sample period and each layer's window, samples (including delta-zigzag coded positions), the outcome, and the sensors' records as events and event columns. Declares `Outcomes`, `Events`, `Samples` and `EventColumns`. The correction grids and power calibration under a laser's `Corrections`, and a sensor's `Calibration_Data`, are kept in `extra` but not typed. Images are archive members and are not read. See [IO: V18](../../reference/io-v18.md). |
| V18 writer | **Exists, not registered, provisional.** `adapters::v18::write` writes a build into an archive's working file as it is captured: whole chunks, delta-zigzag coded positions, one set of columns per sensor, trailing samples discarded, a mandatory `flush`. The registry still declares V18's writer unsupported (it arrives with IP-08, which will wrap this one). |
| Lazy opening | Every adapter reads only the build's level and the list of layers when a file opens; a layer is read on first use. |
| Column engine | Index ranges, blocks, a shared decoded-block cache with a per-read budget, precision conversion, cancellation and progress, frames and grids, and the `delta_zigzag` coding (`uint32` stored, `int32` read). A block too big for the budget decodes only the rows asked for. |
| Container | Detects a bare HDF5 file or an `.lbl` archive, guards a source read from an archive, creates a working file for a writer, and answers `Opened::check_done` with a `Done`. |
| libhdf5 check | Minimum 1.10.8, checked before every open. |

### Processing

| Stage | Status |
|---|---|
| Z calibration and conversion | Built. `bits_to_mm` still refuses X and Y with `ZRefusal::AxisNotBuilt`, because X and Y are converted by the correction. `convert_z` converts a laser's Z from a file. |
| XY correction | **Built for `Identity` and `BitsGrid`.** `resolve_correction_inputs` gathers the inputs with their origins (overrides first, then the file; flips off unless set); `XyCorrection` calls the vendored corrector's arithmetic; `correct_xy` corrects a laser from a file. `Grid` and `Geometric` are refused with `CorrectionUnavailable::NotSupported`, never with a fallback. See [XY correction](../../reference/processing/xy-correction.md). |
| Position accessor | Built: `laser_position` gives X, Y and Z of a laser on the same rows, and can reuse a `BitsGridLookup`. See [Position accessors](../../reference/processing/position-accessors.md). |
| Timing offsets | Built: seconds, the card's sign convention, explicit fallbacks. |
| Time shift | Built: algorithm version 1, positions only. |
| Beam units and beam resolver | Built. |
| Spot size | Built: the kernel (`SPOT_SIZE_ALGORITHM_VERSION` 1) and the accessors `spot_size` and `spot_size_beam`. A laser's recorded parameters come from the overview, so no other layer is walked. |
| Stages | `Raw`, `Physical`, `Corrected` (X and Y) and `Shifted` are produced, in that order. Z goes from `Physical` to `Shifted`. |

Every built stage is held bit for bit to the vectors in `testdata/vectors`, including `xy_correction.json` (Identity) and `xy_bitsgrid.json` (BitsGrid). See [Processing internals](processing-internals.md).

### Testing support

| Part | Status |
|---|---|
| Mock version | Key `9001` (any key from 9000 to 9999). Registered only by injection, never in production. Can stand in for a version that lives in an archive. The facade's `testing` module exposes it to consumers. |
| Miniatures | Eight committed miniatures, including the provisional V18 file and its expectation file, which the V18 adapter now reads. |
| Guards | Besides the policy and architecture guards: every Rust file below `rust/` carries the licence header, and the vendored corrector matches its record. See [Licensing and vendoring](licensing-and-vendoring.md). |
| Conformance | Expectations, metadata checks by part, fingerprints of columns, events, frames and grids, report checks, vectors. |

## What is not built yet

| Item | What the code shows today |
|---|---|
| **The rest of V18** | The correction grids and the power calibration under a laser's `Corrections`, and a sensor's `Calibration_Data`, are kept in `extra` but not typed, so V18 does not declare `CorrectionGrids` and a V18 laser cannot be BitsGrid-corrected from its file yet. The images are archive members and are not read. The format itself is still provisional. |
| **Registered writers and patchers** | An `AdapterSet`'s writer and patcher are typed `Surface<Infallible>`, so no version can register one. `resolve_for_create` answers `UnsupportedInVersion` for every version. The V18 writer exists as the adapter's own provisional module (see [IO: V18](../../reference/io-v18.md)); IP-08 will wrap it as the registered writer, and the V18 patcher arrives with IP-11. `create_working_file`, `seal` and `append_members` are the steps around a writer. |
| **Migrations and conversion between versions** | Nothing upgrades or downgrades a file: `open` keeps the on-disk version. The mock version covers dispatch but not migration manifests. |
| **Probes for files without a marker** | `open_probing` and `AdapterSetBuilder::probe` exist, but no production adapter registers a probe. A V16 file with no marker is not recognised. |
| **Jobs layer** | The facade's `jobs` feature is a placeholder (it only implies `hdf5`). The read signatures (`ReadContext` with its cancel token and progress sink) are already shaped for it. |
| **Schema and specification** | The `schema/` folder holds no schema yet, and the model's `json` module is empty. The Rust types are the only definition. |
| **TypeScript generation** | The facade's `specta` feature is a placeholder and adds nothing. |
| **Query tier** | Not built. It is outside the frozen read surface. |
| **Time ranges** | `ColumnRange::Time` on samples is answered with `UnsupportedInVersion`, because no version stores a segment table. V18's sample period and layer windows are nominal times, not a segment table. V18's sensor records do take a time range. |
| **Sensors** | Sensor modelling is minimal and provisional: `ChannelKind::Sensor` is a placeholder kind. V18 sensor records are read as event series; their values are text and their calibration is not typed. |
| **Other corrections** | `CorrectionKind::Grid` and `CorrectionKind::Geometric` are named and refused with `CorrectionUnavailable::NotSupported`. |
| **Decimation** | Not built. The processing crate's documentation lists it as a stage to come. |

## How to use this page

- Before you depend on a feature, check that it is in [What exists](#what-exists).
- Before you start work on an item in [What is not built yet](#what-is-not-built-yet), read the contributor guide for its layer: [IO internals](io-internals.md), [Adding a version](adding-a-version.md), [Processing internals](processing-internals.md) or [Model rules](model-rules.md).
- When you build something listed here, update this page in the same change.

## Next

Back to the [documentation index](../../README.md).

## See also

- [Reference index](../../reference/README.md)
- [Facade reference](../../reference/facade.md): the features, including the placeholders `jobs` and `specta`.
- [IO reference](../../reference/io.md): the registry and the supported versions.
- [IO: V18](../../reference/io-v18.md): the V18 adapter and its writer.
- [XY correction](../../reference/processing/xy-correction.md) and [Position accessors](../../reference/processing/position-accessors.md).
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `Unversioned`, `UnsupportedVersion` and `UnsupportedInVersion`, the errors that report what is not built.
