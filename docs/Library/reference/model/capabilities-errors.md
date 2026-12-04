# Capabilities and errors

This page covers what a file version can do (capabilities per feature and direction), the version report with its three version numbers, and the error type the whole library returns: its kinds, classes, retry rules, locations and violations. All items are in `build-log-model` and re-exported at the root of `build_log`. See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

## Contents

- [Module `capabilities`](#module-capabilities): [`CDM_VERSION`](#cdm_version), [`Capabilities`](#capabilities), [`Feature`](#feature), [`Direction`](#direction), [`ContainerKind`](#containerkind), [`VersionReport`](#versionreport)
- [Module `error`](#module-error): [`Error`](#error), [`ErrorKind`](#errorkind), [`ErrorClass`](#errorclass), [`Location`](#location), [`Violation`](#violation)

---

## Module `capabilities`

Source: [capabilities.rs](../../../../rust/model/src/capabilities.rs)

Versioning as a consumer sees it. The rules:

- **Capabilities are per feature and per direction.** A version may read a feature and not write it, so each `Direction` has its own set of `Feature`s. A consumer asks before it tries (for example "does this file's version record events?"). An adapter builds its `Capabilities` once with the builder; a consumer only asks.
- **A version report names three versions and the adapter.** The *schema version* is the key of the adapter in use (a string such as `"17"`), the *CDM version* is the version of `build-log-model`, and the *package version* is the version of the facade the application depends on. They are unrelated numbers, reported separately.
- **This is data, not behaviour.** The registry that picks an adapter for a file is in the IO layer (see [IO](../io.md)).

### `CDM_VERSION`

```rust
pub const CDM_VERSION: &str = env!("CARGO_PKG_VERSION");
```

The version of the Common Data Model: the version of the `build-log-model` crate (semver of the public model). The crate takes its version from the workspace, so for the version these pages describe its value is **`"0.1.0-rc.11"`**.

### `Capabilities`

```rust
#[non_exhaustive]
pub struct Capabilities { /* private: a read set and a write set of Feature */ }
```

What a version can do, by feature and by direction. Nothing is supported until an adapter says so.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | Can do nothing yet (same as `Default`). |
| `with` | `fn with(self, direction: Direction, feature: Feature) -> Self` | Builder: can also do `feature` in `direction`. Saying it twice changes nothing. |
| `with_all` | `fn with_all(self, direction: Direction, features: impl IntoIterator<Item = Feature>) -> Self` | Builder: can also do each of `features`. |
| `supports` | `fn supports(&self, direction: Direction, feature: Feature) -> bool` | Can the version do `feature` in `direction`? |
| `features` | `fn features(&self, direction: Direction) -> Vec<Feature>` | The features in `direction`, in declaration order (stable). |

**Constructed by:** library. `non_exhaustive`.

```rust
let capabilities = Capabilities::new()
    .with_all(Direction::Read, [Feature::Samples, Feature::Events, Feature::EventColumns]);
if capabilities.supports(Direction::Read, Feature::EventColumns) {
    // safe to call read_events
}
```

### `Feature`

Something a version of the file format may or may not be able to hold: a feature of the data, not of a layout. `Copy`, ordered (by declaration). `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Segments` | The table of runs of consecutive stored samples of a gated capture. |
| `Events` | OPC UA events and task events (described in the metadata). |
| `Images` | Camera images (described in the metadata). |
| `Outcomes` | The quality outcomes of a layer or a laser, including whether a laser completed. |
| `Samples` | The sample columns of the lasers, read by range: the power, the state and the positions of each laser in each layer. |
| `EventColumns` | The times and values of the event series, read with [`ColumnSource::read_events`](columns-selection.md#columnsource). |
| `ImageRegions` | Regions of the camera frames, read as stored with `ColumnSource::read_image`. |
| `CorrectionGrids` | The lasers' correction grids, read as stored with `ColumnSource::read_grid`. |
| `Sensors` | Sensor series. |
| `Digests` | The integrity digests of the data. |
| `OpaqueBlobs` | Blobs kept as they are, such as the correction file. |

### `Direction`

```rust
pub enum Direction { Read, Write }
```

Whether a version is being read or written. **Closed** (not `non_exhaustive`): there is nothing else. `Copy`, ordered.

### `ContainerKind`

The kind of file a version lives in. **A version lives in exactly one kind** (its adapter declares which), so a file of the other kind is refused with `ErrorKind::WrongContainer`: V17 and earlier are bare HDF5 files, V18 and later are `.lbl` archives. `Copy`, ordered. `non_exhaustive`.

| Variant | Meaning | `Display` |
|---|---|---|
| `BareHdf5` | A plain HDF5 file (`.h5`, `.hdf5`): the build is the file. | `a bare HDF5 file` |
| `Archive` | A Lossless Build Log archive (`.lbl`): a ZIP file whose members are stored uncompressed, one of which is the HDF5 file with the build. The others (machine configuration, logs, images) are opaque to this library. See [Archive](../archive.md). | `an .lbl archive` |

### `VersionReport`

```rust
#[non_exhaustive]
pub struct VersionReport {
    pub schema_version: String,
    pub cdm_version: String,
    pub package_version: String,
    pub adapter: String,
}
impl VersionReport {
    pub fn new(
        schema_version: impl Into<String>,
        adapter: impl Into<String>,
        package_version: impl Into<String>,
    ) -> Self;
}
```

The three version numbers and the adapter in use.

| Field | Meaning |
|---|---|
| `schema_version` | The version of the file format: the key of the adapter in use, such as `"17"`. |
| `cdm_version` | The version of the Common Data Model: always [`CDM_VERSION`](#cdm_version); `new` fills it. |
| `package_version` | The version of the package the application depends on, supplied by the facade. |
| `adapter` | The adapter in use, by name. |

Note the parameter order of `new`: schema version, adapter, package version. `Display` prints `schema 17, CDM 0.1.0-rc.11, package <version>, adapter <name>`. **Constructed by:** library. `non_exhaustive`.

---

## Module `error`

Source: [error.rs](../../../../rust/model/src/error.rs)

One error taxonomy for the whole library. The rules:

- **Each kind has a class** (who is at fault) **and a default for whether trying again can help**; a single error may override the default.
- **An error is a value.** It has no state that outlives it and nothing is sticky: a failure in one item does not hide the next.
- **A file that fails its checks is not an error.** Validation returns a report (see [Availability and validation](availability-validation.md)).
- **Every violation is kept.** A `ValidationError` lists all the violations found, each with where it was found.
- **Locations are neutral:** a layer, a laser, a channel and the operation, never a group or path of a file.

```mermaid
flowchart LR
    E["Error"] --> K["kind(): ErrorKind"]
    K --> C["class(): ErrorClass"]
    K --> R["default_retryable()"]
    E --> L["location(): Location"]
    E --> RT["is_retryable()"]
    E --> S["source(): the cause"]
```

### `Error`

```rust
#[non_exhaustive]
pub struct Error { /* private: Box<{ kind, location, retryable, source }> */ }
```

An error of the library: what went wrong, where, whether trying again can help, and the cause when there is one. A plain value that can be cloned, sent and shared. Its parts are boxed, so an `Error` is one pointer wide and `Result<T, Error>` stays small. Implements `std::error::Error` (with `source()` returning the recorded cause) and `Display`.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(kind: ErrorKind) -> Self` | An error of this kind, with no location, no cause, and the kind's default retry flag. |
| `at` | `fn at(self, location: Location) -> Self` | Builder: sets where it happened. |
| `with_source` | `fn with_source(self, source: impl std::error::Error + Send + Sync + 'static) -> Self` | Builder: records the cause, reached through `source()`. |
| `with_retryable` | `fn with_retryable(self, retryable: bool) -> Self` | Builder: replaces the default retry flag when the cause says otherwise. |
| `kind` | `fn kind(&self) -> &ErrorKind` | What went wrong. |
| `location` | `fn location(&self) -> &Location` | Where. |
| `class` | `fn class(&self) -> ErrorClass` | Who is at fault (the kind's class). |
| `is_retryable` | `fn is_retryable(&self) -> bool` | Whether trying again can help. |

**Display:** the kind's text, then ` [<location>]` if the location is not empty, for example `invalid index: a layer that the build does not hold [layer 9, operation discover]`.

**Constructed by:** library. `non_exhaustive`.

```rust
match source.read(&request, &ReadContext::new()) {
    Ok(data) => use_it(data),
    Err(error) if matches!(error.kind(), ErrorKind::NotPresent { .. }) => skip(),
    Err(error) if error.is_retryable() => retry_later(error),
    Err(error) => return Err(error),
}
```

### `ErrorKind`

What went wrong. `non_exhaustive`, so a `match` needs a wildcard arm.

| Variant | Meaning | Class | Retryable by default |
|---|---|---|---|
| `UnsupportedVersion { found, supported }` | The file's version has no adapter. Versions are spelled as the adapter registry spells them (the integer as text). | `Caller` | no |
| `UnsupportedInVersion { version, feature }` | A feature or direction the version does not offer; the feature is named. | `Caller` | no |
| `Unversioned { detail }` | The file carries no version marker, so no adapter can be chosen. A kind of its own so a caller can tell it apart and, if it knows what the file is, ask for a probe explicitly. `detail` says where the marker was looked for. | `Validation` | no |
| `NotPresent { what }` | An optional group or field is absent. | `Validation` | no |
| `ValidationError { violations }` | One or more [`Violation`](#violation)s, every one listed. | `Validation` | no |
| `IoError { os_code, detail, transient }` | A read or write failed. `transient` says whether the cause can pass (a busy device) or not (a full disk). | `Io` | the value of `transient` |
| `InvalidIndex { what }` | A layer, laser, channel or range outside what exists. | `Caller` | no |
| `Closed` | A handle used after it was closed. | `Caller` | no |
| `Cancelled` | The caller's [`CancelToken`](columns-selection.md#canceltoken) fired. | `Caller` | **yes** |
| `OutOfWidth { value, stored_as }` | A value does not fit the width it would be stored in, and would have been narrowed. | `Validation` | no |
| `BudgetExceeded { limit_bytes, needed_bytes }` | The memory or in-flight budget the application set was exceeded. | `Io` | **yes** |
| `Corrupt { detail }` | The file is damaged or breaks the rules of its own version. | `LibraryOrFile` | no |
| `WrongContainer { found, expected, detail }` | A build log in the wrong kind of file ([`ContainerKind`](#containerkind)): the version its marker names lives in `expected` and this is `found` (a V18 build as a bare `.h5`, a V17 build inside an `.lbl`), or the extension names one kind and the content is the other. `detail` says which. | `Validation` | no |
| `Unsealed { detail }` | An `.lbl` that has not been sealed: an HDF5 file in the place of the archive's first member, but no archive directory yet. The working file of a build being captured, or one whose sealing was interrupted. | `Validation` | **yes** (it can be read once sealed) |
| `FileChanged { detail }` | The file was modified, replaced or removed after it was opened, so what was read may no longer match. Close it and open the file again. | `Io` | **yes** |

| Method | Signature | Purpose |
|---|---|---|
| `class` | `fn class(&self) -> ErrorClass` | The class of the kind, as in the table. |
| `default_retryable` | `fn default_retryable(&self) -> bool` | The default retry flag, as in the table. |

**Display** texts, for reference:

| Variant | Text |
|---|---|
| `UnsupportedVersion` | `unsupported version {found} (supported: {list or "none"})` |
| `UnsupportedInVersion` | `{feature} is not supported in version {version}` |
| `Unversioned` | `the file has no version marker: {detail}` |
| `NotPresent` | `{what} is not present in the file` |
| `ValidationError` | `validation failed with N violation(s): v1; v2; ...` |
| `IoError` | `I/O error (os error {code}): {detail}` or `I/O error: {detail}` |
| `InvalidIndex` | `invalid index: {what}` |
| `Closed` | `the handle is closed` |
| `Cancelled` | `cancelled` |
| `OutOfWidth` | `the value {value} does not fit {stored_as}` |
| `BudgetExceeded` | `budget exceeded: {needed_bytes} bytes needed, {limit_bytes} allowed` |
| `Corrupt` | `corrupt file: {detail}` |
| `WrongContainer` | `the file is {found}, but {expected} is expected: {detail}` |
| `Unsealed` | `the archive is not sealed: {detail}` |
| `FileChanged` | `the file changed after it was opened: {detail}` |

### `ErrorClass`

Who or what is at fault; it decides what a caller can do about it. `Copy`. `non_exhaustive`.

| Variant | Meaning | Kinds |
|---|---|---|
| `Caller` | The caller asked for something that cannot be done: a bug on the calling side, or a request the version or the handle does not allow. | `UnsupportedVersion`, `UnsupportedInVersion`, `InvalidIndex`, `Closed`, `Cancelled` |
| `Validation` | The data or the request breaks a rule: something absent, a value that does not fit, a check that failed. | `NotPresent`, `Unversioned`, `ValidationError`, `OutOfWidth`, `WrongContainer`, `Unsealed` |
| `Io` | The environment failed (a disk, a device, a memory budget); not the caller's bug. | `IoError`, `BudgetExceeded`, `FileChanged` |
| `LibraryOrFile` | The library or the file itself is at fault: a library bug or a damaged file. | `Corrupt` |

### `Location`

```rust
#[non_exhaustive]
pub struct Location {
    pub layer: Option<LayerId>,
    pub laser: Option<LaserKey>,
    pub channel: Option<ChannelKey>,
    pub operation: Option<String>,
}
```

Where something happened: the layer, laser and channel it concerns, and the operation that was running (such as `read`, `discover`, `read_events`). Every part is optional.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | Says nothing (same as `Default`). |
| `with_layer`, `with_laser`, `with_channel` | `fn with_layer(self, layer: LayerId) -> Self` | Builders: set one part. |
| `with_operation` | `fn with_operation(self, operation: impl Into<String>) -> Self` | Builder: sets the operation. |
| `is_empty` | `fn is_empty(&self) -> bool` | Whether it says nothing at all. |

**Display:** the parts present, in the order layer, laser, channel, operation: `layer 3, laser 2, channel position/x, operation read`.

**Constructed by:** library. `non_exhaustive`.

### `Violation`

```rust
#[non_exhaustive]
pub struct Violation {
    pub location: Location,
    pub message: String,
}
impl Violation {
    pub fn new(message: impl Into<String>) -> Self;
    pub fn at(self, location: Location) -> Self;
}
```

One thing that is wrong, with where it was found. `new` gives an empty location; `at` sets it. **Display:** the message, then ` (<location>)` if the location is not empty. Used in `ErrorKind::ValidationError` and in [`Availability::Degraded`](identity-meta-context.md#availability). **Constructed by:** library. `non_exhaustive`.

## See also

- [Columns and selection](columns-selection.md)
- [Availability and validation](availability-validation.md)
- [Facade](../facade.md)
- [Errors (guide)](../../guide/tasks/errors.md)
