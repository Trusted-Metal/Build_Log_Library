# Repository and build

This page is for contributors. It covers how the workspace is laid out, how to build and test it with or without a system libhdf5, what CI checks, how to write commit messages, and how releases are made.

## The workspace

The repository is one Cargo workspace. The root [`Cargo.toml`](../../../../Cargo.toml) lists `members = ["rust/*"]`, so every folder under `rust/` is a crate of the workspace. It also lists `exclude = ["vendor/tmscanfieldcorrector"]`: the vendored corrector is a path dependency of `build-log-processing`, not a member, so the workspace's tests, lints and version sync are about the library's own crates. These settings are shared by every crate:

| Setting | Value | Where |
|---|---|---|
| Version | `0.1.0-rc.11` (one version for every crate) | `[workspace.package] version` |
| Edition | 2021 | `[workspace.package] edition` |
| Minimum supported Rust version (MSRV) | 1.85.1 | `[workspace.package] rust-version` |
| Lint | `unsafe_code = "deny"` | `[workspace.lints.rust]`; every crate opts in with `[lints] workspace = true` |
| HDF5 binding | `hdf5-metno` 0.12, renamed `hdf5` | `[workspace.dependencies]` |
| Publishing | none: every crate has `publish = false` | each crate's `Cargo.toml` |

### The crates

| Folder | Package | Role | Normal dependencies inside the workspace |
|---|---|---|---|
| [`rust/model`](../../../../rust/model) | `build-log-model` | The Common Data Model: plain types, no I/O, no HDF5. Builds for `wasm32`. | none |
| [`rust/archive`](../../../../rust/archive) | `build-log-archive` | The `.lbl` archive: reading members, sealing, unsealing, packing. No HDF5. | model |
| [`rust/io`](../../../../rust/io) | `build-log-io` | The HDF5 primitives, the column engine, dispatch, the version adapters and the container. | model, archive |
| [`rust/processing`](../../../../rust/processing) | `build-log-processing` | Derived computation over model values. No HDF5. | model (and the vendored corrector, outside the workspace) |
| [`rust/build-log`](../../../../rust/build-log) | `build-log` | The facade that consumers depend on. Re-exports the model at its root and the other layers behind features. | model; archive, io, processing (all optional) |
| [`rust/conformance`](../../../../rust/conformance) | `build-log-conformance` | Dev-only. Holds what the model must show for each committed miniature, and reads the processing vectors. | model |
| [`rust/testkit`](../../../../rust/testkit) | `build-log-testkit` | Dev-only. Finds the test data and lets a test skip. | none |

The allowed edges are data, not code. They are in [`allowed_dependencies.json`](../../../../rust/build-log/tests/data/allowed_dependencies.json), and the test `layering_is_one_way` in [`architecture.rs`](../../../../rust/build-log/tests/architecture.rs) fails on any edge that no rule names.

```mermaid
flowchart BT
    model["build-log-model"]
    archive["build-log-archive"]
    io["build-log-io"]
    processing["build-log-processing"]
    facade["build-log (facade)"]
    conformance["build-log-conformance (dev)"]
    testkit["build-log-testkit (dev)"]
    archive --> model
    io --> model
    io --> archive
    processing --> model
    facade --> model
    facade -. "feature archive" .-> archive
    facade -. "feature hdf5" .-> io
    facade -. "feature processing" .-> processing
    conformance --> model
```

Arrows point from a crate to what it depends on. Dashed arrows are optional and sit behind a feature. The dev-only crates are used as dev-dependencies: `build-log-testkit` by model, io, processing and the facade, and `build-log-conformance` by io, processing and the facade. Nothing inside the workspace depends on the facade.

### Other top-level folders

| Folder | What it holds |
|---|---|
| [`testdata/`](../../../../testdata) | The committed miniatures, their expectation files, the primitives oracle and the processing vectors. See [Testing and conformance](testing-and-conformance.md). |
| [`vendor/`](../../../../vendor) | A read-only copy of the corrector `tmscanfieldcorrector`, its hashes and its record, and the script that refreshes it. Excluded from the workspace. See [Licensing and vendoring](licensing-and-vendoring.md). |
| [`LICENSE`](../../../../LICENSE) | The Consortium Shared-Source and Derivative Works License Agreement. |
| [`schema/`](../../../../schema) | Reserved for the language-neutral specification. It holds no schema yet. A guard keeps it at the top level and out of `rust/`. |
| [`.github/`](../../../../.github) | The CI workflow, its helper scripts and the pull request template. |
| `docs/` | The documentation, including these pages. |
| [`package.json`](../../../../package.json), [`tooling/`](../../../../tooling) | The Node tooling for commit linting and releases. It holds no library code. |

## Toolchain and MSRV

- CI builds with the latest stable Rust (`dtolnay/rust-toolchain@stable`), and the `Minimum Rust` job also tests the workspace on the MSRV.
- The MSRV is **1.85.1**. It is the oldest compiler that builds and tests the workspace, and the HDF5 binding declares the same number.
- The MSRV is recorded twice: in `rust-version` in the root `Cargo.toml`, and in the root README. The test `msrv_recorded_and_set` in [`architecture.rs`](../../../../rust/build-log/tests/architecture.rs) checks that the README states it and that every crate sets `rust-version.workspace = true`.
- **The `Minimum Rust` CI job proves it.** It reads `rust-version` from the root `Cargo.toml`, installs that toolchain, and runs `cargo test --locked --workspace` on Ubuntu. Raising the MSRV is one edit in `Cargo.toml`.
- The workspace uses `resolver = "3"`, which picks for each dependency the newest version that builds on `rust-version`. So adding a dependency or running `cargo update` does not lift `Cargo.lock` above the MSRV.
- Unsafe code is denied in every crate. The model, processing, conformance and facade crates go further with `#![forbid(unsafe_code)]`. The IO crate stays at `deny` because the `hdf5-metno` wrapper means it needs no unsafe code of its own. The test `unsafe_code_is_forbidden_where_the_decision_says` checks this.

## Installing libhdf5

The IO crate links libhdf5, so anything that builds the IO crate (and so the facade with its default features) needs it. There are two ways to provide it.

### Option 1: a system libhdf5

Install it the way CI does:

| System | Steps |
|---|---|
| Debian, Ubuntu | `sudo apt-get install libhdf5-dev`. The Debian bookworm leg of CI also installs `pkg-config`. |
| Windows | 1. `vcpkg install hdf5:x64-windows`. <br>2. Set `HDF5_DIR` to `<vcpkg root>\installed\x64-windows`. CI first checks that `include\H5pubconf.h` is there. <br>3. Put `<vcpkg root>\installed\x64-windows\bin` on `PATH` so the DLLs are found at run time. |

### Option 2: compile libhdf5 from source

The `static-hdf5` feature compiles libhdf5 from source and links it in. Use it on a machine with no libhdf5 installed.

- It is defined in [`rust/io/Cargo.toml`](../../../../rust/io/Cargo.toml) as `static-hdf5 = ["hdf5/static", "hdf5/zlib"]`. The zlib part is there because the files are gzip-compressed.
- The facade forwards it: `build-log/static-hdf5` turns on `hdf5` and `build-log-io/static-hdf5`.
- It needs CMake and a C compiler. The first build takes a few minutes and leaves the result in `target/`, so later builds are fast.

### The libhdf5 minimum

The oldest libhdf5 the library supports is **1.10.8**. There is no maximum.

| Where | What it does |
|---|---|
| `LIBHDF5_MINIMUM` in [`version.rs`](../../../../rust/io/src/version.rs) | Declares the minimum once, as `Libhdf5Version::new(1, 10, 8)`. |
| `open_file` in [`hdf5/file.rs`](../../../../rust/io/src/hdf5/file.rs) and `create_working_file` in [`container/working.rs`](../../../../rust/io/src/container/working.rs) | Check the linked libhdf5 against the minimum **before** touching the file. An older library is `UnsupportedInVersion`, and the error names both versions. |
| `env.LIBHDF5_MINIMUM` in [`rust.yml`](../../../../.github/workflows/rust.yml) | The same number for CI. The test `the_minimum_declared_in_ci_is_the_one_the_library_declares` in [`libhdf5_minimum.rs`](../../../../rust/io/tests/libhdf5_minimum.rs) keeps the two equal. |
| [`report-libhdf5.sh`](../../../../.github/scripts/report-libhdf5.sh) | Runs on every CI test leg. It asks the linked library for its version, writes a report, and fails the leg if the version is older than the minimum. With `--exactly X.Y.Z` it also fails on any other version. |
| [`examples/libhdf5_version.rs`](../../../../rust/io/examples/libhdf5_version.rs) | The program the script runs. It prints `major.minor.micro` and accepts `--at-least` and `--exactly`. |

To check your own machine:

```text
cargo run -p build-log-io --example libhdf5_version -- --at-least 1.10.8
```

On a machine without libhdf5, the script reads extra cargo arguments from `LIBHDF5_CARGO_ARGS`, for example `--features static-hdf5`.

## Building and testing

With a system libhdf5:

```text
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt -- --check
```

Without a system libhdf5, add `--features build-log/static-hdf5` to each command that builds:

```text
cargo build --workspace --features build-log/static-hdf5
cargo test --workspace --features build-log/static-hdf5
cargo clippy --workspace --all-targets --features build-log/static-hdf5 -- -D warnings
cargo fmt -- --check
```

Other useful commands:

| Command | What it does |
|---|---|
| `cargo test --workspace -- --nocapture` | Also prints the `SKIPPED: <reason>` lines of tests that could not run. |
| `cargo test -p build-log --test feature_matrix` | Builds the facade with each feature combination of the matrix (see below). |
| `cargo check --target wasm32-unknown-unknown -p build-log-model` | Proves the model still builds for the web. |
| `cargo test -p build-log-io --features static-hdf5` | The IO crate with libhdf5 compiled from source, as the advisory CI job runs it. |

CI adds `--locked` to every cargo command, so a change that needs a different `Cargo.lock` must commit it.

### The feature matrix

[`feature_matrix.rs`](../../../../rust/build-log/tests/feature_matrix.rs) runs `cargo` in its own target folder (`target/feature-matrix`) for each of these combinations of the facade's features:

1. the default features;
2. `--no-default-features` (the model only);
3. `--no-default-features --features archive`;
4. `--no-default-features --features processing`;
5. `--features processing,jobs,specta` (every feature except `static-hdf5`).

When the test itself runs with `static-hdf5`, it passes that feature on to each combination that includes the IO layer. The features themselves are described in the [facade reference](../../reference/facade.md).

## Continuous integration

The workflow is [`.github/workflows/rust.yml`](../../../../.github/workflows/rust.yml). It runs on every pull request, on pushes to `main` and `release`, and by hand (`workflow_dispatch`).

| Job | Gates a merge | What it does |
|---|---|---|
| `Lint` | yes | `cargo fmt -- --check`, then `cargo clippy --locked --workspace --all-targets -- -D warnings`. Installs `libhdf5-dev`, because clippy compiles the IO crate. `cargo fmt` is run without `--all`, which would also format path dependencies such as the vendored corrector; that copy is never edited here. |
| `Test (ubuntu-24.04)`, `Test (windows-latest)` | yes | The libhdf5 report, then `cargo test --locked --workspace`. Linux uses apt, Windows uses vcpkg. |
| `Test (ubuntu-26.04)` | no (advisory leg of the same matrix) | The same, on the next Ubuntu image. `continue-on-error` means it cannot fail the required check. |
| `Test (debian-bookworm)` | yes | The tests in a `rust:1-bookworm` container with apt's libhdf5. The libhdf5 report runs with `--exactly 1.10.8`, so this leg proves the minimum itself. |
| `Feature matrix` | yes | `cargo test --locked -p build-log --test feature_matrix`. |
| `Commit messages` | yes | commitlint over the commits of the change (see below). |
| `Minimum Rust` | yes | Reads `rust-version` from the root `Cargo.toml`, installs that toolchain, then `cargo test --locked --workspace`. Ubuntu only: the Windows leg of `Test` runs the current compiler. |
| `WebAssembly check (advisory)` | no | `cargo check --locked --target wasm32-unknown-unknown -p build-log-model`. |
| `Static libhdf5 (advisory)` | no | `cargo test --locked -p build-log-io --features static-hdf5`. |
| `Test` | **the required check** | Depends on `Lint`, the test matrix, `Test (debian-bookworm)`, `Feature matrix`, `Commit messages` and `Minimum Rust`. It passes only if each of them succeeded. A skipped or cancelled job counts as a failure. |
| `Release` | runs after `Test` | Makes a release on a push to `main` or `release`. A manual run is a dry run. See [Releases](#releases). |

Things to know when you change the workflow:

- **Keep the name `Test` for the aggregator job only.** A matrix renames its legs, so the name that the branch ruleset requires lives on one job that depends on all the gating ones. A new job that must gate merging goes into its `needs` list and into the results it checks.
- **Ubuntu jobs are pinned to `ubuntu-24.04`**, not `ubuntu-latest`, so a release never depends on a floating image.
- **Each apt install step has a 5-minute timeout**, so a stalled package mirror fails the job quickly.
- **The build cache is keyed by the libhdf5 version.** The binding's build script does not rerun when the installed libhdf5 changes, so a cached `target/` must not outlive the library it was built against.
- **On Windows only vcpkg's archives are cached**, never its `installed/` folder, which can go stale when the runner's compiler changes.
- **Each test leg uploads its libhdf5 report** as the artifact `libhdf5-<leg>`.
- **`workflow_dispatch` has an input `simulate`.** `fail-lint` and `skip-lint` make the `Lint` job fail or be skipped, which proves that `Test` then fails and that `Release` does not run.

## Commit messages

Commits follow Conventional Commits: `type(scope): subject`. The rules are in [`commitlint.config.cjs`](../../../../commitlint.config.cjs). They are checked in two places:

- **locally**, by a husky `commit-msg` hook ([`.husky/commit-msg`](../../../../.husky/commit-msg)), which `npm install` sets up through the `prepare` script;
- **in CI**, by the `Commit messages` job.

The pull request title is a Conventional Commit too, as the [pull request template](../../../../.github/pull_request_template.md) says.

### Types

An unknown type is an error. The type also decides whether the commit makes a release (see [Releases](#releases)).

| Type | Use it for | Release |
|---|---|---|
| `feat` | a new feature | yes (minor rule) |
| `fix` | a bug fix | yes (patch rule) |
| `perf` | a performance improvement | yes (patch rule) |
| `refactor` | a change of code that changes no behaviour | yes (patch rule) |
| `revert` | reverting an earlier commit | yes (patch rule) |
| `docs` | documentation only | no |
| `style` | formatting only | no |
| `test` | tests only | no |
| `build` | the build system | no |
| `ci` | the CI configuration | no |
| `chore` | anything else | no |

A breaking change is marked with a `BREAKING CHANGE:` footer or with `!` after the type or scope, for example `feat(model)!: ...`.

### Scopes

The scope is optional. An unknown scope is only a warning.

| Scope | Covers |
|---|---|
| `model` | the model crate |
| `io` | the IO layer |
| `processing` | the processing layer |
| `facade` | the `build-log` crate |
| `archive` | the archive crate: the `.lbl` container, seal, append and the done check |
| `adapter` | a version adapter |
| `ci` | the workflows |
| `docs` | standalone documentation (rustdoc belongs to its crate's scope) |
| `schema` | the `schema/` folder |
| `tools` | scripts under `tools/` |
| `fixtures` | fixture handling |
| `testdata` | the committed miniatures in `testdata/` |
| `release` | the release automation's own commits and configuration |

Merge commits are not linted, and the subject may use any case.

## Releases

Nothing is published to a registry. A consumer depends on the facade by git tag, so **a tag and a GitHub release are the delivery**. Nobody tags by hand: the `Release` job does it with semantic-release.

### When a release is made

| Event | Result |
|---|---|
| A push to `main` (a merged pull request) | A **release candidate**, `X.Y.Z-rc.N`, as a GitHub pre-release. `main` is configured as a prerelease branch with the identifier `rc`. |
| A push to `release` | A **stable version**, as a GitHub release. |
| A manual run of the workflow | A **dry run**: `semantic-release --dry-run` prints the version it would make and creates nothing. |

A release is made only if two things hold:

1. the required check `Test` succeeded on that commit (the `Release` job `needs` it);
2. at least one commit since the last release has a releasing type: `feat`, `fix`, `perf`, `refactor`, `revert`, or a breaking change. If none has, the job ends without a release.

### What the job does

The rules are in [`.releaserc.json`](../../../../.releaserc.json). In order, the job:

1. works out the next version from the tags and the commit types;
2. runs [`guard-version.mjs`](../../../../.github/scripts/guard-version.mjs), which refuses a candidate with a major number above 0 while no stable version exists, before anything is created;
3. runs [`sync-version.mjs`](../../../../.github/scripts/sync-version.mjs), which writes the version into `[workspace.package] version`, into each path dependency in `[workspace.dependencies]` and into `Cargo.lock`, then reads every place back and fails if any differs; then `cargo tree --locked --workspace --depth 0` checks the result;
4. commits `Cargo.toml` and `Cargo.lock` as `chore(release): bump version to X [skip ci]`, tags the commit `vX`, and creates the GitHub release with notes generated from the commits.

It pushes with a deploy key (loaded by [`configure-deploy-key-git.sh`](../../../../.github/scripts/configure-deploy-key-git.sh)), because the rulesets on `main` and `release` accept pull requests only. Only one release runs at a time across both branches, and a running release is never cancelled.

**The tag always equals the version in `Cargo.toml`**, so the version that the facade reports (`PACKAGE_VERSION`, from `CARGO_PKG_VERSION`) is the version of the tag a consumer pinned.

### Version numbering

- Until the first stable version, the last rule in `.releaserc.json` treats a breaking change as `minor`. With the prerelease branch this keeps the series below 1.0.0; so far every candidate has been `0.1.0-rc.N`.
- The first stable version, `1.0.0`, is made deliberately. Change that last rule from `"minor"` to `"major"` in a pull request into `main`, then merge `main` into `release` through a pull request.
- After a stable version is released from `release`, the job runs [`back-merge.sh`](../../../../.github/scripts/back-merge.sh). It merges `release` back into `main` with the `ours` strategy and sets the stable version in `main`'s files. Without this merge the stable tag would not be in `main`'s history, and the next candidate would be numbered from the old version.

### How a consumer pins a release

1. Depend on the facade by git with `tag = "vX"`, never by commit. Cargo records the tag and the commit in `Cargo.lock`.
2. To move: change the tag, run `cargo update -p build-log`, run the application's own tests, and read the release notes of the new candidate. Breaking changes are listed there under "BREAKING CHANGES".

## The licence header

The library is under the Consortium Shared-Source and Derivative Works License Agreement, in [`LICENSE`](../../../../LICENSE). **Every Rust file below `rust/` starts with the licence header.** A new file needs it: copy it from the top of any other file. The guard `every_rust_file_of_the_library_has_the_licence_header` fails and names each file without it. The header, the guard and the vendored corrector are described in [Licensing and vendoring](licensing-and-vendoring.md).

## Pitfalls

- **A stale build cache after a libhdf5 upgrade** fails at link time (for example `undefined symbol: H5Literate`). Run `cargo clean -p hdf5-metno-sys` or remove `target/`.
- **Mixing a system libhdf5 and `static-hdf5`** in one target folder rebuilds the binding each time you switch. Use one or the other, or separate `CARGO_TARGET_DIR`s.
- **Forgetting `--locked` locally** can hide a `Cargo.lock` change that CI then rejects.
- **A `docs:` or `test:` commit makes no release.** If a fix should reach consumers, give it a releasing type.
- **Do not delete or move a release tag.** The tag ruleset forbids it. If a run failed after the tag was pushed, create the GitHub release from the existing tag by hand.
- **`cargo fmt --all` changes the vendored corrector.** It formats path dependencies too, and the copy is not rustfmt-clean. Run `cargo fmt`, as CI does.
- **A dependency that needs a newer Rust than the MSRV** fails the `Minimum Rust` job, even when every other job passes.

## Next

[Model rules](model-rules.md): the rules of the Common Data Model and how to change it.

## See also

- [Facade reference](../../reference/facade.md): the features, `PACKAGE_VERSION` and `library_versions`.
- [IO reference](../../reference/io.md): `LIBHDF5_MINIMUM`, `libhdf5_version`, `check_libhdf5` and `check_linked_libhdf5`.
- [Getting started](../04-getting-started.md): the same build options, as a consumer sees them.
- [Architecture](../02-architecture.md): the layers and the dependency rules.
- [Licensing and vendoring](licensing-and-vendoring.md): the licence, the header and the vendored corrector.
