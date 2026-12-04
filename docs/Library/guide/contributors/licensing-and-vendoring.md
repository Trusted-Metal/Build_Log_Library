# Licensing and vendoring

This page is for contributors. It covers the licence of the library, the header that every Rust file carries and the guard that checks it, and the vendored copy of the corrector: why it is there, the rules it is held to, and how to refresh it.

## The licence

The library is under the **Consortium Shared-Source and Derivative Works License Agreement**. The agreement is [`LICENSE`](../../../../LICENSE), at the root of the repository.

| Term | What it says |
|---|---|
| Use and modification | Limited to active corporate members of America Makes in good standing. |
| Redistribution of the code or of derivative works | Only to a recipient verified as an active member, with a copy of the agreement included and accepted. Never to the general public or to non-members. |
| Generated artifacts | May not be transferred outside the licensee's organization. |
| The vendored corrector | Under the same agreement. Its own `LICENSE` travels with the copy. |

`LICENSE` is authoritative. The table is a summary from the root [README](../../../../README.md#license).

## The licence header

Every Rust file below `rust/` starts with this header, exactly: ten comment lines, then a blank line.

```rust
// Copyright (c) 2026 Trusted Metal. All Rights Reserved.
//
// This source code is licensed under a proprietary Consortium Shared-Source License.
//
// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly
// limited to active corporate members of America Makes in good standing.
// Redistribution to the general public or non-members is strictly prohibited.
// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.
//
// See the accompanying LICENSE file for the full terms of this agreement.

```

Where it applies:

| Files | Checked |
|---|---|
| Every `.rs` file below `rust/`: sources, tests, examples, build scripts | yes |
| The vendored corrector under `vendor/` | no: its files come with the header from the corrector's release, and `vendored_corrector.rs` holds them to their hashes |
| A `.rs` file anywhere else | no; there is none |

The header comes first. In a `lib.rs` the `//!` description follows it; the test `every_lib_rs_states_its_layer_and_what_it_may_depend_on` skips plain `//` comment lines before it looks for the description.

### The guard

[`rust/testkit/tests/licence_header.rs`](../../../../rust/testkit/tests/licence_header.rs) holds three tests:

| Test | What it refuses |
|---|---|
| `every_rust_file_of_the_library_has_the_licence_header` | A Rust file below `rust/` that does not start with the header. It names every such file. It also fails if it finds 100 files or fewer, because then it is not looking where the crates are. |
| `the_licence_file_is_there_and_is_the_consortium_licence` | A missing `LICENSE`, or one that does not start with `CONSORTIUM SHARED-SOURCE AND DERIVATIVE WORKS LICENSE AGREEMENT` and name America Makes. |
| `the_check_names_a_file_without_the_header_and_accepts_every_platforms_line_endings` | The companion: it runs the check on a folder made to break it. |

The check accepts Windows line endings and a byte-order mark. It refuses a file with no header, a header with another copyright holder, and a header that is not the first thing in the file (even after one blank line).

### Fixing a failure

1. Read the list of files in the failure message.
2. Copy the header from `HEADER` in `licence_header.rs`, or from the top of any other Rust file, to the very top of each file.
3. Keep the blank line after the header.
4. Run `cargo test -p build-log-testkit --test licence_header`.

## The vendored corrector

[`vendor/README.md`](../../../../vendor/README.md) is authoritative for everything in this section.

### What it is and why it is vendored

`vendor/tmscanfieldcorrector/` is the corrector's **apply-only release**: the code that applies corrections (the bit conversions, the grid cleaning, the bilinear lookup) and none of the code that generates them. It is the tree of a corrector release tag, byte for byte.

The corrector's repository is private. The library holds a copy of one release, so that neither the library's CI nor Vision needs access to that repository. Only the person who refreshes the copy does.

### The rules

- **The copy is read-only.** Never edit anything under `vendor/` by hand. `vendor/refresh-corrector.sh` replaces the copy whole and writes the two files beside it.
- **It is excluded from the workspace.** The root [`Cargo.toml`](../../../../Cargo.toml) has `exclude = ["vendor/tmscanfieldcorrector"]`. It is a dependency, not a member, so the workspace's tests, lints and version sync are about the library's own crates.
- **Only `build-log-processing` depends on it**, by path, in [`rust/processing/Cargo.toml`](../../../../rust/processing/Cargo.toml):

  ```toml
  tmscanfieldcorrector = { path = "../../vendor/tmscanfieldcorrector", default-features = false }
  ```

  `default-features = false` is essential: the defaults add the C interface (all of the crate's `unsafe` code) and the ZIP loader.
- **It is called directly.** Processing calls the corrector's functions where it needs them (`bits::bits_to_mm`, `bits::upscale_in_place`, `sanitize_grid`, `interpolate::interpolate_pair`) and holds no copy of them and no wrapper around them. The calls are in `z_conversion.rs`, `xy_correction.rs` and `bits_grid.rs` in [`rust/processing/src`](../../../../rust/processing/src). What stays in the library is the composition: the rotation, the order of the operations, the sign of the offset, the flips.
- **It is kept out of the public API.** No corrector type appears in a public signature of the library, so a change in the corrector does not reach Vision through the library.
- **It has no C interface.** Since corrector release `0.1.0-rc.2`, the release leaves out `src/ffi.rs`, `tests/ffi.rs`, the `ffi` feature and the `cdylib` crate type. The library never calls the C interface, and a code scanner reads this copy.
- **Run `cargo fmt`, not `cargo fmt --all`.** `--all` also formats path dependencies, and the copy is not rustfmt-clean. CI runs `cargo fmt -- --check`, which formats the workspace's members and nothing else.
- **Line endings are LF.** [`.gitattributes`](../../../../.gitattributes) keeps the copy and its two files LF on every platform, so the hashes hold on a Windows checkout.

### The files beside the copy

| File | What it holds |
|---|---|
| [`tmscanfieldcorrector.SHA256SUMS`](../../../../vendor/tmscanfieldcorrector.SHA256SUMS) | The SHA-256 of every file in the copy, in the format `sha256sum -c` reads. |
| [`tmscanfieldcorrector.vendored`](../../../../vendor/tmscanfieldcorrector.vendored) | Where the copy came from: `crate`, `version`, `status` (`released` or `provisional`), `repository`, `tag`, `snapshot_commit`, `tree`, `source_tag` and `source_commit`. |

The copy is currently corrector `0.1.0-rc.2`, `released`, from tag `corrector-v0.1.0-rc.2`.

To check the copy yourself:

```text
cd vendor/tmscanfieldcorrector
sha256sum -c ../tmscanfieldcorrector.SHA256SUMS
```

With read access to the corrector's repository, `git rev-parse corrector-v<version>^{tree}` there gives the `tree` in the record.

### The guard

[`rust/testkit/tests/vendored_corrector.rs`](../../../../rust/testkit/tests/vendored_corrector.rs) holds the copy to its record. Its check, `verify`, is a function over a folder, so its negative tests run it on folders made to be wrong.

| Test | What it refuses |
|---|---|
| `the_vendored_corrector_matches_its_record` | A file of the copy that is changed, missing, not listed in the sums, or not a regular file. Sums that do not list `Cargo.toml` and `src/lib.rs`. A record whose `crate` is not `tmscanfieldcorrector`, whose `version` differs from the copy's `Cargo.toml`, or whose `status` is neither `released` nor `provisional`. A released record whose `tag` is not `corrector-v<version>`, whose `source_tag` is not `corrector-src-v<version>`, or whose commits are not 40-digit hashes. A dependency in `rust/processing/Cargo.toml` that is missing, does not point at `../../vendor/tmscanfieldcorrector`, or lacks `default-features = false`. |
| `the_vendored_corrector_matches_its_record`, continued | **A copy that holds the C interface**: `src/ffi.rs` or `tests/ffi.rs`, a manifest line with an `ffi` key, a `cdylib` crate type or a `[[test]]` table (indented, tabbed, quoted or dotted), or a source line in `src/` or `tests/` with `feature = "ffi"` or `mod ffi`. |
| `the_vendored_copy_is_a_release` | A record whose `status` is `provisional`. |

Every problem list of `verify` ends with the same remedy: the copy is read-only, so refresh it with `vendor/refresh-corrector.sh`, never by hand.

### Refreshing the copy

You need read access to the corrector's repository. Nothing else does.

1. Run the script with the release tag:

   ```text
   vendor/refresh-corrector.sh --tag corrector-v<version>
   ```

   It clones the tag, checks that it is an apply-only snapshot made by the corrector's own scripts, refuses a snapshot that holds the C interface, replaces the copy and rewrites the two files. `--repo URL_OR_PATH` names another clone source. A release before `0.1.0-rc.2` holds the C interface, so it is refused.
2. Verify the copy: `cd vendor/tmscanfieldcorrector && sha256sum -c ../tmscanfieldcorrector.SHA256SUMS`.
3. Read the diff of the copy.
4. Run `cargo test --locked --workspace`.
   - **If a vector fails, a result moved in the corrector.** The vectors hold the library to Vision's output bit for bit, so this is a decision, not a fix. Do not change a vector to make it pass.
   - **If it does not compile, the corrector's API changed.** The calls are few: `z_conversion.rs`, `xy_correction.rs` and `bits_grid.rs` in `rust/processing/src`.
5. Commit the copy, its two files and the `Cargo.lock` change together.

### A provisional copy

Before a corrector release exists, the copy can be made from a snapshot that is not a release:

```text
vendor/refresh-corrector.sh --provisional --from DIR --source-commit SHA
```

The record then says `provisional`, and `the_vendored_copy_is_a_release` fails on purpose. You can build on a provisional copy locally, but it can never be merged, because the required check cannot pass. Refreshing from the released tag turns it green.

## Pitfalls

- **Editing a file under `vendor/`** fails `the_vendored_corrector_matches_its_record`. Undo the edit, or refresh the copy.
- **`cargo fmt --all`** reformats the vendored copy and breaks its hashes.
- **Turning on the corrector's default features** fails the guard. Keep `default-features = false`.
- **A new Rust file without the header** fails `every_rust_file_of_the_library_has_the_licence_header`.
- **A line-ending conversion** on a checkout would change the copy's hashes. Do not override `.gitattributes` for `vendor/`.

## Next

[Model rules](model-rules.md): the rules of the Common Data Model and how to change it.

## See also

- [`vendor/README.md`](../../../../vendor/README.md): the authoritative description of the copy.
- [Repository and build](repository-and-build.md): the workspace, CI and the `cargo fmt` command.
- [Testing and conformance](testing-and-conformance.md): the other guards.
- [Architecture](../02-architecture.md#the-vendored-corrector): where the corrector sits among the crates.
