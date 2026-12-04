# vendor/: code from other repositories, held verbatim

## tmscanfieldcorrector

The corrector's **apply-only release**: the code that applies corrections (the bit conversions, the grid cleaning, the bilinear lookup) and none of the code that generates them. The corrector's repository is private; the library holds **a copy of one release**, so that neither the library's CI nor Vision needs access to it (decision D29-22).

| Path | What it is |
|---|---|
| `tmscanfieldcorrector/` | The copy: the tree of a corrector release tag, byte for byte (`Cargo.toml`, `Cargo.lock`, `LICENSE`, `src/`, `tests/`: the licence the corrector is under travels with the copy). |
| `tmscanfieldcorrector.SHA256SUMS` | The SHA-256 of every file in the copy, in the format `sha256sum -c` reads. |
| `tmscanfieldcorrector.vendored` | Where the copy came from: the version, the tag, the snapshot commit, the source tag and the source commit, and whether it is `released` or `provisional`. |

**Never edit anything here by hand.** `vendor/refresh-corrector.sh` replaces the copy whole and writes the two files beside it. The guard test `rust/testkit/tests/vendored_corrector.rs` fails if a file is changed, missing or not listed, if the record disagrees with the crate, or if the library's dependency on it does not say `default-features = false`, or if the copy holds the C interface.

**The copy has no C interface** (from `0.1.0-rc.2`: the corrector's release leaves out `src/ffi.rs`, `tests/ffi.rs`, the `ffi` feature, the `cdylib` crate type and the lines that name them; the full crate keeps it for its Python package). It holds all of the crate's `unsafe` code, the library never calls it, and a code scanner reads this copy (18 alerts on `ffi.rs`, 2026-12-03, in a check that gates merges). `refresh-corrector.sh` refuses a snapshot that holds it, and so does the guard test, in every form TOML writes it (indented, tabbed, quoted or dotted keys, `[[ test ]]`). A refresh to a release before `rc.2` is therefore refused: that is intended.

To check the copy yourself: `cd vendor/tmscanfieldcorrector && sha256sum -c ../tmscanfieldcorrector.SHA256SUMS`. To compare it with the release, with read access to the corrector's repository: `git rev-parse corrector-v<version>^{tree}` there is the `tree` in the record.

### How the library uses it

**Directly.** `rust/processing` calls the corrector's functions where it needs them (`tmscanfieldcorrector::bits::bits_to_mm`, `upscale_in_place`, and later `sanitize_grid` and `interpolate_pair`), and holds no copy of them and no wrapper around them. What stays in the library is what the corrector does not have: the composition (rotation, the order of the operations, the sign of the offset, the flips). The corrector's types stay out of the library's public API, so a change in the corrector does not reach Vision through the library.

The dependency is `default-features = false`: the defaults add the C interface (all of the crate's `unsafe` code) and the ZIP loader. The copy is **excluded from the workspace** (`exclude` in the root `Cargo.toml`): it is a dependency, not a member, so the workspace's tests, lints and version sync are about the library's own crates.

### Updating to a new corrector release

1. `vendor/refresh-corrector.sh --tag corrector-v<version>` (needs read access to the corrector's repository; nothing else does). It clones the tag, checks that it is an apply-only snapshot made by the corrector's own scripts, replaces the copy and rewrites the two files.
2. `cargo test --locked --workspace`. **If a vector fails, a result moved in the corrector:** the vectors hold the library to Vision's output bit for bit, so this is a decision, not a fix. Do not change a vector to make it pass.
3. **If it does not compile,** the corrector's API changed. The places that call it are few: `rust/processing/src/z_conversion.rs` and `xy_correction.rs` (and the BitsGrid code once it exists).
4. Commit the copy, its two files and the `Cargo.lock` change together.

### A provisional copy

Before a corrector release exists, the copy can be made from a snapshot that is not a release (`--provisional`). The record then says `provisional`, and the test `the_vendored_copy_is_a_release` **fails on purpose**: a provisional copy can be built on locally and can never be merged, because the required check cannot pass. Refreshing from the released tag turns it green.

### Two practical notes

* **Run `cargo fmt`, not `cargo fmt --all`.** `--all` also formats path dependencies, and this copy is one; it is not rustfmt-clean, and formatting it would change it. The CI runs `cargo fmt -- --check`, which formats every member of the workspace and nothing else.
* **Line endings:** `.gitattributes` keeps the copy and its two files LF on every platform, so the hashes hold on a Windows checkout.
