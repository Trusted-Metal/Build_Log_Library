# XY correction

This page lists every public item of three modules of `build-log-processing`: the inputs of the correction of X and Y (`correction_inputs`), the correction grid of a BitsGrid (`bits_grid`) and the correction itself (`xy_correction`). It also describes the vendored corrector that does the arithmetic, and the vectors that pin the results.

All items are behind the facade's `processing` feature *(feature `processing`)* and are reached as `build_log::processing::...`. Every item on this page is also re-exported at the crate root, so `build_log::processing::XyCorrection` and `build_log::processing::xy_correction::XyCorrection` are the same type. The crate works on Model values only and needs no HDF5.

The accessors that read a laser from a file and correct it in one call (`correct_xy`, `convert_z`, `laser_position`) are on [Position accessors](position-accessors.md). For the task-oriented walk-through, see [Processing: XY correction](../../guide/tasks/processing-xy-correction.md).

## Contents

- [How the three modules fit together](#how-the-three-modules-fit-together)
- [Module correction_inputs](#module-correction_inputs)
  - [CorrectionKind](#correctionkind)
  - [PositionStream](#positionstream)
  - [PositionStreams](#positionstreams)
  - [CorrectionAssumptions](#correctionassumptions)
  - [CorrectionRequest](#correctionrequest)
  - [StoredXyWidths](#storedxywidths)
  - [XyCalibration](#xycalibration)
  - [resolve_xy_calibration](#resolve_xy_calibration)
  - [CalibrationProblem](#calibrationproblem)
  - [CorrectionUnavailable](#correctionunavailable)
  - [CorrectionFinding](#correctionfinding)
  - [SeriesDepth](#seriesdepth)
  - [AxisInputs](#axisinputs)
  - [CorrectionInputs](#correctioninputs)
  - [resolve_correction_inputs](#resolve_correction_inputs)
- [Module bits_grid](#module-bits_grid)
  - [GridAxes](#gridaxes)
  - [GridDomain](#griddomain)
  - [GridValueDomain](#gridvaluedomain)
  - [GridBounds](#gridbounds)
  - [GridBoundsOverride](#gridboundsoverride)
  - [GridAssumptions](#gridassumptions)
  - [GridUnusable](#gridunusable)
  - [GridFacts](#gridfacts)
  - [grid_facts](#grid_facts)
  - [BitsGridLookup](#bitsgridlookup)
- [Module xy_correction](#module-xy_correction)
  - [XyRefusal](#xyrefusal)
  - [CorrectedXy](#correctedxy)
  - [XyCorrection](#xycorrection)
- [The vendored corrector](#the-vendored-corrector)
- [Verification vectors](#verification-vectors)
- [See also](#see-also)

## How the three modules fit together

```mermaid
flowchart LR
    P["LaserParameters (file)"] --> R["resolve_correction_inputs"]
    O["CorrectionOverride (user)"] --> R
    W["StoredXyWidths (channels)"] --> R
    A["CorrectionAssumptions (caller)"] --> R
    R -->|"Ok"| I["CorrectionInputs"]
    R -->|"Err"| U["CorrectionUnavailable"]
    I --> K{"kind"}
    K -->|"Identity"| N["XyCorrection::new"]
    K -->|"BitsGrid"| G["XyCorrection::with_grid"]
    L["BitsGridLookup::read (GridAssumptions)"] --> G
    N --> C["correct / correct_in_place, one stream at a time"]
    G --> C
    C --> X["CorrectedXy: Stage::Corrected"]
```

1. `resolve_correction_inputs` takes the file's values, the user's overrides, the stored widths and the caller's assumptions. It checks what the chosen kind needs and returns `CorrectionInputs` or a `CorrectionUnavailable`.
2. For Identity, `XyCorrection::new` builds the correction. For BitsGrid, the caller first builds a `BitsGridLookup` from the laser's grid and passes it to `XyCorrection::with_grid`.
3. `XyCorrection::correct` turns one stream's X and Y codes into millimetres. Call it once per stream.
4. The result is at `Stage::Corrected`: corrected, and not shifted in time. The time shift comes after (see [Timing offsets and time shift](timing-time-shift.md)).

**The library never applies another kind than the one asked for.** A kind it does not serve, or a BitsGrid whose grid cannot be used, is a typed reason. What the caller does then (run its own path, fall back to Identity, drop the laser) is the caller's decision.

---

## Module correction_inputs

Source: [correction_inputs.rs](../../../../rust/processing/src/correction_inputs.rs)

The inputs of the correction of X and Y for one laser: the request, the numbers that the file and the user give with the origin of each, and the typed reasons a laser cannot be corrected. **This module does not call the corrector.**

### The values and where they come from

| Value | Order of the sources | Identity | BitsGrid |
|---|---|---|---|
| Field size of X and of Y (mm) | the user's override, then the file | needed | not used; refused if present and not finite |
| Offset of X and of Y (mm) | the user's override, then the file | needed | needed |
| Rotation (degrees) | the user's override, then the file | needed | not used; refused if present and not finite |
| Bit resolution of the commanded and of the actual X and Y | the user's override, then the file | needed | needed |
| Flip of X and of Y | the user's override only; the file has none | off unless set | off unless set |

Rules:

- **A value that neither the user nor the file gives is absent.** A kind that needs it is refused with `CorrectionUnavailable::BadCalibration(CalibrationProblem::Missing { .. })`. There is no silent default.
- **A flip that is not set is off**, with the origin `Origin::Defaulted`. The files carry no flip attribute. A flip that the user set (to `true` or to `false`) has the origin `Origin::Overridden`.
- **An override wins even where the file has no value.** Its origin is `Origin::Overridden`. The file's value has the origin the reader recorded under the snapshot field name, or `None`.
- **The checks are in the reference order:** the field sizes, the offsets, the rotation, then the bit resolutions. The first failure is returned. A number that is present must be finite whatever the kind. A field size of zero is not refused.
- **A bit resolution must be in `1..=32`** ([`MIN_BIT_RESOLUTION..=MAX_BIT_RESOLUTION`](calibration-z-stage.md#min_bit_resolution-and-max_bit_resolution)).

### The narrower-dataset rule and the common resolution

- **Narrower dataset.** A series is converted at the width of its stored type when that is narrower than its calibrated resolution (a 16-bit dataset under a 20-bit calibration converts at 16). The result says so with `CorrectionFinding::NarrowerDataset`. Unlike Z, this rule is always applied; there is no switch for it.
- **Common resolution.** Each axis has a common resolution: the larger of its two streams' working resolutions. Both streams are scaled up to it before the conversion.

### The mirror rule: a stream that is not given

A caller may give codes for one stream only ([`PositionStreams`](#positionstreams)). Then:

- The stream that is not given takes the resolution of the stream that is given, on each axis. So the common resolution is the given stream's own, and a 16-bit commanded stream read alone is not scaled up to a 20-bit actual calibration.
- The result says so with `CorrectionFinding::AbsentStreamMirrored`.
- **A stream that is not given is not checked.** Its calibrated resolution may be missing or out of range and nothing is refused for it.

### CorrectionKind

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CorrectionKind {
    Identity,
    BitsGrid,
    Grid,
    Geometric,
}

impl CorrectionKind {
    pub fn name(self) -> &'static str;
    pub fn is_supported(self) -> bool;
}
```

The kind of correction a caller asks for: the four kinds of the reference pipeline. **This version serves Identity and BitsGrid.**

| Variant | `name()` | Served | Meaning |
|---|---|---|---|
| `Identity` | `"identity"` | yes | No distortion correction: rotation, codes to millimetres, offset and flips. |
| `BitsGrid` | `"bits grid"` | yes | A grid in the bits domain: the codes are looked up in the grid, the offset is added after, and the result is flipped. |
| `Grid` | `"grid"` | no: `CorrectionUnavailable::NotSupported` | A grid in the millimetre domain, applied after the conversion of the codes. |
| `Geometric` | `"geometric"` | no: `CorrectionUnavailable::NotSupported` | The analytic model of the scanner. |

`is_supported()` is `true` for `Identity` and `BitsGrid`. A request for an unsupported kind is never answered with another kind. Non-exhaustive: match it with a wildcard arm.

### PositionStream

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PositionStream {
    Commanded,
    Actual,
}
```

One of a laser's two position streams: `Commanded` is where the scanner was told to be, `Actual` where it was, as measured. **Closed** (not `non_exhaustive`).

### PositionStreams

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PositionStreams { /* private fields */ }

impl PositionStreams {
    pub fn new(commanded: bool, actual: bool) -> Self;
    pub fn both() -> Self;
    pub fn has(&self, stream: PositionStream) -> bool;
}
```

Which of the two position streams the caller has codes for, or asks for. At least one is needed to correct anything.

| Function | Purpose |
|---|---|
| `new(commanded, actual)` | Says which streams are given. |
| `both()` | Both streams: the default of every request. |
| `has(stream)` | Whether the stream is given. |

The same type selects the Z series in a [`ZRequest`](position-accessors.md#zrequest) and the streams of a [`PositionRequest`](position-accessors.md#positionrequest).

### CorrectionAssumptions

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CorrectionAssumptions { /* private fields */ }

impl CorrectionAssumptions {
    pub fn new(kind: CorrectionKind) -> Self;
    pub fn with_grid(self, grid: GridAssumptions) -> Self;
    pub fn grid(&self) -> Option<&GridAssumptions>;
    pub fn with_streams(self, streams: PositionStreams) -> Self;
    pub fn kind(&self) -> CorrectionKind;
    pub fn streams(&self) -> PositionStreams;
}
```

What the caller decides for a correction: **the kind it wants**, which streams it gives codes for, and, for a grid, what no file states about the grid. There is no request without the kind.

| Method | Purpose | Default |
|---|---|---|
| `new(kind)` | The kind of correction. | both streams, no grid assumptions |
| `with_grid(grid)` | What the caller assumes about the grid ([`GridAssumptions`](#gridassumptions)). **A BitsGrid needs it**; without it the BitsGrid is `CorrectionUnavailable::Grid(GridUnusable::NotGiven)`. Other kinds ignore it. | none |
| `with_streams(streams)` | The streams the caller gives codes for. | `PositionStreams::both()` |
| `kind()`, `streams()`, `grid()` | Read the values back. | |

### CorrectionRequest

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CorrectionRequest { /* private fields */ }

impl CorrectionRequest {
    pub fn new(layer: LayerId, laser: LaserKey, assumptions: CorrectionAssumptions) -> Self;
    pub fn with_selection(self, selection: ReadSelection) -> Self;
    pub fn with_override(self, overrides: CorrectionOverride) -> Self;
    pub fn layer(&self) -> LayerId;
    pub fn laser(&self) -> &LaserKey;
    pub fn selection(&self) -> &ReadSelection;
    pub fn overrides(&self) -> &CorrectionOverride;
    pub fn assumptions(&self) -> &CorrectionAssumptions;
}
```

The correction of X and Y of one laser in one layer, asked for. It is immutable, compares and hashes, so it can key a cache. It is the input of [`correct_xy`](position-accessors.md#correct_xy).

| Method | Purpose | Default |
|---|---|---|
| `new(layer, laser, assumptions)` | The caller's assumptions are required. | every row, no overrides |
| `with_selection(selection)` | The rows to correct: a stride and which rows of the laser's state to keep. | `ReadSelection::new()` |
| `with_override(overrides)` | The user's [`CorrectionOverride`](../model/params-overrides.md#correctionoverride), **as the user set it**. | `CorrectionOverride::new()` |

`LayerId` and `LaserKey` are in [Identity, metadata and context](../model/identity-meta-context.md); `ReadSelection` in [Columns and selection](../model/columns-selection.md#readselection).

### StoredXyWidths

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StoredXyWidths { /* private fields */ }

impl StoredXyWidths {
    pub fn new(
        commanded_x: Option<u32>,
        commanded_y: Option<u32>,
        actual_x: Option<u32>,
        actual_y: Option<u32>,
    ) -> Self;
    pub fn of_channels(channels: &[ChannelDescriptor]) -> Self;
    pub fn width(&self, stream: PositionStream, axis: Axis) -> Option<u32>;
}
```

The stored width, in bits, of each X and Y position dataset of a laser in a layer. Only the library knows it, because it comes from the stored type of the channel. It feeds the narrower-dataset rule.

| Function | Purpose |
|---|---|
| `new(..)` | Builds the value from four widths. |
| `of_channels(channels)` | Finds the first commanded and actual X and Y channels among `channels` (for example a laser's channels from `BuildSource::layer_meta`) and takes the width of each one's stored type. The widths are those of [`StoredWidths`](calibration-z-stage.md#storedwidths). |
| `width(stream, axis)` | The width of one series, or `None` if the laser has no such channel. `None` for `Axis::Z`. |

### XyCalibration

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct XyCalibration { /* private fields */ }

impl XyCalibration {
    pub fn field_size_mm(&self, axis: Axis) -> Option<&Resolved<f64>>;
    pub fn offset_mm(&self, axis: Axis) -> Option<&Resolved<f64>>;
    pub fn rotation_deg(&self) -> Option<&Resolved<f64>>;
    pub fn resolution(&self, stream: PositionStream, axis: Axis) -> Option<&Resolved<i64>>;
    pub fn flip(&self, axis: Axis) -> Option<&Resolved<bool>>;
}
```

The scanner of a laser as the file and the user give it for X and Y: every value with its origin, or absent. **Nothing is defaulted and nothing is refused here**, except that a flip nobody set is off. Returned by [`resolve_xy_calibration`](#resolve_xy_calibration). Only the library constructs it.

| Accessor | Returns |
|---|---|
| `field_size_mm(axis)` | The field size of X or Y in millimetres, or `None`. `None` for Z. |
| `offset_mm(axis)` | The scanner offset of X or Y in millimetres, or `None`. |
| `rotation_deg()` | The rotation of the scanner in degrees, or `None`. |
| `resolution(stream, axis)` | The calibrated bit resolution of a series, or `None`. **Not checked:** an out-of-range value is returned as it is. |
| `flip(axis)` | `Some` for X and Y, always: the user's value with origin `Overridden`, else `false` with origin `Defaulted`. `None` for Z. |

[`Resolved`](calibration-z-stage.md#resolved) is the value-and-origin type that every processing module uses.

### resolve_xy_calibration

```rust
pub fn resolve_xy_calibration(
    parameters: Option<&LaserParameters>,
    overrides: &CorrectionOverride,
) -> XyCalibration
```

The scanner's X and Y: the user's overrides over the file's values. `parameters` is the laser's snapshot, or `None` for a laser with none. A value that neither gives is absent. Nothing is refused.

| Value | Snapshot field | Override field |
|---|---|---|
| field size X, Y | `scanner.field_size_x`, `scanner.field_size_y` (the `value` of the `Quantity`) | `field_size_x_mm`, `field_size_y_mm` |
| offset X, Y | `scanner.offset_x`, `scanner.offset_y` | `offset_x_mm`, `offset_y_mm` |
| rotation | `scanner.rotation` | `rotation_deg` |
| commanded resolution X, Y | `galvo_x.commanded_bit_resolution`, `galvo_y.commanded_bit_resolution` | `commanded_bit_resolution_x`, `commanded_bit_resolution_y` |
| actual resolution X, Y | `galvo_x.actual_bit_resolution`, `galvo_y.actual_bit_resolution` | `actual_bit_resolution_x`, `actual_bit_resolution_y` |
| flip X, Y | none | `flip_x`, `flip_y` |

The numbers are read as millimetres and degrees **whatever unit the file states**, as for Z. An offset is passed as the file records it: a V16 file's offsets have the opposite sign to V17's, and they are reported as recorded, not corrected.

Errors: none. This function never fails.

### CalibrationProblem

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CalibrationProblem {
    Missing { name: &'static str },
    NotFinite { name: &'static str, value: f64 },
    ResolutionOutOfRange { name: &'static str, resolution: i64 },
}
```

What is wrong with the numbers a correction needs. `name` is the name in the parameter snapshot (`"scanner.field_size_x"`, `"scanner.offset_y"`, `"scanner.rotation"`, `"galvo_x.commanded_bit_resolution"` and so on). Implements `Display`.

| Variant | When | `Display` text |
|---|---|---|
| `Missing { name }` | The kind needs a value and neither the user nor the file gives it. | `scanner.rotation is needed and neither the user nor the file gives it` |
| `NotFinite { name, value }` | A value is NaN or infinite. | `scanner.offset_x must be finite, got NaN` |
| `ResolutionOutOfRange { name, resolution }` | A bit resolution is outside `1..=32`. | `galvo_y.actual_bit_resolution 40 is outside 1..=32` |

### CorrectionUnavailable

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CorrectionUnavailable {
    NotSupported(CorrectionKind),
    BadCalibration(CalibrationProblem),
    NoPositionStream,
    Grid(GridUnusable),
    LaserNotInLayer,
    FilterNeedsState,
    NoPositionRows,
}
```

Why a laser cannot be corrected. **It is never a panic and never a silent fallback to an uncorrected result.** Implements `std::error::Error` and `Display`.

| Variant | When | Returned by |
|---|---|---|
| `NotSupported(kind)` | The library does not serve the kind (`Grid`, `Geometric`), or a lookup was given to a kind other than BitsGrid. | `resolve_correction_inputs`, `XyCorrection::new`, `XyCorrection::with_grid`, `correct_xy` |
| `BadCalibration(problem)` | A number the kind needs is missing or unusable ([`CalibrationProblem`](#calibrationproblem)). | `resolve_correction_inputs`, `XyCorrection::new`, `correct_xy` |
| `NoPositionStream` | The caller gives codes for neither stream. | `resolve_correction_inputs`, `correct_xy` |
| `Grid(reason)` | A BitsGrid cannot be made because its grid cannot be used ([`GridUnusable`](#gridunusable)). The caller decides what this means; the reference implementation runs Identity instead and says so. | `XyCorrection::new` (with `NotGiven`), `correct_xy` |
| `LaserNotInLayer` | The laser is not recorded in the layer. | `correct_xy` |
| `FilterNeedsState` | The selection keeps only laser-on or laser-off rows, and the laser has no state channel in the layer. | `correct_xy` |
| `NoPositionRows` | No stream that was asked for has both its X and its Y rows after the selection. | `correct_xy` |

`Display` texts, in order: `the grid correction is not supported by the library`, `the calibration cannot be used: <problem>`, `no position stream is given, so there is nothing to correct`, `the bits grid cannot be made: <reason>`, `the laser is not recorded in the layer`, `the selection keeps laser-on or laser-off rows and the laser has no state channel in the layer`, `none of the streams asked for has its X and Y rows after the selection`.

Non-exhaustive: new reasons may be added, so match it with a wildcard arm.

### CorrectionFinding

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CorrectionFinding {
    NarrowerDataset {
        stream: PositionStream,
        axis: Axis,
        stored: u32,
        calibrated: i64,
    },
    AbsentStreamMirrored { absent: PositionStream },
}
```

Something the caller should know about how the inputs were worked out. Not a refusal.

| Variant | Meaning |
|---|---|
| `NarrowerDataset { stream, axis, stored, calibrated }` | The series is converted at its stored width `stored`, which is narrower than the calibrated resolution `calibrated`. |
| `AbsentStreamMirrored { absent }` | The caller gives no codes for `absent`, so that stream took the other stream's resolution on each axis (the mirror rule). |

### SeriesDepth

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesDepth { /* private fields */ }

impl SeriesDepth {
    pub fn calibrated(&self) -> &Resolved<i64>;
    pub fn mirrored(&self) -> bool;
    pub fn stored(&self) -> Option<u32>;
    pub fn effective(&self) -> u32;
}
```

The resolution of one position series. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `calibrated()` | The calibrated bit resolution, with its origin. For a stream that is not given, it is the other stream's. |
| `mirrored()` | Whether the caller gives no codes for this stream, so its resolution is the other stream's. |
| `stored()` | The width of the stored type, if the laser has the channel. |
| `effective()` | The resolution the series is converted at: the calibrated one, or the stored width when that is narrower. |

### AxisInputs

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct AxisInputs { /* private fields */ }

impl AxisInputs {
    pub fn field_size_mm(&self) -> Option<&Resolved<f64>>;
    pub fn offset_mm(&self) -> &Resolved<f64>;
    pub fn depth(&self, stream: PositionStream) -> &SeriesDepth;
    pub fn common_target(&self) -> u32;
}
```

What one axis needs. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `field_size_mm()` | The field size in millimetres. Always present for Identity; for BitsGrid only if the user or the file gives one (BitsGrid ignores it). |
| `offset_mm()` | The scanner offset in millimetres. Always present. |
| `depth(stream)` | The [`SeriesDepth`](#seriesdepth) of a stream. |
| `common_target()` | The common resolution of the axis: the larger of the two streams' effective resolutions. |

### CorrectionInputs

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectionInputs { /* private fields */ }

impl CorrectionInputs {
    pub fn kind(&self) -> CorrectionKind;
    pub fn axis(&self, axis: Axis) -> Option<&AxisInputs>;
    pub fn rotation_deg(&self) -> Option<&Resolved<f64>>;
    pub fn flip(&self, axis: Axis) -> Option<&Resolved<bool>>;
    pub fn findings(&self) -> &[CorrectionFinding];
}
```

The inputs of the correction of one laser, resolved and checked for the kind that was asked for. Returned by [`resolve_correction_inputs`](#resolve_correction_inputs) and kept by every [`XyCorrection`](#xycorrection), so a result can always say what it was made from. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `kind()` | The kind these inputs were checked for. |
| `axis(axis)` | The [`AxisInputs`](#axisinputs) of X or Y; `None` for Z. |
| `rotation_deg()` | The rotation in degrees. Always present for Identity; for BitsGrid only if given. |
| `flip(axis)` | Whether X or Y is mirrored, with its origin; `None` for Z. |
| `findings()` | The [`CorrectionFinding`](#correctionfinding)s. |

### resolve_correction_inputs

```rust
pub fn resolve_correction_inputs(
    parameters: Option<&LaserParameters>,
    widths: &StoredXyWidths,
    overrides: &CorrectionOverride,
    assumptions: &CorrectionAssumptions,
) -> Result<CorrectionInputs, CorrectionUnavailable>
```

The inputs of the correction of one laser for the kind the caller asked for. **No call to the corrector, and no grid read.**

| Parameter | Meaning |
|---|---|
| `parameters` | The laser's snapshot, or `None` for a laser with none. |
| `widths` | The stored width of its position datasets in the layer ([`StoredXyWidths::of_channels`](#storedxywidths)). |
| `overrides` | The user's [`CorrectionOverride`](../model/params-overrides.md#correctionoverride). |
| `assumptions` | The kind and the streams. The grid assumptions are not used here. |

The checks run in this order, and the first failure is returned:

1. The kind is served, else `NotSupported(kind)`.
2. At least one stream is given, else `NoPositionStream`.
3. Field size X, then Y: needed for Identity (`Missing`); refused if present and not finite (`NotFinite`).
4. Offset X, then Y: needed for both kinds.
5. Rotation: needed for Identity; refused if present and not finite.
6. The bit resolutions of the given streams: commanded X, commanded Y, actual X, actual Y. Each must be present and in `1..=32`. The narrower-dataset rule is applied.
7. The mirror rule for a stream that is not given, then the common resolution of each axis.

```rust
use build_log::{Axis, CorrectionOverride, Origin};
use build_log::processing::{
    resolve_correction_inputs, CorrectionAssumptions, CorrectionKind, StoredXyWidths,
};

let widths = StoredXyWidths::of_channels(&found.channels);
let overrides = CorrectionOverride::new().with_field_size_x_mm(500.0).with_flip_x(true);
let inputs = resolve_correction_inputs(
    parameters,
    &widths,
    &overrides,
    &CorrectionAssumptions::new(CorrectionKind::Identity),
)?;
let field = inputs.axis(Axis::X).expect("X").field_size_mm().expect("Identity has it");
assert_eq!((field.value(), field.origin()), (500.0, Some(&Origin::Overridden)));
```

---

## Module bits_grid

Source: [bits_grid.rs](../../../../rust/processing/src/bits_grid.rs)

The correction grid of a BitsGrid. **The grid is read from the file as it is recorded, made usable the way the reference reader makes it, and looked up bilinearly.** The trimming of the grid and the bilinear interpolation are the corrector's, called directly.

**What no file states about a grid is answered by the caller.** The grid's descriptor says [`GridInterpretation::Unrecorded`](../model/events-images-grids.md#gridinterpretation). So the caller gives [`GridAssumptions`](#gridassumptions): whether the values are bits or millimetres, which grid holds the lookup, which way its axes run, how many bits its codes cover, and the user's bounds. There are no defaults; each assumption is a final answer.

### The rules

The rules are applied in this order. The library reproduces the reference operation for operation, because the order decides the last bit.

| Step | Rule |
|---|---|
| 0. Bits or millimetres | With [`GridValueDomain::GuessLikeVision`](#gridvaluedomain), the grid is in the bits domain if the largest finite absolute value of the **forward** grid is greater than **four times the larger of the two field sizes** the caller gives. Otherwise it is in millimetres, which this version does not serve: [`GridUnusable::NotInBitsDomain`](#gridunusable). With `GridValueDomain::Bits` no guess is made. |
| 1. The lookup grid | The grid whose role is `assumptions.lookup()` (the inverse grid in the reference files). With the guess, the forward grid must also be there, have two channels over two axes, and have the same extents as the lookup. |
| 2. The values | Made into `f64` whatever type the file stores them in. |
| 3. The axes | [`GridAxes::FileAxis0IsX`](#gridaxes): file axis 0 is the X code, axis 1 the Y code; channel 0 is X in millimetres, channel 1 is Y. |
| 4. The domain | [`GridDomain::SymmetricBits { bits }`](#griddomain): both axes run over `-(2^bits - 1) / 2 ..= (2^bits - 1) / 2`. The corrector's sanitiser trims the NaN border, fills the corner cells, and the bounds follow the trimmed grid. |
| 5. The user's bounds | [`GridBoundsOverride`](#gridboundsoverride) replaces the bounds **after** the trimming, one bound at a time. |
| 6. Any failure | No grid, and a [`GridUnusable`](#gridunusable) that says why. |

### GridAxes

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridAxes {
    FileAxis0IsX,
}
```

Which way the axes of a recorded grid run.

| Variant | Meaning |
|---|---|
| `FileAxis0IsX` | File axis 0 is the X code and axis 1 the Y code; channel 0 is X in millimetres and channel 1 is Y. This is the reference reading. **On the reference files the X millimetres this gives follow the Y code**, as the reference results do; the library reproduces that. |

Non-exhaustive: another reading may be added.

### GridDomain

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridDomain {
    SymmetricBits { bits: u32 },
}
```

How many bits the codes of a grid cover. `SymmetricBits { bits }`: both axes run over the symmetric signed range `-(2^bits - 1) / 2 ..= (2^bits - 1) / 2`. **The number of bits is the caller's**, in `1..=32`; outside it the grid is `GridUnusable::BitsOutOfRange`. The library reads no resolution from the file for it. (The reference implementation uses the file's actual X bit resolution, and 20 when the file has none or one outside `1..=32`.)

### GridValueDomain

```rust
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum GridValueDomain {
    Bits,
    GuessLikeVision {
        field_size_x_mm: f64,
        field_size_y_mm: f64,
    },
}
```

What the values of a grid are. `PartialEq`, `Eq` and `Hash` compare the bits of the numbers (a NaN equals itself), so it can be part of a cache key.

| Variant | Meaning |
|---|---|
| `Bits` | The caller says the grid is in the bits domain. No guess is made and the forward grid is not looked at. |
| `GuessLikeVision { field_size_x_mm, field_size_y_mm }` | The reference guess (rule 0). The threshold is `max(abs(field_size_x_mm), abs(field_size_y_mm)) * 4`. A NaN threshold makes nothing greater than it, so the grid is not in the bits domain. **The field sizes are the caller's** (the reference uses the file's, and 400 where the file records none). |

### GridBounds

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridBounds {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}
```

The four bounds of a grid's domain, in codes.

### GridBoundsOverride

```rust
#[derive(Debug, Clone, Copy, Default)]
pub struct GridBoundsOverride {
    pub x_min: Option<f64>,
    pub x_max: Option<f64>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
}

impl GridBoundsOverride {
    pub fn new() -> Self;
}
```

The bounds the user sets, each on its own. A bound that is set replaces the grid's bound **after** the NaN border was trimmed; one that is not set stays. `new()` sets none. `PartialEq`, `Eq` and `Hash` compare the bits.

### GridAssumptions

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridAssumptions { /* private fields */ }

impl GridAssumptions {
    pub fn new(
        values: GridValueDomain,
        lookup: GridRole,
        axes: GridAxes,
        domain: GridDomain,
    ) -> Self;
    pub fn with_bounds(self, bounds: GridBoundsOverride) -> Self;
    pub fn values(&self) -> GridValueDomain;
    pub fn lookup(&self) -> GridRole;
    pub fn axes(&self) -> GridAxes;
    pub fn domain(&self) -> GridDomain;
    pub fn bounds(&self) -> &GridBoundsOverride;
}
```

What no file states about a grid, answered by the caller. There is no default: every number is the caller's.

| Parameter | Meaning |
|---|---|
| `values` | Bits, or the reference guess ([`GridValueDomain`](#gridvaluedomain)). |
| `lookup` | The role of the grid that holds the lookup ([`GridRole`](../model/events-images-grids.md#gridrole)): `GridRole::Inverse` in the reference files. |
| `axes` | [`GridAxes`](#gridaxes). |
| `domain` | [`GridDomain`](#griddomain). |
| `with_bounds(bounds)` | The user's bounds. Default: none set. |

Pass it to [`CorrectionAssumptions::with_grid`](#correctionassumptions).

```rust
use build_log::GridRole;
use build_log::processing::{
    GridAssumptions, GridAxes, GridBoundsOverride, GridDomain, GridValueDomain,
};

// the reference answers: the file's field sizes (400 where none), X's actual resolution (20 where none)
let grid = GridAssumptions::new(
    GridValueDomain::GuessLikeVision { field_size_x_mm: 600.0, field_size_y_mm: 600.0 },
    GridRole::Inverse,
    GridAxes::FileAxis0IsX,
    GridDomain::SymmetricBits { bits: 20 },
)
.with_bounds(GridBoundsOverride::new());
```

### GridUnusable

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum GridUnusable {
    NotGiven,
    NoSuchGrid { role: GridRole },
    NotInBitsDomain { max_abs_finite: f64, threshold: f64 },
    ShapeMismatch { forward: Vec<u64>, lookup: Vec<u64> },
    BitsOutOfRange { bits: u32 },
    Unreadable { reason: String },
    WrongShape { extents: Vec<u64> },
    Empty,
    NotRepairable { reason: String },
    Refused { reason: String },
}
```

Why a grid cannot be used. The library says why; the caller says it in its own words. Implements `std::error::Error` and `Display`. It reaches a correction as `CorrectionUnavailable::Grid(reason)`.

| Variant | When |
|---|---|
| `NotGiven` | A BitsGrid needs a grid and none was given: `XyCorrection::new` on BitsGrid inputs, or a request with no grid assumptions. |
| `NoSuchGrid { role }` | The laser has no grid with the role needed (the lookup's, and with the guess also `Forward`). |
| `NotInBitsDomain { max_abs_finite, threshold }` | The guess says the grid is in millimetres, which this version does not serve. |
| `ShapeMismatch { forward, lookup }` | The lookup grid does not have the forward grid's extents. |
| `BitsOutOfRange { bits }` | `GridDomain::SymmetricBits` was given a number of bits outside `1..=32`. |
| `Unreadable { reason }` | The source could not give the grid's values; `reason` is its error. |
| `WrongShape { extents }` | The grid is not `(n, m, 2)`. |
| `Empty` | The grid holds no node. |
| `NotRepairable { reason }` | The corrector's sanitiser cannot make the grid usable; `reason` is its message. |
| `Refused { reason }` | The corrector's lookup refuses the grid's shape or domain; `reason` is its message. |

Non-exhaustive: match it with a wildcard arm.

### GridFacts

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct GridFacts { /* private fields */ }

impl GridFacts {
    pub fn name(&self) -> &str;
    pub fn role(&self) -> Option<GridRole>;
    pub fn extents(&self) -> &[u64];
    pub fn finite_values(&self) -> u64;
    pub fn max_abs_finite(&self) -> f64;
}
```

What the guess looks at, for a caller that wants to show it: the grid's name, role and extents (in the file's order), how many of its values are finite, and the largest finite absolute value as `f64` (`0` when none is finite). Only the library constructs it.

### grid_facts

```rust
pub fn grid_facts<S: ColumnSource + ?Sized>(
    source: &S,
    laser: &LaserKey,
    grid: &CorrectionGrid,
    context: &ReadContext,
) -> Result<GridFacts, Error>
```

The facts of one of a laser's grids. The grid is read whole and not kept. `source` is any column source, a `&dyn BuildSource` included; `grid` is a descriptor from `LaserParameters::grids`.

Errors: any error of `ColumnSource::read_grid`, or of the conversion of the values to `f64`.

### BitsGridLookup

```rust
#[derive(Clone)]
pub struct BitsGridLookup { /* private fields */ }

impl BitsGridLookup {
    pub fn read<S: ColumnSource + ?Sized>(
        source: &S,
        laser: &LaserKey,
        parameters: &LaserParameters,
        assumptions: &GridAssumptions,
        context: &ReadContext,
    ) -> Result<BitsGridLookup, GridUnusable>;
    pub fn from_file_layout(
        data: &GridData,
        assumptions: &GridAssumptions,
    ) -> Result<BitsGridLookup, GridUnusable>;
    pub fn from_nodes(
        x_mm: &[Vec<f64>],
        y_mm: &[Vec<f64>],
        bounds: GridBounds,
        overrides: &GridBoundsOverride,
    ) -> Result<BitsGridLookup, GridUnusable>;
    pub fn lookup(&self, x_code: f64, y_code: f64) -> (f64, f64);
    pub fn bounds(&self) -> GridBounds;
    pub fn rows(&self) -> usize;
    pub fn cols(&self) -> usize;
    pub fn trimmed_from(&self) -> Option<(usize, usize)>;
}
```

The lookup of a bits grid: the corrector's grid over the codes, whose two channels are the X and Y millimetres of the scanner, before the offset. Only the library constructs it.

- **Cheap to clone.** The nodes are shared, so a clone copies no node. A caller that corrects many layers of one laser keeps one lookup and hands it to each call (see [Reusing a lookup](position-accessors.md#reusing-a-grid-lookup)).
- **Equality** compares the shape, the bounds, the trimming and every value, to the bit.
- `Debug` shows `rows`, `cols`, `bounds` and `trimmed_from`, not the nodes.

| Function | Purpose |
|---|---|
| `read(source, laser, parameters, assumptions, context)` | Reads the laser's lookup grid from the source and makes it usable with the rules above. `parameters` lists the laser's grids. With `GuessLikeVision` the checks are in the reference reader's order: the forward grid is there and has two channels over two axes, the guess is made from its values, a millimetre grid stops here, then the lookup grid is there and has the forward grid's extents. |
| `from_file_layout(data, assumptions)` | The lookup of a grid as the file stores it: `data` is `(n0, n1, 2)` in the file's order. The guess is not made here. Checks: bits in `1..=32`, shape `(n0, n1, 2)`, then the sanitiser. |
| `from_nodes(x_mm, y_mm, bounds, overrides)` | The lookup of nodes that are already usable: `x_mm[row][column]` and `y_mm[row][column]`, with row the Y index and column the X index, absolute scanner millimetres at each node, over `bounds` (in codes), with `overrides` replacing the bounds one at a time. Empty nodes are `Empty`; X and Y of different shapes are `Refused`. |
| `lookup(x_code, y_code)` | The scanner millimetres (before the offset) at the codes: bilinear, and **extrapolated linearly outside the grid**. |
| `bounds()` | The bounds in use: the grid's after the trimming, with the user's bounds over them. |
| `rows()`, `cols()` | The rows (Y index) and columns (X index) of the grid in use. |
| `trimmed_from()` | `(rows, columns)` of the grid as it was read, if its NaN border was trimmed. |

Errors of `read`: every [`GridUnusable`](#gridunusable) variant except `NotGiven`. A failed read of the grid is `Unreadable`; a caller that needs to tell a cancelled read apart checks its `ReadContext` (the accessor does).

---

## Module xy_correction

Source: [xy_correction.rs](../../../../rust/processing/src/xy_correction.rs)

The correction of a laser's X and Y from codes to millimetres, **Identity** and **BitsGrid**. An [`XyCorrection`](#xycorrection) is built from resolved [`CorrectionInputs`](#correctioninputs), then applied to one stream's codes at a time.

There is no algorithm-version constant for the correction. The vectors pin the results bit for bit (see [Verification vectors](#verification-vectors)).

### The Identity arithmetic

For each stream, on codes read as numbers, **in this order**:

1. **Rotate the raw codes** about zero, if the angle in radians is larger than `f64::EPSILON`: `x' = x cos - y sin`, `y' = x sin + y cos`. This is before the scaling and the offset.
2. **Scale up** to the axis's common resolution when the stream's own is lower: the codes are multiplied by `(2^target - 1) / (2^src - 1)`. A stream is never scaled down. (The corrector's `upscale_in_place`.)
3. **Codes to millimetres:** `mm = code x field_size / (2^target - 1) - offset`. (The corrector's `bits_to_mm`, which the Z conversion calls too.)
4. **Flip:** a flipped axis is negated, last. The flip mirrors the result about zero, so `+0.0` becomes `-0.0`.

**Sine and cosine are the platform's** (`f64::sin`, `f64::cos`). A rotation that is not a multiple of a right angle may differ in the last bit between two platforms' maths libraries.

### The BitsGrid arithmetic

The codes are not rotated and not scaled by a field size. For each stream, **in this order**:

1. **Scale up** to the axis's common resolution, as for Identity.
2. **Look up** each `(x, y)` code pair in the [`BitsGridLookup`](#bitsgridlookup): bilinear, extrapolated linearly outside the grid.
3. **Add the scanner offset.** Identity subtracts it: the two pipelines have opposite signs, as in the reference, and the library copies each one's own.
4. **Flip**, last, as for Identity.

The rotation and the field sizes play no part. The inputs still refuse one that is present and not finite.

```mermaid
flowchart LR
    subgraph Identity
        I1["rotate raw codes"] --> I2["scale up to common resolution"] --> I3["bits_to_mm (offset subtracted)"] --> I4["flip"]
    end
    subgraph BitsGrid
        B1["scale up to common resolution"] --> B2["bilinear lookup"] --> B3["offset added"] --> B4["flip"]
    end
```

### XyRefusal

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum XyRefusal {
    LengthMismatch { x: usize, y: usize },
}
```

Why the codes of a stream cannot be corrected. `LengthMismatch`: the X and Y codes are not the same number of samples. `Display`: `the X and Y codes differ in length: 3 X codes and 2 Y codes`. Implements `std::error::Error`.

### CorrectedXy

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectedXy { /* private fields */ }

impl CorrectedXy {
    pub fn stage(&self) -> Stage;
    pub fn stream(&self) -> PositionStream;
    pub fn x_mm(&self) -> &[f64];
    pub fn y_mm(&self) -> &[f64];
    pub fn into_parts(self) -> (Vec<f64>, Vec<f64>);
}
```

The corrected X and Y of one stream, in millimetres in the build-plate frame. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `stage()` | Always [`Stage::Corrected`](calibration-z-stage.md#stage): corrected and converted, not shifted in time. |
| `stream()` | The stream these values are of. |
| `x_mm()`, `y_mm()` | The series, borrowed. |
| `into_parts()` | The X and Y vectors, moved out without a copy. |

### XyCorrection

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct XyCorrection { /* private fields */ }

impl XyCorrection {
    pub fn new(inputs: CorrectionInputs) -> Result<XyCorrection, CorrectionUnavailable>;
    pub fn with_grid(
        inputs: CorrectionInputs,
        lookup: BitsGridLookup,
    ) -> Result<XyCorrection, CorrectionUnavailable>;
    pub fn grid(&self) -> Option<&BitsGridLookup>;
    pub fn inputs(&self) -> &CorrectionInputs;
    pub fn correct(
        &self,
        stream: PositionStream,
        x_codes: &[f64],
        y_codes: &[f64],
    ) -> Result<CorrectedXy, XyRefusal>;
    pub fn correct_in_place(
        &self,
        stream: PositionStream,
        x: &mut [f64],
        y: &mut [f64],
    ) -> Result<(), XyRefusal>;
}
```

The correction of one laser's X and Y, checked when it is built, so that applying it to codes of equal length cannot fail. Only the library constructs it.

| Function | Purpose | Errors |
|---|---|---|
| `new(inputs)` | The Identity correction. | `Grid(GridUnusable::NotGiven)` for BitsGrid inputs (use `with_grid`); `NotSupported(kind)` for any other kind. |
| `with_grid(inputs, lookup)` | The BitsGrid correction, with the lookup built from the laser's grid. | `NotSupported(kind)` for inputs of any kind other than BitsGrid. |
| `grid()` | The lookup, if this is a BitsGrid. | |
| `inputs()` | What the correction was made from: every value with its origin, and the findings. | |
| `correct(stream, x_codes, y_codes)` | The millimetres of one stream's codes. It copies the codes, then corrects the copy. | `XyRefusal::LengthMismatch` |
| `correct_in_place(stream, x, y)` | The same on buffers that hold the codes, converted in place. No allocation. | `XyRefusal::LengthMismatch` |

`stream` chooses the stream's resolutions: its own effective resolution and the axis's common one.

```rust
use build_log::processing::{PositionStream, XyCorrection};

let correction = XyCorrection::new(inputs)?;
let commanded = correction.correct(PositionStream::Commanded, &x_codes, &y_codes)?;
assert_eq!(commanded.x_mm().len(), x_codes.len());

// no allocation: the buffers become millimetres
correction.correct_in_place(PositionStream::Actual, &mut actual_x, &mut actual_y)?;
```

---

## The vendored corrector

The arithmetic of the conversion, the scaling, the grid trimming and the lookup is the **corrector's** (`tmscanfieldcorrector`). The library calls it directly and holds no copy of it and no wrapper around it:

| Corrector function | Used by |
|---|---|
| `bits::bits_to_mm` | `XyCorrection` (Identity) and the Z conversion ([`ZConverter`](calibration-z-stage.md#zconverter), [`bits_to_mm`](calibration-z-stage.md#bits_to_mm)) |
| `bits::upscale_in_place` | `XyCorrection` (both kinds) |
| `sanitize_grid` | `BitsGridLookup::from_file_layout` |
| `Grid`, `interpolate::interpolate_pair` | `BitsGridLookup` |

What stays in the library is what the corrector does not have: the composition (the rotation, the order of the operations, the sign of the offset, the flips), the typed refusals, and the reading of the file. **The corrector's types are not in the library's public API**, so a change in the corrector does not reach a consumer through the library.

The corrector is a copy of one apply-only release, held in `vendor/tmscanfieldcorrector` and used with `default-features = false`. Its record, checksums, guard test and update procedure are in [vendor/README.md](../../../../vendor/README.md).

## Verification vectors

Two vector files hold the correction to the reference implementation, bit for bit. Both were generated from the reference implementation, never by hand, and are listed in [testdata/README.md](../../../../testdata/README.md).

| File | Kind | Cases | Checked by |
|---|---|---|---|
| [xy_correction.json](../../../../testdata/vectors/xy_correction.json) | Identity | 23 pure, 25 on miniatures (four of these sample by sample) | [processing/tests/xy_correction_vectors.rs](../../../../rust/processing/tests/xy_correction_vectors.rs) (22 pure cases) and [build-log/tests/xy_correction_vectors.rs](../../../../rust/build-log/tests/xy_correction_vectors.rs) |
| [xy_bitsgrid.json](../../../../testdata/vectors/xy_bitsgrid.json) | BitsGrid | 24 pure, 25 on miniatures (four of these sample by sample) | [processing/tests/xy_bitsgrid_vectors.rs](../../../../rust/processing/tests/xy_bitsgrid_vectors.rs) (all 24 pure cases) and [build-log/tests/xy_bitsgrid_vectors.rs](../../../../rust/build-log/tests/xy_bitsgrid_vectors.rs) |

- Every value is compared by its bits, except **two Identity cases with a rotation that is not a right angle** (33.3° and -45°). Those are compared within the platform's sine and cosine, because the vectors were generated on Windows and the CI runs on Linux.
- A BitsGrid case also records which pipeline converted, and the reference warnings about a correction that was not applied. The facade tests compare only those warnings.
- The reference policy (its defaults, which lasers it keeps, its fallback to Identity when a grid cannot be used) lives in the tests' adapter, not in the library.
- The inputs on the miniatures are pinned as facts by [build-log/tests/xy_correction_inputs.rs](../../../../rust/build-log/tests/xy_correction_inputs.rs).

---

## See also

- [Position accessors](position-accessors.md): `correct_xy`, `convert_z` and `laser_position`, which read a laser from a file and use this page's types.
- [Processing: XY correction](../../guide/tasks/processing-xy-correction.md): how to use these functions together.
- [Processing internals](../../guide/contributors/processing-internals.md): how the stages are designed and verified.
- [Calibration, Z conversion and stages](calibration-z-stage.md): `Resolved`, `StoredWidths`, the bit-resolution range and `Stage`.
- [Parameters and overrides](../model/params-overrides.md): `LaserParameters` and `CorrectionOverride`.
- [Events, images and grids](../model/events-images-grids.md): `CorrectionGrid`, `GridRole`, `GridInterpretation` and `GridData`.
- [Provenance, quality and extras](../model/provenance-quality-extra.md): `Origin`.
