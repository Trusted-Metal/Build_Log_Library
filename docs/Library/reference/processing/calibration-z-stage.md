# Calibration, Z conversion and stages

This page lists every public item of three modules of `build-log-processing`: the Z calibration of a laser (`calibration`), the conversion of Z from bits to millimetres (`z_conversion`) and the names of the processing stages (`stage`). The correction of X and Y is on [XY correction](xy-correction.md), and the accessors that read a laser's position from a file are on [Position accessors](position-accessors.md).

All items are behind the facade's `processing` feature *(feature `processing`)* and are reached as `build_log::processing::...`. Every item on this page is also re-exported at the crate root, so `build_log::processing::ZConverter` and `build_log::processing::z_conversion::ZConverter` are the same type. The crate works on Model values only and needs no HDF5.

For the task-oriented walk-through, see [Processing: Z and time](../../guide/tasks/processing-z-time.md).

## Contents

- [Module calibration](#module-calibration)
  - [Resolved](#resolved)
  - [StoredWidths](#storedwidths)
  - [ZCalibration](#zcalibration)
  - [resolve_z_calibration](#resolve_z_calibration)
- [Module z_conversion](#module-z_conversion)
  - [MIN_BIT_RESOLUTION and MAX_BIT_RESOLUTION](#min_bit_resolution-and-max_bit_resolution)
  - [ZSeries](#zseries)
  - [ZRefusal](#zrefusal)
  - [ZConverter](#zconverter)
  - [bits_to_mm](#bits_to_mm)
- [Module stage](#module-stage)
  - [Stage](#stage)
- [See also](#see-also)

## How the three modules fit together

```mermaid
flowchart LR
    P["LaserParameters (file)"] --> R["resolve_z_calibration"]
    O["ZCalibrationOverride (user)"] --> R
    R --> C["ZCalibration: values or absent"]
    C --> D{"Caller fills absent values"}
    D --> N["ZConverter::new"]
    N -->|"Ok"| M["to_mm per code: Stage::Physical"]
    N -->|"Err"| F["ZRefusal"]
```

1. `resolve_z_calibration` takes the file's values and the user's overrides. A value that neither gives is **absent**. Nothing is defaulted.
2. The caller decides what an absent value means and passes plain numbers to `ZConverter::new`.
3. `ZConverter::new` checks the numbers and either returns a converter or a `ZRefusal` that says why.
4. The converted values are at `Stage::Physical`.

To read a laser's Z from a file and convert it in one call, use [`convert_z`](position-accessors.md#convert_z). It runs these steps with your `ZAssumptions` for the absent values, and reports each series on its own.

---

## Module calibration

Source: [calibration.rs](../../../../rust/processing/src/calibration.rs)

The Z calibration of a laser, as the file and the user give it. Each value carries its origin. **There are no defaults:** a value that neither the user nor the file gave is absent, and the caller decides what to use instead.

| Value | Order of the sources | When no source has it |
|---|---|---|
| Z field size (mm) | the user's override, then the file | absent |
| Z offset (mm) | the file only (there is no override) | absent |
| bit resolution of the commanded Z | the user's override, then the file | absent |
| bit resolution of the actual Z | the user's override, then the file | absent |

Rules:

- The numbers are read as millimetres and bits **whatever unit the file states**. A stated unit stays in the parameter snapshot as data; the library does not check it.
- Nothing is refused here. The only checks (a value that is not finite, a resolution outside `1..=32`) are made by [`ZConverter::new`](#zconverter).
- Two policies belong to the caller, not to this module: what to use for an absent value, and the **narrower-dataset rule** (convert a series at the width of its stored type when that is smaller than the calibrated resolution). The module supplies the data for the second one: [`StoredWidths`](#storedwidths).

### Resolved

```rust
pub struct Resolved<T> { /* private fields */ }

impl<T: Copy> Resolved<T> {
    pub fn value(&self) -> T;
    pub fn origin(&self) -> Option<&Origin>;
}
```

A resolved value and where it came from. It is used by every processing module (Z calibration, XY correction, timing, beam, spot size).

| Method | Returns |
|---|---|
| `value()` | The value, in the unit that the producing function documents (millimetres, bits, seconds, micrometres and so on). |
| `origin()` | `None` for the file's own value as recorded. `Some(Origin::Overridden)` for the user's override. `Some(Origin::CallerSupplied)` for a value taken from the caller's explicit answers. `Some(Origin::Inferred)` for a derived value (beam). `Some(Origin::Defaulted)` for an X or Y flip that nobody set, which is off ([XY correction](xy-correction.md#xycalibration)). A version's own origin recorded by the reader (for example `Origin::Other(..)` on a V16 bit resolution that holds for every axis) is kept as is. |

- Derives: `Debug`, `Clone`, `PartialEq`.
- Only the library constructs it.
- `Origin` is documented in [Provenance, quality and extras](../model/provenance-quality-extra.md).

### StoredWidths

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StoredWidths {
    pub commanded: Option<u32>,
    pub actual: Option<u32>,
}

impl StoredWidths {
    pub fn new(commanded: Option<u32>, actual: Option<u32>) -> Self;
    pub fn of_channels(channels: &[ChannelDescriptor]) -> Self;
}
```

The stored width, in bits, of each Z dataset of a laser in a layer. Only the library knows it, because it comes from the stored type of the channel. Whether a series is converted at that width is the caller's rule.

| Field | Meaning |
|---|---|
| `commanded` | The width of the commanded Z channel (`ChannelKind::CommandedPosition { axis: Axis::Z }`), or `None` if the laser has none. |
| `actual` | The width of the actual Z channel (`ChannelKind::ActualPosition { axis: Axis::Z }`), or `None`. |

| Function | Purpose |
|---|---|
| `new(commanded, actual)` | Builds the value from two widths. |
| `of_channels(channels)` | Finds the first commanded-Z and the first actual-Z channel among `channels` (for example the channels that `BuildSource::layer_meta` lists for a laser) and takes the width of each one's stored type. |

Width of a stored type:

| `NumericType` | Width |
|---|---|
| `I8`, `U8` | 8 |
| `I16`, `U16` | 16 |
| `I32`, `U32`, `F32` | 32 |
| `I64`, `U64`, `F64` | 64 |
| a non-numeric `ChannelDType` (such as text), or a numeric type the module does not know yet | `None` |

`ChannelDescriptor`, `ChannelKind` and `Axis` are in [Channels, units and time](../model/channels-units-time.md).

### ZCalibration

```rust
pub struct ZCalibration { /* private fields */ }

impl ZCalibration {
    pub fn field_size_mm(&self) -> Option<&Resolved<f64>>;
    pub fn offset_mm(&self) -> Option<&Resolved<f64>>;
    pub fn commanded_resolution(&self) -> Option<&Resolved<i64>>;
    pub fn actual_resolution(&self) -> Option<&Resolved<i64>>;
}
```

The Z calibration of one laser: every value with its origin, or `None` when absent. Nothing is defaulted and nothing is refused. Returned by [`resolve_z_calibration`](#resolve_z_calibration).

| Accessor | Returns |
|---|---|
| `field_size_mm()` | The Z field size in millimetres, or `None` if neither the user nor the file gave one. |
| `offset_mm()` | The Z offset in millimetres, or `None` if the file has none. There is no override of it. |
| `commanded_resolution()` | The calibrated bit resolution of the commanded Z, or `None`. **Not checked:** a value outside `1..=32` (even `0` or a negative number) is returned as it is, and `ZConverter::new` refuses it. |
| `actual_resolution()` | The same for the actual Z. |

Derives: `Debug`, `Clone`, `PartialEq`. Only the library constructs it.

### resolve_z_calibration

```rust
pub fn resolve_z_calibration(
    parameters: Option<&LaserParameters>,
    overrides: &ZCalibrationOverride,
) -> ZCalibration
```

The Z calibration of a laser: the user's overrides over the file's values.

| Parameter | Meaning |
|---|---|
| `parameters` | The laser's parameter snapshot (`LaserMeta::parameters`), or `None` for a laser with no snapshot. |
| `overrides` | The user's overrides. `ZCalibrationOverride` has `field_size_z_mm`, `commanded_bit_resolution_z` and `actual_bit_resolution_z`; see [Parameters and overrides](../model/params-overrides.md). |

Where each value is read in the snapshot, and the origin key looked up for the file's value:

| Value | Snapshot field | Override field |
|---|---|---|
| field size | `scanner.field_size_z` (the `value` of the `Quantity`) | `field_size_z_mm` |
| offset | `scanner.offset_z` (the `value` of the `Quantity`) | none |
| commanded resolution | `galvo_z.commanded_bit_resolution` | `commanded_bit_resolution_z` |
| actual resolution | `galvo_z.actual_bit_resolution` | `actual_bit_resolution_z` |

Returns a [`ZCalibration`](#zcalibration). An override wins even where the file has no value. The override's origin is `Origin::Overridden`; the file's value has the origin the reader recorded under the snapshot field name, or `None`.

Errors: none. This function never fails.

```rust
use build_log::processing::resolve_z_calibration;
use build_log::ZCalibrationOverride;

let overrides = ZCalibrationOverride::new().with_field_size_z_mm(100.0);
let calibration = resolve_z_calibration(laser.parameters.as_ref(), &overrides);
// the caller decides what an absent value means
let field_mm = calibration.field_size_mm().map(|v| v.value()).unwrap_or(400.0);
```

---

## Module z_conversion

Source: [z_conversion.rs](../../../../rust/processing/src/z_conversion.rs)

The linear conversion of a laser's Z from bits to millimetres, and the reasons a conversion is refused.

**The formula:**

```text
mm = code x field_size / (2^resolution - 1) - offset
```

- The largest code of a resolution is `2^resolution - 1` (not `2^(resolution - 1)`).
- The offset is subtracted **after** the scaling.
- A negative code is converted as it is (no clamp).
- A signed zero is kept (a zero field size with a negative code gives `-0.0`).
- The operations are in this exact order, so the result reproduces a reference implementation bit for bit. The vectors in [z_conversion.json](../../../../testdata/vectors/z_conversion.json) pin it, including the order of the operations.

A Z field size of zero or less is **not refused**: zero gives zero millimetres for every code, and a negative size mirrors the result. This reproduces the reference behaviour and is a known quirk.

The library reports each series on its own; the caller decides what a refused series means for the laser. A caller that wants to drop the whole laser when either series is refused builds the commanded converter first, then the actual one, and takes the first refusal.

**Only Z is converted here.** X and Y are refused by [`bits_to_mm`](#bits_to_mm) with `ZRefusal::AxisNotBuilt`. X and Y are converted inside the correction instead, after the rotation and the scaling to the common resolution, by [`XyCorrection`](xy-correction.md#xycorrection), which calls the same arithmetic.

**The arithmetic is the corrector's**, called directly (`tmscanfieldcorrector::bits::bits_to_mm`; see [The vendored corrector](xy-correction.md#the-vendored-corrector)). The library holds no copy of the formula. What stays here is the library's own: the typed refusals, the check of the resolution's range, and the builders. The vectors pin the result, so a change in the corrector that moved a bit would be seen.

### MIN_BIT_RESOLUTION and MAX_BIT_RESOLUTION

```rust
pub const MIN_BIT_RESOLUTION: i64 = 1;
pub const MAX_BIT_RESOLUTION: i64 = 32;
```

The smallest and the largest bit resolution that converts. A resolution outside `1..=32` is refused with [`ZRefusal::ResolutionOutOfRange`](#zrefusal). The XY correction uses the same range for the resolutions of X and Y ([`CalibrationProblem::ResolutionOutOfRange`](xy-correction.md#calibrationproblem)).

### ZSeries

```rust
#[non_exhaustive]
pub enum ZSeries {
    Commanded,
    Actual,
}
```

Which of a laser's two Z series.

| Variant | Meaning | Name in refusal messages |
|---|---|---|
| `Commanded` | Where the scanner was told to be. | `commanded Z` |
| `Actual` | Where the scanner was, as measured. | `actual Z` |

Derives: `Debug`, `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash`. Non-exhaustive: match it with a wildcard arm.

### ZRefusal

```rust
#[non_exhaustive]
pub enum ZRefusal {
    NotFinite { name: &'static str, value: f64 },
    ResolutionOutOfRange { name: &'static str, resolution: i64 },
    AxisNotBuilt { axis: Axis },
}
```

Why a conversion is refused. Implements `std::error::Error` and `Display`; it is `Clone`, `Send` and `Sync`.

| Variant | When | `name` | `Display` text |
|---|---|---|---|
| `NotFinite` | The field size or the offset is NaN or infinite. | `"field_size_z"` or `"offset_z"` | `field_size_z must be finite, got NaN` |
| `ResolutionOutOfRange` | The bit resolution of a series is outside `1..=32`. | `"commanded Z"`, `"actual Z"` (from `ZConverter::new`) or `"Z"` (from `bits_to_mm`) | `actual Z bit resolution -4 is outside 1..=32` |
| `AxisNotBuilt` | The axis is X or Y; only Z is converted by this module. Use the [XY correction](xy-correction.md) for X and Y. | (none; `axis` holds the axis) | `the conversion of X is not built yet: only Z is (...)` |

### ZConverter

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZConverter { /* private fields */ }

impl ZConverter {
    pub fn new(
        series: ZSeries,
        field_size_mm: f64,
        offset_mm: f64,
        resolution: i64,
    ) -> Result<ZConverter, ZRefusal>;
    pub fn to_mm(&self, code: f64) -> f64;
    pub fn resolution(&self) -> u32;
}
```

A checked conversion of one Z series. Because the numbers were checked when it was built, converting a code cannot fail.

**`ZConverter::new`** builds the converter from explicit numbers that the caller gives. The library applies no default.

| Parameter | Unit and convention |
|---|---|
| `series` | Which series; it only names the series in a refusal. |
| `field_size_mm` | The Z field size in millimetres. Must be finite; zero or negative is accepted. |
| `offset_mm` | The Z offset in millimetres, subtracted after the scaling. Must be finite. |
| `resolution` | The bit resolution of this series. Must be in `1..=32`. |

The checks run in this order, and the first failure is returned:

1. `field_size_mm` is finite, else `ZRefusal::NotFinite { name: "field_size_z", .. }`.
2. `offset_mm` is finite, else `ZRefusal::NotFinite { name: "offset_z", .. }`.
3. `resolution` is in `MIN_BIT_RESOLUTION..=MAX_BIT_RESOLUTION`, else `ZRefusal::ResolutionOutOfRange` with the series name.

A refusal of one series does not affect the other: build one converter per series. [`convert_z`](position-accessors.md#convert_z) and `spot_size` build both, the commanded one first, and report the first refusal.

**`to_mm(code)`** returns the millimetres of one code with the formula above. **`resolution()`** returns the bit resolution the series converts at, in `1..=32`. The largest resolution, 32, converts without overflow (`to_mm(4_294_967_295.0)` with a 400 mm field is exactly `400.0`).

```rust
use build_log::processing::{ZConverter, ZSeries};

let commanded = ZConverter::new(ZSeries::Commanded, 76.5, -1.0, 20)?;
assert_eq!(commanded.to_mm(0.0), 1.0);                 // 0 - (-1.0)
assert_eq!(commanded.to_mm(1_048_575.0), 76.5 + 1.0);  // largest 20-bit code
```

### bits_to_mm

```rust
pub fn bits_to_mm(
    axis: Axis,
    code: f64,
    field_size_mm: f64,
    resolution: u32,
    offset_mm: f64,
) -> Result<f64, ZRefusal>
```

The millimetres of one code of `axis`, with the same formula as `ZConverter::to_mm`. It takes the axis so that X and Y can be added without changing the signature. Today X and Y are refused; to convert them, use the [XY correction](xy-correction.md) (`XyCorrection`, or [`correct_xy`](position-accessors.md#correct_xy) from a file).

| Parameter | Meaning |
|---|---|
| `axis` | Only `Axis::Z` converts. |
| `code` | The stored code. |
| `field_size_mm` | The field size in millimetres. Not checked. |
| `resolution` | The bit resolution, which must be in `1..=32`. |
| `offset_mm` | The offset in millimetres. Not checked. |

Errors:

- `ZRefusal::AxisNotBuilt { axis }` for X or Y (see the [XY correction](xy-correction.md)).
- `ZRefusal::ResolutionOutOfRange { name: "Z", .. }` for a resolution outside `1..=32` (including `0`, `33` and `u32::MAX`; no shift overflows).

Nothing else is refused: a field size of zero or less, or one that is not finite, converts as the formula says. Use a `ZConverter` to have those refused.

---

## Module stage

Source: [stage.rs](../../../../rust/processing/src/stage.rs)

The names of the stages that a laser's data goes through, so that a result can say which stage it reached.

### Stage

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Stage {
    Raw,
    Physical,
    Corrected,
    Shifted,
}

impl Stage {
    pub fn name(self) -> &'static str;
}
```

A stage that a laser's data has been through. The variants are in pipeline order (`Raw < Physical < Corrected < Shifted`), and a result names the last stage that was applied.

| Variant | `name()` | Meaning |
|---|---|---|
| `Raw` | `"raw"` | As stored in the file, after the read selection. |
| `Physical` | `"physical"` | In physical units: Z codes converted to millimetres by [`z_conversion`](#module-z_conversion). Only Z has this stage. |
| `Corrected` | `"corrected"` | X and Y corrected and converted to millimetres by the [XY correction](xy-correction.md#module-xy_correction) (Identity or BitsGrid). **X and Y only:** Z has no correction grid. **It comes before the time shift**, as in the reference implementation, which corrects the codes at load and shifts the corrected millimetres. |
| `Shifted` | `"shifted"` | Moved in time by the scanner card's timing offsets ([time_shift](timing-time-shift.md#module-time_shift)). |

The paths of the axes:

```mermaid
flowchart LR
    R["Raw"] -->|"X, Y: XyCorrection"| C["Corrected"]
    R -->|"Z: ZConverter"| P["Physical"]
    C --> S["Shifted"]
    P --> S
```

`name()` returns the name used in documents and messages. The enum is non-exhaustive: new stages may be added, so match it with a wildcard arm.

Results that report a stage:

| Result | `stage()` |
|---|---|
| `CorrectedXy::stage()`, `CorrectedLaser::stage()` | always `Corrected` ([XY correction](xy-correction.md#correctedxy), [Position accessors](position-accessors.md#correctedlaser)) |
| `ConvertedZ::stage()` | always `Physical` ([Position accessors](position-accessors.md#convertedz)) |
| `ShiftedSeries::stage()` | always `Shifted` |
| `LaserSpotSize::stage()` | `Shifted` or `Physical` |

---

## See also

- [Processing: Z and time](../../guide/tasks/processing-z-time.md): how to use these functions together.
- [Processing: XY correction](../../guide/tasks/processing-xy-correction.md): the correction of X and Y, and a laser's whole position.
- [Processing internals](../../guide/contributors/processing-internals.md): how the stages are designed and verified.
- [XY correction](xy-correction.md), [Position accessors](position-accessors.md), [Timing offsets and time shift](timing-time-shift.md) and [Beam and spot size](beam-spot-size.md): the other processing reference pages.
- [Parameters and overrides](../model/params-overrides.md): `LaserParameters` and `ZCalibrationOverride`.
- [Provenance, quality and extras](../model/provenance-quality-extra.md): `Origin`.
- [Channels, units and time](../model/channels-units-time.md): `ChannelDescriptor`, `ChannelKind`, `Axis` and `Quantity`.
