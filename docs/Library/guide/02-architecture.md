# Architecture

This page shows how the library is split into crates, which crate may depend on which, what each Cargo feature of the facade adds, and which parts are public. Read it to know where a type lives and why a dependency you might expect is not there.

## The crates

The workspace has seven crates under [`rust/`](../../../rust). Four are the library's layers, one is the facade that consumers depend on, and two exist only for tests.

| Crate | Folder | Layer | What it holds |
|---|---|---|---|
| `build-log-model` | [rust/model](../../../rust/model) | Model | The Common Data Model: plain data types, the `BuildSource` and `ColumnSource` traits, validation and availability. No I/O and no HDF5. |
| `build-log-archive` | [rust/archive](../../../rust/archive) | Container | The `.lbl` archive: a ZIP file whose members are stored uncompressed, read by byte range, sealed, unsealed and packed. No HDF5: the HDF5 member is just bytes here. |
| `build-log-io` | [rust/io](../../../rust/io) | IO | HDF5 files to the model: container detection, version dispatch, the V16, V17 and V18 adapters (V18 is provisional), the column engine and its cache, the HDF5 primitives. Links libhdf5. |
| `build-log-processing` | [rust/processing](../../../rust/processing) | Processing | Computation over model values: Z calibration and conversion, the correction of X and Y, timing offsets and time shift, beam model and spot size. No HDF5. Calls the vendored corrector for its arithmetic. |
| `build-log` | [rust/build-log](../../../rust/build-log) | Facade | The one crate a consumer depends on. Re-exports the model at its root and the other layers behind features, and provides `open`. |
| `build-log-testkit` | [rust/testkit](../../../rust/testkit) | none (dev only) | Where tests find the committed miniatures and the large local fixtures. |
| `build-log-conformance` | [rust/conformance](../../../rust/conformance) | none (dev only) | What the model must show for each committed miniature, checked against independent expectation files. |

Every crate's `lib.rs` starts, after the licence header, with a `//!` description that states its layer and what it may depend on; a test checks that it does.

## Dependencies between crates

```mermaid
flowchart BT
    model["build-log-model"]
    archive["build-log-archive"]
    io["build-log-io"]
    processing["build-log-processing"]
    facade["build-log (facade)"]
    testkit["build-log-testkit (dev only)"]
    conformance["build-log-conformance (dev only)"]
    corrector["tmscanfieldcorrector (vendored, outside the workspace)"]

    archive --> model
    io --> model
    io --> archive
    processing --> model
    processing --> corrector
    facade --> model
    facade -- "feature archive" --> archive
    facade -- "feature hdf5" --> io
    facade -- "feature processing" --> processing
    conformance --> model

    io -. "dev" .-> testkit
    io -. "dev" .-> conformance
    processing -. "dev" .-> testkit
    processing -. "dev" .-> conformance
    facade -. "dev" .-> testkit
    facade -. "dev" .-> conformance
```

Solid arrows are normal dependencies; dotted arrows are dev-dependencies (tests only). The facade's arrows to the archive, IO and Processing crates are optional and switched on by features.

### The vendored corrector

`build-log-processing` depends on `tmscanfieldcorrector`, the corrector's apply-only release, by path: `path = "../../vendor/tmscanfieldcorrector", default-features = false`. It calls the corrector's functions directly for the arithmetic of the Z conversion and the XY correction.

- **It is outside the workspace.** The root `Cargo.toml` excludes `vendor/tmscanfieldcorrector`, so it is a dependency, not a member. The allowed-edges list governs workspace crates only, so it has no rule for this edge.
- **It is not part of the public API.** No corrector type appears in a public signature of `build-log-processing`, so a change in the corrector does not reach a consumer through the library.
- **`default-features = false` is required.** The defaults would add the corrector's C interface and its ZIP loader.

See [Licensing and vendoring](contributors/licensing-and-vendoring.md) for the rules of the copy.

### The allowed edges

The allowed dependencies are data, in [allowed_dependencies.json](../../../rust/build-log/tests/data/allowed_dependencies.json). An edge between two workspace crates is allowed only if a rule names it with its kind.

| From | To | Kind |
|---|---|---|
| `build-log-model` | `build-log-testkit` | dev |
| `build-log-archive` | `build-log-model` | normal |
| `build-log-io` | `build-log-model`, `build-log-archive` | normal |
| `build-log-io` | `build-log-testkit`, `build-log-conformance` | dev |
| `build-log-processing` | `build-log-model` | normal |
| `build-log-processing` | `build-log-testkit`, `build-log-conformance` | dev |
| `build-log` | `build-log-model` | normal |
| `build-log` | `build-log-archive`, `build-log-io` | normal, must be optional |
| `build-log` | `build-log-processing` | normal (optional) and dev |
| `build-log` | `build-log-testkit`, `build-log-conformance` | dev |
| `build-log-conformance` | `build-log-model` | normal and dev |

Three rules follow from the table and are worth stating on their own:

- **Nothing inside the workspace depends on the facade.** Only outside consumers do.
- **The test kit depends on no workspace crate.** A crate that dev-depends on a kit that depends back on it would be compiled twice, and the two copies of its types would not match.
- **Processing never reaches the IO layer**, directly or through another crate. It works on model values, so it runs without HDF5.

### The guards

The tests in [rust/build-log/tests/architecture.rs](../../../rust/build-log/tests/architecture.rs) check the real workspace with `cargo metadata`:

| Test | What it refuses |
|---|---|
| `layering_is_one_way` | Any edge between workspace crates that the allowed list does not name. |
| `model_has_no_hdf5_dependency` | The model reaching HDF5. |
| `processing_does_not_depend_on_io` | Processing reaching the IO layer. |
| `no_mcf_dependency` | Any dependency on the machine configuration library. |
| `unsafe_code_is_forbidden_where_the_decision_says` | A `lib.rs` of the model, archive, Processing, facade or conformance crate without `#![forbid(unsafe_code)]`. The IO crate stays at the workspace's `deny`. |
| `every_crate_opts_into_the_workspace_lints` | A crate manifest without `[lints] workspace = true`. |
| `msrv_recorded_and_set` | A minimum supported Rust version (1.85.1) that is not recorded, or not set in every crate. |

[guards_reject_violations.rs](../../../rust/build-log/tests/guards_reject_violations.rs) shows each guard failing on a workspace built to break its rule. Inside the IO crate, further guards keep the dispatch core, the column engine and the toolkit free of any version's layout names, and keep each adapter from naming another version's module ([adapter_isolation.rs](../../../rust/io/tests/adapter_isolation.rs), [primitives_layout_guard.rs](../../../rust/io/tests/primitives_layout_guard.rs)).

## Features of the facade

The features are declared in [rust/build-log/Cargo.toml](../../../rust/build-log/Cargo.toml) and documented in [rust/build-log/src/lib.rs](../../../rust/build-log/src/lib.rs).

| Feature | Default | What it adds | Implies |
|---|---|---|---|
| `hdf5` | yes | Opening a build: `open`, `open_at`, `open_with`, `open_at_with`, `supported_versions`, `library_versions`, `Opened`, `LibraryVersions`, `Registry`, `VersionKey`; the HDF5 binding as `build_log::hdf5`; the module `build_log::io`; the module `build_log::testing`. | `archive` |
| `archive` | through `hdf5` | The `.lbl` archive as the module `build_log::archive`: reading members, sealing, unsealing and packing. No HDF5. | none |
| `processing` | no | The Processing layer as the module `build_log::processing`. It brings the vendored corrector into the build, as a private dependency of the Processing crate. | none |
| `static-hdf5` | no | Compiles libhdf5 from source (with zlib) instead of linking the installed library. Needs CMake and a C compiler. | `hdf5` |
| `jobs`, `specta` | no | Placeholders that add nothing yet. See [Status and roadmap](contributors/status-and-roadmap.md). | `jobs` implies `hdf5` |

What each combination pulls in, as checked by [feature_matrix.rs](../../../rust/build-log/tests/feature_matrix.rs):

| Features | Workspace crates in the build |
|---|---|
| `--no-default-features` | `build-log`, `build-log-model` |
| `--no-default-features --features archive` | adds `build-log-archive` |
| `--no-default-features --features processing` | adds `build-log-processing` |
| default | `build-log`, `build-log-model`, `build-log-archive`, `build-log-io` |
| default plus `processing` | all four layers |

**No feature changes the on-disk format.** A feature adds or removes code, never what a file means or contains.

## WebAssembly

The model has no I/O and no HDF5, so it builds for `wasm32-unknown-unknown`; an advisory CI job checks this. The facade built with `--no-default-features` is the model only and builds for `wasm32` too.

The archive crate also builds for `wasm32`, without its file-system part: `FileArchive`, `FileState`, `GuardedFile`, `seal`, `unseal` and `pack` exist only on other targets (see [rust/archive/src/lib.rs](../../../rust/archive/src/lib.rs)). The IO layer needs libhdf5 and does not target `wasm32`.

## What is public and what is internal

A consumer imports from `build_log` only. Every model type is re-exported at the root, so `build_log::BuildMeta` is the very same type as `build_log_model::BuildMeta` (a test compares their `TypeId`s).

| Path | Feature | What it is |
|---|---|---|
| `build_log::*` (root) | always | Every model type and function, and `PACKAGE_VERSION`. |
| `build_log::{open, open_at, open_with, open_at_with, Opened, ...}` | `hdf5` | Opening a build. Source: [open.rs](../../../rust/build-log/src/open.rs). |
| `build_log::hdf5` | `hdf5` | The HDF5 binding (`hdf5-metno` 0.12) the library is built on, so `open_at` takes the same `Group` type the caller holds. |
| `build_log::io` | `hdf5` | `libhdf5_version`, `check_libhdf5`, `check_linked_libhdf5`, `Libhdf5Version`, `ParseLibhdf5VersionError`, `LIBHDF5_MINIMUM` (1.10.8), and `create_working_file` / `create_working_file_with_minimum` for a writer that will seal an archive. |
| `build_log::testing` | `hdf5` | The mock version and the paths of the committed miniatures, for a consumer's own tests. Source: [testing.rs](../../../rust/build-log/src/testing.rs). |
| `build_log::archive` | `archive` | The whole `build-log-archive` crate. |
| `build_log::processing` | `processing` | The whole `build-log-processing` crate. |

Inside `build-log-io`, only `container`, `binding` and the libhdf5 version items are documented public API. The modules `adapters`, `columns`, `dispatch`, `hdf5` and `toolkit` are `pub` so that the facade and the crate's integration tests can reach them, but they are marked `#[doc(hidden)]` and are **not** part of the contract (see [rust/io/src/lib.rs](../../../rust/io/src/lib.rs)). A consumer reaches an adapter only through `open`, and columns only through `ColumnSource`. `Registry` and `VersionKey` are the two dispatch types the facade re-exports.

## Pitfalls

- **Turning off default features removes `open`.** With `--no-default-features` you get the model only; add `hdf5` (or drop the flag) to read files.
- **`processing` is not on by default.** Enable it to use `build_log::processing`.
- **Do not depend on `build-log-io` directly.** Its hidden modules can change without notice. Depend on `build-log` and use the facade.

## Next

Continue with [Data flow](03-data-flow.md): what happens between a path on disk and the values you read.

## See also

- [Facade](../reference/facade.md)
- [IO](../reference/io.md)
- [Archive](../reference/archive.md)
- [Repository and build](contributors/repository-and-build.md)
