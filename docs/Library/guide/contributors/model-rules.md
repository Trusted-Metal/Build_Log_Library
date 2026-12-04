# Model rules

This page is for contributors who change the Common Data Model (CDM), the `build-log-model` crate in [`rust/model`](../../../../rust/model). It states the principles the model follows, the policy guards that enforce them, the surface that is frozen, and a checklist for any change.

## Principles

The CDM is plain Rust types for a build, its layers, lasers and channels, and the requests that reach their samples. Six principles shape every type:

1. **Version-neutral.** The adapter of each file version fills the same types. No type names a group, dataset or attribute of any file.
2. **No I/O and no HDF5.** The crate depends on no other crate of the workspace (the test kit is a dev-dependency only) and must build for `wasm32`. CI checks the `wasm32` build, and the architecture guard `model_has_no_hdf5_dependency` checks the dependency.
3. **As recorded.** A value keeps the form the file gave it. Where a value needs a note (a placeholder dropped, a channel that could not be read), the note is an `Origin` in a side table (`Origins`), not a change to the value.
4. **Bulk data is never metadata.** Samples, event values, image pixels and correction grids are reached through a column accessor (`ColumnSource` and the request types). A metadata type never holds them, so a build of many gigabytes is never held whole.
5. **The constructor is explicit.** Every public struct says who builds it, and that decides how it may grow (see [rule 2 and rule 3](#rules-2-and-3-who-builds-a-struct)).
6. **One flat namespace.** Every public type is re-exported from the crate root, and the facade re-exports the root. A consumer never names a module.

## The modules

The model has exactly 23 modules, one file each in [`rust/model/src`](../../../../rust/model/src). The list is fixed in the guard test (`CDM_MODULES` in [`policy_guards.rs`](../../../../rust/model/tests/policy_guards.rs)).

| Module | Holds | Main types |
|---|---|---|
| `identity` | The keys of layers, lasers and channels, and the two kinds of "not there" | `LayerId`, `LaserKey`, `ChannelKey`, `ByLayer`, `Presence`, `Availability` |
| `meta` | The build, its layers, its lasers, and each laser in each layer | `BuildIdentity`, `BuildMeta`, `LayerMeta`, `LaserMeta`, `LaserLayerMeta` |
| `overview` | What a source can say without reading every layer | `BuildOverview`, `LayerDetail`, `LaserInLayer`, `LaserOverview` |
| `context` | The machine, the material, the starting height and the build plate | `BuildContext`, `BuildPlate` |
| `channel` | What a channel is: kind, clock class, data type, captured width | `ChannelDescriptor`, `ChannelKind`, `ChannelDType`, `NumericType`, `ClockClass`, `Axis` |
| `time` | A time as the file gave it, and the time axis with its accuracy | `TimeValue`, `TimeAxis`, `TimeWindow`, `Segment`, `Instant` |
| `units` | A number with its unit, and the unit vocabulary | `Quantity`, `Unit`, `Dimension`, `UnitSource`, `parse_embedded` |
| `params` | The parameter snapshot of a laser | `LaserParameters`, `ScannerParameters`, `Equation`, `ParameterValue` |
| `overrides` | The user's settings that a request carries | `TimingOverride`, `ZCalibrationOverride`, `SpotSizeOverride` |
| `grids` | A laser's correction grids: descriptor, request and values | `CorrectionGrid`, `GridRequest`, `GridData` |
| `quality` | The outcome of a build, with "none available" expressible | `Outcome`, `QualityRecord` |
| `provenance` | Where a value came from | `Origin`, `Origins`, `NotReadCause`, `Provenance`, `JoinStatus` |
| `events` | OPC UA event series, described | `EventSeries`, `EventKind`, `EventDataType`, `EventPart` |
| `event_columns` | The times and values of one place of one series | `EventRequest`, `EventPlace`, `EventColumns`, `TypedValues` |
| `image_regions` | A rectangle of a camera frame and its pixels | `ImageRequest`, `ImageRegion`, `ImageData` |
| `column` | Column access: requests, shared results, cancellation, progress, the reader traits | `ColumnSource`, `BuildSource`, `ColumnRequest`, `ColumnData`, `ReadContext`, `InMemorySource` |
| `selection` | Which samples of a laser a read keeps | `ReadSelection`, `StateRows`, `NativeIndex`, `SelectedColumn`, `select_rows` |
| `availability` | What a consumer can do with each layer, laser and channel | `AvailabilityReport`, `Item`, `availability_of` |
| `validation` | What is wrong or odd about a build, found without reading a sample | `ValidationReport`, `Finding`, `FindingCode`, `Severity`, `validate_build` |
| `extra` | Unknown attributes and groups, kept so they round-trip verbatim | `Extra`, `ExtraAttribute`, `AttrValue`, `UnknownNode` |
| `capabilities` | What a version can do, and which container it lives in | `Capabilities`, `Feature`, `Direction`, `ContainerKind`, `VersionReport`, `CDM_VERSION` |
| `error` | The error taxonomy | `Error`, `ErrorKind`, `ErrorClass`, `Location`, `Violation` |
| `json` | Reserved for canonical metadata JSON and the JSON Schema export. It holds nothing yet. | none |

## The policy guards

[`policy_guards.rs`](../../../../rust/model/tests/policy_guards.rs) reads the source of every module as text and fails when a rule is broken. It uses no parser, because the model crate must stay free of dependencies.

How the scanner reads a file:

- It looks only at items whose line starts with `pub struct` or `pub enum`. `pub(crate)` and private items are not public API and are not checked.
- A **marker** is a plain `//` comment line directly above the item, in the form `// key: value`. Doc comments (`///`) are not markers. Markers usually sit between the doc comment and the `#[derive]`.
- Comments are removed before the code is checked, so a name in a comment is documentation, not a violation.
- Each rule is also run on a hand-made sample that breaks it (`each_policy_guard_rejects_a_synthetic_violation`), so a guard that stopped looking would be noticed.

### Rule 1: every enum is non_exhaustive or closed

Every public enum is `#[non_exhaustive]`, **or** says `// closed: <reason>`. Never both, never neither, and the reason may not be empty.

Use `closed` only when the set of variants cannot grow and a consumer must be able to match on all of them:

```rust
/// An axis of the scanner. `Z` is the focus axis, which is not the height of the build.
// closed: a laser scans in X and Y and focuses along Z, and the physical axes do not grow
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
    Z,
}
```

### Rules 2 and 3: who builds a struct

Every public struct has exactly one marker `// constructed-by: producer`, `// constructed-by: library` or `// constructed-by: caller-options`. The marker decides the struct's shape:

| Marker | Who fills it | Shape the guard requires | Why |
|---|---|---|---|
| `producer` | An adapter or another producer of a build, with a full struct literal | **Not** `#[non_exhaustive]`, and **no** `Default` (neither derived nor implemented) | A new field must be a compile error in every producer, so each producer decides about it. A forgotten field must never be written as a default. |
| `library` | The library | `#[non_exhaustive]`, and `Default` or a public `new` | The library can add fields without breaking consumers. |
| `caller-options` | The caller, for a request | `#[non_exhaustive]`, and `Default` or a public `new` | The same, and a caller starts from `new` or `Default` and sets what it needs. |

A producer struct:

```rust
/// Who and what a build is, as its producer states it. A producer builds this with a full struct literal, so that a new field makes it decide.
// constructed-by: producer
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildIdentity {
    pub build_id: Option<String>,
    // ... every other field is public too, and has no default
}
```

A library struct:

```rust
/// A layer of the build: its id (the file's own), its times as written and its two thicknesses.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayerMeta {
    // ...
}
```

Each module's documentation also lists who constructs each of its types, in a line that starts `//! * **Constructed by:**` (see [the module rules](#the-module-rules)).

### Rule 4: no bulk data in a metadata type

No field of a public struct or enum may hold bulk data. The guard treats these as bulk:

- a `Vec` of numbers (`Vec<f64>`, `Vec<u8>` and so on), of vectors, of slices, or of tuples that contain a number;
- a slice of numbers in any form (`[f32]` behind a `Box`, an `Arc`, a reference). A fixed-size array such as `[f64; 3]` is not bulk.

A type that exists to hold bulk data says so with `// bulk-container: <reason>`, and then its fields are not checked. The reason may not be empty. The column results are the main examples:

```rust
/// The values of a column, typed. Which variant a source returns follows the stored type, unless a precision was asked for.
// bulk-container: the typed values of one column read
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ColumnData {
    I8(Shared<i8>),
    // ... one variant for each stored type
}
```

Other bulk containers include `Shared`, `GridData`, `ImageData`, `EventColumns`, `TypedValues`, `SelectedColumn`, `LaserRows` and `NativeIndex`. A new kind of bulk data gets a container of its own and a request type, and is read through `ColumnSource`.

### Rule 5: an open domain has an Other variant

An enum whose set of values comes from outside the library (files, servers, consumers) says `// open-domain: <reason>`. It must then:

- have a variant named `Other` that **carries** something, normally the text the file used;
- not also be marked `closed`;
- give a non-empty reason.

```rust
/// What a channel records.
// open-domain: kinds of channel that files or consumers may bring that nobody has listed yet
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ChannelKind {
    LaserPower,
    LaserState,
    ActualPosition { axis: Axis },
    CommandedPosition { axis: Axis },
    Sensor,
    Image,
    /// A kind this library does not know, by the name the file gives it.
    Other(String),
}
```

### Rule 6: no HDF5 names

The code of the model (comments removed, strings kept) must not contain:

- any of the group, dataset and attribute names listed in `LAYOUT_NAMES` (33 names read from the committed miniatures, such as `Built_Part`, `Laser_Data`, `Pre_Exposure` and `Source_ts`), as a whole word;
- a numbered or generic group name: `Layer_`, `Laser_`, `Optical_Train_` or `Laser_Calibration_` followed by a digit, `{`, `N` or `M`;
- a string that looks like an HDF5 path: one that starts with `/` and a letter, and contains another `/`.

A new file dialect that brings new names adds them to `LAYOUT_NAMES`. The names belong in an adapter's `layout.rs` (see [IO internals](io-internals.md)).

### The module rules

Three more tests keep the list of modules honest:

| Test | Rule |
|---|---|
| `every_module_of_appendix_a_exists_and_states_its_rule` | Each module in `CDM_MODULES` has a file, its module documentation has a line starting `//! * **Layer:**` and one starting `//! * **Constructed by:**`, and `lib.rs` declares `mod <name>;`. |
| `every_source_file_is_a_cdm_module` | Every `.rs` file in `src/` other than `lib.rs` is in `CDM_MODULES`, so no file escapes the guards. |
| `old_vec_bearing_types_are_gone` | The removed modules (`build`, `by_layer`, `corrections`, `laser`, `sensor`) and the 16 removed types that held whole vectors (`Build`, `Laser`, `Sensor`, `EventRecord` and others) do not come back as files, `mod` lines or exports. |

## How types are re-exported

1. Each module is private (`mod column;`) in [`rust/model/src/lib.rs`](../../../../rust/model/src/lib.rs).
2. `lib.rs` re-exports each public type by name, one `pub use` per module:

   ```rust
   pub use column::{
       BuildSource, CacheStats, CancelToken, ColumnData, ColumnRange, ColumnRequest, ColumnSource,
       InMemorySource, Precision, ProgressSink, ReadContext, Revision, Shared, CANCEL_CHECK_INTERVAL,
   };
   ```

3. The facade re-exports the whole root with `pub use build_log_model::*;` in [`rust/build-log/src/lib.rs`](../../../../rust/build-log/src/lib.rs). The architecture test `the_facade_reexports_the_model_at_its_root` checks it.

So a type that is added to a module but not to its `pub use` line is invisible to consumers. Adding it to the line is part of adding the type.

## The frozen read surface

The read surface is frozen. It is everything a consumer uses to read V16 and V17: the names, types, errors and request shapes, including the `BuildSource` trait in [`column.rs`](../../../../rust/model/src/column.rs). It was frozen on 2026-11-05. The provisional V18 adapter reads through the same surface.

| Kind of change | What it needs |
|---|---|
| **Additive** (a new type, a new variant of a `non_exhaustive` enum, a new field of a `library` or `caller-options` struct, a new provided trait method) | Allowed. Log it. |
| **A change to a frozen item** (a rename, a removal, a changed signature, a new field of a `producer` struct) | A recorded decision, a review of the consumers, and a commit marked as a breaking change so the release notes name it (see [Repository and build](repository-and-build.md)). |

Still provisional, and so outside the freeze: the query tier (not built), sensor modelling and the fields that only V18 needs.

## Changing the model: the checklist

Answer each question in the change itself.

1. **Optional or required?** A new optional field is safe. A new required field only if every existing adapter can supply it.
2. **New concept or replacement?** If the new field replaces one the model already has, **remove the old field in the same change**, so a consumer reading only the old field never silently gets empty data.
3. **Removing or renaming?** That breaks the frozen surface. See [the frozen read surface](#the-frozen-read-surface).
4. **Where does it come from?** Name where each file version stores it, or say why a version does not. Do not add a field that no version supplies and no consumer asks for.
5. **Which markers?** A new enum is `non_exhaustive` or `closed`. A new struct has its `constructed-by` marker and the matching shape. A bulk type has `bulk-container`. An open set has `open-domain` and `Other(...)`.
6. **A new module?** Add the file, the `mod` line, the `pub use` line, the two module documentation lines and the entry in `CDM_MODULES`.
7. **Is it checked independently?** Extend the expectation files of the miniatures and the conformance checks that read them **first**, then the adapters (see [Testing and conformance](testing-and-conformance.md)).
8. **Is it re-exported?** From the model root, and so from the facade.
9. **Does it name a file?** It must not. Layout names live in the adapters.

Then run the guards:

```text
cargo test -p build-log-model
cargo check --target wasm32-unknown-unknown -p build-log-model
```

## Pitfalls

- **Adding `Default` to a producer struct** to make tests shorter breaks rule 3. Build the value with a full literal, or use a `library` struct.
- **A doc comment is not a marker.** `/// closed: ...` does not count; write `// closed: ...`.
- **A layout name in a string** fails rule 6 even in a test helper inside `src/`. Keep such names out of the model entirely.
- **`Vec<String>` is fine; `Vec<f64>` is not.** A list of names is metadata; a list of numbers is bulk.
- **A new file in `src/`** that is not in `CDM_MODULES` fails `every_source_file_is_a_cdm_module`.

## Next

[IO internals](io-internals.md): dispatch, the adapters, the column engine and the HDF5 primitives.

## See also

- [Identity, metadata and context](../../reference/model/identity-meta-context.md)
- [Channels, units and time](../../reference/model/channels-units-time.md)
- [Columns and selection](../../reference/model/columns-selection.md)
- [Events, images and grids](../../reference/model/events-images-grids.md)
- [Parameters and overrides](../../reference/model/params-overrides.md)
- [Provenance, quality and extras](../../reference/model/provenance-quality-extra.md)
- [Availability and validation](../../reference/model/availability-validation.md)
- [Capabilities and errors](../../reference/model/capabilities-errors.md)
