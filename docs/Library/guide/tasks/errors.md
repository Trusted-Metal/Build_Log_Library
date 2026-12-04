# Errors

This page explains the one error type the library returns, what each kind of error means, and how to handle errors: retry, report, or match on the kind.

## The idea

Every fallible function returns `Result<T, build_log::Error>`. One taxonomy covers the whole library, from opening a file to reading a column.

- **An error is a plain value.** It can be cloned, sent between threads and shared. It keeps no state, and nothing is sticky: a failure in one item does not hide the next.
- **It says what, who, where, and whether to retry.** `kind()` says what went wrong, `class()` who is at fault, `location()` where (layer, laser, channel and operation), and `is_retryable()` whether trying again can help.
- **Locations are neutral.** They name a layer, a laser, a channel and an operation, never a group or a path inside a file.
- **The cause is kept.** When the error came from the HDF5 binding or the operating system, `std::error::Error::source()` returns it.
- **A failed check is not an error.** A file that fails validation is read successfully, with a report (see [Availability and validation](availability-validation.md)).
- **`Error` is small.** Its parts are boxed, so it is one pointer wide and a `Result` stays small.

```mermaid
flowchart TD
    E["Error"] --> K["kind(): ErrorKind"]
    E --> C["class(): ErrorClass"]
    E --> L["location(): Location"]
    E --> R["is_retryable(): bool"]
    E --> S["source(): the underlying cause, if any"]
    K --> C
```

## `Error`

| Method | Returns |
|---|---|
| `kind()` | `&ErrorKind`: what went wrong. |
| `class()` | `ErrorClass`: who is at fault. Follows from the kind. |
| `location()` | `&Location`: where. Every part is optional. |
| `is_retryable()` | Whether trying again can help. Starts as the kind's default; a cause may override it. |
| `source()` (from `std::error::Error`) | The binding's or operating system's error, when there is one. |
| `Display` | The kind's message, then the location in brackets: `invalid index: ... [layer 3, laser 2, channel position/x, operation read]`. |

You can also build one, for example in a source of your own: `Error::new(kind)`, then `at(location)`, `with_source(cause)` and `with_retryable(flag)`.

## `ErrorKind`

The enum is `#[non_exhaustive]`: a `match` on it needs a `_` arm.

| Kind | Meaning | Class | Retryable by default |
|---|---|---|---|
| `UnsupportedVersion { found, supported }` | The file's version has no adapter. `supported` lists the versions that do. | Caller | No |
| `UnsupportedInVersion { version, feature }` | The version, the source or the library does not offer this feature (a time range on a file, a stored type the engine does not read, a libhdf5 older than the minimum). The feature is named. | Caller | No |
| `Unversioned { detail }` | The file has no version marker, so no adapter can be chosen. `detail` says where it was looked for. | Validation | No |
| `NotPresent { what }` | Something optional is absent: a column, a series, a frame, a grid, a group. | Validation | No |
| `ValidationError { violations }` | One or more rules were broken. **Every** violation is listed, each with its location. | Validation | No |
| `IoError { os_code, detail, transient }` | A read or write failed in the operating system. `os_code` is the OS error number where known; `transient` says whether the cause can pass. | Io | If `transient` |
| `InvalidIndex { what }` | A layer, laser, channel, range or region outside what exists; or a request the data cannot answer (a precision for a text column). | Caller | No |
| `Closed` | A handle was used after it was closed. | Caller | No |
| `Cancelled` | Your cancel token fired. No partial result is returned. | Caller | Yes |
| `OutOfWidth { value, stored_as }` | A value does not fit the width it would be stored in, and would have been narrowed. | Validation | No |
| `BudgetExceeded { limit_bytes, needed_bytes }` | The memory or in-flight budget the application set was exceeded. | Io | Yes |
| `Corrupt { detail }` | The file is damaged or breaks the rules of its own version: not HDF5, truncated, a marker that cannot be a version, markers on two mounts, a dataset of the wrong shape, data the metadata promised and the file lacks. | LibraryOrFile | No |
| `WrongContainer { found, expected, detail }` | The file is a build log in the wrong kind of file: a V18 build as a bare `.h5`, a V17 build inside an `.lbl`, or an extension that names one kind and content that is the other. | Validation | No |
| `Unsealed { detail }` | The `.lbl` has not been sealed: it is the working file of a build being captured, or one whose sealing was interrupted. It is also the answer while an append to the archive was interrupted (an append note `<path>.append` is next to it); then the detail names `recover_append`. | Validation | Yes, once sealed, or after `recover_append` |
| `FileChanged { detail }` | The file was modified in place after it was opened, or while `check_done` read it (the done check gives no verdict on mixed bytes). Close the source and open the file again. | Io | Yes, by opening again |

`ErrorKind::class()` and `ErrorKind::default_retryable()` give the class and the default for a kind without an `Error`.

## `ErrorClass`

| Class | Who is at fault | What you can do |
|---|---|---|
| `Caller` | The request cannot be done: a bug on the calling side, or something the version or the handle does not allow. | Fix the request, or check capabilities first. |
| `Validation` | The data or the request breaks a rule: something absent, a value that does not fit, a check that failed. | Report it to the user; skip the item. |
| `Io` | The environment failed: a disk, a device, a memory budget. | Retry if retryable; otherwise report it. |
| `LibraryOrFile` | The library or the file is at fault: a library bug or a damaged file. | Report it; the file needs attention. |

## `Location` and `Violation`

`Location` has four optional public fields: `layer: Option<LayerId>`, `laser: Option<LaserKey>`, `channel: Option<ChannelKey>` and `operation: Option<String>` (such as `read`, `read_events`, `read_image`, `read_grid`, `read_selected`, `laser_rows`, `read_rows` or `discover`). `is_empty()` says whether it says nothing. It is built with `Location::new()` and `with_layer`, `with_laser`, `with_channel`, `with_operation`. Its `Display` lists the parts that are there: `layer 3, laser 2, channel position/x, operation read`.

A `Violation` is one broken rule: `location` and `message`. `ValidationError` holds all of them, never just the first.

## How HDF5 failures map

When the HDF5 binding fails, the library maps the failure to a kind in one place and keeps the binding's error as the `source()`.

| The binding reports | Kind | Class | Retryable |
|---|---|---|---|
| An object (group, dataset, attribute) that is not there, or not of the kind asked for | `NotPresent` | Validation | No |
| An operating-system error, with its error number | `IoError { os_code }` | Io | Only for an interrupted call, try-again, busy device or too many open files (error numbers 4, 11, 16, 24) |
| A file that is not HDF5, is truncated or fails a checksum | `Corrupt` | LibraryOrFile | No |
| A conversion or datatype class the binding does not offer | `UnsupportedInVersion` | Caller | No |
| Anything else from libhdf5 | `Corrupt`, with what libhdf5 said | LibraryOrFile | No |

So a missing file is `IoError` with `os_code` `Some(2)` and not retryable, and a truncated file is `Corrupt`, never a panic: the HDF5 primitives do not panic on the content of a file.

## Errors from writing and checking archives

The archive functions use the same kinds. The ones a writer or a capture meets most:

| Call | Kind | When |
|---|---|---|
| `open`, `FileArchive::open_path`, `unseal` | `Unsealed` | An append note `<path>.append` exists: an append was interrupted. Call `archive::recover_append(path)`, then try again. `recover_append` is safe on any archive (with no note it answers `NothingToRecover`), so a writer can call it on every `Unsealed` from an `.lbl` instead of reading the detail. |
| `Opened::check_done`, `Archive::check_done` | `FileChanged` | The archive was modified in place before or while it was read. Open it again and check again. A damaged member is not an error: it is listed in `DoneReport::damaged`. |
| `append_members` | `ValidationError` | The options are invalid (a bad member name; a name used twice in the options; `mimetype` or `lbl-manifest.json`; a bad expected name; a skip with an empty or blank reason); an append note exists; the file is not a sealed archive; the archive has no manifest; the archive is **final**; a member name is already in the archive (a member is never replaced). |
| `seal` | `ValidationError` | Invalid options (the same name rules, and the expectations), the file is already sealed, or an append note exists. |
| `recover_append` | `Corrupt` | The note does not say how long the archive was, the file is shorter than it was, or it is not an archive once cut back. |
| `Manifest::from_json` (and so every open) | `Corrupt` | A skipped entry of `expected` has no reason, or an empty or blank one. |

The full lists are in [Archives: Errors](archives.md#errors) and the [Archive reference](../../reference/archive.md#appending-and-recovery).

## Handling patterns

### Match on the kind

```rust
use build_log::{open, Error, ErrorKind};

match open(path) {
    Ok(opened) => { /* use it */ }
    Err(e) => match e.kind() {
        ErrorKind::UnsupportedVersion { found, supported } => {
            eprintln!("version {found} is not supported; this build reads {}", supported.join(", "));
        }
        ErrorKind::Unversioned { .. } => eprintln!("this is not a build file"),
        ErrorKind::Unsealed { .. } => eprintln!("the build is still being captured, or an append to it was interrupted"),
        ErrorKind::WrongContainer { found, expected, .. } => eprintln!("{found}, but {expected} is expected"),
        _ => eprintln!("cannot open: {e}"),
    },
}
```

### Treat "absent" as an answer, not a failure

```rust
use build_log::ErrorKind;

let column = match source.read(&request, &context) {
    Ok(column) => Some(column),
    Err(e) if matches!(e.kind(), ErrorKind::NotPresent { .. }) => None,
    Err(e) => return Err(e),
};
```

### Retry what can pass

```rust
use build_log::{Error, ErrorKind};

fn with_retry<T>(mut attempt: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    let mut tries = 0;
    loop {
        match attempt() {
            Err(e) if e.is_retryable() && tries < 3 && !matches!(e.kind(), ErrorKind::Cancelled) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(200 * tries));
            }
            other => return other,
        }
    }
}
```

`Cancelled` is retryable because the request itself was fine, but you cancelled it on purpose, so do not retry it blindly. `FileChanged` is retryable only by opening the file again: the old source stays failed.

### Report with the class and the location

```rust
use build_log::{Error, ErrorClass};

fn report(e: &Error) {
    let who = match e.class() {
        ErrorClass::Caller => "request",
        ErrorClass::Validation => "data",
        ErrorClass::Io => "environment",
        ErrorClass::LibraryOrFile => "file or library",
        _ => "unknown",
    };
    eprintln!("[{who}] {e}");
    if let Some(layer) = e.location().layer {
        eprintln!("  in layer {layer}");
    }
    let mut cause = std::error::Error::source(e);
    while let Some(c) = cause {
        eprintln!("  caused by: {c}");
        cause = c.source();
    }
}
```

## Pitfalls

- **Matching `ErrorKind` or `ErrorClass` exhaustively.** Both are non-exhaustive; add a `_` arm.
- **Retrying every error.** Check `is_retryable()`; a `Corrupt` file stays corrupt.
- **Treating `NotPresent` as a failure of the whole build.** It is usually about one item.
- **Parsing the message.** Match on the kind and read the location's fields.
- **Keeping only the first violation.** `ValidationError` lists them all.

## Next

[Testing a consumer](testing-a-consumer.md): test your own application against the library.

## See also

- [Capabilities and errors](../../reference/model/capabilities-errors.md): `Error`, `ErrorKind`, `ErrorClass`, `Location`, `Violation`.
- [Archives](archives.md): the errors of sealing, appending, recovering and the done check.
- [IO reference](../../reference/io.md): the libhdf5 version check.
- Source: [error.rs](../../../../rust/model/src/error.rs), [hdf5/error.rs](../../../../rust/io/src/hdf5/error.rs), [error_mapping.rs](../../../../rust/io/tests/error_mapping.rs).
