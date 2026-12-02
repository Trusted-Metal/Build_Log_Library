# Availability and validation

This page shows how to find out, without reading a sample, what is wrong or odd about a build (validation) and what you can do with each layer, laser and channel (availability).

## The idea

Both reports are **functions of the metadata**. They read no sample, they are the same for every version and every source, and a file source makes each one once and shares it.

- **Validation** lists *findings*: something legitimate worth knowing, something suspect, or something that was not read.
- **Availability** gives each *item* (a layer, a laser in a layer, a channel in a layer) one of five states, and counts them.
- **One item never changes another.** A laser that cannot be read in one layer is unreadable there and nowhere else.
- **A failed check is a result, not an error.** A build with faults still opens and still reports.

```mermaid
flowchart LR
    B["BuildMeta"] --> V["validate_build"]
    V --> VR["ValidationReport"]
    B --> A["availability_of"]
    VR --> A
    C["what the source cannot read"] --> A
    A --> AR["AvailabilityReport"]
```

| Call | Returns | Notes |
|---|---|---|
| `source.validate()` | `Result<Arc<ValidationReport>, Error>` | Needs the whole build (every layer is read once). |
| `source.availability()` | `Result<Arc<AvailabilityReport>, Error>` | Uses `validate()`; same cost. |
| `validate_build(&build)` | `ValidationReport` | The pure function, for a `BuildMeta` you hold. |
| `availability_of(&build, &report, &cannot_read)` | `AvailabilityReport` | The pure function. `cannot_read` is asked about each channel and returns the missing feature, or `None`. A source that reads everything passes `&|_| None`. |

## Validation

### The rules

| `FindingCode` | Severity | Found when |
|---|---|---|
| `LayerCountDiffers` | Note | The build declares a number of layers that is not the number it holds. The declared count is not a count, and is zero in a file that was not closed. |
| `LayerEndsBeforeItStarts` | Warning | A layer's end time is before its start time, in the integers the file wrote. |
| `LayersOverlap` | Warning | A layer starts before the last layer that had times ended. A gap between layers is **not** a finding. |
| `ChannelShorterThanStream` | Warning | A channel of a laser in a layer holds fewer samples than the laser's stream there. A channel that is not recorded at all is **not** a finding. |
| `NotRead` | Fault | Something was not read because the file is at fault (an `Origin::NotRead` with cause `Fault`). |
| `NotSupported` | Note | Something was not read because the version or the library does not read it (cause `Unsupported`). This is a fact about the library, not the file. |
| `LayerWithoutLasers` | Note | No laser is recorded in a layer of a build that has lasers. |

Each code always has the same severity (`FindingCode::severity`) and a stable name (`FindingCode::name`, such as `"LayersOverlap"`).

| `Severity` | Means | Effect on availability |
|---|---|---|
| `Note` | Legitimate and worth knowing. | None. |
| `Warning` | The data is suspect. | The item it names becomes `Degraded`. |
| `Fault` | Something was not read. | None from the finding itself. The `NotRead` origin behind it makes the laser or channel it is on `Unreadable`. |

Validation deliberately leaves out checks that need sample values, comparisons of a laser's window with its layer's (no file states their units), groups a version expects and a file lacks, and event value columns shorter than their timestamps (a read reports that).

### The report

| Item | Meaning |
|---|---|
| `findings: Vec<Finding>` | Each with `code`, `severity`, `location` (layer, laser, channel as far as it applies) and `message` for a person. Sorted by code, then layer, laser number and channel, so two sources of one build give the same report. |
| `counts: ValidationCounts` | `notes`, `warnings`, `faults`. |
| `is_clean()` | No findings at all. |
| `count_of(code)` | How many findings have this code. |

```rust
use build_log::{BuildSource, Error, FindingCode, Severity};

fn check(source: &dyn BuildSource) -> Result<(), Error> {
    let report = source.validate()?;
    println!("{} notes, {} warnings, {} faults",
        report.counts.notes, report.counts.warnings, report.counts.faults);
    for finding in report.findings.iter().filter(|f| f.severity >= Severity::Warning) {
        println!("{} at {}: {}", finding.code.name(), finding.location, finding.message);
    }
    if report.count_of(FindingCode::LayersOverlap) > 0 { /* warn the user */ }
    Ok(())
}
```

`Severity` is ordered `Note < Warning < Fault`, so `>=` comparisons work.

## Availability

### Items and states

| `Item` | `ItemKind` | Counted |
|---|---|---|
| `Item::Layer(id)` | `Layer` | Every layer of the build. |
| `Item::Laser { layer, laser }` | `Laser` | Every laser of the build in every layer. |
| `Item::Channel { layer, laser, channel }` | `Channel` | Every channel of a laser in the layers where that laser is recorded. `laser: None` is a build-level channel. |

`Item::kind()` and `Item::location()` help with display. The state of an item is an `Availability`:

| State | Comes from |
|---|---|
| `Present` | Recorded in the file, with samples or empty. |
| `NotRecorded` | Not in the file. |
| `Degraded { issues }` | A validation warning names the item; `issues` holds the findings as `Violation`s. |
| `Unreadable { error }` | The item is in the file and could not be read: a `NotRead` origin with cause `Fault` on that laser in that layer, or on one of its channels. `error` is a `Corrupt` error with the reason and the location. |
| `Unsupported { feature }` | The library does not read it: a `NotRead` origin with cause `Unsupported`, or a stored type the source cannot read. |

When several things are said of one item, **the strongest state wins**: unreadable, then unsupported, then degraded. Two degradations combine their issues.

### The report

A build of 2,000 layers has tens of thousands of items, so the report keeps counts and exceptions, not a list of every item.

| Method | Returns |
|---|---|
| `counts()` | `AvailabilityCounts` over every item. |
| `counts_for(kind)` | `&AvailabilityCounts` for one `ItemKind`. |
| `exceptions()` | `&[ItemAvailability]`: the items that are degraded, unreadable or unsupported, in item order. Each has `item` and `availability`. |
| `status(&item)` | The `Availability` of any item: its exception, or what its presence says. |

`AvailabilityCounts` has `present`, `not_recorded`, `degraded`, `unreadable`, `unsupported` and `total()`.

```rust
use build_log::{Availability, BuildSource, Error, Item, ItemKind, LaserKey, LayerId};

fn usable(source: &dyn BuildSource, layer: LayerId, laser: LaserKey) -> Result<bool, Error> {
    let report = source.availability()?;
    let lasers = report.counts_for(ItemKind::Laser);
    println!("{} of {} laser entries are present", lasers.present, lasers.total());

    for exception in report.exceptions() {
        match &exception.availability {
            Availability::Unreadable { error } => eprintln!("{:?}: {error}", exception.item),
            Availability::Unsupported { feature } => eprintln!("{:?}: needs {feature}", exception.item),
            _ => {}
        }
    }
    Ok(report.status(&Item::Laser { layer, laser }).is_readable())
}
```

`Availability::is_readable()` is true for `Present` and `Degraded`. `Item`, `ItemKind` and `Availability` are non-exhaustive: a `match` on them needs a `_` arm.

## Steps

1. Open the build and, if your screen must be fast, show the overview first.
2. Call `validate()` and show the counts; list warnings and faults with their locations.
3. Call `availability()`. Use `counts_for` for a summary and `exceptions()` for the details.
4. Before reading a layer, laser or channel, ask `status(&item)`. Skip what is not readable, and show why.

## Pitfalls

- **Calling these first on a slow path.** Both read every layer once. Show the overview first.
- **Treating a note as a problem.** `LayerCountDiffers` is normal for a file that was not closed.
- **Expecting a channel that is not recorded to be a finding.** It is not: a writer may omit an empty channel. Its availability is `NotRecorded`.
- **Treating `Degraded` as unusable.** It is readable, with issues.
- **Building a list of every item yourself.** Use `status` for any item; it answers from the presence when there is no exception.

## Next

[Processing: Z and time](processing-z-time.md): convert Z to millimetres and shift positions in time.

## See also

- [Availability and validation reference](../../reference/model/availability-validation.md): `AvailabilityReport`, `Item`, `ItemKind`, `ItemAvailability`, `AvailabilityCounts`, `availability_of`, `ValidationReport`, `Finding`, `FindingCode`, `Severity`, `ValidationCounts`, `validate_build`.
- [Identity, metadata and context](../../reference/model/identity-meta-context.md): `Availability` and `Presence`.
- [Provenance, quality and extras](../../reference/model/provenance-quality-extra.md): `Origin::NotRead` and `NotReadCause`.
- Source: [availability.rs](../../../../rust/model/src/availability.rs), [validation.rs](../../../../rust/model/src/validation.rs).
