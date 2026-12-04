# Processing internals

This page is for contributors who work on the `build-log-processing` crate in [`rust/processing`](../../../../rust/processing). It explains the rules every processing stage follows, how the algorithm is versioned, and how recorded vectors hold each result to a reference implementation, bit for bit.

## Where processing sits

Processing computes derived values (Z in millimetres, corrected X and Y, time-shifted positions, the beam model, spot size) from model values. It depends on `build-log-model` and on the vendored corrector `tmscanfieldcorrector` (see [The vendored corrector](#the-vendored-corrector)). The architecture guard `processing_does_not_depend_on_io` fails if it ever reaches `build-log-io`, directly or through another crate. Consumers reach it through the facade's `processing` feature as `build_log::processing`.

| Module | What it does |
|---|---|
| [`stage`](../../../../rust/processing/src/stage.rs) | `Stage`: the named stages a laser's data goes through, in order: `Raw`, `Physical`, `Corrected`, `Shifted`. |
| [`calibration`](../../../../rust/processing/src/calibration.rs) | `resolve_z_calibration`: the Z calibration from the user's override over the file's value, each value with its origin. |
| [`z_conversion`](../../../../rust/processing/src/z_conversion.rs) | `ZConverter`, `bits_to_mm`: the linear conversion of Z from bits to millimetres, with the corrector's arithmetic. |
| [`correction_inputs`](../../../../rust/processing/src/correction_inputs.rs) | `resolve_correction_inputs`, `CorrectionRequest`, `CorrectionUnavailable`: the inputs of the correction of X and Y, with their origins, the narrower-dataset rule, the common resolution and the mirror rule. |
| [`bits_grid`](../../../../rust/processing/src/bits_grid.rs) | `BitsGridLookup`, `GridAssumptions`, `GridUnusable`: the correction grid of a BitsGrid, read, made usable and looked up. |
| [`xy_correction`](../../../../rust/processing/src/xy_correction.rs) | `XyCorrection`: the Identity and BitsGrid corrections of X and Y, one stream at a time. |
| [`xy_access`](../../../../rust/processing/src/xy_access.rs) | `correct_xy`: the correction of a laser's X and Y from a file. |
| [`z_access`](../../../../rust/processing/src/z_access.rs) | `convert_z`: the Z of a laser from a file, in millimetres. |
| [`position_access`](../../../../rust/processing/src/position_access.rs) | `laser_position`: X, Y and Z of a laser on one choice of rows. |
| [`laser_facts`](../../../../rust/processing/src/laser_facts.rs) | Private. What every accessor needs first: the laser's facts from one layer and the overview, and its rows chosen once. |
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

**Accessors read through `BuildSource`.** The accessors (`spot_size`, `spot_size_beam`, `correct_xy`, `convert_z`, `laser_position`) are the places that read data, and they read only through the model's `BuildSource` trait. `BitsGridLookup::read` and `grid_facts` read a grid through `ColumnSource`. So they work on any source: a file, an archive, the in-memory source or the mock version. Each accessor reads the **one layer** it is asked about and takes the laser's parameters from the overview; the shared code is in `laser_facts`.

### 2. No defaults: explicit assumptions and fallbacks

**The library reports, and the caller decides.** A value that neither the file nor the user gives is reported as absent. Where a computation needs an answer anyway, the caller supplies it in an explicit object:

| Object | Answers |
|---|---|
| `TimingFallbacks` | No offset, an offset that cannot be parsed, an unknown unit, an unrecognised galvo protocol, no usable sample period. |
| `BeamAssumptions` | The units assumed for a waist, other lengths, angles and wavelength; the value of an absent offset, shift, threshold, angle or rotation; the M² when none is known; what one missing waist means. |
| `ZAssumptions` | The values for a Z calibration the file lacks, and the narrower-dataset rule. |
| `UnitlessPeriod` | How a sample period with no unit is read. |
| `SpotSizeAssumptions` | All of the above for the spot-size accessor, plus the time of the first sample. |
| `CorrectionAssumptions` | The kind of XY correction, the streams given, and the grid assumptions. |
| `GridAssumptions` | What no file states about a grid: bits or millimetres (or the reference guess, with the caller's field sizes), the lookup's role, the axes, the domain's bits, the user's bounds. |

These objects are **immutable and hashable, and every field is required**, so each decision is visible at the call site and becomes part of a request's identity. `resolve_z_calibration` and `resolve_xy_calibration` have no such object at all: a missing value is simply absent, and the caller passes explicit numbers (`ZConverter::new`) or an override (`CorrectionOverride`).

**One documented exception: the flips of X and Y default to off.** The files carry no flip attribute, so a flip that the user did not set is `false` with the origin `Origin::Defaulted`.

### 3. Every value carries its origin

A resolved value says where it came from. In `calibration`, a `Resolved<T>` has `value()` and `origin()`:

| `origin()` | Meaning |
|---|---|
| `None` | The file's own value, as recorded. |
| `Some(Origin::Overridden)` | The user's override. |
| `Some(Origin::CallerSupplied)` | The caller's fallback or assumption. |
| `Some(Origin::Defaulted)` | An X or Y flip that nobody set (off). |

The beam resolver returns each beam value with its origin in the same way, and the spot-size result carries the beam, the timing and the Z calibration as they were resolved.

### 4. Refusals are values

A stage that cannot produce a result returns a typed reason instead of panicking or guessing:

| Type | Returned by | Examples |
|---|---|---|
| `ZRefusal` | `ZConverter::new`, `bits_to_mm` | `NotFinite`, `ResolutionOutOfRange` (outside `1..=32`), `AxisNotBuilt` (X and Y) |
| `ShiftRefusal` | `shift_channel`, `shift_series` | `LengthMismatch`, `TooFewSamples`, `NotAPosition` |
| `BeamUnavailable` | `resolve_beam_of`, `spot_size_beam` | `NoTrain` |
| `SpotSizeUnavailable` | `spot_size` | `LaserNotInLayer`, `Beam(BeamUnavailable)`, `NoZChannel`, `ZRefused`, `FilterNeedsState`, `NoRows` |
| `CalibrationProblem` | inside `CorrectionUnavailable::BadCalibration` | `Missing`, `NotFinite`, `ResolutionOutOfRange` |
| `GridUnusable` | `BitsGridLookup`, inside `CorrectionUnavailable::Grid` | `NotGiven`, `NoSuchGrid`, `NotInBitsDomain`, `NotRepairable`, `Refused` |
| `CorrectionUnavailable` | `resolve_correction_inputs`, `XyCorrection`, `correct_xy` | `NotSupported`, `BadCalibration`, `Grid`, `LaserNotInLayer`, `NoPositionRows` |
| `XyRefusal` | `XyCorrection::correct` | `LengthMismatch` |
| `ZUnavailable` | `convert_z` | `LaserNotInLayer`, `NoSeriesAsked`, `ZRefused`, `FilterNeedsState` |
| `ZSeriesAbsent` | one series of `convert_z` | `NoChannel`, `Unreadable` |

The accessors return `Result<Result<T, Unavailable>, Error>`. The outer `Error` is a real failure (a corrupt file, a failed read, a laser the build does not hold). The inner `Err` is an expected absence that a caller shows and moves on from.

Each series is reported on its own. A caller that wants to drop a whole laser when either Z series is refused builds the commanded converter first, then the actual one, and takes the first refusal:

```rust
let commanded = ZConverter::new(ZSeries::Commanded, field_size, offset, commanded_resolution);
let actual = ZConverter::new(ZSeries::Actual, field_size, offset, actual_resolution);
let refusal: Option<ZRefusal> = commanded.as_ref().err().or(actual.as_ref().err()).cloned();
```

### 5. Results name their stage

`Stage` is ordered (`Raw < Physical < Corrected < Shifted`), and a result names the last stage applied to it. For example `ShiftedSeries::stage()` returns `Stage::Shifted`, `CorrectedXy::stage()` and `CorrectedLaser::stage()` return `Stage::Corrected`, and `ConvertedZ::stage()` returns `Stage::Physical`. X and Y go `Raw` to `Corrected` to `Shifted`; Z goes `Raw` to `Physical` to `Shifted`.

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
| `MIN_BIT_RESOLUTION`, `MAX_BIT_RESOLUTION` | `1`, `32` | The range of bit resolutions the Z conversion and the XY correction accept. |

The XY correction has **no algorithm-version constant**. Its results are pinned by the vectors `xy_correction.json` and `xy_bitsgrid.json`.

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

## How a correction request flows

`correct_xy(source, request, lookup, context)` composes the XY stages for one laser in one layer. `convert_z` and `laser_position` share its first two steps through `laser_facts`.

```mermaid
flowchart TD
    A["CorrectionRequest"] --> K{"kind served?"}
    K -->|"no"| U["CorrectionUnavailable"]
    K -->|"yes"| F["with_facts: layer_meta + overview"]
    F --> R["RowsOnce: rows chosen once"]
    R --> X["read X, Y codes of each stream at f64"]
    X --> G{"BitsGrid?"}
    G -->|"yes"| L["kept lookup, or BitsGridLookup::read"]
    G -->|"no"| I
    L --> I["resolve_correction_inputs for the given streams"]
    I --> C["XyCorrection::new / with_grid"]
    C --> P["correct_in_place, stream by stream"]
    P --> O["CorrectedLaser: Stage::Corrected"]
    F -->|"not in layer"| U
    R -->|"no state channel"| U
    L -->|"unusable"| U
    I -->|"bad calibration"| U
```

`laser_position` runs `correct_xy`'s and `convert_z`'s bodies over **one** `LaserFacts` and **one** `RowsOnce`, so the layer, the overview and the state are read once and the three axes are the same rows.

## Correction design decisions

| Decision | Rule |
|---|---|
| Kinds served | Identity and BitsGrid only. `Grid` and `Geometric` are `NotSupported`. |
| No fallback | The library never applies a kind other than the one asked for. A BitsGrid with an unusable grid is `CorrectionUnavailable::Grid(reason)`; the fallback to Identity is the caller's. `Applied::kind()` is therefore always the requested kind. |
| Offset signs | Identity subtracts the offset, BitsGrid adds it, as the reference pipelines do. Each keeps its own sign. |
| Offsets as recorded | A V16 offset has the opposite sign to V17's, and is passed as recorded, not corrected. |
| Flips | The files carry none, so an unset flip is off (`Origin::Defaulted`). A flip set to `false` is a setting. |
| Mirror rule | A stream that is not given takes the given stream's resolution, so it does not drive the common resolution. It is not checked. |
| Narrower dataset | Always applied for X and Y (no switch, unlike `ZAssumptions::narrow_to_stored_width`). |
| Grid assumptions | Nothing about a grid's meaning is in the file. The reference guess (bits if the forward grid's largest value is above four times the larger field size) is carried as an explicit assumption, `GridValueDomain::GuessLikeVision`, with the caller's field sizes. |
| Rotation | Applied to the raw codes, with the platform's `sin` and `cos`. Rotations that are not right angles may differ in the last bit between platforms; the vectors allow for it in two cases. |
| Correction before shift | `Stage::Corrected` comes before `Stage::Shifted`, as in the reference, which corrects at load and shifts the millimetres. |
| Z is a conversion | Z has no grid. `convert_z` converts it in every correction kind; it is never corrected. |
| Z series are independent | Each series has its own outcome and length. A missing or unreadable Z series does not lose the other, nor X and Y. |
| Serving a laser whole | `laser_position` gives each part its own result. Whether a laser with one part missing is served is the caller's decision. |

## The vendored corrector

The arithmetic of the conversion, the upscaling, the grid sanitising and the bilinear lookup is the corrector's, `tmscanfieldcorrector`, held as a verbatim copy of one release in [`vendor/tmscanfieldcorrector`](../../../../vendor/README.md).

| Rule | Why |
|---|---|
| **Call it directly.** `bits::bits_to_mm`, `bits::upscale_in_place`, `sanitize_grid`, `Grid`, `interpolate::interpolate_pair`. No copy, no wrapper. | One implementation of the arithmetic; the vectors catch a change. |
| **Keep its types out of the public API.** `BitsGridLookup` wraps the grid; nothing public names a corrector type. | A corrector change does not reach a consumer. |
| **The composition is the library's.** Rotation, the order of operations, the offset sign, the flips, refusals and file reading. | The corrector has none of these. |
| **`default-features = false`.** | The defaults add the C interface (all the corrector's `unsafe`) and the ZIP loader. |
| **Never edit the copy.** Refresh it with `vendor/refresh-corrector.sh`. | The guard test `rust/testkit/tests/vendored_corrector.rs` checks every file against its checksum. |

The few places that call it are `z_conversion.rs`, `xy_correction.rs` and `bits_grid.rs`. If a corrector update fails a vector, a result moved: that is a decision, not a fix. The procedure is in [vendor/README.md](../../../../vendor/README.md).

## Memory semantics

The accessors are written so that a stream is not copied on its way to the caller. Keep it that way when you change them.

| Step | Rule |
|---|---|
| Read | Read at `f64` and take the buffer with `ColumnData::into_f64_vec`: the column's own buffer when nothing else holds it (`Shared::try_into_vec`), a copy when a cache or a slice does. Never `as_f64().to_vec()`. |
| Convert | In place: `XyCorrection::correct_in_place`, `ZConverter::to_mm` over the buffer. `XyCorrection::correct` copies, and is for callers who hold codes. |
| Cut | `Vec::truncate` to `n`; no copy. |
| Hand over | `into_streams`, `into_parts`, `into_outcomes` move the vectors. |
| Grid | `BitsGridLookup` shares its nodes; a clone copies none. A caller keeps one per laser and grid assumptions. |

The tests [xy_access_memory.rs](../../../../rust/processing/tests/xy_access_memory.rs), [z_access_memory.rs](../../../../rust/processing/tests/z_access_memory.rs) and [position_access_memory.rs](../../../../rust/processing/tests/position_access_memory.rs) pin this: they record the address of each buffer the source hands over and check that the result holds the same one, and that a kept lookup stops the grid from being read again.

## The vectors

A **vector file** records, for many cases, the inputs and the outputs the reference implementation returned. The files are in [`testdata/vectors`](../../../../testdata/vectors), one per chunk:

| File | Checked by |
|---|---|
| `read_selection.json` | [`rust/io/tests/read_selection_vectors.rs`](../../../../rust/io/tests/read_selection_vectors.rs) (the model's read selection) |
| `z_conversion.json` | [`rust/processing/tests/z_conversion_vectors.rs`](../../../../rust/processing/tests/z_conversion_vectors.rs) and [`rust/build-log/tests/z_conversion_vectors.rs`](../../../../rust/build-log/tests/z_conversion_vectors.rs) |
| `time_shift.json` | [`rust/processing/tests/time_shift_vectors.rs`](../../../../rust/processing/tests/time_shift_vectors.rs) and [`rust/build-log/tests/time_shift_vectors.rs`](../../../../rust/build-log/tests/time_shift_vectors.rs) |
| `spot_size_resolver.json` | [`rust/processing/tests/spot_size_resolver_vectors.rs`](../../../../rust/processing/tests/spot_size_resolver_vectors.rs) and [`rust/build-log/tests/spot_size_resolver_vectors.rs`](../../../../rust/build-log/tests/spot_size_resolver_vectors.rs) |
| `spot_size_kernel.json` | [`rust/processing/tests/spot_size_kernel_vectors.rs`](../../../../rust/processing/tests/spot_size_kernel_vectors.rs) and [`rust/build-log/tests/spot_size_kernel_vectors.rs`](../../../../rust/build-log/tests/spot_size_kernel_vectors.rs) |
| `xy_correction.json` (Identity) | [`rust/processing/tests/xy_correction_vectors.rs`](../../../../rust/processing/tests/xy_correction_vectors.rs) (22 of the 23 pure cases) and [`rust/build-log/tests/xy_correction_vectors.rs`](../../../../rust/build-log/tests/xy_correction_vectors.rs) (the 25 file cases) |
| `xy_bitsgrid.json` (BitsGrid) | [`rust/processing/tests/xy_bitsgrid_vectors.rs`](../../../../rust/processing/tests/xy_bitsgrid_vectors.rs) (all 24 pure cases) and [`rust/build-log/tests/xy_bitsgrid_vectors.rs`](../../../../rust/build-log/tests/xy_bitsgrid_vectors.rs) (the 25 file cases) |

Two XY cases rotate by an angle that is not a right angle (33.3° and -45°). They are compared within the platform's sine and cosine, not bit for bit, because the vectors were generated on Windows and the CI runs on Linux. A BitsGrid file case also records the reference warnings for a correction that was not applied; the tests compare only those. The inputs on the miniatures are pinned by [`rust/build-log/tests/xy_correction_inputs.rs`](../../../../rust/build-log/tests/xy_correction_inputs.rs).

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
- **Calling `build()` in a per-layer path** reads every layer of a lazy source. Use `laser_facts` in a new accessor.
- **Copying a read buffer** (`as_f64().to_vec()`) defeats the memory tests. Use `into_f64_vec` and convert in place.
- **Editing `vendor/`** fails the guard test. Refresh the copy with the script.
- **A silent fallback** from one correction kind to another breaks the "no fallback" decision. Return a reason.

## Next

[Testing and conformance](testing-and-conformance.md): test conventions, guards, test data and the conformance crate.

## See also

- [Calibration, Z conversion and stages](../../reference/processing/calibration-z-stage.md)
- [XY correction](../../reference/processing/xy-correction.md)
- [Position accessors](../../reference/processing/position-accessors.md)
- [Timing offsets and time shift](../../reference/processing/timing-time-shift.md)
- [Beam and spot size](../../reference/processing/beam-spot-size.md)
- [Processing: Z and time](../tasks/processing-z-time.md)
- [Processing: XY correction](../tasks/processing-xy-correction.md)
- [Processing: beam and spot size](../tasks/processing-beam-spot.md)
- [vendor/README.md](../../../../vendor/README.md): the vendored corrector
