# Processing: XY correction

This page shows how to turn a laser's recorded X and Y codes into corrected millimetres, with the Identity or the BitsGrid correction, and how to get a laser's whole position (X, Y and Z) in one call. Every function here lives in the Processing layer and reads through any `BuildSource`.

## Before you start

The Processing layer is the crate `build-log-processing`. The facade re-exports it as `build_log::processing` when you turn on the `processing` feature. Opening a file needs the `hdf5` feature, which is on by default.

```toml
[dependencies]
build-log = { git = "<repository URL>", tag = "<release tag>", features = ["processing"] }
```

Read [Processing: Z and time](processing-z-time.md) first: it explains the principle that the library reports and the caller decides, the `Resolved` values with their origins, and the stages.

## When to use which function

| You want | Call | Result |
|---|---|---|
| The corrected X and Y of a laser in a layer | [`correct_xy`](../../reference/processing/position-accessors.md#correct_xy) | `CorrectedLaser`, at `Stage::Corrected` |
| The Z of a laser in millimetres | [`convert_z`](../../reference/processing/position-accessors.md#convert_z) | `ConvertedZ`, at `Stage::Physical` |
| X, Y and Z of a laser, on the same rows | [`laser_position`](../../reference/processing/position-accessors.md#laser_position) | `LaserPosition`, each part with its own result |
| To correct codes you already hold | [`resolve_correction_inputs`](../../reference/processing/xy-correction.md#resolve_correction_inputs) and [`XyCorrection`](../../reference/processing/xy-correction.md#xycorrection) | `CorrectedXy` |

None of these shifts the result in time. **For X and Y, the correction comes before the shift:** correct first, then shift the millimetres with [`shift_series`](processing-z-time.md#step-6-shift-the-position-series).

## What you decide

| Question | Where the library reports it | Where you answer it |
|---|---|---|
| Which correction to apply | `CorrectionUnavailable::NotSupported` for a kind it does not serve | `CorrectionAssumptions::new(kind)` |
| Which streams you want | `CorrectedLaser::commanded()` / `actual()` is `None` for a stream not given | `with_streams(PositionStreams)` |
| A field size, offset, rotation or resolution the file lacks | `CalibrationProblem::Missing { name }` | a `CorrectionOverride` value |
| Whether an axis is flipped | the flip's origin is `Defaulted` (off) | `CorrectionOverride::with_flip_x` / `with_flip_y` |
| Whether a grid is in bits or millimetres, which grid is the lookup, its axes and domain | the grid descriptor says `GridInterpretation::Unrecorded` | `GridAssumptions` |
| What to do when a grid cannot be used | `CorrectionUnavailable::Grid(GridUnusable)` | your code (the reference implementation runs Identity and warns) |
| What to do with a laser that cannot be corrected | `CorrectionUnavailable` | your code |
| A placeholder for a stream that was not read | `None` | your code (the reference implementation fills NaN) |

## The flow

```mermaid
flowchart TD
    A["CorrectionAssumptions::new(kind)"] --> B{"kind"}
    B -->|"Identity"| R["CorrectionRequest::new(layer, laser, assumptions)"]
    B -->|"BitsGrid"| G["with_grid(GridAssumptions)"]
    G --> R
    R --> S["with_selection, with_override"]
    S --> C["correct_xy(source, request, kept lookup, context)"]
    C -->|"Err(Error)"| E["real failure: stop"]
    C -->|"Ok(Err(reason))"| U{"reason"}
    U -->|"Grid(..)"| F["your fallback, for example Identity"]
    U -->|"other"| D["your rule: drop the laser, show the reason"]
    C -->|"Ok(Ok(corrected))"| K["keep corrected.grid() for the next layer"]
    K --> M["into_streams, into_parts: the vectors"]
    M --> T["shift_series, if you shift"]
```

## Step 1: choose the kind

| Kind | What it does | Needs |
|---|---|---|
| `CorrectionKind::Identity` | Rotates the raw codes, scales them to the common resolution, converts them to millimetres (`code x field_size / (2^bits - 1) - offset`) and flips. No distortion correction. | field sizes, offsets, rotation, bit resolutions |
| `CorrectionKind::BitsGrid` | Scales the codes to the common resolution, looks them up bilinearly in the laser's correction grid, **adds** the offset and flips. | offsets, bit resolutions, a grid, and your `GridAssumptions` |
| `CorrectionKind::Grid`, `CorrectionKind::Geometric` | Not served by this version: `CorrectionUnavailable::NotSupported(kind)`. | |

The library never applies a kind you did not ask for. `CorrectionKind::is_supported()` tells you which kinds it serves.

## Step 2: build the request

```rust
use build_log::{open, ReadContext, ReadSelection, StateRows};
use build_log::processing::{
    correct_xy, CorrectionAssumptions, CorrectionKind, CorrectionRequest, PositionStreams,
};

let opened = open("build.h5")?;
let source = opened.source();
let layer = source.layers()?[0];
let detail = source.layer_meta(layer)?;
let laser = &detail.lasers[0];

let assumptions = CorrectionAssumptions::new(CorrectionKind::Identity)
    .with_streams(PositionStreams::both());
let request = CorrectionRequest::new(layer, laser.key.clone(), assumptions)
    .with_selection(ReadSelection::new().with_stride(1).with_rows(StateRows::All));
```

- `CorrectionRequest::new` asks for every row, with no overrides. The kind is required.
- `with_selection` chooses the rows; [Selecting samples](selecting-samples.md) explains selections.
- `PositionStreams::new(false, true)` asks for the actual stream only. The stream you do not ask for takes the other stream's resolution, so a 16-bit stream read alone is not scaled up to the other stream's 20 bits (the mirror rule).
- The request is immutable and implements `Eq` and `Hash`, so it can key a cache.

## Step 3: overrides and flips

`CorrectionOverride` (in the model, `build_log::CorrectionOverride`) holds the values the user set. A value that is set replaces the file's value for this request and has the origin `Origin::Overridden`. A value that is not set is the file's.

```rust
use build_log::CorrectionOverride;

let overrides = CorrectionOverride::new()
    .with_field_size_x_mm(500.0)
    .with_rotation_deg(0.0)        // a V16 file records no rotation: Identity needs one
    .with_actual_bit_resolution_y(16)
    .with_flip_x(true);
let request = request.with_override(overrides.clone());
```

| Rule | Meaning |
|---|---|
| Override over file | Your value wins, even where the file has none. |
| No silent default | A value neither gives is absent, and a kind that needs it is `BadCalibration(Missing { name })`. Fill the gap with an override if you have an answer. |
| Flips | The files carry no flip. A flip you do not set is **off**, with origin `Origin::Defaulted`. `with_flip_x(false)` is a setting: its origin is `Overridden`, and the override is not empty. |
| Offsets as recorded | An offset is used as the file records it. A V16 file's offsets have the opposite sign to V17's; the library does not change them. |
| BitsGrid ignores some values | A BitsGrid does not use the field sizes or the rotation. `Applied::ignored_overrides()` names the ones you set that it ignored. |

The full entry is [CorrectionOverride](../../reference/model/params-overrides.md#correctionoverride).

## Step 4: for a BitsGrid, say what the file does not

No file states how to read a grid. You give `GridAssumptions`; each one is a final answer, not a hint.

```rust
use build_log::GridRole;
use build_log::processing::{
    CorrectionAssumptions, CorrectionKind, GridAssumptions, GridAxes, GridBoundsOverride,
    GridDomain, GridValueDomain,
};

// the reference answers: the file's field sizes for the guess (400 where none),
// and X's actual bit resolution for the domain (20 where none or out of range)
let parameters = source.overview()?
    .lasers
    .iter()
    .find(|l| l.key == laser.key)
    .and_then(|l| l.parameters.clone());
let file = parameters.unwrap_or_default();
let field = |q: &Option<build_log::Quantity>| q.as_ref().map_or(400.0, |q| q.value);
let bits = file.galvo_x.actual_bit_resolution
    .and_then(|r| u32::try_from(r).ok())
    .filter(|r| (1..=32).contains(r))
    .unwrap_or(20);

let grid = GridAssumptions::new(
    GridValueDomain::GuessLikeVision {
        field_size_x_mm: field(&file.scanner.field_size_x),
        field_size_y_mm: field(&file.scanner.field_size_y),
    },
    GridRole::Inverse,
    GridAxes::FileAxis0IsX,
    GridDomain::SymmetricBits { bits },
)
.with_bounds(GridBoundsOverride::new());

let assumptions = CorrectionAssumptions::new(CorrectionKind::BitsGrid).with_grid(grid);
```

| Assumption | Choices |
|---|---|
| Values | `GridValueDomain::Bits` (you know), or `GuessLikeVision { field_size_x_mm, field_size_y_mm }`: the grid is bits if its forward grid's largest finite absolute value is above four times the larger field size. A millimetre grid is `GridUnusable::NotInBitsDomain`. |
| Lookup | The `GridRole` of the grid that holds the lookup: `GridRole::Inverse` in the reference files. |
| Axes | `GridAxes::FileAxis0IsX`. |
| Domain | `GridDomain::SymmetricBits { bits }`, `bits` in `1..=32`. |
| Bounds | `GridBoundsOverride`: each bound you set replaces the grid's after its NaN border was trimmed. |

Without `with_grid`, a BitsGrid is `CorrectionUnavailable::Grid(GridUnusable::NotGiven)`.

## Step 5: call `correct_xy` and read the result

```rust
use build_log::processing::PositionStream;

match correct_xy(source, &request, None, &ReadContext::new())? {
    Ok(corrected) => {
        println!("{} rows, kind {}", corrected.n(), corrected.applied().kind().name());
        if let Some(commanded) = corrected.commanded() {
            // commanded.stage() is Stage::Corrected
            println!("x[0] = {} mm, y[0] = {} mm", commanded.x_mm()[0], commanded.y_mm()[0]);
        }
        for finding in corrected.inputs().findings() {
            println!("note: {finding:?}");
        }
    }
    Err(reason) => println!("no correction: {reason}"),
}
```

| Accessor of `CorrectedLaser` | Returns |
|---|---|
| `n()` | The rows of each given stream: the shortest given stream. |
| `commanded()`, `actual()` | `Option<&CorrectedXy>`: `None` for a stream not asked for or with no X and Y rows. |
| `applied()` | The kind applied (always the one asked for) and the ignored overrides. |
| `inputs()` | Every value used, with its origin, and the findings (`NarrowerDataset`, `AbsentStreamMirrored`). |
| `correction()` | The `XyCorrection`, to apply to more codes. |
| `grid()` | The BitsGrid lookup, to keep for the next layer. |

## Handling refusals and absences

`correct_xy` returns `Result<Result<CorrectedLaser, CorrectionUnavailable>, Error>`:

- **`Err(Error)`** is a real failure: a layer or a laser the build does not hold, a corrupt file, a failed read, a cancelled read. Stop or report it.
- **`Ok(Err(reason))`** is an expected absence. Show it and go on.

| `CorrectionUnavailable` | Typical cause | A reasonable response |
|---|---|---|
| `NotSupported(kind)` | `Grid` or `Geometric` | Run your own path for that kind. |
| `LaserNotInLayer` | The laser is in other layers only | Skip the laser in this layer. |
| `NoPositionStream` | You asked for neither stream | Fix the request. |
| `FilterNeedsState` | A laser-on or laser-off filter, and no state channel | Ask again with `StateRows::All`, or skip. |
| `NoPositionRows` | No X and Y rows after the selection | Skip the laser (the reference drops it). |
| `Grid(reason)` | The grid is missing, unreadable, in millimetres, or not repairable | Fall back to Identity and warn, as the reference does. |
| `BadCalibration(problem)` | A value is missing, not finite, or a resolution is outside `1..=32` | Supply an override, or drop the laser. |

The fallback from a BitsGrid to Identity is yours to make, explicitly:

```rust
use build_log::processing::{CorrectionUnavailable, CorrectionKind, CorrectionAssumptions};

let bits_grid = CorrectionRequest::new(layer, laser.key.clone(),
    CorrectionAssumptions::new(CorrectionKind::BitsGrid).with_grid(grid));
let corrected = match correct_xy(source, &bits_grid, None, &ReadContext::new())? {
    Ok(corrected) => Some(corrected),
    Err(CorrectionUnavailable::Grid(reason)) => {
        eprintln!("laser {}: correction not applied: {reason}", laser.key.number);
        let identity = CorrectionRequest::new(layer, laser.key.clone(),
            CorrectionAssumptions::new(CorrectionKind::Identity));
        correct_xy(source, &identity, None, &ReadContext::new())?.ok()
    }
    Err(_) => None, // drop the laser
};
```

`CorrectionUnavailable`, `GridUnusable` and `CalibrationProblem` are `#[non_exhaustive]`: match them with a wildcard arm.

## Reusing a `BitsGridLookup` across layers

A grid is about a megabyte, and `correct_xy` reads it on every call when you pass `None`. Keep the lookup that a result gives and hand it to the next layer of the **same laser with the same grid assumptions**:

```rust
use std::collections::HashMap;
use build_log::LaserKey;
use build_log::processing::{BitsGridLookup, GridAssumptions};

let mut lookups: HashMap<(LaserKey, GridAssumptions), BitsGridLookup> = HashMap::new();

for &layer in source.layers()?.iter() {
    let request = CorrectionRequest::new(layer, laser.key.clone(), assumptions);
    let key = (laser.key.clone(), grid);
    let kept = lookups.get(&key);
    if let Ok(corrected) = correct_xy(source, &request, kept, &ReadContext::new())? {
        if let Some(lookup) = corrected.grid() {
            lookups.entry(key).or_insert_with(|| lookup.clone()); // cheap: the nodes are shared
        }
        // use corrected
    }
}
```

- A lookup passed in is used as it is; the grid is not read again.
- Cloning a lookup copies no node.
- Drop the cache when the file changes.
- `laser_position` takes the same `lookup` argument.

## The whole position in one call

`laser_position` corrects X and Y and converts Z **over one choice of rows**, so the three axes are the same samples and a state filter reads the state once. Each part keeps its own result.

```rust
use build_log::processing::{
    laser_position, CorrectionAssumptions, CorrectionKind, PositionRequest, ZAssumptions,
};
use build_log::ZCalibrationOverride;

let z = ZAssumptions {
    field_size_mm: 400.0,
    offset_mm: 0.0,
    bit_resolution: 20,
    narrow_to_stored_width: true,
};
let request = PositionRequest::new(
    layer,
    laser.key.clone(),
    CorrectionAssumptions::new(CorrectionKind::Identity),
    z,
)
.with_selection(selection)
.with_override(overrides.clone())
.with_z_override(ZCalibrationOverride::new());

let position = laser_position(source, &request, None, &ReadContext::new())?;
match (position.xy(), position.z()) {
    (Ok(xy), Ok(z)) => { /* serve the laser whole */ }
    (Err(why), Ok(_)) => println!("Z only: {why}"),
    (Ok(_), Err(why)) => println!("X and Y only: {why}"),
    (Err(a), Err(b)) => println!("nothing: {a}; {b}"),
}
```

- The streams of the request (`with_streams`) are used for both parts. They replace the streams of the `CorrectionAssumptions` you pass.
- **Each Z series is its own outcome.** A Z channel the layer does not record is `ZSeriesAbsent::NoChannel`; a Z dataset that cannot be read is `ZSeriesAbsent::Unreadable`. Neither loses the laser's X and Y.
- **Z is not cut to the length of X and Y.** Each Z series comes back at its own length, with its native index in `ZSamples::rows()`.
- Whether a laser with one part missing is served is your decision.

For Z alone, call `convert_z` with a `ZRequest`; see [Position accessors](../../reference/processing/position-accessors.md#convert_z).

## Correcting codes you already hold

Without a file, resolve the inputs and build the correction yourself. This is what `correct_xy` does after it has read the codes.

```rust
use build_log::processing::{
    resolve_correction_inputs, CorrectionAssumptions, CorrectionKind, PositionStream,
    StoredXyWidths, XyCorrection,
};

let widths = StoredXyWidths::of_channels(&laser.channels);
let inputs = resolve_correction_inputs(
    parameters,
    &widths,
    &overrides,
    &CorrectionAssumptions::new(CorrectionKind::Identity),
)?;
let correction = XyCorrection::new(inputs)?;
let commanded = correction.correct(PositionStream::Commanded, &x_codes, &y_codes)?;
```

For a BitsGrid, build the lookup with `BitsGridLookup::read(source, &laser.key, &parameters, &grid, &context)` (or `from_nodes` for nodes you hold) and call `XyCorrection::with_grid(inputs, lookup)`. `XyCorrection::new` on BitsGrid inputs is `Grid(GridUnusable::NotGiven)`.

## Avoiding copies

The accessors are written so that a stream is not copied on its way to you:

1. Each column is read at `f64` and taken with `ColumnData::into_f64_vec`: the column's own buffer when nothing else holds it, a copy only when a cache or a slice does.
2. The codes are corrected in place in that buffer.
3. `CorrectedLaser::into_streams()` and `CorrectedXy::into_parts()` move the vectors out. So do `ConvertedZ::into_outcomes()`, `ZSamples::into_parts()` and `LaserPosition::into_parts()`.

```rust
let n = corrected.n();                 // read what you need first
let applied = corrected.applied().clone();
let (commanded, actual) = corrected.into_streams();
if let Some(commanded) = commanded {
    let (x_mm, y_mm) = commanded.into_parts(); // the buffers the reads made
}
```

For codes you hold, `XyCorrection::correct_in_place` converts your buffers with no allocation; `correct` copies them first.

## Pitfalls

- **Do not expect a fallback.** A BitsGrid whose grid cannot be used is `Grid(reason)`, never an Identity result. Make the fallback yourself if you want one.
- **The offset has opposite signs in the two kinds.** Identity subtracts it, BitsGrid adds it, as in the reference implementation. Do not "fix" one to match the other.
- **A flip set to `false` is a setting.** It makes the override non-empty and changes its hash. Leave the flip unset for the file's behaviour (off).
- **The rotation is applied to raw codes**, before scaling and offset, and uses the platform's sine and cosine. A rotation that is not a multiple of 90° can differ in the last bit between platforms.
- **A V16 laser has no rotation.** Identity refuses it with `Missing { name: "scanner.rotation" }`; set `with_rotation_deg` if you have an answer. BitsGrid does not need it.
- **A stream that is not given is `None`**, not NaN or zeros. Fill it yourself if your consumer needs a placeholder.
- **Reuse a lookup only for the same laser and the same `GridAssumptions`.** The library cannot tell that a kept lookup belongs to another laser.
- **Do not shift before you correct.** The corrected millimetres are what the shift moves.
- **The X and Y result has no native index.** The rows are the selection's rows cut to `n()`. Use `ZSamples::rows()` or `BuildSource::laser_rows` if you need indices.

## Next

[Processing: beam and spot size](processing-beam-spot.md): resolve a laser's beam and compute its spot size.

## See also

- [XY correction](../../reference/processing/xy-correction.md): reference for `correction_inputs`, `bits_grid` and `xy_correction`, the vendored corrector and the vectors.
- [Position accessors](../../reference/processing/position-accessors.md): reference for `correct_xy`, `convert_z` and `laser_position`.
- [Processing: Z and time](processing-z-time.md): the Z conversion and the time shift.
- [Parameters and overrides](../../reference/model/params-overrides.md): `CorrectionOverride`, `ZCalibrationOverride` and the parameter snapshot.
- [Events, images and grids](../../reference/model/events-images-grids.md): `CorrectionGrid` and `GridRole`.
- [Processing internals](../contributors/processing-internals.md): how the correction is designed and verified.
- Source: [correction_inputs.rs](../../../../rust/processing/src/correction_inputs.rs), [bits_grid.rs](../../../../rust/processing/src/bits_grid.rs), [xy_correction.rs](../../../../rust/processing/src/xy_correction.rs), [xy_access.rs](../../../../rust/processing/src/xy_access.rs), [z_access.rs](../../../../rust/processing/src/z_access.rs), [position_access.rs](../../../../rust/processing/src/position_access.rs), and the tests [xy_access_memory.rs](../../../../rust/processing/tests/xy_access_memory.rs) and [position_access_memory.rs](../../../../rust/processing/tests/position_access_memory.rs).
