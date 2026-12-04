# Testing a consumer

This page shows how to test your own application against the library without depending on any particular build file, and how to show that your code needs no change when a new file version arrives. Everything here is in the facade's module `build_log::testing` ([`rust/build-log/src/testing.rs`](../../../../rust/build-log/src/testing.rs)) *(feature `hdf5`)*.

## Two tools

| Tool | What it gives you | Use it to |
|---|---|---|
| **The mock version** | A version that is not a real file format: a build id and a layer count, under a key from 9000 to 9999. | Test the open path, error handling and version-independence of your code, with files that your test writes itself. |
| **The miniatures** | Eight small real build files committed in `testdata/`, one for each version and flavour. | Test your code on real metadata, columns, events, images and grids. |

## The mock version

### The concept

The mock version exists so that a consumer can be tested **before any real adapter reads a real file**, and so that a consumer can be shown to work for a version it has never seen.

- Its key is any number from **9000 to 9999**. That range is reserved for versions of this kind. Any other key is refused with `ValidationError`.
- It is **never in the production registry**. `open` and `supported_versions` do not know it. A test builds its own registry with `mock_registry` and opens files with `open_with` or `open_at_with`.
- Its layout is a mount group with three attributes: the marker `File_Version` (the key, as `int32`), `Build_ID` (UTF-8 text) and `Layer_Count` (`int32`).
- It is read-only and has no capabilities (`Capabilities::new()`).

What a mock build reads back as:

| Item | Value |
|---|---|
| `Opened::key()` | the key, such as `9001` |
| `Opened::adapter()` | `mock` for 9001, and `mock-<key>` for any other key |
| `build().identity.build_id` | `Some(build_id)` as written |
| `build().layers_declared` | `Some(layers)` |
| `layers()` | layers `1` to `layers`, all present |
| Everything else in the build | empty: no lasers, channels or columns |

The mount group is called `Mock_Mount` for key 9001 and `Mock_Mount_<key>` for any other key (`mount_for(key)`), so two mock versions can sit in one file.

```mermaid
flowchart LR
    W["write_mock_file(path, key, id, layers)"] --> F["HDF5 file with the mount of the key"]
    R["mock_registry(keys)"] --> O["open_with(registry, path)"]
    F --> O
    O --> C["Opened: the code under test"]
```

### Steps

1. Pick a unique temporary path for each test, because tests run in parallel.
2. Write a mock file with `write_mock_file(path, key, build_id, layers)`. An existing file at the path is replaced.
3. Build a registry with `mock_registry(&[key])`.
4. Open the file with `open_with(&registry, path)` and run your code on the `Opened`.
5. Remove the file.

```rust
use build_log::testing::{mock_registry, write_mock_file};
use build_log::{open_with, Error};

#[test]
fn my_app_describes_a_build() -> Result<(), Error> {
    let path = std::env::temp_dir().join(format!("my-app-{}-describe.h5", std::process::id()));
    write_mock_file(&path, "9001", "a build", 4)?;
    let registry = mock_registry(&["9001"])?;

    let opened = open_with(&registry, &path)?;
    assert_eq!(opened.key().as_str(), "9001");
    assert_eq!(opened.adapter(), "mock");
    let build = opened.source().build()?;
    assert_eq!(build.identity.build_id.as_deref(), Some("a build"));
    assert_eq!(build.layers_declared, Some(4));
    assert_eq!(opened.source().layers()?.len(), 4);

    let _ = std::fs::remove_file(&path);
    Ok(())
}
```

### A build inside a group you hold

If your application keeps the build inside a larger HDF5 file, write the mock into any group with `write_mock_group(mount, key, build_id, layers)` and open it with `open_at_with`. The group can have any name and sit at any depth, and the build reads the same as from a standalone file.

```rust
use build_log::testing::{mock_registry, write_mock_group};
use build_log::{hdf5, open_at_with};

let registry = mock_registry(&["9001"])?;
{
    let file = hdf5::File::create(&path).expect("a new file");
    let deep = file
        .create_group("one")
        .and_then(|g| g.create_group("two"))
        .expect("nested groups");
    write_mock_group(&deep, "9001", "a build", 4)?;
}
let held = hdf5::File::open(&path).expect("the file opens");
let mount = held.group("one/two").expect("the mount");
let opened = open_at_with(&registry, &mount)?;
```

Use the HDF5 binding re-exported as `build_log::hdf5`, so that the group is the same type that `open_at_with` takes.

### What the production entry points say about a mock file

These are useful for testing your error handling:

| Call | Result |
|---|---|
| `open(path)` on a mock file | `Unversioned`: the production versions look for their marker elsewhere. |
| `open_at(&mount)` on a mock mount | `UnsupportedVersion { found: "9001", supported }`, where `supported` lists the production versions. |
| `open_with(&registry, path)` on a key that the registry does not hold | `Unversioned` or `UnsupportedVersion`. |
| `mock_registry(&["42"])` | `ValidationError`: 42 is outside 9000 to 9999. |

## Showing that a consumer needs no change for a new version

The library chooses the adapter from the file's own version marker. So if your code never names a version, it needs no change when the library learns a new one. The example [`rust/build-log/examples/mock_consumer.rs`](../../../../rust/build-log/examples/mock_consumer.rs) shows the shape of such a consumer, and the facade's test `a_consumer_needs_no_change_for_a_new_version` in [`rust/build-log/tests/facade.rs`](../../../../rust/build-log/tests/facade.rs) proves it. The same proof works for your own code:

1. Write your consumer code against the facade only. The file's version may appear only as data, for example in `Opened::report()`.
2. In a test, register two mock versions: one that stands for a version you know (`9001`) and one that stands for a version you have never seen (`9002`).
3. Write one file for each and run **the same** consumer function on both. Both must succeed.
4. Check that a version the registry does not hold is refused.
5. Optionally, check that your consumer source contains no version number.

```rust
use std::path::Path;

use build_log::testing::{mock_registry, write_mock_file};
use build_log::{open_with, Error, ErrorKind, Opened, Registry};

// the consumer: no version appears anywhere in it
fn describe(opened: &Opened) -> Result<String, Error> {
    let build = opened.source().build()?;
    let layers = opened.source().layers()?;
    Ok(format!(
        "{}\nbuild {} with {} layers",
        opened.report(),
        build.identity.build_id.as_deref().unwrap_or("(not recorded)"),
        layers.len()
    ))
}

fn run(registry: &Registry, path: &Path) -> Result<String, Error> {
    describe(&open_with(registry, path)?)
}

#[test]
fn the_consumer_needs_no_change_for_a_new_version() -> Result<(), Error> {
    let registry = mock_registry(&["9001", "9002"])?;
    for key in ["9001", "9002"] {
        let path = std::env::temp_dir().join(format!("my-app-{}-{key}.h5", std::process::id()));
        write_mock_file(&path, key, "a build", 3)?;
        let text = run(&registry, &path);
        let _ = std::fs::remove_file(&path);
        assert!(text?.contains("build a build with 3 layers"));
    }

    let path = std::env::temp_dir().join(format!("my-app-{}-9003.h5", std::process::id()));
    write_mock_file(&path, "9003", "a build", 1)?;
    let error = run(&registry, &path).expect_err("9003 is not registered");
    let _ = std::fs::remove_file(&path);
    assert!(matches!(
        error.kind(),
        ErrorKind::Unversioned { .. } | ErrorKind::UnsupportedVersion { .. }
    ));
    Ok(())
}
```

`Opened::report()` is a `VersionReport`. It displays as `schema <file version>, CDM <model version>, package <package version>, adapter <adapter>`, so for the two mock files above it contains `schema 9001, … adapter mock` and `schema 9002, … adapter mock-9002`.

## The miniatures

The miniatures are eight small HDF5 files cut from real build files. Each keeps the structure of the file it was cut from and drops most of the data. Their names are constants in `build_log::testing::miniature`, and `miniature_path(name)` gives the path of each one.

| Constant | File | What it is |
|---|---|---|
| `V16` | `v16.h5` | V16, layers 1 and 2 of a 15-layer trimmed copy of a 200-layer build. |
| `V17_MARCH` | `v17_march.h5` | V17 of March 2026, layers 1 and 2 of a 15-layer trimmed copy of a 2,110-layer real build. |
| `V17_MOCK` | `v17_mock.h5` | V17 in the shape that the current release of a capture application writes. |
| `V17_OCT15` | `v17_oct15.h5` | V17 of 2026-10-15, a real machine build with an empty `Laser_2`. |
| `V17_TRIGGERED_2026_10_19` | `v17_triggered_2026_10_19.h5` | V17 of 2026-10-19 with the OPC UA join output: one layer, both lasers recorded, no `Synchronous_*` samples. |
| `V17_2026_08_18_IMAGES` | `v17_2026_08_18_images.h5` | V17 of 2026-08-18, the fullest: three layers, each with camera images and OPC UA events. |
| `V17_SPECIAL_LAYERS` | `special_layers_v17.h5` | Layers 1964 to 1967 and 2006 to 2008 of the 2,110-layer V17 build: gaps in the layer ids, a long pause and a laser that did not fire. It still declares 2110 layers. |
| `V18` | `v18.h5` | V18 from an earlier draft, as a bare HDF5 file. V18 is provisional. **`open` refuses this file by its path**, because a V18 build lives in an `.lbl` archive (see below). |

`miniature::ALL` lists all eight in a stable order. `open` opens every one of them by its path except `V18`.

```rust
use build_log::testing::{miniature, miniature_path};

#[test]
fn my_app_reads_every_miniature() {
    for name in miniature::ALL {
        if name == miniature::V18 {
            continue;
        }
        let opened = build_log::open(miniature_path(name))
            .unwrap_or_else(|error| panic!("{name} does not open: {error}"));
        assert!(opened.source().overview().is_ok(), "{name}");
    }
}
```

### The V18 miniature

The V18 adapter is registered, and it is provisional. It reads the samples, the outcomes, the events and the event columns of a V18 `.lbl` archive. A V18 build as a bare `.h5` is refused with `WrongContainer`, so `v18.h5` must be packed into an archive before it opens. The library's own test does this in [`rust/io/tests/v18_adapter.rs`](../../../../rust/io/tests/v18_adapter.rs):

```rust
use build_log::archive::{pack, SealOptions};
use build_log::testing::{miniature, miniature_path};

let archive = std::env::temp_dir().join(format!("my-app-{}-v18.lbl", std::process::id()));
pack(&miniature_path(miniature::V18), &archive, &SealOptions::new().with_schema_version(18))?;
let opened = build_log::open(&archive)?;
```

The miniature comes from an earlier draft of V18. Its lasers read through the adapter, but its sensors are per-layer groups, which the reader does not read, so it lists no sensor.

### Where the files are

`miniature_dir()` is the `testdata` folder of the library's repository. It is found from the facade's own source location (two folders above `rust/build-log`), so it does not depend on the test's working directory.

- The folder exists only in a checkout of the library's repository, which is what a git or path dependency gives you. A package distributed without `testdata/` gives a path that does not exist.
- `miniature_path` returns a path and does not check it. If your tests may run where the files are missing, check `path.is_file()` first.

### What comes with them

The folder is described in [`testdata/README.md`](../../../../testdata/README.md). The parts that matter to a consumer:

- **Checksums.** `testdata/SHA256SUMS` holds the SHA-256 hash of every miniature. Check them with `sha256sum -c SHA256SUMS` inside the folder.
- **Sidecars.** Each file has a `.sidecar.json` that records what it was cut from, which layers were kept, and which values were redacted.
- **Redaction.** Identifying values such as `Build_ID`, serial numbers and `Username` were replaced with `X` characters of the same length (`0` for a numeric serial). Do not assert on their content.
- **Expectations.** `testdata/expectations/<name>.json` lists the facts the model must show for each file: layers, lasers, channels and times. An independent script writes them from the file alone.
- **Vectors.** `testdata/vectors/` holds the processing vectors: cases with the outputs that Vision's own code returned, checked by `testdata/vectors/SHA256SUMS`. Among them, `xy_correction.json` covers the XY correction's Identity pipeline and `xy_bitsgrid.json` covers BitsGrid (`CorrectionMode::Grid` with a bits-domain grid). They are the library's tests, not a consumer's; see [Testing and conformance](../contributors/testing-and-conformance.md#the-vectors).

## Pitfalls

- **Use a unique path per test.** Tests run side by side, and `write_mock_file` replaces whatever is at the path. Put the process id and a test label in the name.
- **The mock is not in `open`.** Opening a mock file with `open` gives `Unversioned`. Always go through `open_with` or `open_at_with` with a registry from `mock_registry`.
- **The mock has no samples.** It has a build id and layers, nothing else. Test column reading, events and processing on the miniatures.
- **Never write to a miniature.** HDF5 does not write the same bytes twice, so a changed file no longer matches its checksum. Copy it to a temporary folder if a test must change it.
- **Do not open `v18.h5` by its path.** It is refused with `WrongContainer`. Pack it into an `.lbl` archive first, and remember that V18 is provisional: its structure can still change.

## Next

You have reached the end of the task guides. If you work on the library itself, continue with [Repository and build](../contributors/repository-and-build.md). For the library's own test conventions, see [Testing and conformance](../contributors/testing-and-conformance.md).

## See also

- [Facade reference](../../reference/facade.md): `open_with`, `open_at_with`, `Registry`, `Opened` and the `testing` module.
- [Capabilities and errors](../../reference/model/capabilities-errors.md): `Capabilities`, `VersionReport` and the error kinds.
- [Opening a build](opening-a-build.md): `open` and `open_at` in production.
- Sources: [`rust/build-log/src/testing.rs`](../../../../rust/build-log/src/testing.rs), [`rust/build-log/examples/mock_consumer.rs`](../../../../rust/build-log/examples/mock_consumer.rs), [`rust/build-log/tests/miniatures.rs`](../../../../rust/build-log/tests/miniatures.rs).
