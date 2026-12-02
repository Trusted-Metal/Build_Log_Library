# Processing internals

This page is for contributors who work on the `build-log-processing` crate in [`rust/processing`](../../../../rust/processing). It explains the rules every processing stage follows, how the algorithm is versioned, and how recorded vectors hold each result to a reference implementation, bit for bit.

## Where processing sits

Processing computes derived values (Z in millimetres, time-shifted positions, the beam model, spot size) from model values. It depends on `build-log-model` only. The architecture guard `processing_does_not_depend_on_io` fails if it ever reaches `build-log-io`, directly or through another crate. Consumers reach it through the facade's `processing` feature as `build_log::processing`.

| Module | What it does |
|---|---|
| [`stage`](../../../../rust/processing/src/stage.rs) | `Stage`: the named stages a laser's data goes through, in order: `Raw`, `Physical`, `Shifted`, `Corrected`. |
| [`calibration`](../../../../rust/processing/src/calibration.rs) | `resolve_z_calibration`: the Z calibration from the user's override over the file's value, each value with its origin. |
| [`z_conversion`](../../../../rust/processing/src/z_conversion.rs) | `ZConverter`, `bits_to_mm`: the linear conversion of Z from bits to millimetres. |
| [`timing_offsets`](../../../../rust/processing/src/timing_offsets.rs) | `resolve_timing`: the scanner card's timing offsets in seconds and in the shifter's sign convention. |
| [`time_shift`](../../../../rust/processing/src/time_shift.rs) | `timestamps`, `shift_channel`, `shift_series`: moves a position series in time by its offset. |
| [`beam_units`](../../../../rust/processing/src/beam_units.rs) | Converts the beam's stored values to the units the resolver works in. |
| [`beam`](../../../../rust/processing/src/beam.rs) | `resolve_beam`, `resolve_beam_of`: the beam model of a laser. |
| [`spot_size`](../../../../rust/processing/src/spot_size.rs) | `compute_spot_size`, `spot_size_from_z`: the defocus and the Gaussian-beam kernel. |
| [`spot_size_access`](../../../../rust/processing/src/spot_size_access.rs) | `spot_size`, `spot_size_beam`: the accessors that run the whole chain for one laser through any `BuildSource`. |

## The design rules

Every stage follows the same six rules. When you add or change a stage, keep all of them.

### 1. Pure functions over model values, no IO

A stage takes model values and plain numbers and returns values. It opens no file and holds no state. That is why each module's documentation says it "runs without HDF5", and why its tests need no file.

The accessors in `spot_size_access` are the one place that reads data, and they read only through the model's `BuildSource` trait. So they work on any source: a file, an archive, the in-memory source or the mock version.

### 2. No defaults: explicit assumptions and fallbacks

**The library reports, and the caller decides.** A value that neither the file nor the user gives is reported as absent. Where a computation needs an answer anyway, the caller supplies it in an explicit object:

| Object | Answers |
|---|---|
| `TimingFallbacks` | No offset, an offset that cannot be parsed, an unknown unit, an unrecognised galvo protocol, no usable sample period. |
| `BeamAssumptions` | The units assumed for a waist, other lengths, angles and wavelength; the value of an absent offset, shift, threshold, angle or rotation; the M² when none is known; what one missing waist means. |
| `ZAssumptions` | The values for a Z calibration the file lacks, and the narrower-dataset rule. |
| `UnitlessPeriod` | How a sample period with no unit is read. |
| `SpotSizeAssumptions` | All of the above for the spot-size accessor, plus the time of the first sample. |

These objects are **immutable and hashable, and every field is required**, so each decision is visible at the call site and becomes part of a request's identity. `resolve_z_calibration` has no such object at all: a missing field size, offset or resolution is simply absent, and the caller passes explicit numbers to `ZConverter::new`.

### 3. Every value carries its origin

A resolved value says where it came from. In `calibration`, a `Resolved<T>` has `value()` and `origin()`:

| `origin()` | Meaning |
|---|---|
| `None` | The file's own value, as recorded. |
| `Some(Origin::Overridden)` | The user's override. |
| `Some(Origin::CallerSupplied)` | The caller's fallback or assumption. |

The beam resolver returns each beam value with its origin in the same way, and the spot-size result carries the beam, the timing and the Z calibration as they were resolved.

### 4. Refusals are values

A stage that cannot produce a result returns a typed reason instead of panicking or guessing:

| Type | Returned by | Examples |
|---|---|---|
| `ZRefusal` | `ZConverter::new`, `bits_to_mm` | `NotFinite`, `ResolutionOutOfRange` (outside `1..=32`), `AxisNotBuilt` (X and Y) |
| `ShiftRefusal` | `shift_channel`, `shift_series` | `LengthMismatch`, `TooFewSamples`, `NotAPosition` |
| `BeamUnavailable` | `resolve_beam_of`, `spot_size_beam` | `NoTrain` |
| `SpotSizeUnavailable` | `spot_size` | `LaserNotInLayer`, `Beam(BeamUnavailable)`, `NoZChannel`, `ZRefused`, `FilterNeedsState`, `NoRows` |

The accessors return `Result<Result<T, Unavailable>, Error>`. The outer `Error` is a real failure (a corrupt file, a failed read, a laser the build does not hold). The inner `Err` is an expected absence that a caller shows and moves on from.

Each series is reported on its own. A caller that wants to drop a whole laser when either Z series is refused builds the commanded converter first, then the actual one, and takes the first refusal:

```rust
let commanded = ZConverter::new(ZSeries::Commanded, field_size, offset, commanded_resolution);
let actual = ZConverter::new(ZSeries::Actual, field_size, offset, actual_resolution);
let refusal: Option<ZRefusal> = commanded.as_ref().err().or(actual.as_ref().err()).cloned();
```

### 5. Results name their stage

`Stage` is ordered (`Raw < Physical < Shifted < Corrected`), and a result names the last stage applied to it. For example `ShiftedSeries::stage()` returns `Stage::Shifted`. `Stage::Corrected` exists but is not built yet.

### 6. A reference implementation, reproduced bit for bit

Each stage reproduces a reference implementation **bit for bit**: the same operations in the same order, so the same `f64` bits come out. For example, Z is `code * field_size / (2^resolution - 1) - offset`, with the largest code `2^resolution - 1`, the offset subtracted after the scaling, no clamp on negative codes, and the sign of zero kept.

Where the reference has a known odd behaviour, version 1 keeps it and the module documentation marks it as a quirk. Examples:

- In the time shift, a sample whose shifted time is exactly the first or last timestamp is extrapolated, not read.
- In the Z conversion, a field size of zero or less is not refused: zero gives zero millimetres, and a negative size mirrors them.
- In the beam resolver, the new waist name is read first and the legacy name only when the new one is absent, even when the new one holds zero.

Where the reference would fail silently or index past a slice, the library refuses with a reason instead (rule 4).

## Algorithm versions

| Item | Value | Covers |
|---|---|---|
| `SPOT_SIZE_ALGORITHM_VERSION` | `1` | The spot-size kernel, and the beam resolver and stages it composes. `SpotSize::algorithm_version()` and `LaserSpotSize::algorithm_version()` report it. |
| `SHIFT_FIT_N` | `50` | The number of boundary samples the time shift fits its extrapolation line to, in algorithm version 1. |
| `MIN_BIT_RESOLUTION`, `MAX_BIT_RESOLUTION` | `1`, `32` | The range of bit resolutions the Z conversion accepts. |

**A change that alters any result is a new algorithm version**, with regenerated vectors. Never change the arithmetic of version 1 in place.

## How a spot-size request flows

`spot_size(source, request, context)` composes the stages for one laser in one layer:

```mermaid
flowchart TD
    A["SpotSizeRequest + SpotSizeAssumptions"] --> B["layer_meta: is the laser in this layer?"]
    B --> C["ReadSelection: choose the laser's rows once"]
    C --> D["read commanded Z and actual Z through those rows"]
    D --> E["resolve_z_calibration + ZConverter: bits to mm (Physical)"]
    E --> F["resolve_timing + shift_series: move Z in time (Shifted)"]
    F --> G["resolve_beam: the beam model with origins"]
    G --> H["spot_size_from_z: defocus and kernel"]
    H --> I["LaserSpotSize: series, native indices, beam, timing, Z used, algorithm version, findings"]
    B -->|"not in layer"| U["SpotSizeUnavailable"]
    G -->|"no beam"| U
    E -->|"refused"| U
```

The accessor reads the **one layer** the request names. It calls `build()`, which reads every layer of a lazy source, only in two rare cases: for a laser that the layer does not record, and for a laser recorded under another name of the same number.

## The vectors

A **vector file** records, for many cases, the inputs and the outputs the reference implementation returned. The files are in [`testdata/vectors`](../../../../testdata/vectors), one per chunk:

| File | Checked by |
|---|---|
| `read_selection.json` | [`rust/io/tests/read_selection_vectors.rs`](../../../../rust/io/tests/read_selection_vectors.rs) (the model's read selection) |
| `z_conversion.json` | [`rust/processing/tests/z_conversion_vectors.rs`](../../../../rust/processing/tests/z_conversion_vectors.rs) and [`rust/build-log/tests/z_conversion_vectors.rs`](../../../../rust/build-log/tests/z_conversion_vectors.rs) |
| `time_shift.json` | [`rust/processing/tests/time_shift_vectors.rs`](../../../../rust/processing/tests/time_shift_vectors.rs) and [`rust/build-log/tests/time_shift_vectors.rs`](../../../../rust/build-log/tests/time_shift_vectors.rs) |
| `spot_size_resolver.json` | [`rust/processing/tests/spot_size_resolver_vectors.rs`](../../../../rust/processing/tests/spot_size_resolver_vectors.rs) and [`rust/build-log/tests/spot_size_resolver_vectors.rs`](../../../../rust/build-log/tests/spot_size_resolver_vectors.rs) |
| `spot_size_kernel.json` | [`rust/processing/tests/spot_size_kernel_vectors.rs`](../../../../rust/processing/tests/spot_size_kernel_vectors.rs) and [`rust/build-log/tests/spot_size_kernel_vectors.rs`](../../../../rust/build-log/tests/spot_size_kernel_vectors.rs) |

### Structure of a file

```text
{
  "chunk": "z_conversion",
  "produced_by": { ... },
  "cases": [
    {
      "case": "<label>",
      "kind": "pure" | "file",
      "inputs": { ... },
      "expected": { "columns": { "<name>": { "f64_bits": [...] } | { "i64": [...] } | { "text": [...] } } }
    }
  ]
}
```

- A **pure** case has plain inputs and runs in the processing crate's own tests.
- A **file** case names a committed miniature and a layer, so it needs the IO layer to open the file. It runs in the facade's tests, which have both layers.
- A file case stores counts, digests and the first and last values of a column, never whole arrays.
- Each file is generated from the reference implementation, never written by hand, and held to [`testdata/vectors/SHA256SUMS`](../../../../testdata/vectors/SHA256SUMS) by the test kit's `the_vectors_match_their_checksums`. To change a vector, regenerate the file and add its new hash.

### How "bit for bit" is enforced

The helpers are in [`build_log_conformance::vectors`](../../../../rust/conformance/src/vectors.rs):

| Helper | What it does |
|---|---|
| `load_vectors(chunk)` | Reads `testdata/vectors/<chunk>.json` and checks that `chunk` matches. |
| `expected_columns(case)` | Turns `expected.columns` into `Columns`. An `f64` column is read from its `f64_bits` hex text, never from the decimal numbers beside it. |
| `exact_f64`, `exact_opt_f64`, `exact_f64s` | Read a numeric input from its `<key>_bits` hex text when the case has it, because a decimal that goes through JSON can come back one unit in the last place off. |
| `Col::F64(Vec<u64>)` | Compares numbers by their bits: `0.0` is not `-0.0`, and a `NaN` equals only the same `NaN`. |
| `bits`, `whole`, `words` | Build the library's own output as `Col::F64`, `Col::I64` and `Col::Text`. |
| `digest_f64`, `digest_f32`, `digest_i64`, `digest_u8` | FNV-1a over the little-endian bytes of the values (floats as their bits), written as a signed 64-bit integer, as the vectors store them. |
| `head_and_tail` | The first and last four values, as the vectors store them. |
| `differences(case, expected, actual, skip)` | Every column that differs, is missing, or is extra, as readable lines. `skip` leaves out columns that are not the library's to compare, such as the reference's wording of a reason. |

A vector test follows one pattern:

```rust
#[test]
fn the_pure_cases_of_the_vectors_pass_bit_for_bit() {
    let doc = load_vectors(CHUNK).expect("the vectors");
    let mut ran = 0;
    let mut lines = Vec::new();
    for case in doc["cases"].as_array().expect("cases") {
        if case["kind"] != "pure" {
            continue;
        }
        let label = case["case"].as_str().expect("case");
        let expected = expected_columns(case);
        let (actual, _refusal) = run(&case["inputs"]);
        lines.extend(differences(label, &expected, &actual, &|name| name == "laser_unavailable"));
        ran += 1;
    }
    assert!(lines.is_empty(), "{}", lines.join("\n"));
    assert_eq!(ran, 24, "the file holds 24 pure cases");
}
```

Two details matter:

- **The count is asserted.** A test that silently ran no cases would pass, so each test checks how many it ran.
- **Policy lives in the test, not in the library.** The reference applies its own defaults and rules (for example a default Z field size and the narrower-dataset rule). The test applies them explicitly, the way a consumer would, and the library itself stays free of them.

## Adding or changing a stage

1. **Get the vectors first.** Generate the chunk's vector file from the reference implementation, add it to `testdata/vectors`, and add its hash to `SHA256SUMS`.
2. **Write the stage as pure functions** over model values and numbers. Put anything the file may not say into an explicit, hashable assumptions object.
3. **Return origins and refusals as values.** Add a variant to an existing refusal enum or a new `non_exhaustive` enum.
4. **Name the stage** if it adds one to `Stage`.
5. **Write the vector tests:** pure cases in `rust/processing/tests`, file cases in `rust/build-log/tests`. Assert the number of cases.
6. **Re-export** the public items from [`rust/processing/src/lib.rs`](../../../../rust/processing/src/lib.rs).
7. **If a result changes,** raise the algorithm version and regenerate the vectors.

```text
cargo test -p build-log-processing
cargo test -p build-log --test z_conversion_vectors
```

## Pitfalls

- **Adding a default** "for convenience" breaks rule 2. Add a field to the assumptions object instead.
- **Reformulating arithmetic**, even into a mathematically equal form (`x * x` against `x.powi(2)`, a different order of multiply and divide), can change the last bit and fail the vectors.
- **Comparing floats by value** hides a `-0.0` or a different `NaN`. Compare bits with `Col::F64`.
- **Reading decimal inputs** from a vector instead of their `_bits` can be one unit in the last place off.
- **Calling `build()` in a per-layer path** reads every layer of a lazy source.

## Next

[Testing and conformance](testing-and-conformance.md): test conventions, guards, test data and the conformance crate.

## See also

- [Calibration, Z conversion and stages](../../reference/processing/calibration-z-stage.md)
- [Timing offsets and time shift](../../reference/processing/timing-time-shift.md)
- [Beam and spot size](../../reference/processing/beam-spot-size.md)
- [Processing: Z and time](../tasks/processing-z-time.md)
- [Processing: beam and spot size](../tasks/processing-beam-spot.md)
