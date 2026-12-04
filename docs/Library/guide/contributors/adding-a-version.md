# Adding a version

This page is the procedure for supporting a new on-disk version of the build file. Adding a version is designed to be **one new adapter folder and one line in the registry**, and a test proves it.

## The property

[`adding_a_version.rs`](../../../../rust/io/tests/adding_a_version.rs) defines a second test version, `9002`, entirely inside the test file: its own mount (`Second_Mount`), its own marker attribute stored as text, and its own layout. Then it shows:

1. Registering it is one call, and `supported_versions()` grows from `["9001"]` to `["9001", "9002"]` without anyone editing a list.
2. A file of the new version opens through the same `open`, with `key()` `"9002"` and `adapter()` `"second"`.
3. Files of the version that was already there still open, through the same registry.
4. The same data nested at any depth reads the same through `open_at`, because the adapter reads every path relative to its mount.
5. None of it reaches `production()`.

If that test ever needs a change outside its own file to pass, adding a version has stopped being only an adapter.

```rust
fn second_version() -> AdapterSet {
    AdapterSet::builder("9002", "second", MarkerPlace::new(MOUNT, "Schema"))
        .reader(read_second)
        .without_writer("the second version has no writer")
        .without_patcher("the second version has no patcher")
        .build()
        .expect("a complete set")
}

let registry = Registry::new()
    .with(mock::adapter_set())?
    .with(second_version())?;
assert_eq!(registry.supported_versions(), ["9001", "9002"]);
```

## Overview of the steps

```mermaid
flowchart TD
    A["1. Commit the miniature and its sidecar"] --> B["2. Commit the expectation file"]
    B --> C["3. Extend the conformance checks if the version brings new facts"]
    C --> D["4. Create adapters/vNN with layout.rs"]
    D --> E["5. Read the metadata: read.rs, layers.rs, lasers.rs, walk.rs"]
    E --> F["6. Read the samples: a Locator in columns.rs"]
    F --> G["7. adapter_set() in mod.rs"]
    G --> H["8. One line in build_production"]
    H --> I["9. Tests: registration, conformance, guards"]
```

The test data comes first. The adapter is written against facts that were recorded independently, so a mistake in the adapter is not also a mistake in what it is checked against.

## Step 1: commit the miniature

A **miniature** is a small, redacted file with the structure of a real file of the version.

1. Put it in [`testdata/`](../../../../testdata) as `<name>.h5`, with a `<name>.sidecar.json` beside it that records where it was cut from.
2. Add its SHA-256 to [`testdata/SHA256SUMS`](../../../../testdata/SHA256SUMS). The test `testdata_matches_checksums` fails if an `.h5` file is not listed, differs from its hash, or has no sidecar.
3. Keep it within the budget: at most 12 MB for one file and 75 MB for all of them (`MINIATURE_FILE_LIMIT_BYTES`, `MINIATURE_TOTAL_LIMIT_BYTES`).
4. Add a constant for it in the `miniature` module of [`rust/testkit/src/lib.rs`](../../../../rust/testkit/src/lib.rs), so tests say `miniature_path(miniature::V18)` and never spell a path.

A miniature is committed once and never rebuilt; changing one needs the owner's approval.

## Step 2: commit the expectation file

An **expectation file** in [`testdata/expectations`](../../../../testdata/expectations) says what the model must show for one miniature: the build, the layers and lasers and whether each is recorded, the channels with their kinds and units, the times as written, the sensors and events, and the expected validation and availability. It also carries column fingerprints instead of sample values.

- It is generated from the miniature alone by an independent script and is never edited by hand. Its `about` field says so.
- It names its miniature (`miniature.file`) and the file version (`file_version`).
- Its `expectations_version` must equal `EXPECTATIONS_VERSION` (currently 1), or `Expectation::parse` refuses it.

## Step 3: extend the conformance checks, if needed

If the new version brings a fact that no check reads yet (a new part of the model), extend the [`build-log-conformance`](../../../../rust/conformance) crate first: the check, its `synthesise` support, and the conformance crate's own tests, which show that a model built from the expectation passes and that a changed one fails. See [Testing and conformance](testing-and-conformance.md).

If the model itself needs a new type or field, follow the checklist in [Model rules](model-rules.md) before writing the adapter.

## Step 4: create the folder and its layout

Create `rust/io/src/adapters/vNN/`. Every file of the folder follows three rules, each checked by [`adapter_isolation.rs`](../../../../rust/io/tests/adapter_isolation.rs):

| Rule | Guard test |
|---|---|
| The folder never names another version's module (for example `v17::`), in code or in `#[path]`, `include!` or a string that climbs out of the folder. | `adapter_does_not_reference_other_versions`, `an_adapter_borrows_no_file_of_another_folder` |
| Every group, dataset and attribute name is a constant in `layout.rs`, and no other file of the folder holds one of those names as a string. | `layout_names_appear_only_in_the_layout_module` |
| The folder is not called `toolkit`. | `no_adapter_folder_is_named_toolkit` |

Start `layout.rs` with the place of the marker:

```rust
/// The mount: the group under the root that holds the library's data.
pub const MOUNT: &str = "...";
/// The attribute on the mount that holds the version.
pub const MARKER: &str = "...";
```

Two versions may share a marker place: V16 and V17 both use the mount `Built_Part` and the attribute `File_Version`, and the value of the marker picks the adapter. V18 uses its own mount, `Build`.

## Step 5: read the metadata

Build the model's types from the file. Read every path relative to the mount you are given.

1. **Decide what to reuse.** The [toolkit](../../../../rust/io/src/toolkit) holds what V16, V17 and V18 share: value reading in every stored form (`values`), the build context from a table (`context`), the laser reader from a `LaserLayout` (`lasers`), the locators (`columns`, `grids`), lazy metadata (`meta`) and the source (`source`). Pass it your names as data. If a part does not fit the new version, write your own in the folder; the toolkit is not bent to fit one version. The laser reader takes either layout: `LaserLayout::lasers_group` is `None` when the layers hold the lasers (V16, V17, read with `LaserCollector::read_layer`) and `Some(group)` when the lasers hold the layers (V18, read with `LaserCollector::read_layer_across`). A `ChannelSpec` with an empty `group` is a dataset of the laser's group itself.
2. **Write `read.rs`, `layers.rs` and `lasers.rs`.** Produce `BuildMeta` and `LayerDetail`. Keep everything you do not type in `extra` with the `hdf5::keep_*` helpers, so nothing the file holds is dropped. Record a read that failed as `Origin::not_read(&error)`, never as a sentence.
3. **Write `walk.rs`.** Implement the toolkit's `Walk` trait so the source can open lazily:

   ```rust
   impl Walk for VnnWalk {
       fn overview(&self) -> Result<BuildOverview, Error> { /* the build's own level and the layer ids */ }
       fn layer(&self, id: LayerId) -> Result<LayerDetail, Error> { /* one layer */ }
       fn full(&self) -> Result<BuildMeta, Error> { /* every layer */ }
   }
   ```

4. **Write `parameters.rs`** if the version stores a calibration, into `LaserParameters`.

## Step 6: read the samples

Implement the column engine's `Locator` in `columns.rs`. The locator only says which dataset holds a column; the engine handles ranges, blocks, the cache, precision, cancellation and errors.

```rust
impl Locator for VnnLocator {
    fn version(&self) -> &str {
        KEY
    }

    fn locate(&self, request: &ColumnRequest) -> Result<Located, Error> {
        let layer = self.meta.layer(request.layer)?;
        locate(layer.as_deref(), &self.mount, &self.layout, request)
    }

    fn locate_grid(&self, request: &GridRequest) -> Result<Located, Error> {
        locate_grid(&self.meta.overview(), &self.mount, &GRID_HOME, request)
    }
}
```

This is V17's locator. Ask the shared `Meta` for the **one layer** the request names; calling `build()` here would read every layer. If the version has events or images, wrap `SampleSource` in a source of your own and answer `read_events` and `read_image` there, as `V17Source` and `V18Source` do. A version without grids leaves `locate_grid` to its default, as V18 does.

A column stored in the delta + zigzag coding needs nothing from the locator: the engine sees the dataset's attributes and decodes it.

## Step 7: the adapter set

In `mod.rs`, declare the key, the name, the set and the reader:

```rust
pub const KEY: &str = "NN";
pub const NAME: &str = "vNN";

pub fn adapter_set() -> AdapterSet {
    AdapterSet::builder(KEY, NAME, MarkerPlace::new(layout::MOUNT, layout::MARKER))
        .container(ContainerKind::Archive) // only if the version lives in an .lbl archive
        .capabilities(Capabilities::new().with(Direction::Read, Feature::Samples))
        .reader(reader)
        .without_writer("...")
        .without_patcher("...")
        .build()
        .expect("the adapter set is whole")
}

fn reader(mount: &Group) -> Result<Box<dyn BuildSource>, Error> {
    let walk = walk::VnnWalk::open(mount)?;
    let meta = Meta::lazy(Arc::new(walk))?;
    let locator = columns::VnnLocator::with_meta(Arc::clone(&meta), mount.clone());
    Ok(Box::new(SampleSource::with_meta(meta, locator)))
}
```

- **Capabilities:** declare only what the reader actually returns. Add a feature when the phase that returns it lands.
- **Container:** the default is `ContainerKind::BareHdf5`. A version that lives in an archive says `ContainerKind::Archive`; a file of the other kind is then refused with `WrongContainer`.
- **Writer and patcher:** declare them unsupported with a reason. `build()` refuses an undeclared surface or a blank reason.

### The registered writer and a writer implementation

These are two different things:

| | Registered writer surface | A writer implementation in the folder |
|---|---|---|
| Where | `AdapterSet::writer()`, a `Surface<Infallible>` | A module of the version's folder, such as [`v18/write.rs`](../../../../rust/io/src/adapters/v18/write.rs) |
| Today | Always `Unsupported { reason }`; `resolve_for_create` answers `UnsupportedInVersion` | V18 has one, `BuildWriter`. It is not registered and not reachable from the facade |
| Contract | Will be the stable way to write a version | Provisional; can change in any release |

V18 declares `.without_writer("the V18 writer arrives with IP-08")` even though its writer module exists. Registering a writer needs the surface to take a provided value, which is IP-08's work. See [IO: the V18 adapter](../../reference/io-v18.md#module-write-provisional).

### A worked example: V18

V18 is the first version that lives in an `.lbl` archive, and the one to copy for another. Its folder shows:

- `.container(ContainerKind::Archive)` in the set, so a bare HDF5 file of that version is refused with `WrongContainer`.
- A `LaserLayout` with `lasers_group`, for lasers that hold their layers.
- A sample period read from the mount (`PeriodFn` ignores the laser number).
- A source of its own (`V18Source`) that answers `read_events` from build-wide sensor columns, by layer label or by time.
- Everything it does not type kept in `extra`, and archive members (images, logs) left to the archive.

Read [IO: the V18 adapter](../../reference/io-v18.md) beside [`rust/io/src/adapters/v18`](../../../../rust/io/src/adapters/v18) and its tests in [`v18_adapter.rs`](../../../../rust/io/tests/v18_adapter.rs).

## Step 8: register it

Two lines, both in the IO crate:

1. `pub mod vNN;` in [`adapters/mod.rs`](../../../../rust/io/src/adapters/mod.rs).
2. One `register` call in `build_production` in [`registry.rs`](../../../../rust/io/src/dispatch/registry.rs), beside the existing ones:

   ```rust
   registry
       .register(crate::adapters::v17::adapter_set())
       .expect("the production list names each version once");
   ```

`every_adapter_folder_is_registered_exactly_once` fails if a folder (other than `mock`) is missing from that list or is in it twice.

Nothing else changes: not the dispatcher, not the facade, and not a consumer. `supported_versions()` and `library_versions()` report the new version because they are derived from the registry.

## Step 9: tests

Write the adapter's tests in [`rust/io/tests`](../../../../rust/io/tests), named `vNN_<topic>.rs` like the existing ones. Cover at least:

| Claim | How the existing adapters test it |
|---|---|
| It is registered under its key, with its name, marker place and capabilities. | `the_v16_adapter_is_registered_under_16`, `v16_declares_samples_and_correction_grids_and_nothing_else` in [`v16_adapter.rs`](../../../../rust/io/tests/v16_adapter.rs) |
| A writer is not offered. | `create_16_is_unsupported_in_version`: `resolve_for_create` answers `UnsupportedInVersion` |
| The miniature conforms, part by part as the adapter grows. | `check_parts(&build, &expectation, &[Part::Build, Part::Layers])`, then `check` for all parts |
| The samples conform. | `check_columns(source, &expectation)`, and `check_grids`, `check_event_columns`, `check_image_regions` where they apply |
| The reports conform. | `check_validation`, `check_availability` |

A conformance test reads like this:

```rust
let opened = open(production(), miniature_path(miniature::V16)).expect("the V16 miniature opens");
let build = opened.source().build().expect("the metadata");
let expectation = Expectation::load(&expectations_dir().join("v16.json")).expect("the expectation file");
let found = check_parts(&build, &expectation, &[Part::Build, Part::Layers]);
assert!(found.is_empty(), "the build and the layers do not conform:\n  {}", found.join("\n  "));
```

Then run the whole IO suite, which includes the isolation guards:

```text
cargo test -p build-log-io
```

## Trying a version before it is real

The mock version (`9001`, in [`adapters/mock`](../../../../rust/io/src/adapters/mock)) and the range 9000 to 9999 are reserved for test-only versions. They are registered only by injection and never reach `production()`.

- `mock::adapter_set_for(key)` makes a mock version with any key in the range.
- `mock::adapter_set_in(key, ContainerKind::Archive)` makes one that lives in an archive, which is how the container rules are tested without a real archive version.
- The facade's `build_log::testing` module offers the same to a consumer (`mock_registry`, `write_mock_file`).

## Pitfalls

- **Writing the adapter before the expectation file** means the adapter is checked against itself. Commit the miniature and the expectation first.
- **Reusing another version's file** with `#[path]` or `include!` fails the borrowing guard. Move shared code to the toolkit once two versions need it.
- **Declaring a capability the reader does not return yet** misleads consumers. Declare it when it works.
- **Absolute paths.** A path that starts at the file's root breaks `open_at` on a nested mount. Always start from the mount.
- **Forgetting the registry line** compiles fine; the registration guard catches it.

## Next

[Processing internals](processing-internals.md): how processing stages are designed and verified.

## See also

- [IO reference](../../reference/io.md): the registry, `VersionKey` and the facade's open functions.
- [IO: the V18 adapter](../../reference/io-v18.md): a worked example of an archive-based version.
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `Capabilities`, `Feature`, `ContainerKind` and the error kinds dispatch returns.
- [Facade reference](../../reference/facade.md): `open_with`, `supported_versions` and the `testing` module.
- [IO internals](io-internals.md): dispatch, the toolkit and the column engine.
