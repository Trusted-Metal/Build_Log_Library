# Status and roadmap

This page lists what the library does today, at workspace version `0.1.0-rc.9`, and what is not built yet. Everything here is taken from the code: its module documentation, its placeholders and the errors it returns for what is missing. No dates are given, because the code states none.

## At a glance

```mermaid
flowchart LR
    subgraph built["Built"]
        m["Model: 22 modules with types, read surface frozen"]
        a["Archive: read, seal, unseal, pack"]
        r16["V16 adapter, read-only"]
        r17["V17 adapter, read"]
        eng["Column engine and cache"]
        p["Processing: Z, timing, time shift, beam, spot size"]
        mock["Mock version for tests"]
    end
    subgraph notyet["Not built yet"]
        v18["V18 adapter"]
        w["Writers and patchers"]
        mig["Migrations and conversion"]
        jobs["Jobs layer"]
        spec["Schema and specification"]
        ts["TypeScript generation"]
        q["Query tier"]
        more["Sensors, X and Y conversion, corrections, decimation"]
    end
```

## What exists

### Model

| Part | Status |
|---|---|
| The Common Data Model | 23 modules, 22 with types. Every public type is re-exported from the root and from the facade. |
| The read surface | Frozen: the names, types, errors and request shapes used to read V16 and V17, including `BuildSource`. See [Model rules](model-rules.md). |
| Policy guards | All six rules and the module rules are enforced. |
| `json` module | Reserved for canonical metadata JSON and the JSON Schema export. It holds nothing yet. |
| `quality` | Holds `Outcome` and `QualityRecord` with the build's outcome. Layer outcomes, telemetry counts, gating statistics and sequence integrity arrive with the versions that record them. |
| `provenance` | Holds `Origin`, `Origins` and `Provenance` with the OPC UA join status. The producer information, parameter source, storage stage and decode and sign conventions arrive with the versions that need them. |

### Archive

`build-log-archive` is complete for its current scope: open an `.lbl` archive and read its members by range, verify a member's CRC-32, seal a working file into an archive, unseal an archive to change its HDF5 member, pack a bare HDF5 file into an archive, and tell whether an open file was replaced, removed or modified. See the [archive reference](../../reference/archive.md).

### IO

| Part | Status |
|---|---|
| Dispatch | Marker reading, the registry with exact matching, `open`, `open_at` and `open_probing`, with typed outcomes. |
| V16 adapter | **Read-only, for good.** Metadata, context, layers, lasers, parameters, samples and correction grids. Declares `Samples` and `CorrectionGrids`. Its writer and patcher are declared unsupported permanently. |
| V17 adapter | **Read.** One reader for every flavour of V17. Metadata, context, layers, lasers, parameters, outcomes, OPC UA events and their records, camera images and their regions, samples and correction grids. |
| Lazy opening | Both adapters read only the build's level and the list of layers when a file opens; a layer is read on first use. |
| Column engine | Index ranges, blocks, a shared decoded-block cache with a per-read budget, precision conversion, cancellation and progress, frames and grids. |
| Container | Detects a bare HDF5 file or an `.lbl` archive, guards a source read from an archive, and creates a working file for a future writer. |
| libhdf5 check | Minimum 1.10.8, checked before every open. |

### Processing

| Stage | Status |
|---|---|
| Z calibration and conversion | **Built for Z only.** `bits_to_mm` refuses X and Y with `ZRefusal::AxisNotBuilt`. |
| Timing offsets | Built: seconds, the card's sign convention, explicit fallbacks. |
| Time shift | Built: algorithm version 1, positions only. |
| Beam units and beam resolver | Built. |
| Spot size | Built: the kernel (`SPOT_SIZE_ALGORITHM_VERSION` 1) and the accessors `spot_size` and `spot_size_beam`. |
| Stages | `Raw`, `Physical` and `Shifted` are produced. `Corrected` is named but not built. |

Every built stage is held bit for bit to the vectors in `testdata/vectors`. See [Processing internals](processing-internals.md).

### Testing support

| Part | Status |
|---|---|
| Mock version | Key `9001` (any key from 9000 to 9999). Registered only by injection, never in production. Can stand in for a version that lives in an archive. The facade's `testing` module exposes it to consumers. |
| Miniatures | Eight committed miniatures, including a provisional V18 file and its expectation file. |
| Conformance | Expectations, metadata checks by part, fingerprints of columns, events, frames and grids, report checks, vectors. |

## What is not built yet

| Item | What the code shows today |
|---|---|
| **V18 adapter** | The production registry holds V16 and V17 only, and `registry.rs` marks where V18 is added. No registered adapter reads version 18, so the production registry cannot open a V18 file. The V18 miniature and expectation file are already committed, and the archive container that V18 lives in is ready. V18 itself is provisional. |
| **Writers and patchers** | An `AdapterSet`'s writer and patcher are typed `Surface<Infallible>`, so no version can provide one. `resolve_for_create` answers `UnsupportedInVersion` for every version. The write half of the HDF5 primitives does not exist. `create_working_file` and `seal` exist as the first and last steps of a future writer. |
| **Migrations and conversion between versions** | Nothing upgrades or downgrades a file: `open` keeps the on-disk version. The mock version covers dispatch but not migration manifests. |
| **Probes for files without a marker** | `open_probing` and `AdapterSetBuilder::probe` exist, but no production adapter registers a probe. A V16 file with no marker is not recognised. |
| **Jobs layer** | The facade's `jobs` feature is a placeholder (it only implies `hdf5`). The read signatures (`ReadContext` with its cancel token and progress sink) are already shaped for it. |
| **Schema and specification** | The `schema/` folder holds no schema yet, and the model's `json` module is empty. The Rust types are the only definition. |
| **TypeScript generation** | The facade's `specta` feature is a placeholder and adds nothing. |
| **Query tier** | Not built. It is outside the frozen read surface. |
| **Time ranges** | `ColumnRange::Time` is answered with `UnsupportedInVersion`, because the V16 and V17 files store no segment table. |
| **Sensors** | Sensor modelling is minimal and provisional: `ChannelKind::Sensor` is a placeholder kind. |
| **X and Y conversion** | Only Z is converted to millimetres. |
| **Corrections** | `Stage::Corrected` is named but not built. Correction grids are read as stored, and nothing interprets them. |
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
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `Unversioned`, `UnsupportedVersion` and `UnsupportedInVersion`, the errors that report what is not built.
