# Getting started

This page takes you from an empty Rust project to a program that opens a build file, prints its version report, lists its layers and reads one column. It also covers choosing features and getting libhdf5.

## 1. Add the dependency

Nothing is published to a registry. A consumer depends on the facade crate `build-log` by **git tag**, and pins a tag, never a branch or a commit. Tags have the form `v<version>`, and the tag always equals the version in the workspace [Cargo.toml](../../../Cargo.toml). These pages describe `0.1.0-rc.11`, so the tag is `v0.1.0-rc.11`:

```toml
[dependencies]
build-log = { git = "https://github.com/Trusted-Metal/Build_Log_Library", tag = "v0.1.0-rc.11" }
```

Cargo records the tag and its commit in `Cargo.lock`. To move to another release, change `tag`, run `cargo update -p build-log`, and run your own tests.

At run time, `build_log::PACKAGE_VERSION` and `build_log::library_versions()` report the version you pinned.

## 2. Choose features

The defaults suit an application that reads files. The full table is in [Architecture](02-architecture.md#features-of-the-facade).

| You want to | Features |
|---|---|
| Open build files and read metadata and columns | default (`hdf5`, which brings `archive`) |
| Also compute Z in millimetres, time shifts and spot size | `features = ["processing"]` |
| Build on a machine without libhdf5 | add `"static-hdf5"` |
| Use the model types only, for example in `wasm32` | `default-features = false` |
| Work with `.lbl` archives without HDF5 | `default-features = false, features = ["archive"]` |

For example:

```toml
[dependencies]
build-log = { git = "https://github.com/Trusted-Metal/Build_Log_Library", tag = "v0.1.0-rc.11", features = ["processing"] }
```

## 3. Get a Rust toolchain and libhdf5

**Rust.** The minimum supported Rust version is **1.85.1**. It is set as `rust-version` for every crate of the workspace.

**libhdf5.** The `hdf5` feature links the HDF5 C library through the `hdf5-metno` 0.12 binding. The library refuses a libhdf5 older than **1.10.8** (`build_log::io::LIBHDF5_MINIMUM`): every `open` checks this first and answers `UnsupportedInVersion` naming both versions.

You have two ways to provide libhdf5:

1. **Install it.**
   - Debian or Ubuntu: `sudo apt-get install libhdf5-dev pkg-config`.
   - Windows: `vcpkg install hdf5:x64-windows`, then set `HDF5_DIR` to `<vcpkg root>\installed\x64-windows` and put its `bin` folder on `PATH` so the DLLs are found at run time.
2. **Compile it from source** with the `static-hdf5` feature. This needs CMake and a C compiler (on Windows, the Visual Studio C++ tools). The first build takes a few minutes and leaves libhdf5 in `target/`, so later builds are fast. It also enables zlib, which compressed files need.

**Windows: keep the path short.** With `static-hdf5`, CMake fails to detect the compiler when a path passes 260 characters, and the from-source build adds about 125 characters below `target/`. Keep your project path under about 130 characters, or set `CARGO_TARGET_DIR` to a short folder such as `C:\t`.

To see which libhdf5 your program linked, call `build_log::io::libhdf5_version()`, or check it with `build_log::io::check_linked_libhdf5()`.

## 4. A first program

The program below opens the file named on the command line and walks down from the build to one column. It uses only the facade, and nothing in it depends on the file's version.

```rust
use build_log::{open, ChannelKind, ColumnRequest, Error, Precision, ReadContext};

fn main() -> Result<(), Error> {
    let path = std::env::args().nth(1).expect("usage: first <build file>");

    // Opening reads the marker, chooses the adapter and reads the build's own level.
    let opened = open(&path)?;

    // The file's version, the CDM version, the package version and the adapter.
    println!("{}", opened.report());
    println!("container: {}", opened.container());

    let source = opened.source();

    // The overview reads no layer.
    let overview = source.overview()?;
    let build_id = overview.identity.build_id.as_deref().unwrap_or("(not recorded)");
    println!("build {build_id}");

    // The layer ids, in order. Gaps are allowed.
    let layers = source.layers()?;
    println!("{} layers", layers.len());

    // One layer's metadata: this reads that layer and no other.
    let Some(&layer) = layers.first() else { return Ok(()) };
    let detail = source.layer_meta(layer)?;
    let Some(laser) = detail.lasers.first() else { return Ok(()) };
    let Some(power) = laser
        .channels
        .iter()
        .find(|channel| channel.kind == ChannelKind::LaserPower)
    else {
        return Ok(());
    };

    // One column: the laser's power in that layer, every sample, as f64.
    let request = ColumnRequest::new(layer, Some(laser.key.clone()), power.key.clone())
        .with_precision(Precision::F64);
    let values = source.read(&request, &ReadContext::new())?;
    println!("layer {layer}, {}: {} samples of {}", laser.key, values.len(), power.key);
    if let Some(first) = values.as_f64().and_then(|v| v.first()) {
        println!("first value: {first}");
    }
    Ok(())
}
```

What each step does:

1. **`open(&path)`** detects the container, reads the version marker, picks the adapter from the registry and returns an `Opened`. It fails with a typed `Error` (for example `Unversioned`, `UnsupportedVersion` or `WrongContainer`).
2. **`opened.report()`** returns a `VersionReport`; its `Display` names the file's version, the CDM version, the package version and the adapter.
3. **`source.overview()`** and **`source.layers()`** cost nothing more once the file is open.
4. **`source.layer_meta(layer)`** reads one layer, once, and keeps it. Its `lasers` list each laser recorded in the layer with its channels there.
5. **`ColumnRequest::new(layer, laser, channel)`** asks for the whole column as stored. `with_precision(Precision::F64)` converts it so that `as_f64()` works whatever the stored type; leave it at the default `Precision::Native` to get the exact stored values.
6. **`ReadContext::new()`** never cancels, reports progress nowhere and keeps nothing in the cache.

### Handling an unsupported file

Errors are values with a kind you can match on:

```rust
use build_log::{open, ErrorKind};

match open("old_build.h5") {
    Ok(opened) => println!("{}", opened.report()),
    Err(error) => match error.kind() {
        ErrorKind::UnsupportedVersion { found, supported } => {
            eprintln!("version {found} is not supported; this library reads {supported:?}");
        }
        ErrorKind::Unversioned { detail } => eprintln!("not a build file: {detail}"),
        _ => eprintln!("{error}"),
    },
}
```

`build_log::supported_versions()` gives the same list without a file.

## 5. Try it without a real file

The facade's `testing` module lets you run your code before you have a real build. It holds a **mock version** (keys `9000` to `9999`), which is never in the production registry:

```rust
use build_log::{open_with, testing, Error};

fn demo() -> Result<(), Error> {
    let registry = testing::mock_registry(&["9001"])?;
    let path = std::env::temp_dir().join("demo-9001.h5");
    testing::write_mock_file(&path, "9001", "an example build", 3)?;
    let opened = open_with(&registry, &path)?;
    println!("{}", opened.report());
    println!("{} layers", opened.source().layers()?.len());
    Ok(())
}
```

The complete example is [rust/build-log/examples/mock_consumer.rs](../../../rust/build-log/examples/mock_consumer.rs). From a checkout of the library, run it with:

```text
cargo run -p build-log --example mock_consumer
```

The library also ships small real files of each version (the **miniatures**). `testing::miniature_path(testing::miniature::V17_MOCK)` gives the path of one; the files exist in a checkout of the repository, which a git dependency is. See [Testing a consumer](tasks/testing-a-consumer.md).

## Pitfalls

- **`default-features = false` removes `open`.** You get the model types only.
- **A missing or too old libhdf5 fails at build or link time, or at `open`.** Install libhdf5 1.10.8 or newer, or use `static-hdf5`.
- **On Windows, the DLLs must be on `PATH`** when the program runs, not only when it builds.
- **`source.channels(laser)` and `source.build()` read every layer the first time.** In a first program on a large file, prefer `layer_meta`.
- **V18 is provisional.** Its adapter is registered and opens a V18 `.lbl` archive. It reads the samples, the outcomes, the events and the event columns. It does not read the correction grids, the power calibration or a sensor's calibration data yet, and it has no writer. A V18 build as a bare `.h5` is refused with `WrongContainer`. See [Status and roadmap](contributors/status-and-roadmap.md).

## Next

Continue with the task guides, starting with [Opening a build](tasks/opening-a-build.md).

## See also

- [Facade](../reference/facade.md)
- [Identity, metadata and context](../reference/model/identity-meta-context.md)
- [Columns and selection](../reference/model/columns-selection.md)
- [Capabilities and errors](../reference/model/capabilities-errors.md)
- [Repository and build](contributors/repository-and-build.md)
