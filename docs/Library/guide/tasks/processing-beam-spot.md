# Processing: beam and spot size

This page shows how to resolve the beam model of a laser from its parameters and your overrides, and how to compute its spot size at every sample. You can do it in one call through any `BuildSource`, or piece by piece with the resolver and the kernel.

## Before you start

The functions on this page are in `build_log::processing`, which needs the `processing` feature. They read through the model's `BuildSource` trait, so they work on any source (a file, an archive, the mock) and need no HDF5 of their own. Opening a file needs the `hdf5` feature, which is on by default.

```toml
[dependencies]
build-log = { git = "<repository URL>", tag = "<release tag>", features = ["processing"] }
```

The spot size uses the Z in millimetres, shifted in time. [Processing: Z and time](processing-z-time.md) explains those two stages and the principle that runs through this layer: **the library reports and the caller decides**. Absent values are reported as absent, there are no hidden defaults, and every answer for what the file does not say comes from an object that you pass in.

## The concept

The beam is modelled as a Gaussian beam with an elliptical cross-section. At an axial distance `dz` from the waist, the radius along each axis is:

```text
w(dz) = w0 × sqrt(1 + (dz / zR)²)
```

where `w0` is the waist radius and `zR` the Rayleigh length of that axis. The spot area is `π × w_major × w_minor`.

The distance from the waist, the **defocus**, is different for the two series of a laser:

- **Commanded spot.** The Z axis is a dynamic-focus command that follows the field curvature, so the commanded Z is in focus by definition. The commanded spot is displaced from the waist only by the beam's focus shift: its defocus is `−focus_shift` at every sample, and the commanded Z values are not read.
- **Actual spot.** It also carries the Z tracking error: its defocus at sample *i* is `(actual_z[i] − commanded_z[i]) − focus_shift`.

The focus shift is the waist offset plus the thermal-lensing shift of the focal plane.

### Units and conventions

| Quantity | Unit |
|---|---|
| Z, defocus, Rayleigh length, waist offset, thermal shift | millimetres |
| Waist and spot radii | micrometres |
| Spot area | square micrometres |
| Wavelength | nanometres |
| Angles | degrees |

- Overrides and stored values give the waist as a **diameter** (D4σ). The resolved beam and the kernel use the **radius**, which is half of it.
- The major-axis angle is given in the scanner frame. The resolved `axis_angle_deg` is in the build frame: the axis angle plus the scanner rotation, folded into `[0, 180)` degrees, because an ellipse is unchanged by a half turn.
- The sign of the defocus never reaches the output, because it is squared.

## Two paths

```mermaid
flowchart TD
    subgraph High [High level path]
        R["SpotSizeRequest: layer, laser, selection, overrides, SpotSizeAssumptions"] --> S["spot_size(source, request, context)"]
        S --> O1["LaserSpotSize, or SpotSizeUnavailable"]
        B0["spot_size_beam(source, laser, ...)"] --> O2["ResolvedBeam, or BeamUnavailable"]
    end
    subgraph Low [Low level path]
        P["LaserParameters"] --> RB["RecordedBeam::from_parameters"]
        RB --> BI["BeamInput::from_recorded"]
        BI --> RS["resolve_beam"]
        RS --> RBM["ResolvedBeam"]
        Z["Z in mm, converted and shifted"] --> SZ["spot_size_from_z"]
        RBM --> SZ
        SZ --> SP["SpotSize"]
        SH["BeamShape + SpotKernelInput"] --> K["compute_spot_size"]
        K --> SR["SpotSizeResult"]
    end
```

- Use **`spot_size`** when you have a source and want the spot of one laser in one layer. It reads the rows, converts and shifts the Z, resolves the beam and runs the kernel.
- Use **`spot_size_beam`** for the beam alone, without reading a sample: for warnings when a file opens, or a settings panel.
- Use **the pieces** when you already hold the Z, want to inspect each step, or run the kernel on numbers of your own. `resolve_beam_of` combines the three beam steps in one call.

## The user's overrides: `SpotSizeOverride`

`SpotSizeOverride` (in the model, re-exported as `build_log::SpotSizeOverride`) holds the beam values that the user set. A value that is set replaces the file's value for this request; a value that is not set falls through to the file's.

| Field and builder | Unit |
|---|---|
| `waist_major_um`, `waist_minor_um` | waist **diameter**, micrometres |
| `rayleigh_major_mm`, `rayleigh_minor_mm` | millimetres |
| `m2_major`, `m2_minor` | beam quality factor M², no unit |
| `waist_offset_z_mm` | millimetres, the waist relative to the commanded focus |
| `thermal_shift_mm` | millimetres, the thermal-lensing shift of the focal plane |
| `major_axis_angle_deg` | degrees, in the scanner frame |
| `scanner_rotation_deg` | degrees |

Each field has a `with_*` builder of the same name. Like the other overrides, `SpotSizeOverride` is immutable and compares and hashes by the bits of its numbers. It is never validated when you build it: the resolver says whether a value is usable.

```rust
use build_log::SpotSizeOverride;

let overrides = SpotSizeOverride::new()
    .with_waist_major_um(60.0)
    .with_waist_minor_um(50.0)
    .with_rayleigh_major_mm(4.0)
    .with_rayleigh_minor_mm(3.0);
```

## Your answers: `SpotSizeAssumptions`

Everything the file does not say about a spot size is answered in one explicit, immutable and hashable bundle. Every field is required, and you cannot build a `SpotSizeRequest` without it.

| Field | Type | What it answers |
|---|---|---|
| `beam` | `BeamAssumptions` | units the beam values are taken in when the file states none, the value of an absent offset or angle, the M² to assume, what one missing waist means |
| `timing` | `TimingFallbacks` | the timing offsets and sample period the file lacks (see [Processing: Z and time](processing-z-time.md)) |
| `z` | `ZAssumptions` | the Z field size, offset and bit resolution the file lacks, and whether to convert at a narrower stored width |
| `sample_period` | `UnitlessPeriod` | how to read a sample period that the file writes without a unit |
| `time_origin_s` | `f64` | the time, in seconds, of the first sample of the laser's stream |

`BeamAssumptions` has seven fields:

| Field | Meaning | Reference answer |
|---|---|---|
| `waist_unit: LengthUnit` | unit of a waist with no known unit | `LengthUnit::Micrometre` |
| `length_unit: LengthUnit` | unit of the other lengths (Rayleigh length, waist offset, thermal shift and threshold) with no known unit | `LengthUnit::Millimetre` |
| `angle_unit: AngleUnit` | unit of an angle with no known unit; the scanner rotation is always taken in it | `AngleUnit::Degree` |
| `wavelength_unit: LengthUnit` | unit of the wavelength, whatever the file states | `LengthUnit::Nanometre` |
| `absent_value: f64` | value of an absent offset, shift, threshold, angle or rotation | `0.0` |
| `m2_when_none: f64` | M² assumed to derive a Rayleigh length when none is known | `1.0` |
| `one_waist_missing: OneWaistMissing` | `AssumeCircular` (the other waist stands for both) or `Unavailable` | `OneWaistMissing::AssumeCircular` |

`ZAssumptions` has `field_size_mm`, `offset_mm`, `bit_resolution` and `narrow_to_stored_width`. `UnitlessPeriod` is `Seconds`, `Microseconds`, or `MicrosecondsAbove(threshold)`: microseconds when the number is above the threshold, seconds otherwise.

The bundle below reproduces the reference implementation bit for bit. It is the one the repository's tests use.

```rust
use build_log::processing::{
    AngleUnit, BeamAssumptions, CardConvention, LengthUnit, OneWaistMissing, SpotSizeAssumptions,
    TimingFallbacks, UnitlessPeriod, UnknownUnitAs, ZAssumptions,
};

let assumptions = SpotSizeAssumptions {
    beam: BeamAssumptions {
        waist_unit: LengthUnit::Micrometre,
        length_unit: LengthUnit::Millimetre,
        angle_unit: AngleUnit::Degree,
        wavelength_unit: LengthUnit::Nanometre,
        absent_value: 0.0,
        m2_when_none: 1.0,
        one_waist_missing: OneWaistMissing::AssumeCircular,
    },
    timing: TimingFallbacks {
        sample_period_s: 1e-5,
        absent_offset_s: 0.0,
        unparsed_offset_s: 0.0,
        unknown_unit: UnknownUnitAs::Steps,
        unrecognised_protocol: CardConvention::OppositeToShifter,
    },
    z: ZAssumptions {
        field_size_mm: 400.0,
        offset_mm: 0.0,
        bit_resolution: 20,
        narrow_to_stored_width: true,
    },
    sample_period: UnitlessPeriod::MicrosecondsAbove(0.001),
    time_origin_s: 0.0,
};
```

A value filled in from these answers has the origin `Origin::CallerSupplied` in the result.

## Path 1: the accessors

### Step 1: build the request

`SpotSizeRequest::new(layer, laser, assumptions)` asks for every row of the laser with no overrides. The builders add the rest:

| Builder | Sets |
|---|---|
| `with_selection(ReadSelection)` | the rows to compute: a stride and which state rows to keep |
| `with_timing_override(TimingOverride)` | the user's timing offsets, as the user set them |
| `with_z_override(ZCalibrationOverride)` | the user's Z calibration |
| `with_beam_override(SpotSizeOverride)` | the user's beam |
| `with_beam_from(LaserKey)` | take the beam from another laser's parameters |

The request is immutable and implements `Eq` and `Hash`, so it can key a cache. Its getters (`layer()`, `laser()`, `selection()`, `timing_override()`, `z_override()`, `beam_override()`, `assumptions()`, `beam_from()`) return what was set.

### Step 2: call `spot_size`

```rust
use build_log::{open, ReadContext, ReadSelection, StateRows};
use build_log::processing::{spot_size, SpotSizeRequest, SpotSizeUnavailable};

let opened = open("build.h5")?;
let source = opened.source();
let layer = source.layers()?[0];
let detail = source.layer_meta(layer)?;

for laser in &detail.lasers {
    let request = SpotSizeRequest::new(layer, laser.key.clone(), assumptions)
        .with_selection(ReadSelection::new().with_stride(2).with_rows(StateRows::OnOnly))
        .with_beam_override(overrides.clone());

    match spot_size(source, &request, &ReadContext::new())? {
        Ok(spot) => {
            let radii = &spot.actual().major_radii_um;
            let rows = spot.actual_rows(); // the native index of each value
            println!("{}: {} samples, stage {}", laser.key.key, radii.len(), spot.stage().name());
        }
        // an expected absence: show the reason and go on with the other lasers
        Err(reason) => println!("{}: spot size unavailable: {reason}", laser.key.key),
    }
}
```

`spot_size` returns `Result<Result<LaserSpotSize, SpotSizeUnavailable>, Error>`:

- The outer `Err(Error)` is a real failure: a layer or a laser the build does not hold, a corrupt file, or a failed read.
- The inner `Err(SpotSizeUnavailable)` is an expected absence with its reason. Show it and continue.

### What `spot_size` does

1. Reads the requested layer's metadata (that one layer only) to find the laser and its channels.
2. Takes the laser's parameters from the build's overview, without walking the layers (see [Lazy sources](#lazy-sources)).
3. Resolves the beam from the parameters of the laser, or of the `beam_from` laser. This is metadata only, so it is settled before any sample is read.
4. Resolves the Z calibration: your override, then the file, then your `ZAssumptions`, narrowed to the stored width if your rule says so. It builds a `ZConverter` for each series, commanded first. `convert_z` resolves the Z with the same routine, so the two cannot differ.
5. Chooses the laser's rows once with the selection and reads the commanded and the actual Z through them.
6. Converts both series to millimetres.
7. Reads the sample period: a unit the file states (`s`, `ms`, `us`, `ns`) is applied; a number with no unit is read by your `UnitlessPeriod`; with no period, your `TimingFallbacks::sample_period_s` is used.
8. Resolves the timing offsets and shifts each Z series by its own offset, using timestamps `time_origin_s + native index × period`.
9. Runs the kernel on the shifted Z.

The checks run in this order, and the first that fails is the reason:

| Order | `SpotSizeUnavailable` | Meaning |
|---|---|---|
| 1 | `LaserNotInLayer` | The laser is not recorded in this layer. |
| 2 | `Beam(BeamUnavailable)` | The laser has no beam (see [The resolver's rules](#the-resolvers-rules)). |
| 3 | `NoZChannel { series }` | The laser has no Z channel of this series in the layer; commanded is checked first. |
| 4 | `ZRefused { series, refusal }` | A Z series cannot be converted (a non-finite field size or offset, or a resolution outside `1..=32`); commanded is checked first. |
| 5 | `FilterNeedsState` | The selection keeps laser-on or laser-off rows and the laser has no state channel in the layer. |
| 6 | `NoRows` | The selection keeps no row of the laser's Z. |

`SpotSizeUnavailable` implements `Display` and `std::error::Error`, and is `#[non_exhaustive]`.

### Reading the result: `LaserSpotSize`

| Accessor | Returns |
|---|---|
| `commanded()`, `actual()` | `&SpotSeries`: `major_radii_um`, `minor_radii_um` and `areas_um2`, all the same length |
| `commanded_rows()`, `actual_rows()` | `&NativeIndex`: the native sample index in the file of each value |
| `axis_angle_deg()` | the major-axis orientation in the build frame, in `[0, 180)` degrees |
| `beam()` | `&ResolvedBeam`, with the origin of each value and the beam findings |
| `algorithm_version()` | `SPOT_SIZE_ALGORITHM_VERSION`, currently `1` |
| `stage()` | `Stage::Shifted`, or `Stage::Physical` when a series was not shifted |
| `timing()` | `&TimingResolution`: native period, card sign and both offsets with their origins |
| `z()` | `&ZUsed`: `field_size_mm()`, `offset_mm()`, `commanded_resolution()`, `actual_resolution()`, each a `Resolved` with its origin |
| `period()` | `&Resolved<f64>`: the sample period as recorded, in seconds, not under a stride |
| `findings()` | `&[SpotSizeFinding]` |

`SpotSizeFinding` has two variants:

- `ZLengthsDiffer { commanded, actual }`: the two Z series kept a different number of rows. Each series keeps its own length.
- `NotShifted { series, samples }`: a series of fewer than two samples is not shifted, because a line needs two. The stage is then `Physical`.

In `ZUsed`, a resolution narrowed to the stored width has the origin `CallerSupplied`, because the narrowing is your rule.

### The beam alone: `spot_size_beam`

```rust
use build_log::SpotSizeOverride;
use build_log::processing::spot_size_beam;

match spot_size_beam(source, &laser.key, None, &SpotSizeOverride::new(), &assumptions.beam)? {
    Ok(beam) => println!("waist radius {} um", beam.waist_radius_major_um().value()),
    Err(reason) => println!("no beam: {reason}"),
}
```

`spot_size_beam(source, laser, beam_from, overrides, assumptions)` returns `Result<Result<ResolvedBeam, BeamUnavailable>, Error>`. No sample is read. `beam_from` names another laser whose parameters are used instead. The outer error is a real failure, such as a `laser` or a `beam_from` laser that the build does not hold.

### Lazy sources

On a lazy source, `BuildSource::build()` reads every layer the first time it is called. The accessors avoid it where they can:

- `spot_size` takes a laser's parameters from the build's **overview** when the requested layer records the laser. It calls `build()` only for a laser the layer does not record, or for a laser that the overview names under another name with the same number (a group `Laser_01` for a calibration of `Laser_1`).
- `spot_size_beam` has no layer to prove that the laser exists, so it always calls `build()`.
- **A name in the overview is not proof that the build holds the laser.** The overview lists the lasers that the calibration names; the build holds the lasers that a layer records. A laser that only the calibration names is an error from both accessors.
- **The other accessors follow the same rule.** `correct_xy`, `convert_z` and `laser_position` read the one layer they are asked about and take the parameters from the overview, with the same internal routine (see [Position accessors](../../reference/processing/position-accessors.md#laser-facts-from-the-overview)).

To list the beams of the calibration's lasers without reading any layer, call `resolve_beam_of` with the parameters from the overview (`source.overview()?.lasers`).

### No train: use another laser's beam

A laser with no parameter snapshot has no beam: `BeamUnavailable::NoTrain`. The library never picks another laser's train on its own. The reference implementation uses the first train's beam; to do the same, ask again with `with_beam_from`:

```rust
use build_log::processing::BeamUnavailable;

let request = SpotSizeRequest::new(layer, laser.key.clone(), assumptions);
let result = match spot_size(source, &request, &ReadContext::new())? {
    Err(SpotSizeUnavailable::Beam(BeamUnavailable::NoTrain)) => {
        let again = request.clone().with_beam_from(first_laser_key.clone());
        spot_size(source, &again, &ReadContext::new())?
    }
    other => other,
};
```

The Z stays the requested laser's; only the beam changes.

## Path 2: the pieces

### Step 1: resolve the beam

`resolve_beam_of(parameters, overrides, assumptions)` runs the three beam steps. You can also run them one at a time:

1. **Read.** `RecordedBeam::from_parameters(&LaserParameters)` takes the beam values from the snapshot: quantities with their units, numbers, or nothing. Its getters (`waist_major()`, `rayleigh_major()`, `m2_major()`, `wavelength()`, `waist_offset()`, `thermal_shift()`, `thermal_threshold()`, `thermal_test_passed()`, `major_axis_angle()`, `scanner_rotation()` and the minor-axis twins) return them as recorded.
2. **Units.** `BeamInput::from_recorded(&RecordedBeam, &BeamAssumptions)` brings each value to the resolver's units and fills in your answers where the file is silent. `origin_of("waist_major_um")` and the other field names say where a value did not simply come from the file.
3. **Resolve.** `resolve_beam(&BeamInput, &SpotSizeOverride, &BeamAssumptions)` returns `Result<ResolvedBeam, BeamUnavailable>`.

```rust
use build_log::SpotSizeOverride;
use build_log::processing::{resolve_beam_of, BeamFinding};

let build = source.build()?;
let parameters = build.laser(&laser.key).and_then(|l| l.parameters.as_ref());

let beam = match resolve_beam_of(parameters, &SpotSizeOverride::new(), &assumptions.beam) {
    Ok(beam) => beam,
    Err(reason) => {
        println!("no beam: {reason}");
        return Ok(());
    }
};
for finding in beam.findings() {
    if let BeamFinding::RayleighDerived { axis, derived_mm, m2_assumed } = finding {
        println!("{axis} Rayleigh length derived: {derived_mm} mm (M² assumed: {m2_assumed:?})");
    }
}
```

`BeamInput` has public fields in the resolver's units, so you can also build one by hand. In it, a waist, Rayleigh length, M² or wavelength that is zero, negative or not finite counts as **missing**.

```rust
use build_log::processing::{resolve_beam, BeamInput};

let mut input = BeamInput::default();
input.waist_major_um = 66.0; // diameters
input.waist_minor_um = 68.0;
input.rayleigh_major_mm = 3.0;
input.rayleigh_minor_mm = 3.0;
let beam = resolve_beam(&input, &SpotSizeOverride::new(), &assumptions.beam).expect("a beam");
assert_eq!(beam.waist_radius_major_um().value(), 33.0);
```

### Units of stored values

The module `beam_units` holds the unit table. The unit text is trimmed and lowercased, and the micro sign (U+00B5) is read as the Greek mu (U+03BC).

| Kind | Words | Multiplier |
|---|---|---|
| length, to millimetres | `nm` | 1e-6 |
| | `μm`, `µm`, `um`, `micron`, `microns`, `micrometer`, `micrometers` | 1e-3 |
| | `mm`, `millimeter`, `millimeters` | 1 |
| | `cm` | 10 |
| | `m` (so `M` too) | 1000 |
| angle, to degrees | `deg`, `degree`, `degrees`, `°` | 1 |
| | `rad`, `radian`, `radians` | 180/π |

| Function | Does |
|---|---|
| `length_multiplier(unit)`, `angle_multiplier(unit)` | the multiplier of a unit as the file spells it, or `None` for a word not in the table |
| `convert_length(&Quantity, assumed, target)` | `value × to_mm / target`, with the file's unit if the table knows it and `assumed` otherwise |
| `convert_angle(&Quantity, assumed)` | `value × to_degrees`, with the file's unit or `assumed` |
| `wavelength_in_nanometres(value, assumed)` | the number taken in `assumed`; the file's stated unit is not consulted |
| `LengthUnit::to_millimetres()`, `AngleUnit::to_degrees()` | the multiplier of an assumed unit |

`LengthUnit` is `Nanometre`, `Micrometre`, `Millimetre`, `Centimetre` or `Metre`; `AngleUnit` is `Degree` or `Radian`. The arithmetic runs in the order shown, so `value × 1e-3 / 1e-3` is not always the value. This is deliberate: it reproduces the reference implementation bit for bit.

### The resolver's rules

| Value | Rule | Origin of the result |
|---|---|---|
| Waist, each axis | the override if positive and finite, else the stored value if positive and finite | `Overridden`, the file's, or `Inferred` for a circular beam |
| One waist missing | `AssumeCircular`: the other stands for both, with `BeamFinding::CircularBeamAssumed { missing }`; `Unavailable`: `BeamUnavailable::OneWaistMissing { missing }` | `Inferred` |
| Both waists missing | `BeamUnavailable::NoWaist` | |
| Rayleigh length, each axis | the override if positive; else the stored value; else derived as `π·w0² / (M²·λ)` with `BeamFinding::RayleighDerived`; else `BeamUnavailable::NoRayleigh { axis }` (no wavelength) | `Overridden`, the file's, or `Inferred` |
| Stored Rayleigh length | kept, with `BeamFinding::RayleighMismatch` when it differs from the derived one by more than 20% and an M² is known | the file's |
| Waist offset, thermal shift, axis angle, scanner rotation | the override if there is one, whatever its value, else the stored value; a non-finite value counts as 0 | `Overridden` or the file's |
| Axis angle in the build frame | `(major_axis_angle + scanner_rotation)` folded into `[0, 180)` | |

`ResolvedBeam` gives `waist_radius_major_um()`, `waist_radius_minor_um()`, `rayleigh_major_mm()`, `rayleigh_minor_mm()`, `waist_offset_mm()`, `thermal_shift_mm()`, `major_axis_angle_deg()` and `scanner_rotation_deg()` as `&Resolved<f64>`, plus `focus_shift_mm()`, `axis_angle_deg()`, `thermal_test()`, `findings()` and `shape()`, which returns the `BeamShape` the kernel reads.

`thermal_test()` returns a `ThermalTest` with the recorded result (`passed: Option<bool>`) and the stored shift and threshold, not the overridden ones. The thermal-lensing flag raises no finding: what to show for it is your decision.

`BeamAxis` (`Major`, `Minor`) names the axis in findings and reasons. `BeamUnavailable` and its `Display` text name the missing fact.

### Step 2: compute the spot

With a resolved beam and the Z of the laser in millimetres, **converted and shifted**, `spot_size_from_z` runs the kernel. The counts are the lengths of the two slices.

```rust
use build_log::processing::spot_size_from_z;

let spot = spot_size_from_z(&beam, &commanded_z_mm, &actual_z_mm);
let areas = &spot.actual().areas_um2;
assert_eq!(spot.algorithm_version(), 1);
```

`SpotSize` gives `commanded()`, `actual()`, `axis_angle_deg()`, `beam()` and `algorithm_version()`.

### The kernel on numbers of your own

`compute_spot_size(&BeamShape, &SpotKernelInput)` is the kernel alone. `BeamShape` and `SpotKernelInput` have public fields.

```rust
use build_log::processing::{compute_spot_size, BeamShape, SpotKernelInput};

let shape = BeamShape {
    waist_radius_major_um: 33.0,
    waist_radius_minor_um: 34.0,
    rayleigh_major_mm: 3.0,
    rayleigh_minor_mm: 3.0,
    focus_shift_mm: 0.0,
    axis_angle_deg: 0.0,
};
let result = compute_spot_size(
    &shape,
    &SpotKernelInput {
        commanded_samples: commanded_z.len(),
        actual_samples: actual_z.len(),
        commanded_z_mm: &commanded_z,
        actual_z_mm: &actual_z,
    },
);
// result.commanded, result.actual: SpotSeries; result.axis_angle_deg
```

The kernel is built from three functions that you can also call directly:

| Function | Returns |
|---|---|
| `commanded_defocus(n, focus_shift_mm)` | `n` copies of `−focus_shift_mm`; a focus shift of 0 gives `-0.0` |
| `actual_defocus(n, actual_z_mm, commanded_z_mm, focus_shift_mm)` | the tracking error minus the focus shift at each of `n` samples; the tracking error is 0 where either Z is missing or the difference is not finite |
| `propagate(defocus_mm, &BeamShape)` | a `SpotSeries` with one radius pair and area per defocus value; a Rayleigh length whose absolute value is at most `f64::EPSILON` leaves the radius at the waist radius |

**The counts decide the lengths, not the slices.** A longer slice is cut, and a shorter one leaves samples with no tracking error.

`SPOT_SIZE_ALGORITHM_VERSION` is `1`. A change that alters any result is a new version. Version 1 is the reference implementation's CPU `f64` path, reproduced bit for bit.

## Pitfalls

- **Waist overrides are diameters.** `with_waist_major_um(66.0)` gives a waist radius of 33 µm.
- **An override of 0 or NaN does not always mean the same.** A zero, negative or NaN override of a waist, Rayleigh length or M² falls through to the stored value. A NaN override of the waist offset, thermal shift, axis angle or rotation counts as 0 and does not fall through.
- **The first waist name wins, even with zero.** The current name (`Beam_Waist_*`) is read; the legacy `*_Waist_D4Sigma` is read only when the current one is not there. A current name holding 0 makes the waist missing.
- **The thermal alias is not read.** The shift comes from `Thermal_Lensing_Focal_Plane_Shift`; the alias `Thermal_Lensing_Focal_Shift` is not read.
- **Wavelength and scanner rotation ignore the file's unit.** They are read as numbers in your assumed unit. The stated unit stays in `RecordedBeam` if you want to guard against it.
- **The mismatch finding needs a known M².** A stored Rayleigh length is compared with the derived one only when an M² is given, even though the derived one could assume `m2_when_none`.
- **A V16 laser reports `NoWaist`, not `NoTrain`.** Its snapshot exists but holds no waist.
- **A laser with no Z channel is unavailable.** The reference implementation fills a missing series with zeros; a spot from a Z of zero has no meaning, so the library refuses.
- **The library does not mirror timing overrides.** Pass the `TimingOverride` you want applied; to use a commanded override for the actual offset too, set both fields.
- **Under a stride, the native period is `(period × stride) / stride`.** This matches the reference implementation and can be one unit in the last place off the plain period.
- **Each Z series keeps its own rows.** The reference implementation keeps the shortest of all the streams it reads. The two agree when a laser's channels have the same length; otherwise you get `ZLengthsDiffer`.
- **The commanded spot does not depend on the commanded Z.** Changing the commanded offset moves only the actual spot, through the tracking error.

## Next

[Archives](archives.md): read, seal, unseal and pack `.lbl` archives.

## See also

- [Beam and spot size](../../reference/processing/beam-spot-size.md): reference for `beam_units`, `beam`, `spot_size` and `spot_size_access`.
- [Timing offsets and time shift](../../reference/processing/timing-time-shift.md) and [Calibration, Z conversion and stages](../../reference/processing/calibration-z-stage.md): the stages that `spot_size` runs before the kernel.
- Other accessors that read a laser through any `BuildSource`: [`correct_xy`](../../reference/processing/position-accessors.md#correct_xy) (corrected X and Y), [`convert_z`](../../reference/processing/position-accessors.md#convert_z) (Z in millimetres, without the spot) and [`laser_position`](../../reference/processing/position-accessors.md#laser_position) (both, on the same rows). The guide is [Processing: XY correction](processing-xy-correction.md).
- [Parameters and overrides](../../reference/model/params-overrides.md): `SpotSizeOverride` and the parameter snapshot.
- [Processing internals](../contributors/processing-internals.md): how the stages are designed and verified against the reference vectors.
- Source: [beam_units.rs](../../../../rust/processing/src/beam_units.rs), [beam.rs](../../../../rust/processing/src/beam.rs), [spot_size.rs](../../../../rust/processing/src/spot_size.rs), [spot_size_access.rs](../../../../rust/processing/src/spot_size_access.rs), [overrides.rs](../../../../rust/model/src/overrides.rs), and the facade test [spot_size_accessor.rs](../../../../rust/build-log/tests/spot_size_accessor.rs).
