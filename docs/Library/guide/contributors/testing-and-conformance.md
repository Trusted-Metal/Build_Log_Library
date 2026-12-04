# Testing and conformance

This page is for contributors who write or run tests. It covers how tests are named and placed, the guard tests that protect the architecture, the test data and the test kit, and the conformance crate that holds every adapter to independently recorded facts.

## Test conventions

### A test states a claim

- **The name is a sentence in snake_case that says what is true**, so a failure reads as a broken claim. Examples from the repository: `layering_is_one_way`, `large_fixture_is_none_when_the_variable_is_unset`, `adding_a_version_touches_only_its_own_adapter`, `a_v16_file_opens_as_schema_16_with_the_v16_adapter`.
- **One claim per test.** If a name needs "and", consider two tests. A guard that checks a rule together with its synthetic violation is the usual exception.
- **A rule is shown to fail.** A guard test has a companion that feeds the rule a case made to break it and asserts the guard names the offender (see [Guards](#guards)).
- **The module documentation of a test file lists its claims**, so the file reads as a specification.

### Where tests live

| Kind | Where | Example |
|---|---|---|
| Unit tests | Inline, in a `#[cfg(test)] mod tests` at the bottom of the source file they test. | [`rust/io/src/version.rs`](../../../../rust/io/src/version.rs), [`rust/processing/src/stage.rs`](../../../../rust/processing/src/stage.rs) |
| Integration tests | The crate's `tests/` folder, one file per topic. They use the crate's public surface (the IO crate's hidden modules are public for this reason). | [`rust/io/tests`](../../../../rust/io/tests) |
| Architecture guards | [`rust/build-log/tests`](../../../../rust/build-log/tests), because the facade's tests see the whole workspace. | `architecture.rs` |
| Shared test helpers | A `common/` or `support/` module inside a crate's `tests/`. | [`rust/io/tests/common`](../../../../rust/io/tests/common), [`rust/build-log/tests/support`](../../../../rust/build-log/tests/support) |
| Test data | [`testdata/`](../../../../testdata), reached through the test kit's constants, never through a literal path. | `miniature_path(miniature::V16)` |

## Guards

A **guard** is a test that protects a rule nobody should be able to break silently. Every guard works on a parsed model of what it checks (a workspace from `cargo metadata`, a source file as text, a folder of files), so it can be run on the real repository **and** on a hand-made violation.

| Rule | Guard on the real repository | Negative test (a violation made for it) | File |
|---|---|---|---|
| Crates depend only along allowed edges; the model has no HDF5; processing does not reach IO; no machine-configuration crate; `schema/` stays top-level; every crate states its layer; MSRV and lints are set | `layering_is_one_way`, `model_has_no_hdf5_dependency`, `processing_does_not_depend_on_io`, `no_mcf_dependency`, `spec_directory_is_outside_language_directories`, `every_lib_rs_states_its_layer_and_what_it_may_depend_on`, `msrv_recorded_and_set` and others | `each_guard_rejects_a_synthetic_violation`, `the_healthy_workspace_passes_every_guard`, `layering_guard_accepts_the_conformance_crate_and_rejects_other_edges` | [`architecture.rs`](../../../../rust/build-log/tests/architecture.rs), [`guards_reject_violations.rs`](../../../../rust/build-log/tests/guards_reject_violations.rs) |
| The model's six policy rules and its module list | `enums_are_non_exhaustive_or_marked_closed` and the other rule tests | `each_policy_guard_rejects_a_synthetic_violation`, `a_comment_or_a_string_does_not_hide_or_invent_a_violation` | [`policy_guards.rs`](../../../../rust/model/tests/policy_guards.rs) |
| Adapters stay isolated; every folder is registered once; layout names stay in `layout.rs`; the toolkit holds only shared code | `adapter_does_not_reference_other_versions`, `every_adapter_folder_is_registered_exactly_once`, `layout_names_appear_only_in_the_layout_module`, `the_toolkit_holds_only_what_two_versions_use` | `the_guard_rejects_an_adapter_made_to_break_it`, `the_layout_guard_rejects_a_name_outside_the_layout_module`, `the_sharing_guard_rejects_a_toolkit_made_to_break_it` and others | [`adapter_isolation.rs`](../../../../rust/io/tests/adapter_isolation.rs) |
| The primitives, the engine, the toolkit and the dispatcher name no layout | `no_layout_name_appears_in_the_primitives`, `the_engine_names_no_layout_word`, `the_toolkit_names_no_layout_word`, `the_dispatcher_holds_no_layout_names` | `the_guard_rejects_a_source_made_to_break_it`, `the_scan_of_a_folder_rejects_a_source_made_to_break_it` | [`primitives_layout_guard.rs`](../../../../rust/io/tests/primitives_layout_guard.rs) |
| A failed read is a typed origin, not a sentence | `no_free_text_not_read_origin_remains` | `the_guard_rejects_a_source_made_to_break_it` | [`typed_origins_guard.rs`](../../../../rust/io/tests/typed_origins_guard.rs) |
| Every relative link and `#anchor` in every Markdown file resolves | `documentation_links_resolve` | `a_broken_link_of_each_kind_is_found`, `heading_anchors_follow_githubs_rules` | [`documentation.rs`](../../../../rust/build-log/tests/documentation.rs) |
| The miniatures and the vectors match their hashes and budgets | `testdata_matches_checksums`, `the_vectors_match_their_checksums` | `each_way_a_folder_can_be_wrong_is_found`, `a_correct_folder_has_no_problems` | [`testdata_checksums.rs`](../../../../rust/testkit/tests/testdata_checksums.rs) |
| Every Rust file below `rust/` starts with the licence header; `LICENSE` is the Consortium licence | `every_rust_file_of_the_library_has_the_licence_header`, `the_licence_file_is_there_and_is_the_consortium_licence` | `the_check_names_a_file_without_the_header_and_accepts_every_platforms_line_endings` | [`licence_header.rs`](../../../../rust/testkit/tests/licence_header.rs) |
| The vendored corrector matches its hashes and its record, has no C interface, and `processing` depends on it with `default-features = false`; the copy is a release | `the_vendored_corrector_matches_its_record`, `the_vendored_copy_is_a_release` | `a_changed_file_is_caught`, `a_missing_file_is_caught`, `a_dependency_that_turns_the_defaults_on_is_caught`, `a_copy_that_holds_the_c_interface_files_is_caught` and others | [`vendored_corrector.rs`](../../../../rust/testkit/tests/vendored_corrector.rs) |
| Each feature combination of the facade builds | `every_feature_combination_in_the_matrix_builds`, `no_default_features_leaves_the_model_only` | none (it is a build check) | [`feature_matrix.rs`](../../../../rust/build-log/tests/feature_matrix.rs) |

### The architecture guards in detail

1. [`support/mod.rs`](../../../../rust/build-log/tests/support/mod.rs) holds the guards as pure functions over a `Workspace`, a small model of the packages and their dependencies. `load_workspace` builds it from `cargo metadata`.
2. `architecture.rs` runs each guard on the real workspace.
3. `guards_reject_violations.rs` builds a healthy `Workspace` by hand, shows that it passes, then breaks it one rule at a time and checks that each guard names the offender.
4. **The allowed dependencies are data**, in [`allowed_dependencies.json`](../../../../rust/build-log/tests/data/allowed_dependencies.json): one rule per edge, with its kinds (`normal`, `dev`) and whether it must be optional. A new crate adds lines there and changes no code.

### Writing a new guard

1. Write the check as a function from a parsed model (or source text) to a list of violations, each naming the offender.
2. Run it on the real thing, and assert the list is empty.
3. Feed it at least one hand-made violation per rule, and assert the offender is named.
4. For guards that read Rust source as text, use `build_log_testkit::scan::code_of(text, keep_strings)`. It blanks comments (and, if asked, string contents) and keeps every line break, so a name in a comment does not count and line numbers stay correct.

### Links in documentation

`documentation_links_resolve` checks every relative link in every Markdown file of the repository. A link must point to a file or folder in the repository (tracked, or new and not ignored), and a `#fragment` must name a heading of the target. Its anchor rule follows GitHub: lower case; letters, digits, `-` and `_` kept; spaces become `-`; everything else dropped; a repeated heading gets `-1`, `-2`. Links inside fenced code blocks are ignored.

### The licence and the vendored corrector

Two guards in the test kit hold files that are not the library's code:

- `licence_header.rs` fails and names every Rust file below `rust/` that does not start with the licence header. The vendored corrector is not checked there. Fix a failure by copying the header from the top of any other file.
- `vendored_corrector.rs` holds `vendor/tmscanfieldcorrector/` to its hashes and its record. The copy is never edited by hand: fix a failure by refreshing it with `vendor/refresh-corrector.sh`.

Both are described in [Licensing and vendoring](licensing-and-vendoring.md).

## Test data

### Three tiers

| Tier | Where | Who reads it |
|---|---|---|
| 1. **Miniatures** | [`testdata/`](../../../../testdata), committed | Every test, and CI. The only files CI reads. |
| 2. **Large local fixtures** | `fixtures/` (git-ignored), or the folder named by `BUILD_LOG_FIXTURES_DIR` | Tests that need realistic scale. They skip when the file is not there. |
| 3. **Untrimmed originals** | not in the repository | No Rust code. |

### The miniatures

Each miniature is a small, redacted HDF5 file with the structure of a real file. The test kit names each one with a constant in `build_log_testkit::miniature`:

| Constant | File | What it is |
|---|---|---|
| `V16` | `v16.h5` | V16, trimmed from a 200-layer build |
| `V17_MARCH` | `v17_march.h5` | V17 in an earlier writer's form, trimmed from a 2,110-layer build |
| `V17_MOCK` | `v17_mock.h5` | V17 as the current writer produces it, from a mock capture |
| `V17_OCT15` | `v17_oct15.h5` | V17 from a real machine build, with an empty second laser |
| `V17_TRIGGERED_2026_10_19` | `v17_triggered_2026_10_19.h5` | V17 with the OPC UA join output: one layer, both lasers |
| `V17_2026_08_18_IMAGES` | `v17_2026_08_18_images.h5` | V17 with camera images and OPC UA events in each layer |
| `V17_SPECIAL_LAYERS` | `special_layers_v17.h5` | Layers around a long pause and a laser that did not fire |
| `V18` | `v18.h5` | V18, which is provisional |

Rules for the miniatures:

- **Each `.h5` has a `.sidecar.json`** beside it that records where it was cut from and what was redacted, and **a line in [`testdata/SHA256SUMS`](../../../../testdata/SHA256SUMS)** in `sha256sum` format.
- **Budgets:** at most `MINIATURE_FILE_LIMIT_BYTES` (12 MB) per file and `MINIATURE_TOTAL_LIMIT_BYTES` (75 MB) in all.
- **A miniature is committed and never rebuilt.** HDF5 does not write the same bytes twice, so a rebuilt file would change its hash. Changing one needs the owner's approval and a new line in `SHA256SUMS`.
- `testdata_matches_checksums` runs on every operating system in CI, which also proves a checkout did not change a byte (`*.h5` is marked binary in [`.gitattributes`](../../../../.gitattributes)).

[`testdata/`](../../../../testdata) also holds the expectation files (`expectations/`, see below), the processing vectors (`vectors/`, with their own `SHA256SUMS`; see [Processing internals](processing-internals.md)), and `primitives.json`, the oracle of the HDF5 primitives' tests.

### The vectors

The vectors are JSON files of cases in [`testdata/vectors`](../../../../testdata/vectors). Each case holds its inputs and the outputs that Vision's own code returned for them. They are generated in Vision, never written by hand, and each has a line in [`testdata/vectors/SHA256SUMS`](../../../../testdata/vectors/SHA256SUMS). The library's tests compare their results with them bit for bit.

| File | What it covers | Cases (pure, on miniatures) | Run by |
|---|---|---|---|
| `read_selection.json` | The read selection: a stride and the laser-state filter | 15, 20 | `rust/io/tests/read_selection_vectors.rs` |
| `z_conversion.json` | Z calibration and conversion to millimetres | 24, 12 | `z_conversion_vectors.rs` in `rust/processing/tests` and `rust/build-log/tests` |
| `time_shift.json` | Timing offsets and time shift | 67, 15 | `time_shift_vectors.rs`, in both folders |
| `spot_size_resolver.json` | Resolving the beam model | 50, 11 | `spot_size_resolver_vectors.rs`, in both folders |
| `spot_size_kernel.json` | The spot size kernel | 29, 11 | `spot_size_kernel_vectors.rs`, in both folders |
| `xy_correction.json` | The XY correction, Identity pipeline only | 23, 25 | `xy_correction_vectors.rs`, in both folders (the processing test runs 22 of the pure cases) |
| `xy_bitsgrid.json` | The XY correction with BitsGrid: `CorrectionMode::Grid` with a bits-domain grid | 24, 25 | `xy_bitsgrid_vectors.rs`, in both folders (the processing test runs all 24 pure cases) |

Four of the miniature cases of each XY file are recorded sample by sample. An XY case also records which pipeline converted and, for a case on a file, Vision's warnings about a correction that was not applied; the library compares those too. **Do not edit a vector.** A change is a new file generated in Vision, a reviewed diff and a new line in `SHA256SUMS`. See [`testdata/README.md`](../../../../testdata/README.md) for where each file was made.

### The test kit

`build-log-testkit` ([`rust/testkit/src/lib.rs`](../../../../rust/testkit/src/lib.rs)) is a dev-dependency only. It depends on no workspace crate, so a crate that uses it is not compiled twice in its own tests.

| Item | What it gives |
|---|---|
| `repo_root()`, `testdata_dir()` | The repository root and `<repo>/testdata`, found from the crate's own location, so they do not depend on the working directory. |
| `miniature_path(name)` | `<repo>/testdata/<name>`. A path, not a check. |
| `FIXTURES_ENV` | `"BUILD_LOG_FIXTURES_DIR"`. |
| `fixtures_dir()` | The value of `BUILD_LOG_FIXTURES_DIR` if set and not empty, else `<repo>/fixtures`. |
| `large_fixture(name)` | The path of a large fixture inside that folder, or `None` if the file is not there. |
| `skip_message(reason)` | The line a skipped test prints: `SKIPPED: <reason>`. |
| `skip_unless!(condition, "reason {}", detail)` | Prints the skip line to standard error and returns, unless the condition holds. |
| `large_fixture_or_skip!("extracts/v16_layer_1.h5")` | The path of a large fixture, or prints a skip line that names the folder and the variable, and returns. |
| `scan::code_of(text, keep_strings)` | Rust source with comments blanked, for guards. |

A Rust test cannot be marked skipped, so a test that cannot run prints its reason and returns. Both macros must be used in a function that returns `()`:

```rust
use build_log_testkit::large_fixture_or_skip;

#[test]
fn the_trimmed_v16_file_reads_every_column() {
    let path = large_fixture_or_skip!("Build Log Fixtures/V16_trimmed_fixture.h5");
    // ... open `path` and check it
}
```

To run the large-fixture tests, point the variable at your fixtures folder:

```text
$env:BUILD_LOG_FIXTURES_DIR = "D:\fixtures"        # PowerShell
export BUILD_LOG_FIXTURES_DIR=/data/fixtures       # bash
cargo test --workspace -- --nocapture
```

## The conformance crate

`build-log-conformance` ([`rust/conformance`](../../../../rust/conformance)) states **what the model must show** for each committed miniature, and checks a build against it. It never says how an adapter reads a file, so every adapter of every version is held to the same facts.

- It depends on `build-log-model` only (plus `serde_json` with `float_roundtrip` to read numbers exactly, and `sha2` for fingerprints).
- The IO, processing and facade crates use it as a **dev**-dependency.

### Expectation files

An expectation file in [`testdata/expectations`](../../../../testdata/expectations) is written by an independent script from the miniature alone and never edited by hand. It holds no sample value: columns, frames and grids are described by fingerprints.

| Item | What it does |
|---|---|
| `Expectation::parse(text)`, `Expectation::load(path)` | Read one file. Refuses an `expectations_version` other than `EXPECTATIONS_VERSION` (1). |
| `Expectation::miniature()` | The name of the miniature the file describes. |
| `expectations_dir()` | `<repo>/testdata/expectations`. |
| `load_all()` | Every expectation file, sorted by name. |

### Checking metadata

| Item | What it does |
|---|---|
| `check(meta, expectation)` | Every way a `BuildMeta` does not conform, as lines that say what was found and what was expected. Empty when it conforms. |
| `check_parts(meta, expectation, parts)` | The same for the named parts only, so an adapter built in steps asserts what it implements so far. The parts together are the whole. |
| `Part` | `Build`, `Context`, `Layers`, `Lasers`, `Parameters`, `Sensors`, `Events`; `Part::ALL` lists them in report order. |
| `check_validation(source, expectation)`, `check_availability(source, expectation)` | The validation and availability reports of a `BuildSource` against the expected ones. |
| `synthesise(expectation)` | A `BuildMeta` made straight from an expectation. This is how the checks themselves are tested: a synthesised build passes, and the same build with one thing changed fails. |

### Checking bulk data by fingerprint

Each check reads the data in full from a `ColumnSource`, computes its fingerprint the same way the script did from the file, and compares.

| Check | Fingerprint type | What the fingerprint holds |
|---|---|---|
| `check_columns(source, expectation)` | `Fingerprint` | `count`, `stored_as`, `min`, `max`, the first and last three values, and the SHA-256 of the values' little-endian bytes |
| `check_event_columns(source, expectation)` | `EventFingerprint` | The same idea for one place of one OPC UA series (times, values as text, a task's start and stop), plus a check that the typed view matches the series' declared type |
| `check_image_regions(source, expectation)` | (frame expectations) | A frame's dimensions and the fingerprint of its pixels row by row, plus a check that a rectangle of the frame equals the same rectangle cut from the whole frame, which catches a rows-and-columns mix-up |
| `check_grids(source, expectation)` | `GridFingerprint` | `count`, `stored_as`, `not_a_number`, `min`, `max` of the numbers, and the SHA-256 of the exact stored bytes, NaNs included |

`column_expectations`, `event_expectations`, `frame_expectations` and `grid_expectations` list what an expectation file asks for, if a test wants to iterate itself.

### Vectors

The `vectors` module reads the processing vectors and compares results bit for bit. It is described in [Processing internals](processing-internals.md).

### How an adapter test uses it

```rust
use build_log_conformance::{check_parts, expectations_dir, Expectation, Part};

#[test]
fn the_v16_build_and_layers_equal_the_expectation() {
    let opened = open(production(), miniature_path(miniature::V16)).expect("the V16 miniature opens");
    let build = opened.source().build().expect("the metadata");
    let expectation =
        Expectation::load(&expectations_dir().join("v16.json")).expect("the V16 expectation file");
    let found = check_parts(&build, &expectation, &[Part::Build, Part::Layers]);
    assert!(found.is_empty(), "the build and the layers do not conform:\n  {}", found.join("\n  "));
}
```

Print every line on failure, not just the first: one run then shows everything that is wrong.

## Running the tests

| Command | What it runs |
|---|---|
| `cargo test --workspace` | Everything that can run on this machine. |
| `cargo test --workspace -- --nocapture` | The same, and shows the `SKIPPED:` reasons. |
| `cargo test -p build-log-model` | The model and its policy guards. No libhdf5 needed. |
| `cargo test -p build-log-io` | The primitives, dispatch, the adapters, the engine and the IO guards. |
| `cargo test -p build-log-processing` | The pure vector cases. No libhdf5 needed. |
| `cargo test -p build-log` | The architecture and documentation guards, the feature matrix, and the vector cases on miniatures. |
| `cargo test -p build-log-testkit` | The test kit, the checksums of the miniatures and the vectors, the licence header and the vendored corrector. |
| `cargo test -p build-log --test documentation` | Only the link check, after editing documentation. |

On a machine without libhdf5, add `--features build-log/static-hdf5` to each command that builds the IO crate (see [Repository and build](repository-and-build.md)).

## Pitfalls

- **A literal path to a miniature** breaks when the working directory changes. Use `miniature_path(miniature::...)`.
- **A test that needs a large fixture must skip, not fail**, when the fixture is missing. Use `large_fixture_or_skip!`.
- **A skip is silent without `--nocapture`.** A test that "passes" may not have run.
- **Editing an expectation file by hand** defeats its purpose. Regenerate it from the miniature.
- **Comparing samples by value in an expectation** is not possible: they are fingerprinted. Add or change the fingerprint through the generating script.
- **A broken link or anchor anywhere in the repository** fails `documentation_links_resolve`, including in these pages.
- **A new Rust file without the licence header** fails `every_rust_file_of_the_library_has_the_licence_header`. Copy the header from the top of any other file.

## Next

[Status and roadmap](status-and-roadmap.md): what exists and what is not built yet.

## See also

- [Facade reference](../../reference/facade.md): the `testing` module for a consumer's own tests.
- [Testing a consumer](../tasks/testing-a-consumer.md)
- [Licensing and vendoring](licensing-and-vendoring.md): the licence header and the vendored corrector.
- [Columns and selection](../../reference/model/columns-selection.md): `ColumnSource` and `InMemorySource`, which tests use to serve columns without a file.
- [Availability and validation](../../reference/model/availability-validation.md): the reports that `check_validation` and `check_availability` compare.
