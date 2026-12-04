# Reference

The reference lists every public type and function of the library. Use it to look things up; the [Guide](../README.md#guide) explains how the parts fit together.

## How the reference is organised

Entries are grouped by **crate**, then by **module**, then by **item**.

| Crate | What it holds | Pages |
|---|---|---|
| `build-log` (the facade) | The crate a consumer depends on: opening a build, the `io` and `testing` modules, the re-exports and the features | [Facade](facade.md) |
| `build-log-model` | The Common Data Model: every type a build is read into | [Identity, metadata and context](model/identity-meta-context.md) · [Channels, units and time](model/channels-units-time.md) · [Columns and selection](model/columns-selection.md) · [Events, images and grids](model/events-images-grids.md) · [Parameters and overrides](model/params-overrides.md) · [Provenance, quality and extras](model/provenance-quality-extra.md) · [Availability and validation](model/availability-validation.md) · [Capabilities and errors](model/capabilities-errors.md) |
| `build-log-archive` | The `.lbl` archive: reading members, sealing, unsealing, packing, appending, recovery and the done check | [Archive](archive.md) |
| `build-log-io` | The HDF5 side: libhdf5 checks, the container module, the V18 adapter and its writer, and a summary of the internal modules | [IO](io.md) · [IO: V18](io-v18.md) |
| `build-log-processing` | Derived values computed from model data | [Calibration, Z conversion and stages](processing/calibration-z-stage.md) · [XY correction](processing/xy-correction.md) · [Position accessors](processing/position-accessors.md) · [Timing offsets and time shift](processing/timing-time-shift.md) · [Beam and spot size](processing/beam-spot-size.md) |

The dev-only crates `build-log-conformance` and `build-log-testkit` are not part of the public surface and have no reference page; see [Testing and conformance](../guide/contributors/testing-and-conformance.md). The vendored corrector `tmscanfieldcorrector` (in `vendor/`, outside the workspace) is a dependency of `build-log-processing` only and is not re-exported; see [Licensing and vendoring](../guide/contributors/licensing-and-vendoring.md).

## Where a name lives

**Every model item is re-exported at the facade root.** The facade declares `pub use build_log_model::*;`, so the model type `ColumnRequest` is `build_log::ColumnRequest`. Model pages give the short name; prefix it with `build_log::`.

The other crates are re-exported as modules of the facade:

| Crate | Path in the facade | Feature |
|---|---|---|
| `build-log-model` | `build_log::` | none |
| `build-log-archive` | `build_log::archive` | `archive` |
| `build-log-processing` | `build_log::processing` | `processing` |
| `build-log-io` (part of it) | `build_log::io`, `build_log::hdf5`, and the opening functions at the root | `hdf5` |

A consumer should depend on `build-log` only, never on the inner crates directly.

## Entry format

Each entry has the same parts, in this order. Trivial accessors are grouped in one table rather than listed one by one.

| Part | Content |
|---|---|
| Heading | The item's name, in `monospace` |
| Feature gate | In italics under the heading, if the item needs one (see the legend below) |
| Signature | A `rust` code block with the declaration, its derives and its public fields |
| Purpose | One or two sentences on what the item is for |
| Parameters and returns | A table or a sentence, where they are not obvious from the signature |
| Errors | The `ErrorKind` variants a function can return, and when |
| Source | A link to the file that defines the item. The file is authoritative if it ever disagrees with these pages |

## Feature-gate legend

| Mark | Meaning |
|---|---|
| *(no mark)* | Always available, including with `--no-default-features` |
| *(feature `hdf5`)* | Needs the `hdf5` feature, on by default. It also turns on `archive` |
| *(feature `archive`)* | Needs the `archive` feature (or `hdf5`, which implies it) |
| *(feature `processing`)* | Needs the `processing` feature, off by default |
| *(not on wasm32)* | Not compiled for `wasm32` targets, even with its feature on (the file-system part of the archive) |

`static-hdf5` builds libhdf5 from source instead of linking the system library; it adds no items. The full table is in [Facade: Features](facade.md#features).

## Generating rustdoc

The source documentation can be built locally:

```text
cargo doc -p build-log --open
```

This documents the facade with its default features (`hdf5`, and so `archive`). Add features to see the other parts:

| Command | Documents |
|---|---|
| `cargo doc -p build-log --open` | Model, IO surface, archive, `testing` |
| `cargo doc -p build-log --features processing --open` | The same, plus `processing` |
| `cargo doc -p build-log --no-default-features --open` | The model only |
| `cargo doc -p build-log --features static-hdf5 --open` | The default set, on a machine without libhdf5 installed (needs CMake and a C compiler; the first build takes a few minutes) |

The IO layer's internal modules (`adapters`, `columns`, `dispatch`, `hdf5`, `toolkit`) are marked `#[doc(hidden)]` and do not appear in rustdoc. They are summarised in [IO: Internal modules](io.md#internal-modules), and the V18 adapter and its writer are described in [IO: V18](io-v18.md).

## See also

- [Documentation index](../README.md)
- [Getting started](../guide/04-getting-started.md)
- [Architecture](../guide/02-architecture.md)
