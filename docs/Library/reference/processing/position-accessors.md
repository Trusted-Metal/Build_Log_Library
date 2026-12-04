# Position accessors

This page lists every public item of three modules of `build-log-processing` that read a laser's position from a file: the correction of X and Y (`xy_access`), the conversion of Z (`z_access`) and the whole position in one call (`position_access`).

All items are behind the facade's `processing` feature *(feature `processing`)* and are reached as `build_log::processing::...`. Every item on this page is also re-exported at the crate root, so `build_log::processing::correct_xy` and `build_log::processing::xy_access::correct_xy` are the same function. The accessors read through any `BuildSource` (a file, an archive, the in-memory source, the mock) and need no HDF5 themselves.

The types that describe the correction itself (`CorrectionRequest`, `CorrectionAssumptions`, `CorrectionUnavailable`, `XyCorrection`, `BitsGridLookup` and so on) are on [XY correction](xy-correction.md). For the task-oriented walk-through, see [Processing: XY correction](../../guide/tasks/processing-xy-correction.md).

## Contents

- [What the three accessors share](#what-the-three-accessors-share)
  - [Outer error and expected absence](#outer-error-and-expected-absence)
  - [Laser facts from the overview](#laser-facts-from-the-overview)
  - [One choice of rows](#one-choice-of-rows)
  - [Reusing a grid lookup](#reusing-a-grid-lookup)
  - [Memory: buffers are reused and moved](#memory-buffers-are-reused-and-moved)
- [Module xy_access](#module-xy_access)
  - [CorrectionRequest](#correctionrequest)
  - [Applied](#applied)
  - [CorrectedLaser](#correctedlaser)
  - [correct_xy](#correct_xy)
- [Module z_access](#module-z_access)
  - [ZRequest](#zrequest)
  - [ZUnavailable](#zunavailable)
  - [ZSeriesAbsent](#zseriesabsent)
  - [ZSamples](#zsamples)
  - [ZSeriesOutcome](#zseriesoutcome)
  - [ConvertedZ](#convertedz)
  - [convert_z](#convert_z)
- [Module position_access](#module-position_access)
  - [PositionRequest](#positionrequest)
  - [LaserPosition](#laserposition)
  - [laser_position](#laser_position)
- [See also](#see-also)

## What the three accessors share

```mermaid
flowchart TD
    R["request"] --> F["layer_meta(layer) + overview(): the laser's facts"]
    F --> S["laser_rows(selection): rows chosen once"]
    S --> XY["X and Y codes read at f64"]
    S --> Z["Z codes read at f64"]
    G["BitsGridLookup: kept, or read once"] --> C
    XY --> C["XyCorrection, in place"]
    Z --> V["ZConverter, in place"]
    C --> CL["CorrectedLaser: Stage::Corrected"]
    V --> CZ["ConvertedZ: Stage::Physical"]
    CL --> LP["LaserPosition"]
    CZ --> LP
```

| Accessor | Request | Result | Stage |
|---|---|---|---|
| [`correct_xy`](#correct_xy) | [`CorrectionRequest`](#correctionrequest) | `Result<Result<CorrectedLaser, CorrectionUnavailable>, Error>` | `Stage::Corrected` |
| [`convert_z`](#convert_z) | [`ZRequest`](#zrequest) | `Result<Result<ConvertedZ, ZUnavailable>, Error>` | `Stage::Physical` |
| [`laser_position`](#laser_position) | [`PositionRequest`](#positionrequest) | `Result<LaserPosition, Error>` | both, per part |

**None of them shifts in time.** X and Y are corrected before the shift; Z goes from physical to shifted with no correction. Shift the results with [`shift_series`](timing-time-shift.md#shift_series) if you need it.

### Outer error and expected absence

The accessors have the shape of the [spot-size accessor](beam-spot-size.md#module-spot_size_access):

- The **outer** `Err(Error)` is a real failure: a layer or a laser that the build does not hold (`ErrorKind::NotPresent`), a corrupt file, a failed read, or a read that was cancelled (`ErrorKind::Cancelled`). See [Capabilities and errors](../model/capabilities-errors.md).
- The **inner** `Err` is an expected absence with its reason. The caller shows it and goes on with the other lasers.

A laser that this layer does not record, but another layer does, is an expected absence (`LaserNotInLayer`). A laser that no layer records is an outer error.

### Laser facts from the overview

**The one layer that is asked about is read, and no other.** Each accessor reads `layer_meta(layer)` to find the laser and its channels, and takes the laser's parameter snapshot from the build's `overview()`. `build()`, which reads every layer the first time on a lazy source, is called only in two rare cases:

- the layer does not record the laser (to tell a laser recorded elsewhere from one the build does not hold);
- the overview names the laser under another name of the same number (a group `Laser_01` for a calibration of `Laser_1`).

This is the same rule as [`spot_size`](beam-spot-size.md#spot_size-function). The three accessors and `spot_size` share one internal routine for it.

### One choice of rows

The rows of a laser are chosen once, with the request's `ReadSelection`, through `BuildSource::laser_rows`. Every channel is then read through those rows, so the X, the Y and the Z are the same samples. A selection that keeps laser-on or laser-off rows reads the laser's state to choose them; when the laser has no state channel in the layer, the absence is `FilterNeedsState`.

`laser_position` chooses the rows **once for both parts**, so the state is read once, not twice.

### Reusing a grid lookup

A grid is about a megabyte. For a BitsGrid, `correct_xy` and `laser_position` take a `lookup: Option<&BitsGridLookup>`:

- `None` reads the grid from the file with the request's grid assumptions.
- `Some(lookup)` uses the lookup as it is; the grid is not read. Pass one only for **the same laser and the same grid assumptions**.
- A result gives its lookup back with [`CorrectedLaser::grid`](#correctedlaser). [`BitsGridLookup`](xy-correction.md#bitsgridlookup) is cheap to clone (its nodes are shared).
- Key a cache of lookups by laser and grid assumptions (`CorrectionRequest` and `GridAssumptions` compare and hash for that purpose), and drop it when the file changes.
- The argument is ignored for any kind other than BitsGrid.

### Memory: buffers are reused and moved

| Step | What happens |
|---|---|
| Read | Each position column is read at `f64` and taken with [`ColumnData::into_f64_vec`](../model/columns-selection.md#columndata): **the column's own buffer when no one else holds it**, and a copy when something else does (a cached column, a slice of a larger one). |
| Convert | The codes are corrected (X, Y) or converted (Z) **in place** in that buffer. Nothing is read twice, and no other copy of a stream is kept. |
| Cut | X and Y streams are truncated to `n`, the shortest given stream; truncation does not copy. |
| Hand over | `CorrectedLaser::into_streams`, `CorrectedXy::into_parts`, `ConvertedZ::into_outcomes`, `ZSamples::into_parts` and `LaserPosition::into_parts` **move** the vectors out; no copy is made. Read what you need of the rest of the result first. |

---

## Module xy_access

Source: [xy_access.rs](../../../../rust/processing/src/xy_access.rs)

The correction of a laser's X and Y from a file. [`correct_xy`](#correct_xy) chooses the rows, reads the codes of each stream that was asked for and, for a BitsGrid, the grid, resolves the inputs, builds the correction and corrects each stream.

**It decides what the arithmetic needs, and nothing else.** No default for a value the file lacks (the request's overrides carry the caller's answers), no fallback to another kind when a grid cannot be used, no placeholder for a stream that was not read, and no choice of what a refused laser means for the layer.

### CorrectionRequest

The request of `correct_xy`. It is defined in `correction_inputs`; its full entry is [CorrectionRequest](xy-correction.md#correctionrequest).

```rust
CorrectionRequest::new(layer: LayerId, laser: LaserKey, assumptions: CorrectionAssumptions) -> Self
    .with_selection(selection: ReadSelection)
    .with_override(overrides: CorrectionOverride)
```

### Applied

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Applied { /* private fields */ }

impl Applied {
    pub fn kind(&self) -> CorrectionKind;
    pub fn ignored_overrides(&self) -> &[&'static str];
}
```

What the correction did, for a caller that shows it. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `kind()` | The kind that was applied. **Always the kind that was asked for:** the library never applies another. |
| `ignored_overrides()` | The names, as [`CorrectionOverride::values`](../model/params-overrides.md#correctionoverride) gives them, of the overrides the user set and the applied kind does not use, in name order. For a BitsGrid: `"field_size_x_mm"`, `"field_size_y_mm"` and `"rotation_deg"`, those that are set. Empty for Identity. |

### CorrectedLaser

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectedLaser { /* private fields */ }

impl CorrectedLaser {
    pub fn layer(&self) -> LayerId;
    pub fn laser(&self) -> &LaserKey;
    pub fn n(&self) -> usize;
    pub fn commanded(&self) -> Option<&CorrectedXy>;
    pub fn actual(&self) -> Option<&CorrectedXy>;
    pub fn stage(&self) -> Stage;
    pub fn applied(&self) -> &Applied;
    pub fn inputs(&self) -> &CorrectionInputs;
    pub fn correction(&self) -> &XyCorrection;
    pub fn grid(&self) -> Option<&BitsGridLookup>;
    pub fn into_streams(self) -> (Option<CorrectedXy>, Option<CorrectedXy>);
}
```

The corrected X and Y of one laser in one layer, with what they were made from. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `layer()`, `laser()` | Which laser in which layer. |
| `n()` | The number of rows of each given stream: the shortest of the streams that are given. |
| `commanded()`, `actual()` | The [`CorrectedXy`](xy-correction.md#correctedxy) of the stream, or `None` if it was not asked for or has no X and Y rows after the selection. |
| `stage()` | Always `Stage::Corrected`: corrected and converted, not shifted in time. |
| `applied()` | [`Applied`](#applied). |
| `inputs()` | The [`CorrectionInputs`](xy-correction.md#correctioninputs): every value with its origin, and the findings (narrower dataset, mirror rule). |
| `correction()` | The [`XyCorrection`](xy-correction.md#xycorrection), which a caller may apply to more codes. |
| `grid()` | The lookup of a BitsGrid, to keep and hand to the next layer of this laser. Cheap to clone. |
| `into_streams()` | The two streams, commanded then actual, **moved out**. A stream that is not given is `None` in its place. This consumes the result. |

The result has no `NativeIndex`: the X and Y rows are those that the selection keeps, cut to `n`.

### correct_xy

```rust
pub fn correct_xy(
    source: &dyn BuildSource,
    request: &CorrectionRequest,
    lookup: Option<&BitsGridLookup>,
    context: &ReadContext,
) -> Result<Result<CorrectedLaser, CorrectionUnavailable>, Error>
```

The correction of one laser's X and Y in one layer.

| Parameter | Meaning |
|---|---|
| `source` | Any `BuildSource`. |
| `request` | The [`CorrectionRequest`](xy-correction.md#correctionrequest). |
| `lookup` | A BitsGrid lookup kept from an earlier layer of the same laser and grid assumptions, or `None` to read the grid. Ignored for other kinds. See [Reusing a grid lookup](#reusing-a-grid-lookup). |
| `context` | The `ReadContext` (cancellation, progress, cache budget) passed to every read; see [Columns and selection](../model/columns-selection.md#readcontext). |

**Which streams are given.** A stream is given when it was asked for and has both its X and its Y channels **and rows** after the selection. `n` is the shortest of the given streams, and each given stream is cut to it. A stream that was asked for but is not given is `None` in the result, and takes the other stream's resolution (the [mirror rule](xy-correction.md#the-mirror-rule-a-stream-that-is-not-given)); the numbers are resolved for the given streams only.

The checks run in this order, and the first that fails is the reason (`Ok(Err(..))`):

| Order | `CorrectionUnavailable` | When |
|---|---|---|
| 1 | `NotSupported(kind)` | The kind is not served. Nothing is read, not even the layer. |
| 2 | `LaserNotInLayer` | The layer does not record the laser. |
| 3 | `NoPositionStream` | The request asks for neither stream. |
| 4 | `FilterNeedsState` | The selection filters on the laser's state and the laser has no state channel in the layer. |
| 5 | `NoPositionRows` | No stream that was asked for has its X and Y rows after the selection. |
| 6 | `Grid(reason)` | BitsGrid only: no grid assumptions (`NotGiven`), or the grid cannot be made. The grid is made before the numbers are resolved, as the reference reader makes it. |
| 7 | `BadCalibration(problem)` | The numbers the kind needs are missing or unusable ([`resolve_correction_inputs`](xy-correction.md#resolve_correction_inputs)). |

Errors (`Err(..)`):

- a layer that the build does not hold (from `layer_meta`);
- a laser that the build does not hold: `ErrorKind::NotPresent`;
- a failure to choose the rows other than a missing state channel;
- a failed read of an X or Y column, or a read that was cancelled (`ErrorKind::Cancelled`), including while the grid is read;
- `ErrorKind::Corrupt` when a position read at `f64` does not come back as `f64`.

```rust
use build_log::{LayerId, LaserKey, ReadContext};
use build_log::processing::{
    correct_xy, CorrectionAssumptions, CorrectionKind, CorrectionRequest,
};

let request = CorrectionRequest::new(
    LayerId(1),
    LaserKey::new("Laser_1", 1),
    CorrectionAssumptions::new(CorrectionKind::Identity),
);
match correct_xy(source, &request, None, &ReadContext::new())? {
    Ok(corrected) => {
        let commanded = corrected.commanded().expect("a commanded stream");
        println!("{} rows, x[0] = {} mm", corrected.n(), commanded.x_mm()[0]);
    }
    Err(reason) => println!("no correction: {reason}"),
}
```

---

## Module z_access

Source: [z_access.rs](../../../../rust/processing/src/z_access.rs)

The Z of a laser from a file, converted to millimetres. **This is a conversion, not a correction:** Z has no grid and no lookup. Each code is converted with the linear conversion of [`z_conversion`](calibration-z-stage.md#module-z_conversion), whatever correction kind X and Y use.

[`convert_z`](#convert_z) chooses the rows, resolves the Z calibration (the user's override over the file's value, the caller's [`ZAssumptions`](beam-spot-size.md#zassumptions) for what neither gives, the narrower-dataset rule), builds a converter for each series, reads the Z codes of each series asked for and converts them in place. The calibration is resolved by the same internal routine as [`spot_size`](beam-spot-size.md#spot_size-function), so the two cannot differ.

Rules:

- **The numbers of both series are checked, even when only one is asked for**, the commanded series first. The first refusal is the reason (`ZUnavailable::ZRefused`).
- **Each series has its own outcome.** A Z channel that the layer does not record, or a Z dataset that cannot be read, is an absence of that series only. It does not lose the other series, nor the laser's X and Y.
- **No cut to a common length.** Each series comes back at the length its own column gives through the rows. A Z shorter than X and Y is not an error; what it means is the caller's decision.
- **No shift, no default, no placeholder** for a series that is not there.

### ZRequest

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ZRequest { /* private fields */ }

impl ZRequest {
    pub fn new(layer: LayerId, laser: LaserKey, assumptions: ZAssumptions) -> Self;
    pub fn with_selection(self, selection: ReadSelection) -> Self;
    pub fn with_z_override(self, overrides: ZCalibrationOverride) -> Self;
    pub fn with_streams(self, streams: PositionStreams) -> Self;
    pub fn layer(&self) -> LayerId;
    pub fn laser(&self) -> &LaserKey;
    pub fn selection(&self) -> &ReadSelection;
    pub fn z_override(&self) -> &ZCalibrationOverride;
    pub fn streams(&self) -> PositionStreams;
    pub fn assumptions(&self) -> &ZAssumptions;
}
```

The Z of one laser in one layer, asked for. Immutable; compares and hashes, so it can key a cache.

| Method | Purpose | Default |
|---|---|---|
| `new(layer, laser, assumptions)` | The caller's [`ZAssumptions`](beam-spot-size.md#zassumptions) are required. | both series, every row, no override |
| `with_selection(selection)` | The rows to convert. The same selection as `CorrectionRequest::with_selection`, so that the Z and the X and Y are the same rows. | `ReadSelection::new()` |
| `with_z_override(overrides)` | The user's [`ZCalibrationOverride`](../model/params-overrides.md#zcalibrationoverride), as the user set it. | `ZCalibrationOverride::new()` |
| `with_streams(streams)` | Which series to read and convert ([`PositionStreams`](xy-correction.md#positionstreams)). The numbers of both are checked whichever are asked for. | `PositionStreams::both()` |

### ZUnavailable

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ZUnavailable {
    LaserNotInLayer,
    NoSeriesAsked,
    ZRefused { series: ZSeries, refusal: ZRefusal },
    FilterNeedsState,
}
```

Why a laser has no Z at all. Implements `std::error::Error` and `Display`.

| Variant | When | `Display` text |
|---|---|---|
| `LaserNotInLayer` | The layer does not record the laser. | `the laser is not recorded in the layer` |
| `NoSeriesAsked` | The request asks for neither series. | `neither the commanded nor the actual Z was asked for` |
| `ZRefused { series, refusal }` | A series cannot be converted: a field size or offset that is not finite, or a resolution outside `1..=32` ([`ZRefusal`](calibration-z-stage.md#zrefusal)). Both series are checked, the commanded first. | `the actual Z cannot be converted: <refusal>` |
| `FilterNeedsState` | The selection filters on the laser's state and the laser has no state channel in the layer. | `the selection keeps laser-on or laser-off rows and the laser has no state channel in the layer` |

### ZSeriesAbsent

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ZSeriesAbsent {
    NoChannel,
    Unreadable { reason: String },
}
```

Why one Z series has no values, when the other series and the laser's X and Y are not affected. Implements `std::error::Error` and `Display`.

| Variant | When |
|---|---|
| `NoChannel` | The layer records no Z channel of this series for the laser. (The reference implementation fills zeros, with no note.) |
| `Unreadable { reason }` | The Z dataset is in the layer and could not be read: an `IoError`, `Corrupt` or `NotPresent` error from the source. `reason` is its account. (The reference fills zeros, keeps the laser and adds a note.) A cancelled read is an outer error, not this. |

### ZSamples

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct ZSamples { /* private fields */ }

impl ZSamples {
    pub fn values(&self) -> &[f64];
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn rows(&self) -> &NativeIndex;
    pub fn into_parts(self) -> (Vec<f64>, NativeIndex);
}
```

One Z series in millimetres, at `Stage::Physical`. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `values()` | The millimetres, in the order of the rows. |
| `len()`, `is_empty()` | The number of samples. |
| `rows()` | The [`NativeIndex`](../model/columns-selection.md#nativeindex) of each sample: where in the stored column it was. Use it for [`timestamps`](timing-time-shift.md#timestamps). |
| `into_parts()` | The values and their rows, moved out. |

### ZSeriesOutcome

```rust
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ZSeriesOutcome {
    NotAsked,
    Converted(ZSamples),
    Absent(ZSeriesAbsent),
}

impl ZSeriesOutcome {
    pub fn samples(&self) -> Option<&ZSamples>;
    pub fn absence(&self) -> Option<&ZSeriesAbsent>;
}
```

What became of one Z series.

| Variant | Meaning |
|---|---|
| `NotAsked` | The request did not ask for this series. |
| `Converted(samples)` | The series in millimetres. |
| `Absent(why)` | The series was asked for and has no values. |

`samples()` gives the values of a converted series; `absence()` the reason of an absent one.

### ConvertedZ

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertedZ { /* private fields */ }

impl ConvertedZ {
    pub fn layer(&self) -> LayerId;
    pub fn laser(&self) -> &LaserKey;
    pub fn commanded(&self) -> &ZSeriesOutcome;
    pub fn actual(&self) -> &ZSeriesOutcome;
    pub fn stage(&self) -> Stage;
    pub fn used(&self) -> &ZUsed;
    pub fn into_outcomes(self) -> (ZSeriesOutcome, ZSeriesOutcome);
}
```

The Z of one laser in one layer, converted: each series on its own, and the calibration it was converted with. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `commanded()`, `actual()` | The [`ZSeriesOutcome`](#zseriesoutcome) of each series. |
| `stage()` | Always `Stage::Physical`: converted, not shifted. |
| `used()` | The calibration used, each value with its origin ([`ZUsed`](beam-spot-size.md#zused)): the user's override, the file, or the caller's answer. |
| `into_outcomes()` | The two outcomes, commanded then actual, moved out. |

### convert_z

```rust
pub fn convert_z(
    source: &dyn BuildSource,
    request: &ZRequest,
    context: &ReadContext,
) -> Result<Result<ConvertedZ, ZUnavailable>, Error>
```

The Z of one laser in one layer, converted to millimetres.

The checks run in this order, and the first that fails is the reason (`Ok(Err(..))`):

| Order | `ZUnavailable` |
|---|---|
| 1 | `LaserNotInLayer` |
| 2 | `NoSeriesAsked` |
| 3 | `ZRefused { series, refusal }`, the commanded series first |
| 4 | `FilterNeedsState` |

A series that is asked for and cannot be had is **its own outcome** ([`ZSeriesAbsent`](#zseriesabsent)), not a reason for the laser.

Errors (`Err(..)`): a layer or a laser that the build does not hold; a failure to choose the rows other than a missing state channel; a read that was cancelled; a read error other than `IoError`, `Corrupt` or `NotPresent`.

```rust
use build_log::processing::{convert_z, ZAssumptions, ZRequest, ZSeriesOutcome};
use build_log::ReadContext;

// the reference answers for a Z the file does not describe
let z = ZAssumptions {
    field_size_mm: 400.0,
    offset_mm: 0.0,
    bit_resolution: 20,
    narrow_to_stored_width: true,
};
let request = ZRequest::new(layer, laser.clone(), z);
match convert_z(source, &request, &ReadContext::new())? {
    Ok(converted) => match converted.actual() {
        ZSeriesOutcome::Converted(samples) => println!("{} samples", samples.len()),
        ZSeriesOutcome::Absent(why) => println!("no actual Z: {why}"),
        _ => {}
    },
    Err(reason) => println!("no Z: {reason}"),
}
```

---

## Module position_access

Source: [position_access.rs](../../../../rust/processing/src/position_access.rs)

A laser's whole position from a file. [`laser_position`](#laser_position) is `correct_xy` and `convert_z` called once, **over one choice of the laser's rows**. A consumer asks once and holds one type, [`LaserPosition`](#laserposition).

What the composite adds, and what it leaves alone:

- **The rows are chosen once**, so X, Y and Z are the same samples, and a state filter reads the state once.
- **The layer and the laser's parameters are looked up once.**
- **Each part keeps its own result.** A laser whose X and Y cannot be made still has its Z, and the other way round. Whether such a laser is served whole is the caller's decision.
- **What is shared fails together.** A layer that the build does not hold, a cancelled read, a failure of the rows, or a failed read of X or Y is an error of the whole call. A laser that the layer does not record, or a selection that needs a missing state channel, is an absence **of each part**, each in its own words.
- **The streams are the same for both parts.**

### PositionRequest

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PositionRequest { /* private fields */ }

impl PositionRequest {
    pub fn new(
        layer: LayerId,
        laser: LaserKey,
        correction: CorrectionAssumptions,
        z: ZAssumptions,
    ) -> Self;
    pub fn with_selection(self, selection: ReadSelection) -> Self;
    pub fn with_streams(self, streams: PositionStreams) -> Self;
    pub fn with_override(self, overrides: CorrectionOverride) -> Self;
    pub fn with_z_override(self, overrides: ZCalibrationOverride) -> Self;
    pub fn layer(&self) -> LayerId;
    pub fn laser(&self) -> &LaserKey;
    pub fn selection(&self) -> &ReadSelection;
    pub fn streams(&self) -> PositionStreams;
    pub fn correction_request(&self) -> CorrectionRequest;
    pub fn z_request(&self) -> ZRequest;
}
```

The position of one laser in one layer, asked for. It holds what the two parts share (layer, laser, selection, streams) once, and what each part needs on its own. Immutable; compares and hashes.

| Method | Purpose | Default |
|---|---|---|
| `new(layer, laser, correction, z)` | The caller's answers for both parts are required: [`CorrectionAssumptions`](xy-correction.md#correctionassumptions) and [`ZAssumptions`](beam-spot-size.md#zassumptions). **The streams of `correction` are replaced** by the request's own. | both streams, every row, no overrides |
| `with_selection(selection)` | One selection for both parts. | `ReadSelection::new()` |
| `with_streams(streams)` | The streams, for X and Y and for Z alike. | `PositionStreams::both()` |
| `with_override(overrides)` | The user's [`CorrectionOverride`](../model/params-overrides.md#correctionoverride). | `CorrectionOverride::new()` |
| `with_z_override(overrides)` | The user's [`ZCalibrationOverride`](../model/params-overrides.md#zcalibrationoverride). | `ZCalibrationOverride::new()` |
| `correction_request()` | The request of the X and Y part: this request's layer, laser, selection, streams and override, with the correction assumptions. | |
| `z_request()` | The request of the Z part: this request's layer, laser, selection and streams, with the Z override and Z assumptions. | |

### LaserPosition

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct LaserPosition { /* private fields */ }

impl LaserPosition {
    pub fn layer(&self) -> LayerId;
    pub fn laser(&self) -> &LaserKey;
    pub fn xy(&self) -> &Result<CorrectedLaser, CorrectionUnavailable>;
    pub fn z(&self) -> &Result<ConvertedZ, ZUnavailable>;
    pub fn into_parts(
        self,
    ) -> (
        Result<CorrectedLaser, CorrectionUnavailable>,
        Result<ConvertedZ, ZUnavailable>,
    );
}
```

The position of one laser in one layer, each part with its own result. X and Y are at `Stage::Corrected`, Z at `Stage::Physical`; nothing is shifted. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `xy()` | The [`CorrectedLaser`](#correctedlaser), or why X and Y cannot be made. |
| `z()` | The [`ConvertedZ`](#convertedz), or why the Z cannot be made. |
| `into_parts()` | The two parts, X and Y then Z, moved out. |

### laser_position

```rust
pub fn laser_position(
    source: &dyn BuildSource,
    request: &PositionRequest,
    lookup: Option<&BitsGridLookup>,
    context: &ReadContext,
) -> Result<LaserPosition, Error>
```

The corrected X and Y and the converted Z of one laser in one layer, cut with the same rows, chosen once.

| Parameter | Meaning |
|---|---|
| `lookup` | A BitsGrid lookup kept from an earlier layer of the same laser, or `None` to read the grid. See [Reusing a grid lookup](#reusing-a-grid-lookup). |

Each part runs the checks of its own accessor ([`correct_xy`](#correct_xy), [`convert_z`](#convert_z)) and keeps its own absence. The X and Y part runs first.

Errors (`Err(..)`): what the parts share (a layer or a laser the build does not hold, a failure of the rows, a cancelled read), and any outer error of either part, such as a failed read of X or Y. A Z dataset that cannot be read is not an error: it is a `ZSeriesAbsent::Unreadable` in the Z part.

```rust
use build_log::processing::{
    laser_position, CorrectionAssumptions, CorrectionKind, PositionRequest,
};
use build_log::{CorrectionOverride, ReadContext, ReadSelection, StateRows};

let request = PositionRequest::new(
    layer,
    laser.clone(),
    CorrectionAssumptions::new(CorrectionKind::Identity),
    z_assumptions,
)
.with_selection(ReadSelection::new().with_stride(2).with_rows(StateRows::OnOnly))
.with_override(CorrectionOverride::new().with_flip_y(true));

let position = laser_position(source, &request, None, &ReadContext::new())?;
let (xy, z) = position.into_parts();
match (xy, z) {
    (Ok(xy), Ok(z)) => { /* serve the laser whole */ }
    (xy, z) => { /* your rule: each part says why it is missing */ }
}
```

---

## See also

- [XY correction](xy-correction.md): `CorrectionRequest`, `CorrectionAssumptions`, `CorrectionUnavailable`, `XyCorrection`, `CorrectedXy` and `BitsGridLookup`.
- [Processing: XY correction](../../guide/tasks/processing-xy-correction.md): how to use these accessors.
- [Calibration, Z conversion and stages](calibration-z-stage.md): `ZConverter`, `ZRefusal`, `ZSeries` and `Stage`.
- [Beam and spot size](beam-spot-size.md): `ZAssumptions`, `ZUsed` and the spot-size accessor.
- [Timing offsets and time shift](timing-time-shift.md): `timestamps` and `shift_series`, for the next stage.
- [Parameters and overrides](../model/params-overrides.md): `CorrectionOverride` and `ZCalibrationOverride`.
- [Columns and selection](../model/columns-selection.md): `BuildSource`, `ReadSelection`, `ReadContext`, `NativeIndex` and `ColumnData`.
- [Capabilities and errors](../model/capabilities-errors.md): `Error` and `ErrorKind`.
