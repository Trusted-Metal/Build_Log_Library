# Processing: Z and time

This page shows how to bring a laser's raw Z codes to millimetres and how to shift its position series in time by the scanner card's timing offsets. Both steps live in the Processing layer. You can convert the Z of a laser from a file in one call with `convert_z`, or run each step yourself on values that you have already read through the model.

## Before you start

The Processing layer is the crate `build-log-processing`. The facade re-exports it as `build_log::processing` when you turn on the `processing` feature. Opening a file needs the `hdf5` feature, which is on by default.

```toml
[dependencies]
build-log = { git = "<repository URL>", tag = "<release tag>", features = ["processing"] }
```

The processing functions take model values and plain numbers only. They do not open files and do not need HDF5, so they also run on a source that you built in memory. [Getting started](../04-getting-started.md) explains the dependency and the features.

## The principle: the library reports, the caller decides

Every value that the processing functions produce says where it came from. When the file does not hold a value, the library does not invent one:

1. **An absent value is reported as absent.** `resolve_z_calibration` returns `None` for a field size that neither you nor the file gave. It does not return 400 mm or 0.
2. **There are no hidden defaults.** Wherever an answer is needed and the file is silent, the function takes it from an object that you pass in, such as `TimingFallbacks`. Every field of that object is required, so each decision is visible at the call site.
3. **A value that you supplied is marked.** A value taken from your fallbacks has the origin `Origin::CallerSupplied`, an override has `Origin::Overridden`, and a value that is the file's own has no origin (`None`), or the origin that the reader recorded for it.
4. **A refusal is a reason, not a decision.** If a Z series cannot be converted or a series cannot be shifted, you get a `ZRefusal` or a `ShiftRefusal`. What that means for the laser (drop it, keep its X and Y, show a warning) is up to you.

The table lists what you decide in this part of the pipeline.

| Question | Where the library reports it | Where you answer it |
|---|---|---|
| Z field size, offset or bit resolution missing | `None` from the `ZCalibration` accessors | The numbers you pass to `ZConverter::new` |
| Convert a series at the narrower width of its stored type? | `StoredWidths` | The resolution you pass to `ZConverter::new` |
| Unit of a sample period that the file states without a unit | the period stays a number in the parameter snapshot | `RecordedTiming::with_native_period_s` (in seconds) |
| Offset missing, unreadable, or with an unknown unit | `OffsetReading` | `TimingFallbacks` |
| Galvo protocol unknown, so the sign is unknown | `TimingResolution::convention` is `None` | `TimingFallbacks::unrecognised_protocol` |
| Time of the first sample | not reported | the `origin_s` argument of `timestamps` |
| Mirror a commanded offset override onto the actual offset? | not applied | the `TimingOverride` you pass |
| What to do with a refused series | `ZRefusal`, `ShiftRefusal` | your code |

## Stages

A laser's data goes through named stages, in this order. A result names the last stage that was applied to it, so you can tell a raw value from a converted, corrected or shifted one.

| `Stage` | `Stage::name()` | Meaning | Produced by |
|---|---|---|---|
| `Stage::Raw` | `"raw"` | As stored in the file, after the read selection | the read functions of the model |
| `Stage::Physical` | `"physical"` | In physical units: Z codes converted to millimetres | `ZConverter`, `convert_z` (Z only) |
| `Stage::Corrected` | `"corrected"` | X and Y corrected and converted to millimetres | `XyCorrection`, `correct_xy` (X and Y only) |
| `Stage::Shifted` | `"shifted"` | Moved in time by the scanner card's timing offsets | `shift_series` |

`Stage` derives `Ord`, so `Stage::Raw < Stage::Physical < Stage::Corrected < Stage::Shifted`. The enum is `#[non_exhaustive]`: match it with a wildcard arm.

The two kinds of axis take different paths. **Z goes from physical to shifted**: it has no correction grid. **X and Y go from raw to corrected, then to shifted**: the correction comes before the shift. The correction of X and Y is in [Processing: XY correction](processing-xy-correction.md).

```mermaid
flowchart LR
    R["Raw"] -->|"Z: this page"| P["Physical"]
    R -->|"X, Y: XY correction"| C["Corrected"]
    P --> S["Shifted"]
    C --> S
```

## Two paths for Z

| Path | Use it when | How |
|---|---|---|
| **The accessor** | You want a laser's Z in millimetres from a file, in one call. | [`convert_z`](#the-accessor-convert_z), below. |
| **The pieces** | You hold the codes already, or need to control each step. | Steps 1 to 3 of this page. |

Both paths give the same numbers. The time shift (steps 4 to 6) is the same for both.

### The accessor: `convert_z`

`convert_z(source, &ZRequest, context)` chooses the laser's rows once, resolves the Z calibration with your `ZAssumptions`, builds a converter per series and converts the codes in place. It returns `Result<Result<ConvertedZ, ZUnavailable>, Error>`.

```rust
use build_log::processing::{convert_z, ZAssumptions, ZRequest, ZSeriesOutcome};
use build_log::{ReadContext, ReadSelection, StateRows, ZCalibrationOverride};

let z = ZAssumptions {
    field_size_mm: 400.0,
    offset_mm: 0.0,
    bit_resolution: 20,
    narrow_to_stored_width: true,
};
let request = ZRequest::new(layer, laser.key.clone(), z)
    .with_selection(ReadSelection::new().with_stride(1).with_rows(StateRows::All))
    .with_z_override(ZCalibrationOverride::new().with_field_size_z_mm(100.0));

match convert_z(source, &request, &ReadContext::new())? {
    Ok(converted) => {
        // converted.stage() is Stage::Physical; converted.used() is the calibration with origins
        if let ZSeriesOutcome::Converted(samples) = converted.commanded() {
            let times = build_log::processing::timestamps(samples.rows(), 0.0, 1e-5);
            // shift samples.values() with shift_series (step 6)
        }
    }
    Err(reason) => println!("no Z: {reason}"), // ZUnavailable
}
```

- **Both series are checked**, even when you ask for one with `with_streams`. The first refusal (commanded first) is `ZUnavailable::ZRefused`.
- **Each series has its own outcome:** `Converted(ZSamples)`, `Absent(ZSeriesAbsent)` (no channel, or a dataset that cannot be read) or `NotAsked`. An absent series does not lose the other.
- **Each series keeps its own length** and its own `NativeIndex` (`ZSamples::rows()`).
- **It does not shift.** Shift the values yourself with steps 4 to 6.

To get the corrected X and Y and the converted Z of a laser on the same rows in one call, use [`laser_position`](../../reference/processing/position-accessors.md#laser_position). The full reference is [Position accessors](../../reference/processing/position-accessors.md).

## The flow

```mermaid
flowchart TD
    A["open(path)"] --> B["layer_meta(layer): the laser and its channels"]
    B --> C["laser_rows(layer, laser, selection)"]
    C --> D["read_rows at F64: Z codes and NativeIndex"]
    B --> E["StoredWidths::of_channels"]
    P["LaserParameters + ZCalibrationOverride"] --> F["resolve_z_calibration"]
    F --> G["caller: fallbacks and width rule"]
    E --> G
    G --> H["ZConverter::new, one per series"]
    D --> I["ZConverter::to_mm"]
    H --> I
    D --> J["timestamps(native index, origin, period)"]
    P2["RecordedTiming + TimingOverride + TimingFallbacks"] --> K["resolve_timing"]
    I --> L["shift_series"]
    J --> L
    K --> L
    L --> M["ShiftedSeries: Stage::Shifted"]
```

The rest of this page follows the flow step by step. The snippets come from the repository's vector tests, which run the whole flow on small test files and compare every value bit for bit with a reference implementation.

## Step 1: read the Z codes of a laser

Choose the rows of the laser once with a `ReadSelection`, then read each Z channel through those rows at `f64`. Keep the `NativeIndex` of the rows: the time shift needs it. [Selecting samples](selecting-samples.md) explains selections.

```rust
use build_log::{
    open, Axis, ChannelKind, ColumnRequest, Precision, ReadContext, ReadSelection, StateRows,
};

let opened = open("build.h5")?;
let source = opened.source();
let layer = source.layers()?[0];
let detail = source.layer_meta(layer)?;
let laser = &detail.lasers[0];

let selection = ReadSelection::new().with_stride(1).with_rows(StateRows::All);
let rows = source.laser_rows(layer, &laser.key, &selection, &ReadContext::new())?;

let channel = laser
    .channels
    .iter()
    .find(|c| c.kind == ChannelKind::CommandedPosition { axis: Axis::Z })
    .expect("the laser has a commanded Z");
let request = ColumnRequest::new(layer, Some(laser.key.clone()), channel.key.clone())
    .with_precision(Precision::F64);
let cut = source.read_rows(&request, &rows, &ReadContext::new())?;
let commanded_codes: Vec<f64> = cut.values.as_f64().expect("read at f64").to_vec();
let native_index = cut.native_index;
```

Read the actual Z (`ChannelKind::ActualPosition { axis: Axis::Z }`) the same way.

## Step 2: resolve the Z calibration

`resolve_z_calibration` puts your `ZCalibrationOverride` over the values in the laser's parameter snapshot. It never defaults, narrows or refuses anything.

| Value | Sources, in order | If neither gives one |
|---|---|---|
| Z field size (mm) | your override, then the file | absent |
| Z offset (mm) | the file only: there is no override of the offset | absent |
| Bit resolution of the commanded Z | your override, then the file | absent |
| Bit resolution of the actual Z | your override, then the file | absent |

The numbers are read as millimetres and bits whatever unit the file states for them. The stated unit stays in the parameter snapshot if you want to check it.

```rust
use build_log::ZCalibrationOverride;
use build_log::processing::{resolve_z_calibration, Resolved, StoredWidths};

let build = source.build()?;
let parameters = build.laser(&laser.key).and_then(|l| l.parameters.as_ref());

let overrides = ZCalibrationOverride::new().with_field_size_z_mm(100.0);
let calibration = resolve_z_calibration(parameters, &overrides);

if let Some(field) = calibration.field_size_mm() {
    // field.value() is 100.0, field.origin() is Some(&Origin::Overridden)
}
let offset: Option<f64> = calibration.offset_mm().map(Resolved::value);

// the width in bits of each stored Z channel (int16 is 16, int32 is 32)
let widths = StoredWidths::of_channels(&laser.channels);
```

Each value is a `Resolved<T>`: `value()` gives the number and `origin()` says where it came from. `None` from `origin()` is the file's own value. A version's own origin, such as the single resolution that a V16 file holds for every axis, is kept.

`ZCalibrationOverride` is an immutable value object. Every field is an `Option`, where `None` means "not overridden", which is not the same as zero. Two overrides are equal only if their numbers have the same bits, so they can key a cache. The `values()` method lists what is set, by name.

## Step 3: apply your answers and build a converter per series

Now decide what an absent value means and build one `ZConverter` for each series. The snippet uses the answers of the reference implementation: 400 mm, 0 mm and 20 bits, and a series is converted at the width of its stored type when that width is smaller than the calibrated resolution.

```rust
use build_log::processing::{ZConverter, ZSeries};

const FIELD_SIZE_Z_MM: f64 = 400.0;
const OFFSET_Z_MM: f64 = 0.0;
const BIT_RESOLUTION: i64 = 20;

fn resolution(calibrated: Option<i64>, stored_width: Option<u32>) -> i64 {
    let calibrated = calibrated.unwrap_or(BIT_RESOLUTION);
    match stored_width {
        Some(width) if i64::from(width) < calibrated => i64::from(width),
        _ => calibrated,
    }
}

let field_size = calibration.field_size_mm().map_or(FIELD_SIZE_Z_MM, Resolved::value);
let offset = calibration.offset_mm().map_or(OFFSET_Z_MM, Resolved::value);

let commanded = ZConverter::new(
    ZSeries::Commanded,
    field_size,
    offset,
    resolution(calibration.commanded_resolution().map(Resolved::value), widths.commanded),
);
let actual = ZConverter::new(
    ZSeries::Actual,
    field_size,
    offset,
    resolution(calibration.actual_resolution().map(Resolved::value), widths.actual),
);

// one policy: drop the laser when either series is refused, checking the commanded one first
let (Ok(commanded), Ok(actual)) = (commanded, actual) else {
    return Ok(()); // or keep the laser's X and Y: the choice is yours
};
let commanded_mm: Vec<f64> = commanded_codes.iter().map(|c| commanded.to_mm(*c)).collect();
```

### The formula

```text
mm = code × field_size / (2^resolution − 1) − offset
```

- The largest code of a resolution is `2^resolution − 1`, not `2^(resolution − 1)`.
- The offset is subtracted after the scaling.
- A negative code is converted as it is (no clamp), and a signed zero is kept.
- The operations run in this order so that the result has the same bits as the reference implementation.

### What `ZConverter::new` refuses

`ZConverter::new(series, field_size_mm, offset_mm, resolution)` checks in this order and returns the first failure as a `ZRefusal`:

1. the field size must be finite (`ZRefusal::NotFinite { name: "field_size_z", .. }`);
2. the offset must be finite (`ZRefusal::NotFinite { name: "offset_z", .. }`);
3. the resolution of the series must be in `MIN_BIT_RESOLUTION..=MAX_BIT_RESOLUTION`, that is `1..=32` (`ZRefusal::ResolutionOutOfRange { name, resolution }`, where `name` is `"commanded Z"` or `"actual Z"`).

A field size of zero or less is **not** refused: zero gives 0 mm for every code, and a negative size mirrors the result. Each series is checked on its own, so a bad commanded resolution does not affect the actual converter. `ZRefusal` implements `std::error::Error` and `Display`.

`ZConverter::resolution()` returns the resolution the series converts at.

### Converting one code: `bits_to_mm`

`bits_to_mm(axis, code, field_size_mm, resolution, offset_mm)` applies the same formula to one code. It takes the axis so that X and Y can be added without changing its shape; today `Axis::X` and `Axis::Y` return `ZRefusal::AxisNotBuilt`. X and Y are converted inside the correction instead: see [Processing: XY correction](processing-xy-correction.md). It refuses only a resolution outside `1..=32`; use a `ZConverter` if you also want non-finite numbers refused.

## Step 4: make the timestamps

The shift works on the times of the kept rows. `timestamps` computes them from the native index:

```text
t = origin_s + native_index × native_period_s
```

```rust
use build_log::processing::timestamps;

let period_s = 1e-5; // the native sample period in seconds, as you read it
let times = timestamps(&native_index, 0.0, period_s);
```

- **The index is the native one**, so a strided or filtered row keeps its true time, and a state filter leaves gaps in the time axis.
- **The origin is yours.** The reference implementation uses the `Start_Time` attribute of the laser's group when there is one and `0` otherwise. V17 files write `Start_Laser_Time`, so every V17 laser starts at `0` there.

## Step 5: resolve the timing offsets

`resolve_timing(&RecordedTiming, &TimingOverride, &TimingFallbacks)` returns a `TimingResolution`: the native period, the card's sign convention and both offsets in seconds, each with its origin.

### What the file recorded: `RecordedTiming`

`RecordedTiming::from_parameters(parameters)` takes the two offsets (whole numbers of native steps), the origins the reader recorded for them, and the protocols of the X and Y galvos from a laser's parameter snapshot. It does **not** take the sample period, because a V17 file states no unit for it (it writes `10.0`). Give the native period yourself, in seconds:

```rust
use build_log::processing::RecordedTiming;
use build_log::Origin;

let recorded = RecordedTiming::from_parameters(parameters)
    .with_native_period_s(1e-5)
    // say so when the unit was your reading and not the file's
    .with_native_period_origin(Origin::CallerSupplied);
```

`RecordedTiming::new()` is a laser the file says nothing about. The builders `with_commanded`, `with_actual` and `with_protocols` set the parts by hand. `RecordedOffset::steps(n)`, `RecordedOffset::text(s)` and `RecordedOffset::absent()` make one offset, and `with_origin` adds the reader's origin.

### What the format means

These rules are applied by the library:

| Rule | Meaning |
|---|---|
| A bare number is native steps | `50` with a native period of 10 µs is 500 µs. |
| Text with a unit is a time | `parse_offset_text` reads `s`, `sec`, `ms`, `us`, `µs` (micro sign U+00B5) and `ns`, in any case, and then ignores the period. The Greek letter mu (U+03BC) is not a micro sign: `10 μs` is an unknown unit. |
| Quotes | One pair of `"` or `'` around the text is removed. |
| The sign depends on the galvo protocol | `card_convention`: an `XY2` anywhere in the X or Y protocol text (any case) means the card stores offsets in the shifter's own convention (`CardConvention::AsShifter`, sign `+1`). Otherwise an `SL2` means the opposite convention (`CardConvention::OppositeToShifter`, sign `−1`, the offset is negated). Otherwise `None`. |
| The shifter's convention | `t' = t + offset`: a positive offset shifts a series forward. |
| Your override | `TimingOverride` holds steps. It is multiplied by the native period, replaces the file's value, and is **not** signed: you type it in the shifter's convention. An override of `0` is an override. |

`parse_offset_text` returns a `ParsedOffset`: `Steps(f64)`, `Time { seconds }`, `UnknownUnit { value, unit }` or `Unparsed`.

### Your answers: `TimingFallbacks`

`TimingFallbacks` has five required fields. A value taken from it has the origin `Origin::CallerSupplied`.

| The file | Reported as | Field |
|---|---|---|
| no offset | `OffsetReading::Absent { why }`, with the reader's reason if it recorded one | `absent_offset_s` (seconds, shifter's convention, not signed) |
| text that is not a number | `OffsetReading::Unparsed { text }` | `unparsed_offset_s` (seconds, not signed) |
| a number with an unknown unit | `OffsetReading::UnknownUnit { unit }` | `unknown_unit`: `UnknownUnitAs::Steps` or `UnknownUnitAs::Seconds`; the card's sign still applies |
| a protocol that is neither XY2 nor SL2, or none | `convention()` is `None` | `unrecognised_protocol` |
| no native period, or one not above 0 | `native_period().origin()` is `CallerSupplied` | `sample_period_s` |

```rust
use build_log::TimingOverride;
use build_log::processing::{
    resolve_timing, CardConvention, OffsetReading, TimingFallbacks, UnknownUnitAs,
};

// the answers of the reference implementation
let fallbacks = TimingFallbacks {
    sample_period_s: 1e-5,
    absent_offset_s: 0.0,
    unparsed_offset_s: 0.0,
    unknown_unit: UnknownUnitAs::Steps,
    unrecognised_protocol: CardConvention::OppositeToShifter,
};

let user = TimingOverride::new().with_commanded_offset_steps(12.0);
let timing = resolve_timing(&recorded, &user, &fallbacks);

assert_eq!(timing.commanded().seconds().origin(), Some(&Origin::Overridden));
// the file's own reading is reported even when it was overridden
assert_eq!(timing.commanded().file(), &OffsetReading::Steps);
// the actual offset keeps the file's value: the library does not mirror the override
assert_eq!(timing.actual().seconds().origin(), None);
```

`TimingFallbacks`, like the overrides, compares and hashes by the bits of its numbers, so `0.0` and `-0.0` are different answers and it can be part of a cache key.

### Reading the result

| Accessor of `TimingResolution` | Returns |
|---|---|
| `native_period()` | `&Resolved<f64>`: the native period in seconds |
| `convention()` | `Option<CardConvention>` from the protocols |
| `sign()` | `&Resolved<f64>`: `1.0` or `-1.0`; origin `None` when the protocols decided, `CallerSupplied` when you did |
| `commanded()`, `actual()` | `&ResolvedOffset`; its `seconds()` is the offset in the shifter's convention, and `file()` is the `OffsetReading` of the file's own value |

### Applying an override yourself: `apply_override`

If you already have an offset in seconds and in the shifter's convention, `apply_override(file_seconds, override_steps, native_period_s)` gives `steps × period` with the origin `Overridden`, or the file's value unchanged when `override_steps` is `None`. `resolve_timing` makes this step for each offset.

## Step 6: shift the position series

`shift_series(&timing, &kind, &times, &values)` shifts one position series by the offset that belongs to it: a commanded position by the commanded offset and an actual position by the actual offset. The values keep their unit. **Shift X and Y after you correct them**: the corrected millimetres from [`correct_xy`](processing-xy-correction.md) are what the shift moves.

```rust
use build_log::processing::{shift_series, ShiftRefusal};

let kind = ChannelKind::CommandedPosition { axis: Axis::Z };
match shift_series(&timing, &kind, &times, &commanded_mm) {
    Ok(shifted) => {
        // shifted.stage() is Stage::Shifted
        // shifted.offset().seconds() is the offset used, with its origin
        let values: Vec<f64> = shifted.into_values();
    }
    // one policy: a laser of fewer than two samples is kept unshifted
    Err(ShiftRefusal::TooFewSamples { .. }) => { /* keep commanded_mm as it is */ }
    // ShiftRefusal implements std::error::Error and Display
    Err(other) => eprintln!("the commanded Z is not shifted: {other}"),
}
```

`ShiftedSeries` gives `stage()`, `kind()`, `values()`, `into_values()` and `offset()`.

### How the shift works

The sample at time `t` takes the value that the signal has at `t + offset`:

1. If `t + offset` is inside the time axis, the value is interpolated linearly between the two samples around it, or is the stored sample when it falls exactly on one.
2. If it is outside, the value is extrapolated with the least-squares line through the first (or last) `SHIFT_FIT_N` samples. `SHIFT_FIT_N` is 50.
3. A shift smaller than `1e-15` s returns the values unchanged.
4. A time in a gap of the axis (rows removed by a state filter) is interpolated across the gap.

The results are the same as the reference implementation's, bit for bit.

### What `shift_series` refuses

| `ShiftRefusal` | When |
|---|---|
| `NotAPosition { kind }` | The series is not a commanded or actual position. Power and state are the true laser-on signal and are never shifted. |
| `TooFewSamples { samples }` | Fewer than two samples: a line needs two. |
| `LengthMismatch { timestamps, values }` | The series and its timestamps differ in length. The library refuses rather than returning the series unchanged. |

### The bare shifter: `shift_channel`

`shift_channel(timestamps, values, shift_seconds, fit_n)` is the algorithm without the stage: any shift in seconds, any fit size (taken as at least 2 and at most the number of samples). It does not check the channel kind. With one sample it keeps the value for a forward shift and refuses a backward one with `TooFewSamples`.

## Pitfalls

- **Do not treat "absent" as zero.** `None` from `ZCalibration` means the file does not have the value. Choose your answer explicitly.
- **Z is converted, not corrected.** It has no correction grid, whatever correction kind X and Y use, and goes from `Physical` straight to `Shifted`.
- **The offset of Z has no override.** `ZCalibrationOverride` has a field size and two resolutions only.
- **A resolution is not checked by the resolver.** `resolve_z_calibration` returns `0` or `-4` as given; `ZConverter::new` refuses it. If you narrow to the stored width first, an override of 33 bits on a channel stored as `int32` becomes 32 and converts.
- **The sample period's unit is your reading.** A V17 file writes `10.0` with no unit. The reference implementation reads a unit-less value above 0.001 as microseconds and a smaller one as seconds. Pass the result in seconds to `with_native_period_s` and mark it with `Origin::CallerSupplied`.
- **Under a stride, pass the native period, not the strided one.** The reference implementation stores `period × stride` and divides it again, which is one unit in the last place off the plain period for some strides. Compute `(period × stride) / stride` if you need the same bits.
- **The library does not mirror overrides.** The reference implementation also uses a commanded override as the actual offset when only the commanded one is set. If you want that, set both fields of the `TimingOverride` before calling `resolve_timing`.
- **Each series uses its own timestamps.** Build them from the native index of that series' rows.
- **Known behaviours of the algorithm, kept on purpose:** a sample whose shifted time is exactly the first or the last timestamp is extrapolated, not read; a large absolute time origin (around 1.7e9 s) can make a uniform axis look non-uniform and take the general path; a NaN spreads to the samples that interpolate from it, and a NaN in a fit window makes every extrapolated sample NaN.

## Next

[Processing: XY correction](processing-xy-correction.md): correct a laser's X and Y, and get its whole position (X, Y and Z) in one call with `laser_position`.

## See also

- [Calibration, Z conversion and stages](../../reference/processing/calibration-z-stage.md): reference for `resolve_z_calibration`, `ZCalibration`, `Resolved`, `StoredWidths`, `ZConverter`, `bits_to_mm`, `ZRefusal` and `Stage`.
- [Position accessors](../../reference/processing/position-accessors.md): reference for `convert_z`, `ZRequest`, `ConvertedZ`, `correct_xy` and `laser_position`.
- [Processing: beam and spot size](processing-beam-spot.md): the spot size, which uses the converted and shifted Z from this page.
- [Timing offsets and time shift](../../reference/processing/timing-time-shift.md): reference for `resolve_timing`, `RecordedTiming`, `TimingFallbacks`, `parse_offset_text`, `card_convention`, `apply_override`, `timestamps`, `shift_series` and `shift_channel`.
- [Parameters and overrides](../../reference/model/params-overrides.md): `ZCalibrationOverride`, `TimingOverride` and the parameter snapshot.
- [Processing internals](../contributors/processing-internals.md): how the stages are designed and verified against the reference vectors.
- Source: [calibration.rs](../../../../rust/processing/src/calibration.rs), [z_conversion.rs](../../../../rust/processing/src/z_conversion.rs), [z_access.rs](../../../../rust/processing/src/z_access.rs), [stage.rs](../../../../rust/processing/src/stage.rs), [timing_offsets.rs](../../../../rust/processing/src/timing_offsets.rs), [time_shift.rs](../../../../rust/processing/src/time_shift.rs), [overrides.rs](../../../../rust/model/src/overrides.rs).
