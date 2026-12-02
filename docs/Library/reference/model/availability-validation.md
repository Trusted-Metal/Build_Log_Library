# Availability and validation

This page covers the two reports a source gives about a whole build without reading a sample: the **validation report** (what is wrong or odd, as findings with a code and a severity) and the **availability report** (for every layer, laser in a layer and channel in a layer, whether it can be read). Both are pure functions of the metadata, so they are the same for every file version and every source. All items are in `build-log-model` and re-exported at the root of `build_log`; a source returns them from [`BuildSource::validate`](columns-selection.md#buildsource) and [`BuildSource::availability`](columns-selection.md#buildsource). See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

```mermaid
flowchart LR
    BM["BuildMeta"] --> VB["validate_build"]
    VB --> VR["ValidationReport"]
    BM --> AO["availability_of"]
    VR -->|"warnings degrade items"| AO
    CR["cannot_read (from the source)"] --> AO
    AO --> AR["AvailabilityReport"]
```

## Contents

- [Module `validation`](#module-validation): [`validate_build`](#validate_build), [`ValidationReport`](#validationreport), [`ValidationCounts`](#validationcounts), [`Finding`](#finding), [`FindingCode`](#findingcode), [`Severity`](#severity)
- [Module `availability`](#module-availability): [`availability_of`](#availability_of), [`AvailabilityReport`](#availabilityreport), [`AvailabilityCounts`](#availabilitycounts), [`ItemAvailability`](#itemavailability), [`Item`](#item), [`ItemKind`](#itemkind)

---

## Module `validation`

Source: [validation.rs](../../../../rust/model/src/validation.rs)

What is wrong or odd about a build, found from its metadata alone.

- **A function of the metadata.** It reads no sample, and is the same for every version and every source.
- **Three severities.** A note is legitimate and worth knowing; a warning says the data is suspect and makes the item `Degraded` in the availability report; a fault says something was not read.
- **A fixed order.** Findings are sorted by code (in the order the enum declares them), then layer, laser (by number, then key), channel and message, so two sources of one build give the same report.

**The rules:**

| Code | Severity | Fires when |
|---|---|---|
| `LayerCountDiffers` | note | The build declares a number of layers (`layers_declared`) that is not the number it holds. The declared count is not a count of layers present, and is zero in a file that was not closed. |
| `LayerEndsBeforeItStarts` | warning | A layer's end is before its start, comparing the integers the file wrote. |
| `LayersOverlap` | warning | A layer starts before the last earlier layer (in id order) that had both times ended. **A gap between layers is not a finding**: a real build can pause for many hours. |
| `ChannelShorterThanStream` | warning | Where a laser is recorded in a layer, one of its channels recorded there holds fewer samples than the laser's stream. One finding per short channel. **A channel not recorded at all is not a finding**: a writer that omits an empty channel is normal. |
| `NotRead` | fault | An origin says something was not read because of a fault of the file ([`Origin::NotRead`](provenance-quality-extra.md#origin) with cause `Fault`). |
| `NotSupported` | note | An origin says something was not read because the version or the library does not read it (cause `Unsupported`). A fact about the library, not the file. |
| `LayerWithoutLasers` | note | No laser is recorded in a layer, in a build that has lasers. |

`NotRead` and `NotSupported` look at the origins of the build, every layer, every laser and every laser in a layer; a channel's origin puts the channel in the finding's location.

**Not checked:** anything that needs sample values; a laser's window against its layer's (no unit is stated for either, so a comparison would guess); a group a version expects and the file lacks; a values column shorter than its timestamps in an event series (a read reports that, see [`EventColumns::values_missing`](events-images-grids.md#eventcolumns)).

### `validate_build`

```rust
pub fn validate_build(build: &BuildMeta) -> ValidationReport;
```

The findings about a build, by the rules above. It reads no sample and cannot fail. The provided `BuildSource::validate` calls it.

```rust
let report = validate_build(&build);
println!("{} notes, {} warnings, {} faults", report.counts.notes, report.counts.warnings, report.counts.faults);
for finding in &report.findings {
    println!("[{:?}] {} at {:?}: {}", finding.severity, finding.code.name(), finding.location, finding.message);
}
```

### `ValidationReport`

```rust
#[non_exhaustive]
pub struct ValidationReport {
    pub findings: Vec<Finding>,
    pub counts: ValidationCounts,
}
```

The findings about a build, in the fixed order, and how many there are of each severity. The counts are of the findings and nothing else: the report is the whole of what a source says is wrong with its build.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(findings: Vec<Finding>) -> Self` | Sorts the findings into the fixed order and counts them. |
| `is_clean` | `fn is_clean(&self) -> bool` | Whether there are no findings. |
| `count_of` | `fn count_of(&self, code: FindingCode) -> usize` | How many findings have this code. |

`Default` is an empty report. **Constructed by:** library. `non_exhaustive`.

### `ValidationCounts`

```rust
#[non_exhaustive]
pub struct ValidationCounts {
    pub notes: u64,
    pub warnings: u64,
    pub faults: u64,
}
```

How many findings there are of each severity. `Copy`, `Default`. **Constructed by:** library. `non_exhaustive`.

### `Finding`

```rust
#[non_exhaustive]
pub struct Finding {
    pub code: FindingCode,
    pub severity: Severity,
    pub location: Location,
    pub message: String,
}
impl Finding {
    pub fn new(code: FindingCode, location: Location, message: impl Into<String>) -> Self;
}
```

One thing that is wrong or odd.

| Field | Meaning |
|---|---|
| `code` | What it is about ([`FindingCode`](#findingcode)). |
| `severity` | Always `code.severity()`; `new` sets it. |
| `location` | The layer, laser and channel it is about, as far as it is about one ([`Location`](capabilities-errors.md#location)). |
| `message` | Text for a person. |

**Constructed by:** library. `non_exhaustive`.

### `FindingCode`

```rust
#[non_exhaustive]
pub enum FindingCode {
    LayerCountDiffers,
    LayerEndsBeforeItStarts,
    LayersOverlap,
    ChannelShorterThanStream,
    NotRead,
    NotSupported,
    LayerWithoutLasers,
}
impl FindingCode {
    pub fn name(self) -> &'static str;
    pub fn severity(self) -> Severity;
}
```

What a finding is about; each rule has its own code, and each code always has the same severity (see the [rules table](#module-validation)). `name()` is the stable name of the variant (for example `"LayersOverlap"`), as an expectation file or a report says it. The declaration order is the sort order of a report. `Copy`, ordered. `non_exhaustive`.

### `Severity`

How serious a finding is. Ordered `Note < Warning < Fault`. `Copy`. `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Note` | Legitimate, and worth knowing. |
| `Warning` | The data is suspect; the item it is about is degraded. |
| `Fault` | Something was not read. |

---

## Module `availability`

Source: [availability.rs](../../../../rust/model/src/availability.rs)

What a consumer can do with each layer, each laser in a layer and each channel in a layer. Each item has one of the five states of [`Availability`](identity-meta-context.md#availability).

**Availability is derived, not stored.** An item's state comes from four things only:

1. Its **presence** in the metadata: recorded (with samples or empty) is `Present`; not in the file is `NotRecorded`.
2. The **typed cause** of a failed read (`Origin::NotRead` on a laser in a layer, for the laser or one of its channels): cause `Fault` is `Unreadable`, with an error of kind `Corrupt` carrying the reason and the item's location; cause `Unsupported` is `Unsupported`, naming the reason as the feature.
3. The **warnings** among the validation findings that name the item: `Degraded`, with the findings as its issues. Two degradations of one item are merged.
4. **What the source can read**, passed by the caller as a function: a channel type the source cannot read is `Unsupported` in every layer where it is recorded.

**The strongest state wins**: unreadable, then unsupported, then degraded. **One item never changes another**: a laser that cannot be read in one layer is unreadable there and nowhere else.

**What is counted:** every layer; every laser in every layer of the build (a laser with no entry in a layer counts as not recorded there); every channel of a laser in the layers where that laser is recorded. A state said of an item the metadata does not otherwise describe is counted too.

**The report is compact.** A build of 2,110 layers has about 40,000 items, so the report keeps counts per kind and overall, and the list of exceptions (degraded, unreadable, unsupported). `status` answers for any item.

### `availability_of`

```rust
pub fn availability_of(
    build: &Arc<BuildMeta>,
    validation: &ValidationReport,
    cannot_read: &dyn Fn(&ChannelDescriptor) -> Option<String>,
) -> AvailabilityReport;
```

The availability of every item of a build, by the rules above.

| Parameter | Meaning |
|---|---|
| `build` | The metadata, shared; the report keeps it to answer `status`. |
| `validation` | The validation report of the same build; its warnings degrade the items they name. |
| `cannot_read` | Asked of each laser channel: the missing feature (for example `"a column stored as a 16-bit unsigned integer"`), or `None` if the source can read it. A source that can read everything passes `&\|_\| None`. |

It cannot fail. The provided `BuildSource::availability` calls it with a `cannot_read` that always answers `None`; a source that cannot read some channel types overrides that method.

```rust
let validation = validate_build(&build);
let report = availability_of(&build, &validation, &|_| None);
let lasers = report.counts_for(ItemKind::Laser);
println!("{} of {} laser entries present", lasers.present, lasers.total());
for exception in report.exceptions() {
    println!("{:?}: {:?}", exception.item, exception.availability);
}
```

### `AvailabilityReport`

```rust
#[non_exhaustive]
pub struct AvailabilityReport { /* private: build, counts by kind, exceptions, index */ }
```

What a source says it can do with each item of its build.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(build: Arc<BuildMeta>) -> Self` | A report with nothing counted. |
| `counts_for` | `fn counts_for(&self, kind: ItemKind) -> &AvailabilityCounts` | The counts of one kind of item. |
| `counts` | `fn counts(&self) -> AvailabilityCounts` | The counts of every item, all kinds together. |
| `exceptions` | `fn exceptions(&self) -> &[ItemAvailability]` | The items that are degraded, unreadable or unsupported, in item order. Every other item is present or not recorded, as its presence says. |
| `status` | `fn status(&self, item: &Item) -> Availability` | The state of any item: its exception entry, or what its presence in the metadata says (an unknown item is `NotRecorded`). |

**Constructed by:** library. `non_exhaustive`.

### `AvailabilityCounts`

```rust
#[non_exhaustive]
pub struct AvailabilityCounts {
    pub present: u64,
    pub not_recorded: u64,
    pub degraded: u64,
    pub unreadable: u64,
    pub unsupported: u64,
}
impl AvailabilityCounts {
    pub fn total(&self) -> u64;
}
```

How many items are in each state; `total()` is their sum. `Copy`, `Default`. **Constructed by:** library. `non_exhaustive`.

### `ItemAvailability`

```rust
#[non_exhaustive]
pub struct ItemAvailability {
    pub item: Item,
    pub availability: Availability,
}
impl ItemAvailability {
    pub fn new(item: Item, availability: Availability) -> Self;
}
```

An item and its state. **Constructed by:** library. `non_exhaustive`.

### `Item`

```rust
#[non_exhaustive]
pub enum Item {
    Layer(LayerId),
    Laser { layer: LayerId, laser: LaserKey },
    Channel { layer: LayerId, laser: Option<LaserKey>, channel: ChannelKey },
}
impl Item {
    pub fn kind(&self) -> ItemKind;
    pub fn location(&self) -> Location;
}
```

Something a state is told of.

| Variant | Meaning |
|---|---|
| `Layer(id)` | A layer of the build. |
| `Laser { layer, laser }` | A laser in a layer. |
| `Channel { layer, laser, channel }` | A channel in a layer: of a laser, or of the build when `laser` is `None`. |

`kind()` gives its [`ItemKind`](#itemkind); `location()` gives the [`Location`](capabilities-errors.md#location) an error or a finding uses for it. Ordered. `non_exhaustive`.

### `ItemKind`

The kind of an item: `Layer`, `Laser` or `Channel`. More kinds (sensors, event places, images) are added when a source needs them. `Copy`, ordered. `non_exhaustive`.

## See also

- [Identity, metadata and context](identity-meta-context.md)
- [Provenance, quality and extras](provenance-quality-extra.md)
- [Capabilities and errors](capabilities-errors.md)
- [Availability and validation (guide)](../../guide/tasks/availability-validation.md)
