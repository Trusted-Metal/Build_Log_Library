# Beam and spot size

This page lists every public item of four modules of `build-log-processing`: the units of the beam's stored values (`beam_units`), the beam resolver (`beam`), the spot-size kernel (`spot_size`) and the spot-size accessors that read from a file (`spot_size_access`).

All items are behind the facade's `processing` feature *(feature `processing`)* and are reached as `build_log::processing::...`. Every item on this page is re-exported at the crate root except `length_unit_stated` and `angle_unit_stated`, which are reached through their module (`build_log::processing::beam_units::length_unit_stated`).

> **Two things are named `spot_size`.** `build_log::processing::spot_size(...)` is the accessor *function* from `spot_size_access`; `build_log::processing::spot_size::...` is the kernel *module*. Rust keeps functions and modules in separate namespaces, so both paths work.

For the task-oriented walk-through, see [Processing: beam and spot size](../../guide/tasks/processing-beam-spot.md).

## Contents

- [How the four modules fit together](#how-the-four-modules-fit-together)
- [Module beam_units](#module-beam_units)
  - [LengthUnit](#lengthunit)
  - [AngleUnit](#angleunit)
  - [length_multiplier and angle_multiplier](#length_multiplier-and-angle_multiplier)
  - [length_unit_stated and angle_unit_stated](#length_unit_stated-and-angle_unit_stated)
  - [convert_length and convert_angle](#convert_length-and-convert_angle)
  - [wavelength_in_nanometres](#wavelength_in_nanometres)
- [Module beam](#module-beam)
  - [BeamAxis](#beamaxis)
  - [OneWaistMissing](#onewaistmissing)
  - [BeamAssumptions](#beamassumptions)
  - [RecordedBeam](#recordedbeam)
  - [BeamInput](#beaminput)
  - [BeamFinding](#beamfinding)
  - [BeamUnavailable](#beamunavailable)
  - [ThermalTest](#thermaltest)
  - [ResolvedBeam](#resolvedbeam)
  - [resolve_beam](#resolve_beam)
  - [resolve_beam_of](#resolve_beam_of)
- [Module spot_size](#module-spot_size)
  - [SPOT_SIZE_ALGORITHM_VERSION](#spot_size_algorithm_version)
  - [BeamShape](#beamshape)
  - [SpotSeries](#spotseries)
  - [SpotKernelInput](#spotkernelinput)
  - [SpotSizeResult](#spotsizeresult)
  - [commanded_defocus and actual_defocus](#commanded_defocus-and-actual_defocus)
  - [propagate](#propagate)
  - [compute_spot_size](#compute_spot_size)
  - [SpotSize](#spotsize)
  - [spot_size_from_z](#spot_size_from_z)
- [Module spot_size_access](#module-spot_size_access)
  - [ZAssumptions](#zassumptions)
  - [UnitlessPeriod](#unitlessperiod)
  - [SpotSizeAssumptions](#spotsizeassumptions)
  - [SpotSizeRequest](#spotsizerequest)
  - [SpotSizeUnavailable](#spotsizeunavailable)
  - [SpotSizeFinding](#spotsizefinding)
  - [ZUsed](#zused)
  - [LaserSpotSize](#laserspotsize)
  - [spot_size_beam](#spot_size_beam)
  - [spot_size (function)](#spot_size-function)
- [See also](#see-also)

## How the four modules fit together

```mermaid
flowchart TD
    P["LaserParameters"] --> RB["RecordedBeam::from_parameters"]
    RB --> BI["BeamInput::from_recorded (beam_units)"]
    BA["BeamAssumptions (caller)"] --> BI
    BI --> RES["resolve_beam"]
    OV["SpotSizeOverride (user)"] --> RES
    BA --> RES
    RES --> RBM["ResolvedBeam"]
    Z["Z in mm, converted and shifted"] --> SZ["spot_size_from_z"]
    RBM --> SZ
    SZ --> SS["SpotSize"]
```

- `resolve_beam_of` runs the first three steps in one call.
- `spot_size` (the function) runs the whole chain from a `BuildSource`: it reads the rows, converts and shifts Z, resolves the beam and computes the spot.

---

## Module beam_units

Source: [beam_units.rs](../../../../rust/processing/src/beam_units.rs)

The units of the beam's stored values, and how a stored number is brought to the unit the resolver works in. Newer files store a unit with each length or angle; older ones do not.

**The table of words reproduces a reference implementation.** The unit text is trimmed and lowercased, and for lengths the micro sign (U+00B5) is read as the Greek mu (U+03BC).

| Kind | Words | Multiplier |
|---|---|---|
| length, to millimetres | `nm` | 1e-6 |
| | `μm`, `µm`, `um`, `micron`, `microns`, `micrometer`, `micrometers` | 1e-3 |
| | `mm`, `millimeter`, `millimeters` | 1 |
| | `cm` | 10 |
| | `m` (so `M` too) | 1000 |
| angle, to degrees | `deg`, `degree`, `degrees`, `°` | 1 |
| | `rad`, `radian`, `radians` | 180/π |

This table has more words than the Model's own unit vocabulary (no `cm`, `m`, `micron(s)` or `micrometer(s)` there). It is applied to the spelling the file wrote, so every unit the reference converts is converted here too.

**The arithmetic reproduces the reference bit for bit:** a length is `value x to_mm / target`. This is not an identity even from micrometres to micrometres: `7.857142857142857 x 1e-3 / 1e-3` is not `7.857142857142857`.

A value with no unit, an empty unit or an unknown one is taken in the unit the caller assumes ([`BeamAssumptions`](#beamassumptions)).

### LengthUnit

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LengthUnit { Nanometre, Micrometre, Millimetre, Centimetre, Metre }

impl LengthUnit {
    pub fn to_millimetres(self) -> f64;
}
```

A unit of length that the resolver can be told to assume. The enum is closed: a unit outside the table cannot be assumed.

| Variant | `to_millimetres()` |
|---|---|
| `Nanometre` | `1e-6` |
| `Micrometre` | `1e-3` |
| `Millimetre` | `1.0` |
| `Centimetre` | `10.0` |
| `Metre` | `1000.0` |

### AngleUnit

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AngleUnit { Degree, Radian }

impl AngleUnit {
    pub fn to_degrees(self) -> f64;
}
```

A unit of angle that the resolver can be told to assume. `Degree.to_degrees()` is `1.0`; `Radian.to_degrees()` is `180.0 / std::f64::consts::PI`.

### length_multiplier and angle_multiplier

```rust
pub fn length_multiplier(unit: &str) -> Option<f64>
pub fn angle_multiplier(unit: &str) -> Option<f64>
```

The multiplier to millimetres (or to degrees) of a unit as a file spells it, from the table above. `None` for a word that is not in the table, including an empty or blank unit. Examples: `length_multiplier("  UM ")` is `Some(1e-3)`, `length_multiplier("km")` is `None`, `angle_multiplier("°")` is `Some(1.0)`.

### length_unit_stated and angle_unit_stated

```rust
pub fn length_unit_stated(quantity: &Quantity) -> bool
pub fn angle_unit_stated(quantity: &Quantity) -> bool
```

Whether the file states a unit for `quantity` (its `unit.spelling`) that the length (or angle) table knows. Not re-exported at the crate root: use `build_log::processing::beam_units::...`. `Quantity` is described in [Channels, units and time](../model/channels-units-time.md).

### convert_length and convert_angle

```rust
pub fn convert_length(quantity: &Quantity, assumed: LengthUnit, target: LengthUnit) -> f64
pub fn convert_angle(quantity: &Quantity, assumed: AngleUnit) -> f64
```

| Function | Result |
|---|---|
| `convert_length` | `quantity.value * to_mm / target.to_millimetres()`, where `to_mm` is the multiplier of the file's spelling if the table knows it, else `assumed.to_millimetres()`. |
| `convert_angle` | `quantity.value * to_degrees`, where `to_degrees` is the multiplier of the file's spelling if known, else `assumed.to_degrees()`. |

The multiplication comes before the division, as in the reference. A stated unit always beats the assumed one.

### wavelength_in_nanometres

```rust
pub fn wavelength_in_nanometres(value: f64, assumed: LengthUnit) -> f64
```

A wavelength in nanometres: the number **as recorded**, taken in the unit the caller assumes. The unit the file states is **not** consulted (a known quirk of version 1, kept to match the reference); it stays in the `Quantity` as data. With `assumed == LengthUnit::Nanometre` the value is returned unchanged, bit for bit (NaN and `-0.0` included). Otherwise the result is `value * assumed.to_millimetres() / 1e-6`.

---

## Module beam

Source: [beam.rs](../../../../rust/processing/src/beam.rs)

The beam model of a laser, resolved from the stored values and the user's overrides. The resolver reproduces a reference implementation bit for bit (algorithm version 1, see [`SPOT_SIZE_ALGORITHM_VERSION`](#spot_size_algorithm_version)), returns the **origin of each value**, and returns structured **findings** where the reference returns note texts. The vectors in [spot_size_resolver.json](../../../../testdata/vectors/spot_size_resolver.json) pin it.

Three stages:

1. **Read.** [`RecordedBeam::from_parameters`](#recordedbeam) takes the values as the snapshot holds them.
2. **Units.** [`BeamInput::from_recorded`](#beaminput) brings each value to the resolver's unit (waist in micrometres, other lengths in millimetres, angles in degrees) with the [`beam_units`](#module-beam_units) table.
3. **Resolve.** [`resolve_beam`](#resolve_beam) applies the overrides and returns a [`ResolvedBeam`](#resolvedbeam) or a [`BeamUnavailable`](#beamunavailable).

What the library leaves to the caller:

- **Picking another laser's train.** A laser with no parameter snapshot has no beam (`BeamUnavailable::NoTrain`). The library never picks a train; the caller asks again with another laser's parameters (see [`SpotSizeRequest::with_beam_from`](#spotsizerequest)).
- **The thermal-lensing flag** is carried as recorded and raises no finding; the caller decides what to show.

Known behaviours of version 1, kept to match the reference:

- A NaN override of the waist offset, the thermal shift, the axis angle or the scanner rotation **counts as 0** and does not fall through to the stored value. A zero, negative or NaN override of a waist, a Rayleigh length or M² **does** fall through.
- The Rayleigh mismatch finding is raised only when an M² is known, though the derived length it compares against uses the assumed one.
- For a waist, the first attribute name found wins even when it holds zero.

### BeamAxis

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BeamAxis { Major, Minor }
```

One of the two axes of the beam's ellipse. `Display` writes `major` or `minor`.

### OneWaistMissing

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OneWaistMissing { AssumeCircular, Unavailable }
```

What it means that one of the two waists is missing.

| Variant | Effect |
|---|---|
| `AssumeCircular` | The waist that exists stands for both; the copied one has origin `Origin::Inferred`, and a `BeamFinding::CircularBeamAssumed` says so. This is the reference choice. |
| `Unavailable` | No beam: `BeamUnavailable::OneWaistMissing { missing }`. |

### BeamAssumptions

```rust
#[derive(Debug, Clone, Copy)]
pub struct BeamAssumptions {
    pub waist_unit: LengthUnit,
    pub length_unit: LengthUnit,
    pub angle_unit: AngleUnit,
    pub wavelength_unit: LengthUnit,
    pub absent_value: f64,
    pub m2_when_none: f64,
    pub one_waist_missing: OneWaistMissing,
}
```

What the caller decides where the file is silent: seven answers. Every field is required; the library has no default. A value filled in from here has the origin `Origin::CallerSupplied`. It implements `PartialEq`, `Eq` and `Hash` by the bits of its numbers, so it can be part of a cache key.

| Field | Used for | Reference answer |
|---|---|---|
| `waist_unit` | A waist whose file states no known unit. | `Micrometre` |
| `length_unit` | A Rayleigh length, waist offset, thermal shift or threshold with no known unit. | `Millimetre` |
| `angle_unit` | An axis angle with no known unit; **the scanner rotation always** (version 1). | `Degree` |
| `wavelength_unit` | The wavelength, **whatever the file states** (version 1). | `Nanometre` |
| `absent_value` | An absent waist offset, thermal shift, threshold, axis angle or rotation. | `0.0` |
| `m2_when_none` | The M² used to derive a Rayleigh length when no usable M² is known. | `1.0` |
| `one_waist_missing` | What one missing waist means. | `AssumeCircular` |

```rust
use build_log::processing::{AngleUnit, BeamAssumptions, LengthUnit, OneWaistMissing};

let assumptions = BeamAssumptions {
    waist_unit: LengthUnit::Micrometre,
    length_unit: LengthUnit::Millimetre,
    angle_unit: AngleUnit::Degree,
    wavelength_unit: LengthUnit::Nanometre,
    absent_value: 0.0,
    m2_when_none: 1.0,
    one_waist_missing: OneWaistMissing::AssumeCircular,
};
```

### RecordedBeam

```rust
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecordedBeam { /* private fields */ }

impl RecordedBeam {
    pub fn from_parameters(parameters: &LaserParameters) -> Self;
    // accessors, see the table
}
```

The beam values of one laser as its snapshot holds them, with their units. `from_parameters` reads:

| Accessor | Returns | Snapshot field |
|---|---|---|
| `waist_major()` | `Option<&Quantity>`: the major waist **diameter** | `optics.waist_major`, else `optics.major_waist_d4sigma` |
| `waist_minor()` | `Option<&Quantity>`: the minor waist **diameter** | `optics.waist_minor`, else `optics.minor_waist_d4sigma` |
| `rayleigh_major()`, `rayleigh_minor()` | `Option<&Quantity>` | `optics.rayleigh_length_major`, `optics.rayleigh_length_minor` |
| `m2_major()`, `m2_minor()` | `Option<f64>` | `optics.m2_major`, `optics.m2_minor` |
| `wavelength()` | `Option<&Quantity>`, with the unit the file states (not applied in version 1) | `light_source.wavelength` |
| `waist_offset()` | `Option<&Quantity>` | `optics.waist_offset_z` |
| `thermal_shift()` | `Option<&Quantity>` | `optics.thermal_lensing_focal_plane_shift` |
| `thermal_threshold()` | `Option<&Quantity>` | `optics.thermal_lensing_threshold` |
| `thermal_test_passed()` | `Option<bool>` | `optics.thermal_lensing_test_passed` |
| `major_axis_angle()` | `Option<&Quantity>` | `optics.major_axis_angle` |
| `scanner_rotation()` | `Option<&Quantity>`, with the unit the file states (not applied in version 1) | `scanner.rotation` |

Rules:

- **The new waist name wins**, and the legacy `*_Waist_D4Sigma` value is read only when the new one is absent, even when the new one holds zero.
- The thermal shift is the file's `Thermal_Lensing_Focal_Plane_Shift`. The alias `Thermal_Lensing_Focal_Shift`, which the reference reads first, is not typed by the library and is not read.
- The origin the reader recorded for a present value is kept and carried into `BeamInput`.

### BeamInput

```rust
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BeamInput {
    pub waist_major_um: f64,
    pub waist_minor_um: f64,
    pub rayleigh_major_mm: f64,
    pub rayleigh_minor_mm: f64,
    pub m2_major: f64,
    pub m2_minor: f64,
    pub wavelength_nm: f64,
    pub waist_offset_z_mm: f64,
    pub thermal_shift_mm: f64,
    pub thermal_threshold_mm: f64,
    pub thermal_test_passed: Option<bool>,
    pub major_axis_angle_deg: f64,
    pub scanner_rotation_deg: f64,
    /* private: the origins */
}

impl BeamInput {
    pub fn from_recorded(recorded: &RecordedBeam, assumptions: &BeamAssumptions) -> Self;
    pub fn origin_of(&self, field: &str) -> Option<&Origin>;
}
```

The beam values as plain numbers in the resolver's units. **A waist, Rayleigh length, M² or wavelength that is zero, negative or not finite counts as missing** (the reference's own convention). A hand-built input (`Default`) starts at zero everywhere.

| Field | Unit | Meaning |
|---|---|---|
| `waist_major_um`, `waist_minor_um` | µm | Waist **diameter** (D4σ) along each axis. |
| `rayleigh_major_mm`, `rayleigh_minor_mm` | mm | Rayleigh length along each axis. |
| `m2_major`, `m2_minor` | — | Beam quality factor M². |
| `wavelength_nm` | nm | Wavelength. |
| `waist_offset_z_mm` | mm | Where the waist is relative to the commanded focus. |
| `thermal_shift_mm` | mm | Thermal-lensing shift of the focal plane. |
| `thermal_threshold_mm` | mm | Thermal-lensing acceptance threshold (only carried into `ThermalTest`). |
| `thermal_test_passed` | — | The thermal-lensing test result, if recorded. |
| `major_axis_angle_deg` | degrees | Orientation of the major axis in the scanner frame. |
| `scanner_rotation_deg` | degrees | Rotation of the scanner. |

**`from_recorded`** converts each recorded value:

| Value | Conversion | When absent |
|---|---|---|
| waists | `convert_length(q, waist_unit, Micrometre)` | `0.0` (missing) |
| Rayleigh lengths | `convert_length(q, length_unit, Millimetre)` | `0.0` (missing) |
| waist offset, thermal shift, threshold | `convert_length(q, length_unit, Millimetre)` | `absent_value`, origin `CallerSupplied` |
| axis angle | `convert_angle(q, angle_unit)` | `absent_value`, origin `CallerSupplied` |
| scanner rotation | `q.value * angle_unit.to_degrees()` (file unit ignored) | `absent_value`, origin `CallerSupplied` |
| wavelength | `wavelength_in_nanometres(q.value, wavelength_unit)` | `0.0` (missing) |
| M² | as recorded | `0.0` (missing) |

A length or angle read with the assumed unit (no unit the table knows) gets origin `CallerSupplied`.

**`origin_of(field)`** returns the origin of a field by its name in this struct (for example `"waist_major_um"`): `CallerSupplied` for a filled-in value, the reader's recorded origin, or `None` for the file's own value and for a hand-built input.

### BeamFinding

```rust
#[non_exhaustive]
pub enum BeamFinding {
    CircularBeamAssumed { missing: BeamAxis },
    RayleighDerived { axis: BeamAxis, derived_mm: f64, m2_assumed: Option<f64> },
    RayleighMismatch { axis: BeamAxis, stored_mm: f64, derived_mm: f64 },
}
```

Something the resolver did that a person looking at the beam would want to know. The caller renders its own text from each. Derives `Debug`, `Clone`, `PartialEq`.

| Variant | Meaning |
|---|---|
| `CircularBeamAssumed { missing }` | One waist was missing and the other stands for both. `missing` is the axis that had none. |
| `RayleighDerived { axis, derived_mm, m2_assumed }` | A Rayleigh length that was not given was derived as `π·w0² / (M²·λ)`. `m2_assumed` is `Some(m2_when_none)` when no M² was known, `None` otherwise. |
| `RayleighMismatch { axis, stored_mm, derived_mm }` | A stored Rayleigh length differs from the derived one by more than 20 % (`|stored - derived| / derived > 0.2`); the stored one is kept. Raised only when an M² is known. |

### BeamUnavailable

```rust
#[non_exhaustive]
pub enum BeamUnavailable {
    NoTrain,
    NoWaist,
    OneWaistMissing { missing: BeamAxis },
    NoRayleigh { axis: BeamAxis },
}
```

Why a laser has no beam. Implements `std::error::Error` and `Display`; derives `Debug`, `Clone`, `PartialEq`, `Eq`.

| Variant | When | `Display` |
|---|---|---|
| `NoTrain` | The laser has no parameter snapshot at all (for example a V17 laser whose optical train is missing). A V16 laser is not this case: it has a snapshot without a waist, so it is `NoWaist`. | `the laser has no optical-train parameters` |
| `NoWaist` | Neither a stored nor an overridden waist. | `no beam waist is stored or set` |
| `OneWaistMissing { missing }` | One waist is missing and `one_waist_missing` is `Unavailable`. | `the minor beam waist is not stored or set` |
| `NoRayleigh { axis }` | A Rayleigh length is neither stored, overridden nor derivable (no usable wavelength). | `the major Rayleigh length is not stored or set and cannot be derived (no wavelength)` |

### ThermalTest

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalTest {
    pub passed: Option<bool>,
    pub shift_mm: f64,
    pub threshold_mm: f64,
}
```

The thermal-lensing test as recorded, with the shift and the threshold **as stored, not as overridden**.

| Field | Meaning |
|---|---|
| `passed` | The test result; `None` when none was recorded. |
| `shift_mm` | The stored focal-plane shift in millimetres (`BeamInput::thermal_shift_mm`). |
| `threshold_mm` | The stored acceptance threshold in millimetres. |

### ResolvedBeam

```rust
pub struct ResolvedBeam { /* private fields */ }
```

The beam of a laser: the Gaussian-beam parameters with the origin of each, and the findings. Derives `Debug`, `Clone`, `PartialEq`. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `waist_radius_major_um()`, `waist_radius_minor_um()` | `&Resolved<f64>`: the waist **radius** in µm (the diameter divided by 2). Origin `Overridden`, the stored origin, or `Inferred` when copied from the other axis for a circular beam. |
| `rayleigh_major_mm()`, `rayleigh_minor_mm()` | `&Resolved<f64>`: the Rayleigh length in mm. Origin `Overridden`, the stored origin, or `Inferred` when derived. |
| `waist_offset_mm()` | `&Resolved<f64>`: the waist offset used, in mm (a non-finite value is 0). |
| `thermal_shift_mm()` | `&Resolved<f64>`: the thermal shift used, in mm (a non-finite value is 0). |
| `focus_shift_mm()` | `f64`: the distance between the commanded focus and the waist, `waist_offset + thermal_shift`, in mm. |
| `major_axis_angle_deg()` | `&Resolved<f64>`: the major-axis angle used, in degrees, before the rotation is added. |
| `scanner_rotation_deg()` | `&Resolved<f64>`: the scanner rotation used, in degrees. |
| `axis_angle_deg()` | `f64`: the orientation of the major axis in the build frame, `(angle + rotation).rem_euclid(180.0)`, in `[0, 180)` degrees. An ellipse is unchanged by a half turn. |
| `thermal_test()` | [`ThermalTest`](#thermaltest) as recorded. |
| `shape()` | The [`BeamShape`](#beamshape) the kernel reads: both radii, both Rayleigh lengths, the focus shift and the axis angle. |
| `findings()` | `&[BeamFinding]` in the order made: the waist, then the major Rayleigh length, then the minor. |

[`Resolved`](calibration-z-stage.md#resolved) is described on the calibration page.

### resolve_beam

```rust
pub fn resolve_beam(
    input: &BeamInput,
    overrides: &SpotSizeOverride,
    assumptions: &BeamAssumptions,
) -> Result<ResolvedBeam, BeamUnavailable>
```

The beam of a laser from plain numbers, reproducing the reference resolver bit for bit.

| Parameter | Meaning |
|---|---|
| `input` | The values in the resolver's units, from `BeamInput::from_recorded` or built by hand. |
| `overrides` | The user's `SpotSizeOverride` (waists in µm, Rayleigh lengths in mm, M², waist offset and thermal shift in mm, angles in degrees); see [Parameters and overrides](../model/params-overrides.md). |
| `assumptions` | The caller's answers; this step uses `one_waist_missing` and `m2_when_none`. |

Steps:

1. **Waists.** For each axis, the override if it is finite and above 0, else the stored value if it is. Both missing: `Err(NoWaist)`. One missing: by `one_waist_missing`. Each radius is the diameter divided by 2.
2. **Rayleigh lengths**, per axis:
   1. M² is the override if positive and finite, else the stored one if it is, else unknown.
   2. If the wavelength is positive, `derived = π · w0_mm² / (M² · λ_nm · 1e-6)`, with `w0_mm = radius_um · 1e-3` and `M²` replaced by `m2_when_none` when unknown.
   3. Use the override if positive and finite (origin `Overridden`).
   4. Else use the stored value if positive and finite; if M² is known and the relative difference to `derived` is above 0.2, add `RayleighMismatch`.
   5. Else use `derived` (origin `Inferred`) and add `RayleighDerived`.
   6. Else `Err(NoRayleigh { axis })`.
3. **Offset and shift.** The override if there is one, whatever it is, else the stored value; non-finite becomes 0. `focus_shift = offset + shift`.
4. **Angle.** The same rule for the axis angle and the rotation; `axis_angle = (angle + rotation).rem_euclid(180.0)`.

Errors: `BeamUnavailable::NoWaist`, `OneWaistMissing` or `NoRayleigh` as above. It never returns `NoTrain`.

### resolve_beam_of

```rust
pub fn resolve_beam_of(
    parameters: Option<&LaserParameters>,
    overrides: &SpotSizeOverride,
    assumptions: &BeamAssumptions,
) -> Result<ResolvedBeam, BeamUnavailable>
```

`RecordedBeam::from_parameters`, `BeamInput::from_recorded` and `resolve_beam` in one call. Reads nothing from disk.

Errors: `BeamUnavailable::NoTrain` when `parameters` is `None`; the library never picks another laser's train. Otherwise the errors of `resolve_beam`.

```rust
use build_log::processing::{resolve_beam_of, BeamUnavailable};
use build_log::SpotSizeOverride;

match resolve_beam_of(laser.parameters.as_ref(), &SpotSizeOverride::new(), &assumptions) {
    Ok(beam) => println!("waist radius {} um", beam.waist_radius_major_um().value()),
    Err(BeamUnavailable::NoTrain) => { /* ask again with another laser's parameters */ }
    Err(other) => println!("no beam: {other}"),
}
```

---

## Module spot_size

Source: [spot_size.rs](../../../../rust/processing/src/spot_size.rs)

The spot size of a laser at every sample: the defocus and the Gaussian-beam kernel. Algorithm version 1 reproduces a reference implementation's CPU `f64` path bit for bit; the vectors in [spot_size_kernel.json](../../../../testdata/vectors/spot_size_kernel.json) pin it.

The Z axis is a dynamic-focus command that follows the field curvature, so **the commanded Z is in focus by definition**. The commanded spot is displaced from the waist only by the beam's focus shift, and its Z values are not read. The actual spot also carries the Z tracking error.

1. **Defocus**, the axial distance from the waist in mm:
   - commanded: `-focus_shift` at every sample;
   - actual: `(actual_z[i] - commanded_z[i]) - focus_shift`, where the tracking error is 0 if either value is missing or the difference is not finite.
2. **Kernel**, per sample and axis: `w(dz) = w0 · sqrt(1 + (dz / zR)²)`, or `w0` when `|zR| <= f64::EPSILON`. The square is computed as a product (`x * x`), not `powi(2)`, so the result does not depend on the optimisation level. The area is `PI * w_major * w_minor`, multiplied in that order. The sign of the defocus never reaches the output.
3. **The counts decide the lengths**, not the slices: a longer slice is cut, a shorter one leaves samples with no tracking error.

Units: Z in mm, radii in µm, areas in µm², angles in degrees. A NaN or an infinity in a Z pair gives a tracking error of 0 and so a finite spot.

### SPOT_SIZE_ALGORITHM_VERSION

```rust
pub const SPOT_SIZE_ALGORITHM_VERSION: u32 = 1;
```

The version of the spot-size algorithm, including the beam resolver and the stages it composes. A change that alters any result is a new version, with regenerated vectors. Reported by `SpotSize::algorithm_version()` and `LaserSpotSize::algorithm_version()`.

### BeamShape

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamShape {
    pub waist_radius_major_um: f64,
    pub waist_radius_minor_um: f64,
    pub rayleigh_major_mm: f64,
    pub rayleigh_minor_mm: f64,
    pub focus_shift_mm: f64,
    pub axis_angle_deg: f64,
}
```

The numbers of a beam that the kernel reads. Usually from `ResolvedBeam::shape()`, but the caller may build one.

| Field | Unit |
|---|---|
| `waist_radius_major_um`, `waist_radius_minor_um` | µm (radius) |
| `rayleigh_major_mm`, `rayleigh_minor_mm` | mm |
| `focus_shift_mm` | mm, distance from the commanded focus to the waist |
| `axis_angle_deg` | degrees, in `[0, 180)`, build frame |

### SpotSeries

```rust
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpotSeries {
    pub major_radii_um: Vec<f64>,
    pub minor_radii_um: Vec<f64>,
    pub areas_um2: Vec<f64>,
}

impl SpotSeries {
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
}
```

The spot radii (µm) and the elliptical area (µm²) at each sample. The three vectors have the same length. `len()` and `is_empty()` refer to that length.

### SpotKernelInput

```rust
#[derive(Debug, Clone, Copy)]
pub struct SpotKernelInput<'a> {
    pub commanded_samples: usize,
    pub actual_samples: usize,
    pub commanded_z_mm: &'a [f64],
    pub actual_z_mm: &'a [f64],
}
```

The Z of one laser as the kernel reads it.

| Field | Meaning |
|---|---|
| `commanded_samples` | The length of the commanded output. |
| `actual_samples` | The length of the actual output. |
| `commanded_z_mm` | Commanded Z in mm. Not read by the commanded spot; only used for the tracking error. |
| `actual_z_mm` | Actual Z in mm. |

### SpotSizeResult

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct SpotSizeResult {
    pub commanded: SpotSeries,
    pub actual: SpotSeries,
    pub axis_angle_deg: f64,
}
```

The commanded and actual spot of one laser, and the major-axis angle in degrees (`[0, 180)`, build frame).

### commanded_defocus and actual_defocus

```rust
#[must_use]
pub fn commanded_defocus(n: usize, focus_shift_mm: f64) -> Vec<f64>

#[must_use]
pub fn actual_defocus(
    n: usize,
    actual_z_mm: &[f64],
    commanded_z_mm: &[f64],
    focus_shift_mm: f64,
) -> Vec<f64>
```

| Function | Result |
|---|---|
| `commanded_defocus` | `n` copies of `-focus_shift_mm`. A focus shift of `0.0` gives `-0.0`: the sign of zero is kept. |
| `actual_defocus` | For `i` in `0..n`: `tracking - focus_shift_mm`, where `tracking = actual_z_mm[i] - commanded_z_mm[i]` when both exist and the difference is finite, else `0.0`. The test is on the difference, so `1e308 - (-1e308)`, which overflows, has no tracking error. |

### propagate

```rust
#[must_use]
pub fn propagate(defocus_mm: &[f64], beam: &BeamShape) -> SpotSeries
```

The spot radii and area at each defocus value (mm), one entry per element of `defocus_mm`, with the kernel formula above.

### compute_spot_size

```rust
#[must_use]
pub fn compute_spot_size(beam: &BeamShape, request: &SpotKernelInput<'_>) -> SpotSizeResult
```

The commanded and actual spot of one laser: `commanded_defocus(request.commanded_samples, ..)` and `actual_defocus(request.actual_samples, ..)`, each through `propagate`, and `beam.axis_angle_deg`. Reproduces the reference CPU path bit for bit. Never fails; empty inputs give empty series.

### SpotSize

```rust
pub struct SpotSize { /* private fields */ }

impl SpotSize {
    pub fn commanded(&self) -> &SpotSeries;
    pub fn actual(&self) -> &SpotSeries;
    pub fn axis_angle_deg(&self) -> f64;
    pub fn beam(&self) -> &ResolvedBeam;
    pub fn algorithm_version(&self) -> u32;
}
```

The spot size of a laser together with the beam it came from. Derives `Debug`, `Clone`, `PartialEq`. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `commanded()`, `actual()` | The spot at each commanded or actual sample. |
| `axis_angle_deg()` | The major-axis orientation in the build frame, `[0, 180)` degrees. |
| `beam()` | The [`ResolvedBeam`](#resolvedbeam), with origins and findings. |
| `algorithm_version()` | `SPOT_SIZE_ALGORITHM_VERSION` (1). |

### spot_size_from_z

```rust
#[must_use]
pub fn spot_size_from_z(
    beam: &ResolvedBeam,
    commanded_z_mm: &[f64],
    actual_z_mm: &[f64],
) -> SpotSize
```

The spot size from a resolved beam and Z in millimetres that the caller has already **converted** ([`ZConverter`](calibration-z-stage.md#zconverter)) and **shifted** ([`shift_series`](timing-time-shift.md#shift_series)). The sample counts are the lengths of the two slices. Never fails.

---

## Module spot_size_access

Source: [spot_size_access.rs](../../../../rust/processing/src/spot_size_access.rs)

The spot size of a laser read from a file, through any `BuildSource` (an HDF5 file, an archive or a mock). It needs no HDF5 itself. `BuildSource` is described in [Columns and selection](../model/columns-selection.md).

Two accessors:

| Accessor | Reads samples? | Use |
|---|---|---|
| [`spot_size_beam`](#spot_size_beam) | No, metadata only | Warnings when a file opens, a settings panel. |
| [`spot_size`](#spot_size-function) | Yes, one laser in one layer | The spot size series. |

Both return `Result<Result<T, Unavailable>, Error>`:

- The **outer** `Error` is a real failure: a corrupt file, a failed read, a layer or a laser the build does not hold. See [Capabilities and errors](../model/capabilities-errors.md).
- The **inner** `Err` is an expected absence with its reason. The caller shows it and continues with the other lasers.

Everything the file does not say is answered by the caller's [`SpotSizeAssumptions`](#spotsizeassumptions). A value filled in from it has origin `Origin::CallerSupplied`.

**The laser's parameters come from the build's overview.** The accessor reads the one layer it is asked about (`layer_meta`) and takes a recorded laser's parameter snapshot from `overview()`; it walks no other layer. The same rule, and the same internal routine, serve the [position accessors](position-accessors.md#laser-facts-from-the-overview) (`correct_xy`, `convert_z`, `laser_position`). `spot_size` and [`convert_z`](position-accessors.md#convert_z) also resolve the Z calibration with one shared routine, so the two cannot differ.

How this path differs from the reference behaviour:

| Topic | This library | Reference |
|---|---|---|
| Row count | Each Z series has its own kept rows; `SpotSizeFinding::ZLengthsDiffer` reports a difference. | Keeps the shortest of all the streams it reads. The two agree wherever a laser's channels have the same length. |
| Laser with no Z channel | Unavailable (`NoZChannel`). | Fills the series with zeros. |
| Native period under a stride | `(period x stride) / stride`, reproduced so both paths agree bit for bit (a known quirk of version 1). | The same. |
| Series of fewer than two samples | Not shifted; `SpotSizeFinding::NotShifted`, stage stays `Physical`. | Skips the laser. |

### ZAssumptions

```rust
#[derive(Debug, Clone, Copy)]
pub struct ZAssumptions {
    pub field_size_mm: f64,
    pub offset_mm: f64,
    pub bit_resolution: i64,
    pub narrow_to_stored_width: bool,
}
```

What the caller decides about Z where the file is silent. Every field is required. `PartialEq`, `Eq` and `Hash` compare the bits of the numbers. It is also the Z part of a [`ZRequest`](position-accessors.md#zrequest) and of a [`PositionRequest`](position-accessors.md#positionrequest).

| Field | Used when | Reference answer |
|---|---|---|
| `field_size_mm` | Neither the user nor the file gives a Z field size. | `400.0` |
| `offset_mm` | The file has no Z offset (there is no override of it). | `0.0` |
| `bit_resolution` | Neither the user nor the file gives a series' bit resolution. | `20` |
| `narrow_to_stored_width` | If `true`, a series is converted at its stored type's width when that is smaller than its resolution (a 16-bit dataset under a 20-bit calibration converts at 16). The narrowed value has origin `CallerSupplied`. | `true` |

### UnitlessPeriod

```rust
#[derive(Debug, Clone, Copy)]
pub enum UnitlessPeriod {
    Seconds,
    Microseconds,
    MicrosecondsAbove(f64),
}
```

How a sample period with no unit (a V17 file writes `10.0`) is read. A period whose unit the Model recognises as `s`, `ms`, `us` or `ns` (for example V16's `10us`) is converted by that unit instead. An unknown unit counts as no unit. `PartialEq`, `Eq` and `Hash` compare the threshold by its bits.

| Variant | A bare number is |
|---|---|
| `Seconds` | seconds |
| `Microseconds` | microseconds |
| `MicrosecondsAbove(threshold)` | microseconds when it is strictly above `threshold`, seconds otherwise. Reference: `MicrosecondsAbove(0.001)`. |

### SpotSizeAssumptions

```rust
#[derive(Debug, Clone, Copy)]
pub struct SpotSizeAssumptions {
    pub beam: BeamAssumptions,
    pub timing: TimingFallbacks,
    pub z: ZAssumptions,
    pub sample_period: UnitlessPeriod,
    pub time_origin_s: f64,
}
```

Everything the file does not say about a spot size, as the caller answers it. Explicit, immutable, hashable (by bits) and part of the request's hash. The library has no default for any part.

| Field | Meaning |
|---|---|
| `beam` | The beam's seven answers ([`BeamAssumptions`](#beamassumptions)). |
| `timing` | The timing answers ([`TimingFallbacks`](timing-time-shift.md#timingfallbacks)). |
| `z` | The Z answers ([`ZAssumptions`](#zassumptions)). |
| `sample_period` | How a period with no unit is read ([`UnitlessPeriod`](#unitlessperiod)). |
| `time_origin_s` | The time, in seconds, of the laser's first native sample. Reference: `0.0`. |

```rust
use build_log::processing::{
    CardConvention, SpotSizeAssumptions, TimingFallbacks, UnitlessPeriod, UnknownUnitAs,
    ZAssumptions,
};

let assumptions = SpotSizeAssumptions {
    beam: beam_assumptions, // see BeamAssumptions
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

### SpotSizeRequest

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpotSizeRequest { /* private fields */ }

impl SpotSizeRequest {
    pub fn new(layer: LayerId, laser: LaserKey, assumptions: SpotSizeAssumptions) -> Self;
    pub fn with_selection(self, selection: ReadSelection) -> Self;
    pub fn with_timing_override(self, overrides: TimingOverride) -> Self;
    pub fn with_z_override(self, overrides: ZCalibrationOverride) -> Self;
    pub fn with_beam_override(self, overrides: SpotSizeOverride) -> Self;
    pub fn with_beam_from(self, laser: LaserKey) -> Self;
    // accessors, see the table
}
```

The spot size of one laser in one layer, asked for. Immutable; it compares and hashes, so it can key a cache.

| Builder | Purpose | Default from `new` |
|---|---|---|
| `new(layer, laser, assumptions)` | The layer, the laser and the caller's answers. There is no request without the answers. | — |
| `with_selection(selection)` | The rows to compute: a stride and a state filter. | `ReadSelection::new()` (every row) |
| `with_timing_override(overrides)` | The user's timing offsets, **as the user set them**. Copying a commanded override onto the actual offset is the caller's job. | `TimingOverride::new()` |
| `with_z_override(overrides)` | The user's Z calibration overrides. | `ZCalibrationOverride::new()` |
| `with_beam_override(overrides)` | The user's beam overrides. | `SpotSizeOverride::new()` |
| `with_beam_from(laser)` | Use **another laser's** parameters for the beam. This is how a caller whose laser has no train asks again. | `None` |

Accessors: `layer() -> LayerId`, `laser() -> &LaserKey`, `selection() -> &ReadSelection`, `timing_override() -> &TimingOverride`, `z_override() -> &ZCalibrationOverride`, `beam_override() -> &SpotSizeOverride`, `assumptions() -> &SpotSizeAssumptions`, `beam_from() -> Option<&LaserKey>`.

`LayerId` and `LaserKey` are in [Identity, metadata and context](../model/identity-meta-context.md); `ReadSelection` in [Columns and selection](../model/columns-selection.md); the three override types in [Parameters and overrides](../model/params-overrides.md).

### SpotSizeUnavailable

```rust
#[non_exhaustive]
pub enum SpotSizeUnavailable {
    Beam(BeamUnavailable),
    LaserNotInLayer,
    NoZChannel { series: ZSeries },
    ZRefused { series: ZSeries, refusal: ZRefusal },
    FilterNeedsState,
    NoRows,
}
```

Why a laser has no spot size: an expected absence. Implements `std::error::Error` and `Display`; derives `Debug`, `Clone`, `PartialEq`.

| Variant | When | `Display` |
|---|---|---|
| `Beam(reason)` | The laser has no beam ([`BeamUnavailable`](#beamunavailable)). | `no beam: {reason}` |
| `LaserNotInLayer` | The build holds the laser, but this layer does not record it. | `the laser is not recorded in the layer` |
| `NoZChannel { series }` | The laser has no Z channel of this series in the layer. | `the laser has no commanded Z channel in the layer` |
| `ZRefused { series, refusal }` | A Z series cannot be converted ([`ZRefusal`](calibration-z-stage.md#zrefusal)). The commanded series is checked first. | `the Z cannot be converted: {refusal}` |
| `FilterNeedsState` | The selection keeps only laser-on or only laser-off rows, and the laser has no state channel in the layer. | `the selection keeps laser-on or laser-off rows and the laser has no state channel in the layer` |
| `NoRows` | The selection keeps no row of a Z series (an empty laser, or a filter that keeps nothing). | `the selection keeps no row of the laser` |

### SpotSizeFinding

```rust
#[non_exhaustive]
pub enum SpotSizeFinding {
    ZLengthsDiffer { commanded: usize, actual: usize },
    NotShifted { series: ZSeries, samples: usize },
}
```

Something about the Z that a person looking at the spot size would want to know. Derives `Debug`, `Clone`, `PartialEq`.

| Variant | Meaning |
|---|---|
| `ZLengthsDiffer { commanded, actual }` | The two Z series have different numbers of kept rows; each keeps its own length. |
| `NotShifted { series, samples }` | A series of fewer than two samples was not shifted in time (a line needs two). |

### ZUsed

```rust
pub struct ZUsed { /* private fields */ }

impl ZUsed {
    pub fn field_size_mm(&self) -> &Resolved<f64>;
    pub fn offset_mm(&self) -> &Resolved<f64>;
    pub fn commanded_resolution(&self) -> &Resolved<i64>;
    pub fn actual_resolution(&self) -> &Resolved<i64>;
}
```

The Z calibration that was actually used, each value with its origin: the user's override, the file's value, or the caller's answer. Derives `Debug`, `Clone`, `PartialEq`. Returned by `LaserSpotSize::z()` and by [`ConvertedZ::used()`](position-accessors.md#convertedz).

| Accessor | Returns |
|---|---|
| `field_size_mm()` | The Z field size in mm. |
| `offset_mm()` | The Z offset in mm (no override exists). |
| `commanded_resolution()`, `actual_resolution()` | The bit resolution the series was converted at: the calibration's, or the stored width when that is narrower and `narrow_to_stored_width` is set (then the origin is `CallerSupplied`). |

### LaserSpotSize

```rust
pub struct LaserSpotSize { /* private fields */ }
```

The spot size of one laser in one layer, for the rows the selection kept. Derives `Debug`, `Clone`, `PartialEq`. Only the library constructs it.

| Accessor | Returns |
|---|---|
| `commanded()`, `actual()` | `&SpotSeries`: the spot at each commanded or actual sample. |
| `commanded_rows()`, `actual_rows()` | `&NativeIndex`: the native sample index in the file of each sample. |
| `axis_angle_deg()` | `f64`: the major-axis orientation in the build frame, `[0, 180)` degrees. |
| `beam()` | `&ResolvedBeam`, with origins and findings. |
| `algorithm_version()` | `u32`: `SPOT_SIZE_ALGORITHM_VERSION`. |
| `stage()` | [`Stage`](calibration-z-stage.md#stage): `Shifted` when both series were shifted, else `Physical`. |
| `timing()` | `&TimingResolution`: the native period, the card's sign and the two offsets, with origins ([details](timing-time-shift.md#timingresolution)). |
| `z()` | `&ZUsed`: the Z calibration as used. |
| `period()` | `&Resolved<f64>`: the sample period as recorded, in seconds, **not** under a stride. Origin `None` when the file states its unit, `CallerSupplied` when the caller's `UnitlessPeriod` rule read it or the file has none. |
| `findings()` | `&[SpotSizeFinding]`. |

### spot_size_beam

```rust
pub fn spot_size_beam(
    source: &dyn BuildSource,
    laser: &LaserKey,
    beam_from: Option<&LaserKey>,
    overrides: &SpotSizeOverride,
    assumptions: &BeamAssumptions,
) -> Result<Result<ResolvedBeam, BeamUnavailable>, Error>
```

The beam of a laser, **metadata only**; no sample is read.

| Parameter | Meaning |
|---|---|
| `source` | Any `BuildSource`. |
| `laser` | The laser asked about; it must be held by the build. |
| `beam_from` | Another laser whose parameters are used for the beam, or `None` for the laser's own. |
| `overrides`, `assumptions` | As for [`resolve_beam`](#resolve_beam). |

Returns `Ok(Ok(beam))`, `Ok(Err(reason))` for a laser with no beam, or `Err(error)`:

- `ErrorKind::NotPresent` when the build does not hold `laser` or `beam_from`. A laser that only the calibration names, and no layer records, is **not** held.
- Any error from `source.build()`.

This function always calls `source.build()`, which on a lazy source reads every layer the first time. A caller that already has the parameters (for example from the overview, to list the calibration's lasers) should call [`resolve_beam_of`](#resolve_beam_of), which reads nothing.

### spot_size (function)

```rust
pub fn spot_size(
    source: &dyn BuildSource,
    request: &SpotSizeRequest,
    context: &ReadContext,
) -> Result<Result<LaserSpotSize, SpotSizeUnavailable>, Error>
```

The spot size of one laser in one layer. `context` is the `ReadContext` (cancellation, progress, cache budget) passed to every read; see [Columns and selection](../model/columns-selection.md).

```mermaid
flowchart TD
    A["layer_meta and overview"] --> B{"Laser in layer?"}
    B -->|"no"| U1["LaserNotInLayer"]
    B -->|"yes"| C{"Beam resolves?"}
    C -->|"no"| U2["Beam(reason)"]
    C -->|"yes"| D{"Both Z channels?"}
    D -->|"no"| U3["NoZChannel"]
    D -->|"yes"| E{"Both converters build?"}
    E -->|"no"| U4["ZRefused"]
    E -->|"yes"| F{"Rows can be chosen?"}
    F -->|"no state channel"| U5["FilterNeedsState"]
    F -->|"yes"| G{"Rows kept?"}
    G -->|"none"| U6["NoRows"]
    G -->|"yes"| H["convert, shift, kernel: LaserSpotSize"]
```

Steps:

1. Read the requested layer's metadata (`layer_meta`) and the build's `overview`. Find the laser in the layer.
2. Find the parameters of the laser and of the beam laser (`beam_from`, or the laser itself). For a laser the layer records, they come from the overview without walking the layers. `source.build()` is called only when the laser is not recorded in this layer, or when the overview names it under a different name of the same number (for example `Laser_01` against `Laser_1`). The [position accessors](position-accessors.md#laser-facts-from-the-overview) follow the same rule.
3. If the layer does not record the laser: `LaserNotInLayer`.
4. Resolve the beam with `resolve_beam_of` from the beam laser's parameters; failure is `Beam(reason)`.
5. Find the commanded Z channel, then the actual Z channel; a missing one is `NoZChannel`.
6. Resolve the Z calibration (`resolve_z_calibration` with the request's Z override), fill absent values from `ZAssumptions`, apply the narrower-dataset rule with `StoredWidths::of_channels`, and build a `ZConverter` for the commanded series, then the actual series; a refusal is `ZRefused`. This is the same routine as [`convert_z`](position-accessors.md#convert_z) uses.
7. Choose the laser's rows once with `source.laser_rows` and the request's selection. A `NotPresent` error here (a state filter with no state channel) is `FilterNeedsState`.
8. Read both Z channels through those rows at `Precision::F64`. If either is empty: `NoRows`. Convert each code to mm. The read column's own buffer is converted when nothing else holds it (`ColumnData::into_f64_vec`); it is copied only when a cache or a slice holds it.
9. Read the sample period: the snapshot's `scanner_card.sample_period`, else the channel's time-axis period. Apply its unit if the Model recognises it, else the `UnitlessPeriod` rule. Declare the native period to the timing as `(period x stride) / stride`, and resolve the timing with the request's timing override and `assumptions.timing`.
10. Compute timestamps as `time_origin_s + native index x period` (the period as recorded, not under a stride) and shift each series with its own offset. A series of fewer than two samples is left unshifted with `NotShifted`. Different lengths add `ZLengthsDiffer`.
11. Compute the spot with `spot_size_from_z`.

Returns `Ok(Ok(LaserSpotSize))`, `Ok(Err(SpotSizeUnavailable))`, or `Err(Error)` for:

- a layer the build does not hold (from `layer_meta`);
- a laser (or `beam_from` laser) the build does not hold: `ErrorKind::NotPresent`;
- a failed read, or a cancelled one;
- `ErrorKind::Corrupt` when a Z read at `f64` does not come back as `f64`, or a series cannot be shifted for another reason than too few samples.

```rust
use build_log::processing::{spot_size, SpotSizeRequest};
use build_log::{LaserKey, LayerId, ReadContext, ReadSelection, StateRows};

let request = SpotSizeRequest::new(LayerId(1), LaserKey::new("Laser_1", 1), assumptions)
    .with_selection(ReadSelection::new().with_stride(3).with_rows(StateRows::OnOnly));
match spot_size(&source, &request, &ReadContext::new())? {
    Ok(spot) => {
        let areas = &spot.actual().areas_um2;
        println!("{} samples, stage {}", areas.len(), spot.stage().name());
    }
    Err(reason) => println!("no spot size: {reason}"),
}
```

---

## See also

- [Processing: beam and spot size](../../guide/tasks/processing-beam-spot.md): how to use these functions together.
- [Processing internals](../../guide/contributors/processing-internals.md): how the stages are designed and verified.
- [Calibration, Z conversion and stages](calibration-z-stage.md): `Resolved`, `ZConverter`, `ZRefusal`, `ZSeries` and `Stage`.
- [Position accessors](position-accessors.md): `correct_xy`, `convert_z` and `laser_position`, the other accessors that read a laser through any `BuildSource`.
- [XY correction](xy-correction.md): the correction of X and Y.
- [Timing offsets and time shift](timing-time-shift.md): `TimingFallbacks`, `TimingResolution` and `shift_series`.
- [Parameters and overrides](../model/params-overrides.md): `LaserParameters`, `SpotSizeOverride`, `TimingOverride` and `ZCalibrationOverride`.
- [Columns and selection](../model/columns-selection.md): `BuildSource`, `ReadSelection`, `ReadContext` and `NativeIndex`.
- [Identity, metadata and context](../model/identity-meta-context.md): `LayerId` and `LaserKey`.
- [Channels, units and time](../model/channels-units-time.md): `Quantity` and its unit.
- [Capabilities and errors](../model/capabilities-errors.md): `Error` and `ErrorKind`.
- [Provenance, quality and extras](../model/provenance-quality-extra.md): `Origin`.
