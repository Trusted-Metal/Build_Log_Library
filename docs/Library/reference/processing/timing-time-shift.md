# Timing offsets and time shift

This page lists every public item of two modules of `build-log-processing`: the scanner card's timing offsets of a laser (`timing_offsets`) and the time shift of a position series (`time_shift`).

All items are behind the facade's `processing` feature *(feature `processing`)* and are reached as `build_log::processing::...`. Every item on this page is also re-exported at the crate root (for example `build_log::processing::resolve_timing`). The crate works on Model values and plain numbers only and needs no HDF5.

For the task-oriented walk-through, see [Processing: Z and time](../../guide/tasks/processing-z-time.md).

## Contents

- [How the two modules fit together](#how-the-two-modules-fit-together)
- [Module timing_offsets](#module-timing_offsets)
  - [The format rules](#the-format-rules)
  - [What the file does not say](#what-the-file-does-not-say)
  - [ParsedOffset and parse_offset_text](#parsedoffset-and-parse_offset_text)
  - [CardConvention and card_convention](#cardconvention-and-card_convention)
  - [UnknownUnitAs](#unknownunitas)
  - [TimingFallbacks](#timingfallbacks)
  - [RecordedOffset](#recordedoffset)
  - [RecordedTiming](#recordedtiming)
  - [OffsetReading](#offsetreading)
  - [ResolvedOffset](#resolvedoffset)
  - [TimingResolution](#timingresolution)
  - [resolve_timing](#resolve_timing)
  - [apply_override](#apply_override)
- [Module time_shift](#module-time_shift)
  - [The algorithm](#the-algorithm)
  - [SHIFT_FIT_N](#shift_fit_n)
  - [ShiftRefusal](#shiftrefusal)
  - [timestamps](#timestamps)
  - [shift_channel](#shift_channel)
  - [ShiftedSeries](#shiftedseries)
  - [shift_series](#shift_series)
- [See also](#see-also)

## How the two modules fit together

```mermaid
flowchart LR
    P["LaserParameters"] --> RT["RecordedTiming::from_parameters"]
    RT -->|"with_native_period_s"| R["resolve_timing"]
    O["TimingOverride (user)"] --> R
    F["TimingFallbacks (caller)"] --> R
    R --> TR["TimingResolution"]
    NI["NativeIndex of kept rows"] --> TS["timestamps"]
    TR --> S["shift_series"]
    TS --> S
    V["position values"] --> S
    S --> SS["ShiftedSeries: Stage::Shifted"]
```

1. Build a `RecordedTiming` from the laser's parameter snapshot and declare the native sample period in seconds.
2. Call `resolve_timing` with the user's `TimingOverride` and the caller's `TimingFallbacks`. The result holds both offsets in seconds, in the shifter's convention, each with its origin.
3. Compute the time of each kept row with `timestamps`.
4. Shift each position series with `shift_series`. A commanded position takes the commanded offset; an actual position takes the actual offset.

**The shift is the last stage.** It moves values that are already in millimetres:

| Axis | Before the shift | Produced by |
|---|---|---|
| X and Y | `Stage::Corrected`: **the correction comes before the shift**, as in the reference implementation, which corrects the codes at load and shifts the corrected millimetres | [`correct_xy`](position-accessors.md#correct_xy) or [`XyCorrection`](xy-correction.md#xycorrection) |
| Z | `Stage::Physical`: Z has no correction | [`convert_z`](position-accessors.md#convert_z) or [`ZConverter`](calibration-z-stage.md#zconverter) |

The accessors `correct_xy`, `convert_z` and `laser_position` do not shift. Shift their results with `shift_series`. A converted Z series carries its native index (`ZSamples::rows()`); the X and Y result does not, so take the native index of its rows from the same selection ([`LaserRows`](../model/columns-selection.md#laserrows)), cut to `CorrectedLaser::n()`.

---

## Module timing_offsets

Source: [timing_offsets.rs](../../../../rust/processing/src/timing_offsets.rs)

The timing offsets of a laser's scanner card, as the file and the user give them, in seconds and in the shifter's convention.

**The shifter's convention** is `t' = t + dt`: a positive offset shifts a series forward, so the sample at `t` takes the value the signal has at `t + dt`.

### The format rules

The library applies these rules about what the file means:

| Rule | Detail |
|---|---|
| A bare number is a count of native sample-period steps. | `50` with a native period of 10 µs is 500 µs. The Model types the offsets as whole numbers (`ScannerCardParameters`), and every V17 file records them that way. |
| Text is read by [`parse_offset_text`](#parsedoffset-and-parse_offset_text). | One pair of quotes is tolerated. A bare number is steps. A number with a known unit (`s`, `sec`, `ms`, `us`, `µs` with the micro sign U+00B5, `ns`, in any case) is a time, and the sample period is then ignored. The Greek letter mu (U+03BC) is **not** a micro sign, so `μs` is an unknown unit. |
| The sign depends on the galvo protocol. | See [`card_convention`](#cardconvention-and-card_convention). An SL2 card stores the offset opposite to the shifter's convention, so it is negated. An XY2 card stores it in the shifter's convention. |
| The user's override is in native steps, replaces the file's value, and is **not** signed. | The user types the value in the shifter's convention. |

Each offset takes only its own override. Copying a commanded override onto the actual offset (a policy some callers apply) is the caller's job: give both overrides.

### What the file does not say

The library applies **no default**. It reports each case where the file is silent, and takes the caller's answer from [`TimingFallbacks`](#timingfallbacks). A value taken from the fallbacks has the origin `Origin::CallerSupplied`.

| The file has | Reported as | Answer taken from |
|---|---|---|
| no offset | `OffsetReading::Absent` (with the reader's reason when it recorded one) | `absent_offset_s` |
| text that is empty, is not a number, or has a unit and no number | `OffsetReading::Unparsed` | `unparsed_offset_s` |
| a number with an unknown unit | `OffsetReading::UnknownUnit` | `unknown_unit` (steps or seconds) |
| a protocol that is neither XY2 nor SL2, or none | `TimingResolution::convention()` is `None` | `unrecognised_protocol` |
| no sample period, or one that is not above 0 | the period's origin is `CallerSupplied` | `sample_period_s` |

**The unit of the sample period is declared by the caller.** [`RecordedTiming::with_native_period_s`](#recordedtiming) takes the native period **in seconds**. A V17 file writes the period with no unit (`10.0`), and the library does not guess what unit that is. [`spot_size`](beam-spot-size.md#spot_size-function) reads it with the caller's [`UnitlessPeriod`](beam-spot-size.md#unitlessperiod) rule.

### ParsedOffset and parse_offset_text

```rust
#[non_exhaustive]
pub enum ParsedOffset {
    Steps(f64),
    Time { seconds: f64 },
    UnknownUnit { value: f64, unit: String },
    Unparsed,
}

pub fn parse_offset_text(text: &str) -> ParsedOffset
```

`ParsedOffset` is what a text offset says, before anything is decided about it. Derives `Debug`, `Clone`, `PartialEq`.

| Variant | Meaning |
|---|---|
| `Steps(f64)` | A bare number: a count of native sample-period steps, not yet multiplied by the period. |
| `Time { seconds }` | A number with a known time unit, converted to seconds. |
| `UnknownUnit { value, unit }` | A number with a unit that is not known. `unit` is the unit as written, trimmed. Its meaning is the caller's (see [`UnknownUnitAs`](#unknownunitas)). |
| `Unparsed` | Nothing that is a number: empty or blank text, text that does not start with a number, or a unit with no number. |

`parse_offset_text` reproduces a reference implementation's reading of the text, in the same operations:

1. Trim the text.
2. If it is at least two characters long and starts and ends with `"` or with `'`, remove that one pair and trim again. Only one pair is removed.
3. Empty text is `Unparsed`.
4. The number ends at the first character that is not an ASCII digit, `.`, `-`, `+`, `e` or `E`. The number part is trimmed and parsed as `f64`; failure is `Unparsed`.
5. The rest, trimmed and lowercased, is the unit:

| Unit | Result |
|---|---|
| (none) | `Steps(value)` |
| `s`, `sec` | `Time { seconds: value }` |
| `ms` | `Time { seconds: value * 1e-3 }` |
| `us`, `µs` (U+00B5) | `Time { seconds: value * 1e-6 }` |
| `ns` | `Time { seconds: value * 1e-9 }` |
| anything else | `UnknownUnit { value, unit }` |

Examples: `"50"` is `Steps(50.0)`, `"+1e2"` is `Steps(100.0)`, `"\"10 us\""` is `Time { seconds: 10.0 * 1e-6 }`, `"7 NS"` is `Time { seconds: 7.0 * 1e-9 }`, `"us"` and `"- us"` are `Unparsed`.

### CardConvention and card_convention

```rust
#[non_exhaustive]
pub enum CardConvention {
    AsShifter,
    OppositeToShifter,
}

impl CardConvention {
    pub fn sign(self) -> f64;
}

pub fn card_convention(
    galvo_x: Option<&GalvoProtocol>,
    galvo_y: Option<&GalvoProtocol>,
) -> Option<CardConvention>
```

`CardConvention` says how the card stores its offsets relative to the shifter's convention. Derives `Debug`, `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash`.

| Variant | Card | `sign()` |
|---|---|---|
| `AsShifter` | An XY2 card: the offset is used as it is. | `1.0` |
| `OppositeToShifter` | An SL2 card: the offset is negated. | `-1.0` |

`card_convention` decides the convention from the protocols of the X and the Y galvo:

1. Each protocol is turned into text: `GalvoProtocol::Xy2100` is `"XY2-100"`, `GalvoProtocol::Sl2100` is `"SL2-100"`, `GalvoProtocol::Other(text)` is its text. The text is uppercased.
2. If either text contains `XY2`, the result is `Some(AsShifter)`. An XY2 in either galvo decides.
3. Otherwise, if either contains `SL2`, the result is `Some(OppositeToShifter)`.
4. Otherwise (no protocol, or one the library does not know) the result is `None`, and the caller's `TimingFallbacks::unrecognised_protocol` decides.

`GalvoProtocol` is documented in [Parameters and overrides](../model/params-overrides.md).

### UnknownUnitAs

```rust
#[non_exhaustive]
pub enum UnknownUnitAs {
    Steps,
    Seconds,
}
```

What a number with an unknown unit means. Derives `Debug`, `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash`.

| Variant | Meaning |
|---|---|
| `Steps` | A count of native sample-period steps. This is the reference choice: reading such a number as seconds would be off by about 100,000. |
| `Seconds` | A number of seconds. |

### TimingFallbacks

```rust
#[derive(Debug, Clone, Copy)]
pub struct TimingFallbacks {
    pub sample_period_s: f64,
    pub absent_offset_s: f64,
    pub unparsed_offset_s: f64,
    pub unknown_unit: UnknownUnitAs,
    pub unrecognised_protocol: CardConvention,
}
```

What the caller decides where the file is silent. Every field is required, so each decision is visible at the call site; the library has no default for any of them. A value taken from here has the origin `Origin::CallerSupplied`.

| Field | Unit | Used when |
|---|---|---|
| `sample_period_s` | seconds | No native sample period was declared, or the declared one is not above 0 (zero, negative or NaN). |
| `absent_offset_s` | seconds, shifter's convention, **not signed** | The file has no offset. |
| `unparsed_offset_s` | seconds, shifter's convention, **not signed** | The file's text cannot be read as a number. |
| `unknown_unit` | — | The file's offset has a unit that is not known. |
| `unrecognised_protocol` | — | The galvo protocol is absent or not known; its `sign()` is applied to the file's offsets. |

`TimingFallbacks` implements `PartialEq`, `Eq` and `Hash` **by the bits of its numbers**: `0.0` and `-0.0` differ, and a NaN equals itself. It can therefore be part of a cache key.

```rust
use build_log::processing::{CardConvention, TimingFallbacks, UnknownUnitAs};

let fallbacks = TimingFallbacks {
    sample_period_s: 1e-5,
    absent_offset_s: 0.0,
    unparsed_offset_s: 0.0,
    unknown_unit: UnknownUnitAs::Steps,
    unrecognised_protocol: CardConvention::OppositeToShifter,
};
```

### RecordedOffset

```rust
pub struct RecordedOffset { /* private fields */ }

impl RecordedOffset {
    pub fn steps(steps: i64) -> Self;
    pub fn text(text: impl Into<String>) -> Self;
    pub fn absent() -> Self;
    pub fn with_origin(self, origin: Origin) -> Self;
}
```

A timing offset as the file recorded it. Derives `Debug`, `Clone`, `PartialEq`.

| Function | Purpose |
|---|---|
| `steps(steps)` | A whole number of native sample-period steps (what the Model types). |
| `text(text)` | Text, in any form [`parse_offset_text`](#parsedoffset-and-parse_offset_text) reads. |
| `absent()` | The file has no offset. |
| `with_origin(origin)` | The origin the reader recorded for the value, or for its absence (for example `Origin::NullDataspace` for a value that was not read). |

### RecordedTiming

```rust
pub struct RecordedTiming { /* private fields */ }

impl RecordedTiming {
    pub fn new() -> Self;
    pub fn from_parameters(parameters: Option<&LaserParameters>) -> Self;
    pub fn with_commanded(self, offset: RecordedOffset) -> Self;
    pub fn with_actual(self, offset: RecordedOffset) -> Self;
    pub fn with_protocols(self, galvo_x: Option<GalvoProtocol>, galvo_y: Option<GalvoProtocol>) -> Self;
    pub fn with_native_period_s(self, seconds: f64) -> Self;
    pub fn with_native_period_origin(self, origin: Origin) -> Self;
}
```

What the file records for the time shift of one laser: the two offsets, the protocols of the two galvos, and the native sample period in seconds. Derives `Debug`, `Clone`, `PartialEq`; `Default` is `new()`.

| Function | Purpose |
|---|---|
| `new()` | A laser the file says nothing about: both offsets absent, no protocols, no period. |
| `from_parameters(parameters)` | Reads the snapshot: `scanner_card.commanded_position_timing_offset` and `scanner_card.actual_position_timing_offset` as whole steps (with the origins the reader recorded for them), and `galvo_x.protocol` and `galvo_y.protocol`. `None` gives `new()`. **The native period is not taken from the snapshot**, because its unit is the caller's to declare. |
| `with_commanded(offset)`, `with_actual(offset)` | Replace one offset. |
| `with_protocols(galvo_x, galvo_y)` | Set the two galvo protocols. |
| `with_native_period_s(seconds)` | The **native** sample period in seconds: the period of the stored samples, whatever stride the layer was read with. A value that is not above 0 is treated as unusable and the fallback is used. |
| `with_native_period_origin(origin)` | The origin of the period when it is not simply the file's, for example `Origin::CallerSupplied` when the caller read a unit-less number. |

### OffsetReading

```rust
#[non_exhaustive]
pub enum OffsetReading {
    Steps,
    Time,
    UnknownUnit { unit: String },
    Unparsed { text: String },
    Absent { why: Option<Origin> },
}
```

How the file's own offset was read. Derives `Debug`, `Clone`, `PartialEq`.

| Variant | Meaning | Value used |
|---|---|---|
| `Steps` | A count of native steps (a whole number, or a bare number in text). | `sign x (steps x period)` |
| `Time` | A time with a known unit. | `sign x seconds` |
| `UnknownUnit { unit }` | A number with an unknown unit (as written). | `sign x value x period` for `UnknownUnitAs::Steps`, `sign x value` for `Seconds`; origin `CallerSupplied` |
| `Unparsed { text }` | Text that is not a number. | `unparsed_offset_s`, not signed; origin `CallerSupplied` |
| `Absent { why }` | No offset. `why` is the reader's recorded reason, if any. | `absent_offset_s`, not signed; origin `CallerSupplied` |

### ResolvedOffset

```rust
pub struct ResolvedOffset { /* private fields */ }

impl ResolvedOffset {
    pub fn seconds(&self) -> &Resolved<f64>;
    pub fn file(&self) -> &OffsetReading;
}
```

One offset in seconds, in the shifter's convention, with where it came from. Derives `Debug`, `Clone`, `PartialEq`.

| Accessor | Returns |
|---|---|
| `seconds()` | The offset in seconds; positive shifts forward (`t' = t + offset`). Its origin is `None` for the file's value, `Origin::Overridden` for the user's, `Origin::CallerSupplied` for the caller's fallback. [`Resolved`](calibration-z-stage.md#resolved) is described on the calibration page. |
| `file()` | How the file's own offset was read, **whether or not the user overrode it**. |

### TimingResolution

```rust
pub struct TimingResolution { /* private fields */ }

impl TimingResolution {
    pub fn native_period(&self) -> &Resolved<f64>;
    pub fn convention(&self) -> Option<CardConvention>;
    pub fn sign(&self) -> &Resolved<f64>;
    pub fn commanded(&self) -> &ResolvedOffset;
    pub fn actual(&self) -> &ResolvedOffset;
}
```

The resolved timing of one laser. Derives `Debug`, `Clone`, `PartialEq`.

| Accessor | Returns |
|---|---|
| `native_period()` | The native sample period in seconds. Origin: the one given with `with_native_period_origin` (or `None`), or `CallerSupplied` when the fallback was used. |
| `convention()` | The card's convention from the protocols, or `None` when they say nothing the library knows. |
| `sign()` | The sign applied to the file's offsets, `1.0` or `-1.0`. Origin `None` when the protocols decided it, `CallerSupplied` when the fallback did. |
| `commanded()` | The offset of the commanded positions. |
| `actual()` | The offset of the actual positions. |

### resolve_timing

```rust
pub fn resolve_timing(
    recorded: &RecordedTiming,
    overrides: &TimingOverride,
    fallbacks: &TimingFallbacks,
) -> TimingResolution
```

The timing of a laser: the native period, the card's sign, and the two offsets in seconds, with the user's overrides over the file's values.

| Parameter | Meaning |
|---|---|
| `recorded` | What the file records, with the native period declared by the caller. |
| `overrides` | The user's `TimingOverride` (`commanded_offset_steps`, `actual_offset_steps`, in native steps); see [Parameters and overrides](../model/params-overrides.md). |
| `fallbacks` | The caller's answers where the file is silent. |

Steps:

1. **Period.** The declared native period if it is above 0, else `fallbacks.sample_period_s` (origin `CallerSupplied`).
2. **Sign.** `card_convention` of the two protocols; if `None`, `fallbacks.unrecognised_protocol.sign()` (origin `CallerSupplied`).
3. **File offset.** Each offset is read as in the [`OffsetReading`](#offsetreading) table.
4. **Override.** If the user gave an override for that offset, the value becomes `override_steps x period` with origin `Overridden` and no sign. `file()` still reports how the file's own offset was read.

Errors: none. Every silent case is reported in the result and answered from `fallbacks`.

```rust
use build_log::processing::{resolve_timing, RecordedTiming};
use build_log::TimingOverride;

let recorded = RecordedTiming::from_parameters(laser.parameters.as_ref())
    .with_native_period_s(1e-5);
let timing = resolve_timing(&recorded, &TimingOverride::new(), &fallbacks);
let commanded_s = timing.commanded().seconds().value();
```

### apply_override

```rust
pub fn apply_override(
    file_seconds: f64,
    override_steps: Option<f64>,
    native_period_s: f64,
) -> Resolved<f64>
```

The user's override over an offset that is already in seconds and in the shifter's convention. `resolve_timing` makes this step for each offset; this function is for a caller that already has the offset in seconds.

| Parameter | Meaning |
|---|---|
| `file_seconds` | The file's offset in seconds, shifter's convention. Taken as the file's own value (origin `None`). |
| `override_steps` | The user's override in native steps, or `None`. |
| `native_period_s` | The native sample period in seconds. |

Returns `override_steps x native_period_s` with origin `Overridden` and no sign, or `file_seconds` unchanged with origin `None`. An override of `0` is an override, and a NaN override is used as NaN (the same operations as the reference implementation).

---

## Module time_shift

Source: [time_shift.rs](../../../../rust/processing/src/time_shift.rs)

The time shift of a laser's position series by its offset, and the timestamps it needs.

### The algorithm

Algorithm version 1 reproduces a reference implementation bit for bit. The vectors in [time_shift.json](../../../../testdata/vectors/time_shift.json) pin the results.

A series is **resampled on a time axis moved by its offset**: the sample at `t` takes the value the signal has at `t + offset`.

- Where `t + offset` is inside the axis, the value is **interpolated linearly** between the two enclosing samples, or is the stored sample when it falls exactly on one.
- Where it is not, the value is **extrapolated** with the least-squares line through the first (or last) [`SHIFT_FIT_N`](#shift_fit_n) samples.

```mermaid
flowchart TD
    A["sample at t"] --> B["s = t + offset"]
    B --> C{"s <= first timestamp?"}
    C -->|"yes"| L["left line: a + b * s"]
    C -->|"no"| D{"s >= last timestamp?"}
    D -->|"yes"| R["right line: a + b * s"]
    D -->|"no"| I["linear interpolation"]
```

Rules:

- **The shift is applied after the selection**, on the kept rows, using their timestamps (`origin + native index x native period`). A state filter leaves gaps in the axis; a position whose shifted time falls in a gap is interpolated across it.
- **For X and Y, the shift is applied after the correction**, to the corrected millimetres (`Stage::Corrected` then `Stage::Shifted`).
- **Only positions are shifted.** A commanded position takes the commanded offset, an actual position the actual offset. Power and state are the true laser-on signal and are never shifted.
- The units of the offsets and the period are decided in [`timing_offsets`](#module-timing_offsets), not here.

Known behaviours of version 1, kept to match the reference:

- A sample whose shifted time is **exactly** the first or the last timestamp is extrapolated, not read.
- The axis is treated as uniform when the last timestamp is within `dt x 1e-6` of `first + dt x (n - 1)`. A large absolute time origin (such as 1.7e9 s) quantises the axis so that it is not, and the general path is taken.
- A NaN value spreads to the samples that interpolate from it, and a NaN in the window of a fit makes every extrapolated sample NaN.

Where the reference would index past a slice or hide a mistake, the library refuses with a [`ShiftRefusal`](#shiftrefusal) and the caller decides what that means.

### SHIFT_FIT_N

```rust
pub const SHIFT_FIT_N: usize = 50;
```

The number of boundary samples the extrapolation at each end is fitted to (algorithm version 1). `shift_series` uses it.

### ShiftRefusal

```rust
#[non_exhaustive]
pub enum ShiftRefusal {
    LengthMismatch { timestamps: usize, values: usize },
    TooFewSamples { samples: usize },
    NotAPosition { kind: ChannelKind },
}
```

Why a series is not shifted. Implements `std::error::Error` and `Display`; it is `Clone`, `Send` and `Sync`.

| Variant | When | Reference behaviour it replaces |
|---|---|---|
| `LengthMismatch { timestamps, values }` | The series and its timestamps differ in length. | The reference returns the series unchanged. |
| `TooFewSamples { samples }` | Fewer than the two samples a line needs. | The reference would index past its slice for one sample moved backward, and its use case skips such a laser. |
| `NotAPosition { kind }` | The series is not a commanded or actual position. | — |

### timestamps

```rust
pub fn timestamps(native_index: &NativeIndex, origin_s: f64, native_period_s: f64) -> Vec<f64>
```

The time of each kept row, in seconds: `origin_s + index as f64 * native_period_s`, in that order of operations.

| Parameter | Meaning |
|---|---|
| `native_index` | The native index of each kept row (from a `SelectedColumn` or `LaserRows`; see [Columns and selection](../model/columns-selection.md)). Because the index is the native one, a strided or filtered row keeps its true time. |
| `origin_s` | The time of native sample 0, in seconds. The caller chooses it; V17 lasers start at `0` in the reference implementation. |
| `native_period_s` | The native sample period in seconds. |

Example: `NativeIndex::Strided { step: 3, len: 4 }` with origin `0.0` and period `1e-5` gives `[0.0, 3e-5, 6e-5, 9e-5]`.

### shift_channel

```rust
pub fn shift_channel(
    timestamps: &[f64],
    values: &[f64],
    shift_seconds: f64,
    fit_n: usize,
) -> Result<Vec<f64>, ShiftRefusal>
```

A series moved in time by `shift_seconds`. This is the raw shifter, reproducing the reference implementation to the last bit.

| Parameter | Meaning |
|---|---|
| `timestamps` | The time of each sample, in seconds, ascending. |
| `values` | The series, in any unit; the unit is unchanged. |
| `shift_seconds` | The offset; positive shifts forward (`t' = t + shift`). |
| `fit_n` | The number of boundary samples for the extrapolation lines; clamped to at least 2 and at most the number of samples. |

Behaviour:

1. Different lengths: `Err(LengthMismatch)`.
2. `|shift_seconds| < 1e-15`: the values are returned as they are.
3. **Uniform axis** (step `dt = t[1] - t[0] > 0` and the last timestamp within `dt x 1e-6` of `t[0] + dt x (n - 1)`): the position of each shifted time is found by arithmetic, `j = floor((s - first) / dt)`. A fraction below `1e-12` reads the stored sample; otherwise it interpolates between `j` and `j + 1`. Both end lines are fitted once.
4. **General axis**: each shifted time is found by binary search and interpolated; an interval shorter than `1e-30` takes the left sample. The end lines are fitted when first needed.
5. The least-squares fit `y = a + b x` uses means and sums of squared deviations; one point, or x values that do not vary (denominator below `1e-30`), give a flat line at the mean.

Errors:

- `ShiftRefusal::LengthMismatch` when the lengths differ.
- `ShiftRefusal::TooFewSamples` when a single sample is moved backward (the left fit needs two). A single sample moved forward keeps its value, and an empty series returns an empty vector.

### ShiftedSeries

```rust
pub struct ShiftedSeries { /* private fields */ }

impl ShiftedSeries {
    pub fn stage(&self) -> Stage;
    pub fn kind(&self) -> &ChannelKind;
    pub fn values(&self) -> &[f64];
    pub fn into_values(self) -> Vec<f64>;
    pub fn offset(&self) -> &ResolvedOffset;
}
```

A position series that the time shift was applied to. Derives `Debug`, `Clone`, `PartialEq`. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `stage()` | Always [`Stage::Shifted`](calibration-z-stage.md#stage). |
| `kind()` | Which series this is (`ChannelKind::CommandedPosition { .. }` or `ActualPosition { .. }`). |
| `values()`, `into_values()` | The shifted values, one per timestamp (borrowed, or moved out). |
| `offset()` | The [`ResolvedOffset`](#resolvedoffset) the series was shifted by, with its origin and how the file's own offset was read. |

### shift_series

```rust
pub fn shift_series(
    timing: &TimingResolution,
    kind: &ChannelKind,
    timestamps: &[f64],
    values: &[f64],
) -> Result<ShiftedSeries, ShiftRefusal>
```

One position series of a laser, shifted by the offset that belongs to it.

| Parameter | Meaning |
|---|---|
| `timing` | The laser's resolved timing from [`resolve_timing`](#resolve_timing). |
| `kind` | The series' kind. `CommandedPosition { .. }` takes `timing.commanded()`; `ActualPosition { .. }` takes `timing.actual()`. Any axis is accepted. |
| `timestamps` | The times of the kept rows, from [`timestamps`](#timestamps). |
| `values` | The series at those rows, in the unit it is already in. |

It calls `shift_channel` with `SHIFT_FIT_N`. The checks are in this order:

1. `kind` is not a position: `Err(ShiftRefusal::NotAPosition { kind })` (power, state, sensors, images and others).
2. Fewer than two timestamps: `Err(ShiftRefusal::TooFewSamples { samples })`.
3. Lengths differ: `Err(ShiftRefusal::LengthMismatch { .. })`.

```rust
use build_log::processing::{shift_series, timestamps};
use build_log::{Axis, ChannelKind};

let times = timestamps(&column.native_index, 0.0, timing.native_period().value());
let kind = ChannelKind::CommandedPosition { axis: Axis::Z };
let shifted = shift_series(&timing, &kind, &times, &z_mm)?;
assert_eq!(shifted.values().len(), z_mm.len());
```

---

## See also

- [Processing: Z and time](../../guide/tasks/processing-z-time.md): how to use these functions together.
- [Processing: XY correction](../../guide/tasks/processing-xy-correction.md): the correction of X and Y, which comes before the shift.
- [Processing internals](../../guide/contributors/processing-internals.md): how the stages are designed and verified.
- [Calibration, Z conversion and stages](calibration-z-stage.md): `Resolved` and `Stage`.
- [XY correction](xy-correction.md) and [Position accessors](position-accessors.md): the stages before the shift.
- [Beam and spot size](beam-spot-size.md): `spot_size`, which uses both modules.
- [Parameters and overrides](../model/params-overrides.md): `LaserParameters`, `GalvoProtocol` and `TimingOverride`.
- [Columns and selection](../model/columns-selection.md): `NativeIndex` and the read selection.
- [Channels, units and time](../model/channels-units-time.md): `ChannelKind` and `Axis`.
- [Provenance, quality and extras](../model/provenance-quality-extra.md): `Origin`.
