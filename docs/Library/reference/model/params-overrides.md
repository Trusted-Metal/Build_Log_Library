# Parameters and overrides

This page covers the parameter snapshot of a laser (the calibration of its optical train as the file holds it) and the override objects a caller passes with a processing request to replace some of those values: the timing, the Z calibration, the beam and the correction of X and Y. All items are in `build-log-model` and re-exported at the root of `build_log`. See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

## Contents

- [Module `params`](#module-params)
  - The snapshot: [`LaserParameters`](#laserparameters), [`OpticalTrainParameters`](#opticaltrainparameters), [`ScannerParameters`](#scannerparameters), [`GalvoParameters`](#galvoparameters), [`ScannerCardParameters`](#scannercardparameters), [`LightSourceParameters`](#lightsourceparameters)
  - Values and equations: [`ParameterValue`](#parametervalue), [`GalvoProtocol`](#galvoprotocol), [`Equation`](#equation), [`EquationKind`](#equationkind), [`NamedConstant`](#namedconstant)
  - Origin texts: [`SCAN_HEAD_OFFSET_SIGN_OPPOSITE` and `BIT_RESOLUTION_GLOBAL`](#scan_head_offset_sign_opposite-and-bit_resolution_global)
  - [Parameter names](#parameter-names)
- [Module `overrides`](#module-overrides): [`TimingOverride`](#timingoverride), [`ZCalibrationOverride`](#zcalibrationoverride), [`SpotSizeOverride`](#spotsizeoverride), [`CorrectionOverride`](#correctionoverride)

---

## Module `params`

Source: [params.rs](../../../../rust/model/src/params.rs)

What a file holds for a laser: the calibration of its optical train. **Parameters are held per laser**, with the number of the optical train kept as a label. The snapshot has the scanner, the three galvos, the scanner card, the light source (with its volts-to-watts equation as named constants), the optics of the train, and the descriptors of the laser's correction grids.

- **A grid's values are not here.** They are bulk data, read with `ColumnSource::read_grid` (see [Events, images and grids](events-images-grids.md#module-grids)).
- **A correction file, as distinct from the grids, has no type.** If a file holds one, it is kept untyped in `extra`.
- **Every value is as the file gave it.** A quantity has a unit only if the file states one; otherwise its unit is unknown.
- **An absent value is absent.** Every value is an `Option`; a laser with no calibration has no snapshot at all (`LaserMeta::parameters` is `None`).
- **Equations are a type and named constants**, never a positional string: `b` and `a` for a line, `c0`, `c1`, ... for a polynomial, the intercept first.

The snapshot structs are built by the library with `Default`, because a snapshot has some seventy optional values and a producer sets the ones it knows; a value added later must not break a producer's build.

```mermaid
flowchart TD
    LP["LaserParameters"] --> O["optics: OpticalTrainParameters"]
    LP --> S["scanner: ScannerParameters"]
    LP --> GX["galvo_x, galvo_y, galvo_z: GalvoParameters"]
    LP --> SC["scanner_card: ScannerCardParameters"]
    LP --> LS["light_source: LightSourceParameters"]
    LS --> EQ["volts_to_watts: Equation"]
    LP --> GR["grids: Vec of CorrectionGrid"]
```

### `LaserParameters`

```rust
#[non_exhaustive]
#[derive(Default)]
pub struct LaserParameters {
    pub optical_train_number: Option<u32>,
    pub optics: OpticalTrainParameters,
    pub scanner: ScannerParameters,
    pub galvo_x: GalvoParameters,
    pub galvo_y: GalvoParameters,
    pub galvo_z: GalvoParameters,
    pub scanner_card: ScannerCardParameters,
    pub light_source: LightSourceParameters,
    pub origins: Origins,
    pub grids: Vec<CorrectionGrid>,
    pub extra: Extra,
}
```

The parameters of one laser, as its file holds them. In V17, laser N uses optical train N.

| Field | Meaning |
|---|---|
| `optical_train_number` | The number of the train the values come from, as a label. V17 does not say which train a laser uses, so the adapter pairs them by number and the origins say so. |
| `optics` | [`OpticalTrainParameters`](#opticaltrainparameters). |
| `scanner` | [`ScannerParameters`](#scannerparameters). |
| `galvo_x`, `galvo_y`, `galvo_z` | One [`GalvoParameters`](#galvoparameters) per axis. |
| `scanner_card` | [`ScannerCardParameters`](#scannercardparameters). |
| `light_source` | [`LightSourceParameters`](#lightsourceparameters). |
| `origins` | How a value came to be, when it is not simply "the file said so", by value name (for example `light_source.volts_to_watts`). See [`Origins`](provenance-quality-extra.md#origins). |
| `grids` | The descriptors of the laser's correction grids ([`CorrectionGrid`](events-images-grids.md#correctiongrid)), in the order the file names them. |
| `extra` | What the adapter did not type of the calibration, by path (the grids are typed and not here). See [`Extra`](provenance-quality-extra.md#extra). |

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | An empty snapshot (same as `Default`). |
| `values` | `fn values(&self) -> Vec<(String, ParameterValue)>` | Every value that is set, by [name](#parameter-names), sorted by name. Absent values are not listed, and the equation is not listed (read `light_source.volts_to_watts`). |
| `set` | `fn set(&mut self, name: &str, value: ParameterValue) -> Result<(), Error>` | Sets a value by name: the inverse of `values`, and the single place that maps a name to a field. |

**Errors of `set`:** `ErrorKind::ValidationError` if the name is not a parameter, or the [`ParameterValue`](#parametervalue) is of the wrong kind for it.

**Constructed by:** library. `non_exhaustive`.

```rust
let mut parameters = LaserParameters::new();
parameters.set("scanner.rotation", ParameterValue::Quantity(Quantity::from_file(90.0, Some("deg"))))?;
parameters.set("galvo_x.protocol", ParameterValue::Protocol(GalvoProtocol::Sl2100))?;
for (name, value) in parameters.values() {
    println!("{name} = {value:?}");
}
```

### `OpticalTrainParameters`

The optics of an optical train: what identifies it, its beam and its thermal-lensing test. Several values are absent from older files, which have no units. **Constructed by:** library, with `Default`. `non_exhaustive`.

| Field | Type |
|---|---|
| `id`, `scanner_number`, `metadata`, `profile_type`, `waist_definition` | `Option<String>` |
| `waist_major`, `waist_minor`, `waist_offset_z` | `Option<Quantity>` |
| `build_plane_offset_major`, `build_plane_offset_minor` | `Option<Quantity>` |
| `collimator_focal_length` | `Option<Quantity>` |
| `m2_major`, `m2_minor` | `Option<f64>` (beam quality factor, no unit) |
| `major_axis_angle` | `Option<Quantity>` |
| `major_waist_d4sigma`, `minor_waist_d4sigma` | `Option<Quantity>` |
| `nominal_working_distance`, `default_position`, `position` | `Option<Quantity>` |
| `moveable` | `Option<bool>` |
| `rayleigh_length_major`, `rayleigh_length_minor` | `Option<Quantity>` |
| `thermal_lensing_focal_plane_shift`, `thermal_lensing_threshold` | `Option<Quantity>` |
| `thermal_lensing_test_passed` | `Option<bool>` |

### `ScannerParameters`

The scan head: its model and serial number, the field it covers, where it sits and how it is turned and scaled. **Constructed by:** library, with `Default`. `non_exhaustive`.

| Field | Type |
|---|---|
| `model`, `serial` | `Option<String>` |
| `field_size_x`, `field_size_y`, `field_size_z` | `Option<Quantity>` |
| `offset_x`, `offset_y`, `offset_z` | `Option<Quantity>` |
| `rotation` | `Option<Quantity>` |
| `scaling_x`, `scaling_y` | `Option<f64>` |
| `x_galvo_to_exit_aperture`, `y_galvo_to_exit_aperture` | `Option<Quantity>` |

### `GalvoParameters`

One galvo (an axis of the scan head): its bit widths, protocol, range of motion, smoothing and tuning. **Constructed by:** library, with `Default`. `non_exhaustive`.

| Field | Type |
|---|---|
| `actual_bit_resolution`, `commanded_bit_resolution` | `Option<i64>` |
| `protocol` | `Option<GalvoProtocol>` |
| `range_of_motion` | `Option<Quantity>` |
| `smoothing_kernel` | `Option<String>` |
| `smoothing_parameters` | `Option<f64>` |
| `tuning_parameters`, `tuning_type` | `Option<String>` |

### `ScannerCardParameters`

The scanner card: when each position is sampled, and how often. **Constructed by:** library, with `Default`. `non_exhaustive`.

| Field | Type | Meaning |
|---|---|---|
| `actual_position_timing_offset` | `Option<i64>` | Whole number; the file does not state its unit. |
| `commanded_position_timing_offset` | `Option<i64>` | Whole number; the file does not state its unit. |
| `sample_period` | `Option<Quantity>` | The sample period. |

### `LightSourceParameters`

The light source: the laser's model and serial number, its wavelength and power limits, and the equation from the volts of its power channel to watts. **Constructed by:** library, with `Default`. `non_exhaustive`.

| Field | Type |
|---|---|
| `model`, `serial` | `Option<String>` |
| `wavelength` | `Option<Quantity>` |
| `power_bit_resolution` | `Option<i64>` |
| `power_max_actual`, `power_max_nominal`, `power_min_actual`, `power_min_nominal` | `Option<Quantity>` |
| `volts_to_watts` | `Option<`[`Equation`](#equation)`>` |

### `ParameterValue`

```rust
pub enum ParameterValue {
    Quantity(Quantity),
    Plain(f64),
    Whole(i64),
    Flag(bool),
    Text(String),
    Protocol(GalvoProtocol),
}
```

A value of the snapshot, by kind, as `LaserParameters::values` lists it. Also used by `BuildContext` and the override objects.

| Variant | Meaning |
|---|---|
| `Quantity(q)` | A number with a unit the file states, or an unknown unit ([`Quantity`](channels-units-time.md#quantity)). |
| `Plain(x)` | A number with no unit (a scaling, a smoothing parameter). |
| `Whole(n)` | A whole number (a bit width, a timing offset). |
| `Flag(b)` | A flag. |
| `Text(s)` | Text. |
| `Protocol(p)` | A [`GalvoProtocol`](#galvoprotocol). |

**Closed** (not `non_exhaustive`): a consumer matches on which kind a value is.

### `GalvoProtocol`

The protocol a galvo is driven with. Known words are matched exactly as written. An open domain, `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Xy2100` | `XY2-100`: the 16-bit protocol. |
| `Sl2100` | `SL2-100`: the 20-bit protocol that V17 files hold. |
| `Other(text)` | A protocol this library has no name for, exactly as spelled. |

### `Equation`

```rust
#[non_exhaustive]
pub struct Equation {
    pub kind: EquationKind,
    pub constants: Vec<NamedConstant>,
}
```

An equation: its algorithm and its constants, by name.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(kind: EquationKind) -> Self` | An equation with no constants. |
| `with_constant` | `fn with_constant(self, name: impl Into<String>, value: f64) -> Self` | Builder: one more constant. |
| `constant` | `fn constant(&self, name: &str) -> Option<f64>` | The value of the constant of this name. |

**Match constants by name, never by position.** **Constructed by:** library. `non_exhaustive`.

```rust
let line = Equation::new(EquationKind::Linear).with_constant("b", -3.2).with_constant("a", 101.5);
let watts = line.constant("a").unwrap() * volts + line.constant("b").unwrap();
```

### `EquationKind`

The algorithm of an equation. Known words are matched exactly. An open domain, `non_exhaustive`.

| Variant | Formula | Constants |
|---|---|---|
| `Linear` | `W = a*V + b` | `b` (intercept), `a` (slope), in that order |
| `Polynomial` | `W = c0 + c1*V + c2*V^2 + ...` | `c0`, `c1`, ... in that order |
| `Other(text)` | unknown, as spelled | none are named |

### `NamedConstant`

```rust
#[non_exhaustive]
pub struct NamedConstant {
    pub name: String,
    pub value: f64,
}
impl NamedConstant {
    pub fn new(name: impl Into<String>, value: f64) -> Self;
}
```

A constant of an equation, by name. **Constructed by:** library. `non_exhaustive`.

### `SCAN_HEAD_OFFSET_SIGN_OPPOSITE` and `BIT_RESOLUTION_GLOBAL`

```rust
pub const SCAN_HEAD_OFFSET_SIGN_OPPOSITE: &str =
    "scan-head offset: its sign is opposite to other versions' (inferred), kept as written";
pub const BIT_RESOLUTION_GLOBAL: &str =
    "bit resolution: one value in the file for every laser and axis";
```

Texts that the parameter origins hold:

- `SCAN_HEAD_OFFSET_SIGN_OPPOSITE`: a scan-head offset whose sign is opposite to the sign the same offset has in other versions' files. The relation is inferred from the magnitudes of one machine's two lasers, and **the value is kept as written and never flipped**.
- `BIT_RESOLUTION_GLOBAL`: the file gave one bit resolution for every laser and every axis, and the adapter gave it to this laser's galvo.

### Parameter names

The names `LaserParameters::values` lists and `LaserParameters::set` accepts are `<group>.<field>`, with the field names of the structs above:

| Prefix | Fields |
|---|---|
| `optics.` | every field of `OpticalTrainParameters` |
| `scanner.` | every field of `ScannerParameters` |
| `galvo_x.`, `galvo_y.`, `galvo_z.` | every field of `GalvoParameters` |
| `scanner_card.` | every field of `ScannerCardParameters` |
| `light_source.` | every field of `LightSourceParameters` except `volts_to_watts` |

The kind of each value follows its field type: `Option<Quantity>` is `Quantity`, `Option<f64>` is `Plain`, `Option<i64>` is `Whole`, `Option<bool>` is `Flag`, `Option<String>` is `Text`, `Option<GalvoProtocol>` is `Protocol`.

---

## Module `overrides`

Source: [overrides.rs](../../../../rust/model/src/overrides.rs)

The user's settings that a processing request carries: the timing offsets, the Z calibration, the spot-size beam and the correction of X and Y.

| Type | Carries | Passed to processing with |
|---|---|---|
| [`TimingOverride`](#timingoverride) | the offsets of the commanded and actual positions, in sample-period steps | `resolve_timing`, `SpotSizeRequest::with_timing_override` |
| [`ZCalibrationOverride`](#zcalibrationoverride) | the Z field size and the Z bit resolutions | `resolve_z_calibration`, `SpotSizeRequest::with_z_override`, `ZRequest::with_z_override`, `PositionRequest::with_z_override` |
| [`SpotSizeOverride`](#spotsizeoverride) | the beam | `resolve_beam`, `resolve_beam_of`, `spot_size_beam`, `SpotSizeRequest::with_beam_override` |
| [`CorrectionOverride`](#correctionoverride) | the X and Y field sizes and offsets, the rotation, the X and Y bit resolutions, the flips | `resolve_xy_calibration`, `resolve_correction_inputs`, `CorrectionRequest::with_override`, `PositionRequest::with_override` |

**What an override is.** A value the caller sets **replaces the file's value for this request**; a value it does not set leaves the file's value (and the library's resolution of it) as it is. Every field is an `Option`: `None` means "not overridden", which is not zero. The objects carry what a consumer application's machine settings carry today, and no more; in particular there is **no Z-offset override**. A request carries the override **as the user set it**: the library puts it over the file's values.

The rules:

- **Immutable.** Built once with the `with_*` methods, read through the fields.
- **Hashable, with equal meaning equal bits.** Two overrides are equal when every value has the same bit pattern: a `NaN` equals the same `NaN`, and `0.0` is not `-0.0`. A request used as a key never finds two settings equal that would give different results. A `NaN` override is representable, because a consumer's settings can hold one.
- **Listable by name.** `values()` gives every value that is set, by name, sorted by name, as `ParameterValue::Plain` (for `f64`), `ParameterValue::Whole` (for `i64`) or `ParameterValue::Flag` (for `bool`). Nothing here serializes.
- **Never validated here.** An override is what the user typed; whether it is usable is for the resolver to say, with a reason (see [Calibration, Z conversion and stages](../processing/calibration-z-stage.md) and [XY correction](../processing/xy-correction.md)).

All four types share these methods:

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | No override (same as `Default`). |
| `is_empty` | `fn is_empty(&self) -> bool` | Whether nothing is overridden. |
| `values` | `fn values(&self) -> Vec<(&'static str, ParameterValue)>` | Every value set, by field name, sorted. |
| `with_<field>` | `fn with_<field>(self, value) -> Self` | Builder: sets one field. One per field. |

All four are **constructed by:** caller-options, `non_exhaustive`, and implement `Eq` and `Hash` by bit pattern.

### `TimingOverride`

```rust
#[non_exhaustive]
pub struct TimingOverride {
    pub commanded_offset_steps: Option<f64>,
    pub actual_offset_steps: Option<f64>,
}
```

The timing offsets the user set, **in sample-period steps** (a step is one sample period, not seconds): `-21.0` shifts the commanded positions 21 sample periods earlier.

| Field | Builder | Meaning |
|---|---|---|
| `commanded_offset_steps` | `with_commanded_offset_steps(steps: f64)` | Offset of the commanded positions. |
| `actual_offset_steps` | `with_actual_offset_steps(steps: f64)` | Offset of the actual positions. |

### `ZCalibrationOverride`

```rust
#[non_exhaustive]
pub struct ZCalibrationOverride {
    pub field_size_z_mm: Option<f64>,
    pub commanded_bit_resolution_z: Option<i64>,
    pub actual_bit_resolution_z: Option<i64>,
}
```

The Z calibration the user set. **There is no offset here**: the Z offset is always the file's.

| Field | Builder | Meaning |
|---|---|---|
| `field_size_z_mm` | `with_field_size_z_mm(millimetres: f64)` | The field size of Z, in millimetres. |
| `commanded_bit_resolution_z` | `with_commanded_bit_resolution_z(bits: i64)` | Bit resolution of the commanded Z. |
| `actual_bit_resolution_z` | `with_actual_bit_resolution_z(bits: i64)` | Bit resolution of the actual Z. |

### `SpotSizeOverride`

```rust
#[non_exhaustive]
pub struct SpotSizeOverride {
    pub waist_major_um: Option<f64>,
    pub waist_minor_um: Option<f64>,
    pub rayleigh_major_mm: Option<f64>,
    pub rayleigh_minor_mm: Option<f64>,
    pub m2_major: Option<f64>,
    pub m2_minor: Option<f64>,
    pub waist_offset_z_mm: Option<f64>,
    pub thermal_shift_mm: Option<f64>,
    pub major_axis_angle_deg: Option<f64>,
    pub scanner_rotation_deg: Option<f64>,
}
```

The beam the user set. Note the units: **the waist is a diameter in micrometres**, the Rayleigh length and other lengths are in millimetres, angles in degrees. A value not set falls through to the file's. The scanner rotation is here because spot size reads it (the major axis is given in the scanner frame). Each field has a builder `with_<field>(value: f64)`.

| Field | Builder | Meaning |
|---|---|---|
| `waist_major_um`, `waist_minor_um` | `with_waist_major_um`, `with_waist_minor_um` | The waist **diameter** along the major and minor axis, in µm. |
| `rayleigh_major_mm`, `rayleigh_minor_mm` | `with_rayleigh_major_mm`, `with_rayleigh_minor_mm` | The Rayleigh length along each axis, in mm. |
| `m2_major`, `m2_minor` | `with_m2_major`, `with_m2_minor` | The beam quality factor M² along each axis; a Rayleigh length is derived from it when there is none. |
| `waist_offset_z_mm` | `with_waist_offset_z_mm` | Where the waist is relative to the commanded focus, in mm. |
| `thermal_shift_mm` | `with_thermal_shift_mm` | The thermal-lensing shift of the focal plane, in mm. |
| `major_axis_angle_deg` | `with_major_axis_angle_deg` | The orientation of the major axis in the scanner frame, in degrees. |
| `scanner_rotation_deg` | `with_scanner_rotation_deg` | The rotation of the scanner, in degrees. |

```rust
let timing = TimingOverride::new().with_commanded_offset_steps(-21.0);
let beam = SpotSizeOverride::new().with_waist_major_um(80.0).with_waist_minor_um(78.0);
assert!(!timing.is_empty());
assert_eq!(beam.values().len(), 2);
```

### `CorrectionOverride`

```rust
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct CorrectionOverride {
    pub field_size_x_mm: Option<f64>,
    pub field_size_y_mm: Option<f64>,
    pub offset_x_mm: Option<f64>,
    pub offset_y_mm: Option<f64>,
    pub rotation_deg: Option<f64>,
    pub commanded_bit_resolution_x: Option<i64>,
    pub commanded_bit_resolution_y: Option<i64>,
    pub actual_bit_resolution_x: Option<i64>,
    pub actual_bit_resolution_y: Option<i64>,
    pub flip_x: Option<bool>,
    pub flip_y: Option<bool>,
}

impl CorrectionOverride {
    pub fn new() -> Self;
    pub fn with_field_size_x_mm(self, millimetres: f64) -> Self;
    pub fn with_field_size_y_mm(self, millimetres: f64) -> Self;
    pub fn with_offset_x_mm(self, millimetres: f64) -> Self;
    pub fn with_offset_y_mm(self, millimetres: f64) -> Self;
    pub fn with_rotation_deg(self, degrees: f64) -> Self;
    pub fn with_commanded_bit_resolution_x(self, bits: i64) -> Self;
    pub fn with_commanded_bit_resolution_y(self, bits: i64) -> Self;
    pub fn with_actual_bit_resolution_x(self, bits: i64) -> Self;
    pub fn with_actual_bit_resolution_y(self, bits: i64) -> Self;
    pub fn with_flip_x(self, flip: bool) -> Self;
    pub fn with_flip_y(self, flip: bool) -> Self;
    pub fn is_empty(&self) -> bool;
    pub fn values(&self) -> Vec<(&'static str, ParameterValue)>;
}
```

The correction of X and Y that the user set. A value that is not set is the file's. **The files carry no flip attribute, so a flip that is not set is off.**

| Field | Builder | Meaning | Snapshot value it replaces |
|---|---|---|---|
| `field_size_x_mm`, `field_size_y_mm` | `with_field_size_x_mm(millimetres)`, `with_field_size_y_mm(millimetres)` | The field size of X and of Y, in millimetres. | `scanner.field_size_x`, `scanner.field_size_y` |
| `offset_x_mm`, `offset_y_mm` | `with_offset_x_mm(millimetres)`, `with_offset_y_mm(millimetres)` | The scanner offset of X and of Y, in millimetres. | `scanner.offset_x`, `scanner.offset_y` |
| `rotation_deg` | `with_rotation_deg(degrees)` | The rotation of the scanner, in degrees. | `scanner.rotation` |
| `commanded_bit_resolution_x`, `commanded_bit_resolution_y` | `with_commanded_bit_resolution_x(bits)`, `with_commanded_bit_resolution_y(bits)` | The bit resolution of the commanded X and Y. | `galvo_x.commanded_bit_resolution`, `galvo_y.commanded_bit_resolution` |
| `actual_bit_resolution_x`, `actual_bit_resolution_y` | `with_actual_bit_resolution_x(bits)`, `with_actual_bit_resolution_y(bits)` | The bit resolution of the actual X and Y. | `galvo_x.actual_bit_resolution`, `galvo_y.actual_bit_resolution` |
| `flip_x`, `flip_y` | `with_flip_x(flip)`, `with_flip_y(flip)` | Whether X or Y is mirrored in the result. | none: the files have no flip |

| Method | Behaviour |
|---|---|
| `new()` | No override: every value is the file's, and no flip is set. Same as `Default`. |
| `is_empty()` | Whether nothing is set. **A flip set to `false` is set**, so `CorrectionOverride::new().with_flip_x(false)` is not empty, and is not equal to `CorrectionOverride::new()`. |
| `values()` | Every value that is set, by field name, sorted by name. The `f64` fields are `ParameterValue::Plain`, the `i64` fields `ParameterValue::Whole`, the flips `ParameterValue::Flag`. |

Equality and hashing compare the bits of each value, as for the other overrides: `with_rotation_deg(0.0)` is not `with_rotation_deg(-0.0)`, and a commanded resolution is not the same setting as an actual one of the same value.

**How it reaches processing.** Pass it with [`CorrectionRequest::with_override`](../processing/xy-correction.md#correctionrequest) or [`PositionRequest::with_override`](../processing/position-accessors.md#positionrequest), or directly to `resolve_xy_calibration` and `resolve_correction_inputs`. A value from it has the origin `Origin::Overridden`; an unset flip has `Origin::Defaulted`. A BitsGrid does not use the field sizes or the rotation: `Applied::ignored_overrides()` lists the ones that were set, by the names `values()` gives.

```rust
use build_log::{CorrectionOverride, ParameterValue};

let ovr = CorrectionOverride::new()
    .with_field_size_x_mm(600.0)
    .with_flip_x(true)
    .with_flip_y(false)
    .with_actual_bit_resolution_y(18)
    .with_rotation_deg(0.0);
assert!(!ovr.is_empty());
assert_eq!(
    ovr.values(),
    vec![
        ("actual_bit_resolution_y", ParameterValue::Whole(18)),
        ("field_size_x_mm", ParameterValue::Plain(600.0)),
        ("flip_x", ParameterValue::Flag(true)),
        ("flip_y", ParameterValue::Flag(false)),
        ("rotation_deg", ParameterValue::Plain(0.0)),
    ]
);
```

## See also

- [Events, images and grids](events-images-grids.md)
- [Calibration, Z conversion and stages](../processing/calibration-z-stage.md)
- [XY correction](../processing/xy-correction.md) and [Position accessors](../processing/position-accessors.md): where `CorrectionOverride` is used
- [Beam and spot size](../processing/beam-spot-size.md)
- [Reading metadata](../../guide/tasks/reading-metadata.md)
