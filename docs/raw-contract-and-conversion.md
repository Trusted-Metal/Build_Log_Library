# Raw data, the writer and conversion: plan

**Status:** plan, 2026-12-09. Nothing here is built. It is for the owner's review before any code.
**Owner:** Richard O'Connell.
**Builds on:** [`layouts/v18-members.md`](layouts/v18-members.md), [`archive.md`](archive.md), [`migrations/README.md`](migrations/README.md) (the migration manifests and requirement BL-VA-07) and the registry's exact-match rule (BL-VA-10).

## 1. What this is for

- **One stable raw shape.** Every version of the Build Log returns the same shape for data that has not been converted from codes to millimetres or corrected. An app opts in to that raw payload and either passes it through the library's public processing functions or does its own conversion.
- **One shape, three jobs.** The raw payload is what the reader returns, what the writer is handed and what a conversion moves. It is defined once.
- **Conversion is a capability of a loaded build.** Any version with a reader can be converted to any version with a writer. The library never prompts. It reports what would be lost and the caller decides, interactively or in a headless batch.
- **The library is a query and preprocessing engine.** Raw data is the base. Corrections and conversions are opt-in stages the caller chooses.

## 2. Decisions

All by Richard O'Connell, 2026-12-09, unless marked **proposed**.

| # | Decision |
|---|---|
| C1 | The reader presents the same shape for every version. Where a version stores nothing for a field, the answer is null or empty. |
| C2 | **Raw is as captured:** position codes, power in volts, state, timestamps. No correction, no unit conversion. Channels are addressed by **kind**, not by the name a version spells. Position codes are widened to `i32` and the width they were captured in is recorded. |
| C3 | **The scanner shape is per axis**, not fixed X, Y, Z arrays. There are four possible axes, X, Y, Z and Focus, all with the same shape: an actual and a commanded stream, each with its own bit resolution. A scanner has some subset (XY with an f-theta lens, XYZ, XYZ plus focus, possibly XY plus focus), so nothing hard-wires three axes. |
| C4 | The raw payload type is also the writer's input and the converter's exchange shape (DRY). |
| C5 | Conversion is a method on a loaded (opened) build. The library never prompts: `plan` returns the losses, and the caller passes the policy. The default refuses a lossy conversion. |
| C6 | Conversion reads and writes the raw stage only. It never applies processing. |
| C7 | An interrupted conversion can resume when the target is V18. A V17 target restarts (one HDF5 file is not crash-safe). |
| C8 | Targets: V18 first. A V17 writer is in this effort, built second, which makes V18 to V17 possible. |
| C9 | **The MCF and the build log stay independent.** A build must process without an MCF. An app holding both libraries combines them. The library offers the archive's MCF member (bytes, and a hook for the MCF library's `FileSource`). **Using MCF values is future work.** |
| C10 | A conversion never makes an MCF. The MCF is the source of truth on machine state. |
| C11 | V18's `build.json` lists each laser's **axes** (`Axes`), and each axis entry holds what decodes its streams: the **bit resolution and encoding** of the actual and the commanded stream, and the axis's **smoothing** (kernel and parameters; it applies to the X and Y actual streams, and the library only carries it: another team processes it). The list is the laser's axes: a stream's columns are `Actual_<Axis>` and `Commanded_<Axis>`. These facts stay in the data file so a build decodes, and smooths, without an MCF. Range of motion, control type and the rest of the MCF's per-axis facts stay in the MCF. Vision still needs smoothing, so the stable interface returns it where a file holds it. |
| C12 | Anything V18 would store beyond the V18 fixture is discussed first, because some V17 attributes were removed on purpose. **Discussed and settled in section 11a (2026-12-10).** |
| C13 | **Rayleigh length (owner, 2026-12-10, final): V18 carries both values as recorded.** Vision's spot size uses a Rayleigh length per beam axis, so `Rayleigh_Length_Major` and `Rayleigh_Length_Minor` are stored as V17 holds them, with their units, and a V17 to V18 conversion copies both: nothing is averaged and nothing is lost. A V18 file that holds only the single `Rayleigh_Length` of the first fixture (and the files made at rc.10 or earlier) is read as that value for both axes, with the origin "stored as one value; a circular beam". The spot-size code is untouched. A simpler representation of spot size as Z and Focus move is still open (section 11). |
| C14 | Processing requests take an explicit stage to stop at. |
| C15 | The MCF member's hook is built the way the spike proved (section 8). |
| C16 | **What the axes are.** X and Y steer the beam. **Z** is typically used in place of an f-theta lens: it moves the focus along the beam path as the galvo steers, so the spot stays in focus as the distance to the last mirror changes. It is not the height of the build. **Focus** is a separate axis that focuses the raw beam and changes the diameter of the beam waist while it stays in focus. It usually accompanies Z and may work with an f-theta lens. Without it, a Z system can change the spot size only by moving Z out of focus, which is unstable. |
| C17 | No capture records a Focus stream yet. Doing so needs hardware and software changes to the capture device, which are outside this effort. The shape allows Focus now, and a file lists Focus only when it records it. |
| C18 | The width and encoding of a stream as the hardware delivered it (the Model's `CapturedWidth`) is **the same fact** as the axis's bit resolution plus its encoding. It is one type, populated from them, not a second field. |

## 3. What is true today

Checked on 2026-12-09.

- **Writers:** only V18 has one (`adapters::v18::write::BuildWriter`). V16 is registered "read-only: the library never writes it". V17 is registered "the V17 writer arrives with IP-08". V18's writer is not behind the registry, so callers name `adapters::v18`.
- **BL-VA-10:** "nothing upgrades or downgrades a file". A conversion writes a new file and leaves the source untouched. It is recorded here as an explicit exception.
- **Stored raw data is already uniform.** The V16, V17 and V18 miniatures all store six position channels as `int32` codes, power as `float32` (volts) and state as `uint8`. Sensor events are `uint64` nanosecond timestamps and text values.
- **What is not uniform:**
  - Channel names: V17 `Laser_Power` and `Laser_State`, V18 `Power` and `State`. The Model has no look-up by kind.
  - Width: tauri's baseline test records that the XY2-100E stores commanded positions as `int16` in V17 and `int32` in V18 (not re-checked through the reader).
  - Hard-wired three axes: the Model's `Axis` is a closed X, Y, Z enum (its doc calls Z "the focus axis", which does not match C16), and V18's writer takes `[bool; 3]` and `[Option<&[i32]>; 6]` (`input.rs`, `members/laser.rs`, `leaves.rs`, `verify.rs`).
- **`CapturedWidth` is defined and unused.** The Model has it on channel descriptors (bits and an encoding such as offset binary), but no adapter sets it and nothing reads it. Its own documentation says no file we hold records it yet.
- **The V18 reader does not return what V18 stores.** It returns no laser parameters, no build context, no images (`read_image` is not implemented), no correction grids and no blobs. The V18 reader before Phase 2f did not either, so this is a gap from the start, not a regression. The converter made on 2026-12-08 wrote laser attributes into `build.json` that nothing reads back.
- **V18 as captured by tauri stores little.** tauri's sink writes two laser attributes (single bit resolutions). Offsets, wavelength, optics and corrections exist only in the sealed MCF member.
- **Processing is already opt-in and staged.** `Stage` is raw, physical, corrected or shifted, and results say what was applied. `XyCorrection`, `ZConverter` and `time_shift::shift_channel` are public and take plain slices with explicit inputs. Gaps: no "bits to millimetres only" stage for X and Y (even `Identity` rotates, offsets and flips), and no power conversion from volts to watts.
- **The MCF rule.** The library never depends on the MCF library, enforced by the `no_mcf_dependency` guard. The MCF library's `FileSource` is merged (v1.0.0-rc.2).

### 3a. What the FPGA protocols deliver (clearbox-hal, 2026-12-10)

From `Trusted-Metal/clearbox-api` `main` (27c942c, 30 Oct 2026, the version tauri pins as v0.1.0), crate `clearbox-hal`, `src/protocol/`. Static reading; nothing was run.

| | SL2-100 | XY2-100E |
|---|---|---|
| Commanded X, Y, Z | 20-bit, sign-extended into `i32` | 16-bit, converted from the wire's offset-binary form to signed `i16` |
| Actual X, Y | 20-bit, sign-extended | 16, 18 or 20-bit (a configured `BitResolution`), sign-extended into `i32` |
| Actual Z | 20-bit | **none** (the decoded point has `actual_z: Option`, present only for SL2-100) |
| Stored codes | signed | signed |

- **Protocol names are `XY2-100E` and `SL2-100`** (the HAL's serialized names). This library's `GalvoProtocol::Xy2100` is documented as `XY2-100` ("the 16-bit protocol"), which matches neither the `E` spelling nor the 18/20-bit actual option. It needs correcting once the spelling written to V17 files is checked.
- **Bit resolution is per stream, and differs.** For the XY2-100E the commanded resolution is fixed at 16 and the actual one is configurable (tauri defaults to 18). The HAL documents `BitResolution` as "actual position data (XY2-100E only; SL2-100 is fixed 20-bit)".
- **The HAL does not alter the positions.** The removal of axis inversion (30 Oct) means "decoded values are always the raw sign-extended values from the wire". One optional hook, `CorrectionHook::correct_actual`, can change the actual X and Y before storage. The stored codes are **raw** (owner, 2026-12-10): positions are stored as bits, and the correction file is applied afterwards, at read or processing time, to map those bits to a flat-field millimetre plane. Tauri's capture path has an optional correction hook (`capture/pipeline.rs`, `batch_parser.rs`, `columnize.rs`), but every production settings path leaves `correction_file` as `None` (the only unchecked one is the legacy import, `settings/legacy.rs:62`), so it is not used for normal capture.
- **Consequence for the plan.** The earlier example of offset binary as a stored encoding was wrong: offset binary is the wire form of the XY2 commanded value, decoded before storage. The captured width of a stream is its bit resolution; its encoding is signed.
## 4. The raw contract

One set of types in the Model, used by the reader, the writer and the converter.

```rust
/// What a version holds of one laser in one layer, as captured.
pub struct RawLaser<S> {
    pub layer: LayerId,
    pub laser: LaserKey,
    pub window: Option<TimeWindow>,     // first and last stored sample, as the version gives them
    pub period: Option<Quantity>,       // the sample period
    pub axes: Vec<RawAxis<S>>,          // the scanner's axes, in its order
    pub power: Option<RawStream<f32, S>>,   // volts
    pub state: Option<RawStream<u8, S>>,
}

pub struct RawAxis<S> {
    pub axis: AxisKind,                          // X, Y, Z or Focus; open to more
    pub actual: Option<RawStream<i32, S>>,
    pub commanded: Option<RawStream<i32, S>>,
    pub smoothing: Option<Smoothing>,            // kernel and parameters, as the version holds them
}

pub struct RawStream<T, S> {
    pub values: S,                       // owned, shared or borrowed: one type for reading and writing
    pub captured: CapturedWidth,         // bit resolution and encoding as the hardware delivered it (C18); values are widened to i32
}
```

- **As built (phase 1, `model/src/raw.rs`):** the reader's types hold shared buffers (`RawStream<T>` over `Shared<T>`) and are not generic over the storage; positions are `i32`, power `f32`, state `u8`. `captured` is an `Option`: the descriptor's width, else the axis's recorded bit resolution with the encoding `Unknown` (nothing is guessed). The writer (phase 2) takes a borrowed view of the same shape, so the reader's type and the writer's input stay one definition.
- **Per axis, not per direction.** A laser holds the axes its scanner has, and the list is its `Axes` entry in `build.json` (C11). A scanner with no Z has no Z entry; one without a Focus stream has no Focus entry. Processing finds X and Y by kind, since the correction needs them together.
- **`Axis` is closed today** by an explicit comment ("the physical axes do not grow"), and its doc misdescribes Z. It becomes X, Y, Z and Focus, open to more, with the definitions of C16. That is a recorded change under the CDM evolution checklist ([`models/cdm.md`](models/cdm.md)).
- **Decode inputs travel with each stream:** one `CapturedWidth` (bit resolution and encoding, C18), and with the axis its smoothing. A version that does not hold one returns null. The encoding of a stored code is **signed** for both protocols: the HAL decodes the wire format to signed values before anything is stored (section 3a).
- **Sensors** keep their raw shape: `u64` nanosecond timestamps, stored text and the typed view.
- **Conformance:** the same raw payload is read from the V16, V17 and V18 miniatures and compared. This replaces any per-version special case in a consumer.

An axis entry in V18's `build.json`:

```json
{ "Axis": "X",
  "Actual":    { "Bit_Resolution": 20, "Encoding": "TwosComplement" },
  "Commanded": { "Bit_Resolution": 20, "Encoding": "TwosComplement" },
  "Smoothing": { "Kernel": "GAUSSIAN", "Parameters": 60.0 } }
```

## 5. The V18 reader returns what V18 stores

Under C1, V18 returns the Model's shape for everything the data file holds, and null otherwise. After the attribute review of section 11a, **V18 stores what Vision uses**, outside the MCF. Names follow V18's own: a name V18 already renamed keeps its new one, and a name that is new here keeps the V17 spelling unless marked *proposed*.

| V18 stores | Where | Model field |
|---|---|---|
| `Machine_Serial` | build | `build.machine_serial` |
| `Sample_Period` (one value, seconds) | build | the period of every laser |
| `Actual_Bit_Resolution`, `Commanded_Bit_Resolution`, and the smoothing | per axis, as `Axes[]` (C11) | each stream's `CapturedWidth` (C18), the axis's smoothing |
| `Scan_Head_Offset_X`, `Scan_Head_Offset_Y`, `Scan_Head_Rotation` | laser | `scanner.offset_x`, `offset_y`, `rotation` |
| `Nominal_Working_Distance` | laser | `scanner.offset_z`: the V17 `Scanner_Offset_Z` renamed, value copied (section 11a) |
| `Scan_Head_Field_Size_X/Y/Z` | laser | `scanner.field_size_x/y/z` |
| `Actual_Position_Timing_Offset`, `Commanded_Position_Timing_Offset` | laser | the scanner card's timing offsets, as recorded |
| `Communication_Protocol` | laser | `scanner.protocol` |
| `Wavelength` | laser | `light_source.wavelength` |
| `Power_Min_Actual`, `Power_Max_Actual` (V17's names; the older `Power_Min` and `Power_Max` are not carried) | laser | `light_source.power_min`, `power_max` |
| `Beam_Waist_Major`, `Beam_Waist_Minor`, `Beam_Waist_Offset_Z`, `M2_Major`, `M2_Minor`, `Major_Axis_Angle` | laser | the optics, as recorded |
| `Thermal_Lensing_Focal_Plane_Shift`, `Thermal_Lensing_Threshold`, `Thermal_Lensing_Test_Passed` | laser | the thermal-lensing values, with units |
| `Rayleigh_Length_Major`, `Rayleigh_Length_Minor` (C13) | laser | `optics.rayleigh_length_major` and `_minor`, as recorded; a file with only the single first-fixture `Rayleigh_Length` gives it for both |
| `Corrections/Inverse_Correction_Data` | laser | the correction grids (`read_grid`) |
| `Corrections/Correction_File` and its attributes | laser | opaque blobs |
| `Corrections/Power_Calibration` | laser | `light_source.volts_to_watts` |
| Images (`images/<camera>/layer_NNNNN/<phase>.png`) | members | `read_image` |

Not carried, so the reader returns null (and a conversion reports each):

* The build plate (`Build_Plate_*`): MCF only.
* Layer thickness and `Start/End_Layer_Time`. The reader derives a layer's end from the layer record's `ended_utc` and the lasers' windows.
* The correction grid's extents (`X_Min` and the rest): legacy, absent from current files.
* The descriptive attributes Vision does not use (scan head model and serial, `Scaling_X/Y`, galvo range and tuning, laser model and serial, nominal power limits, power bit resolution, the collimator and build-plane offsets, sensor descriptors). Assumed, not yet confirmed by the owner.
* A V16 or V17 quantity with no V18 slot, such as the V16 `Second_Moment_*_At_Build_Plane`.

Adding these slots changes V18's `build.json`, so each one is a format change recorded in `layouts/v18-members.md` with the phase that makes it. The V18 files made before it (the 32 GB conversion, tauri's captures at rc.10) hold none of them and read as null.
## 6. The neutral writer (IP-08)

- A facade call creates a writer for a version through the registry (`create(version, path, description)`), replacing V18's `without_writer` registration. A writer trait is implemented by V18, and later by V17.
- **Its input is the raw contract** (C4): the build description, then `RawLaser` blocks, sensor records and attachments.
- The writer accepts the **original** layer end time. Today it stamps the time of writing, which is wrong for a conversion.
- clearbox-tauri then writes through the facade and never names `adapters::v18`.

**As built (phase 2, `model/src/write.rs`, `io/src/adapters/v18/members/neutral.rs`):**

- **The trait and the input types are in the Model**: `BuildSpec` (identity, software, sample period, machine serial, the lasers, the members that go in at the start, the sensors), `LaserSpec` (key, `AxisSpec`s, the Model's own `LaserParameters`, and a `CorrectionSpec` for the file and the inverse grid), `RawBlock` with `AxisBlock`s (borrowed samples), `LayerEnd` (windows by laser key, and the original `ended_utc`), `SensorRecord`, `WriteMember`, `FinishSpec`, `WriteOptions`, `WriteReport`; and the trait `BuildWrite` with the registry's `WriterFn`. `RawLaser::blocks()` turns what a reader gave into the blocks a writer takes.
- **The registry provides it**: `AdapterSet::writer(fn)`, `dispatch::create`, and the facade's `build_log::create(version, path, &spec, &options)`. V18 provides one; V16 and V17 still declare none (V17's arrives in phase 6).
- **V18 maps the parameters by the reader's own table** (`members/parameters.rs`, read the other way), so a value written is a value read back. A parameter V18 has no place for is **named in `not_written`**, with the laser (`laser 1: scanner.model`), from the start and in the report. What V18 cannot store (an axis without columns, an axis twice, a parameter of the wrong kind, an inverse grid that is not three-dimensional float64) is refused before a file is made.
- **Focus** has columns (`Actual_Focus`, `Commanded_Focus`); the writer's position slots are eight, in an order that leaves three-axis files byte for byte as they were.
- **The original layer end time** is `LayerEnd::ended_utc`; the writer stamps the time of writing when it is `None`.
- **A laser may have a power equation and no correction file**: the file is optional in `build.json`, and no empty member stands for one.
- **Verified by reading a V17 miniature and writing it as V18 through the facade** (`rust/build-log/tests/neutral_writer.rs`): the raw laser of every layer, the width of every stream, the smoothing, the parameters V18 stores, the inverse grid (NaNs included) and the power equation read back equal. What the V17 miniature has that V18 does not store is reported, and it is the list of section 11a: the descriptive attributes, the beam's `major_waist_d4sigma` aliases, `optics.nominal_working_distance` (a V17 optical-train value that is not the scanner's Z offset), and the forward correction grid.
- **Not done here**: the clearbox-tauri sink still writes through `adapters::v18` at rc.10. Moving it needs a released version of this library, so it follows the release of this branch.

## 7. Conversion

```rust
let plan = opened.conversion_plan(Target::new(version, path))?;   // nothing is written
// the app inspects plan.losses and decides, or a headless batch passes its policy
let report = opened.convert(Target::new(version, path), policy)?; // `.part`, then rename
```

- **Plan.** Lists what is carried, what is dropped and what is unknown, each with a category and a reason: *bulk data* (samples, images, OPC UA records), *descriptive metadata* (parameters the target cannot hold) and *derived or unknown* (for example a layer end time). It is cheap and runs before 25 GB are written.
- **Policy** is the caller's. The default refuses any loss. A caller can allow each category.
- **Report** after the write: what was carried and dropped, the source's identity and the library version. The same facts are recorded in the output as provenance.
- **Never in place.** Output is written to a `.part` file and renamed on success. A disk-space check comes first. Cancel and progress use the existing `ReadContext`.
- **Resume (V18 target).** A conversion records which source it came from (identity and size). On restart it keeps the complete layers, as `recover` does, and continues at the next layer and its missing images. It refuses to resume against a changed source.
- **Verify.** After writing, the output is reopened and compared with the source through the raw contract, then the library's done check runs. This also gives the library a general "compare two builds" capability.
- **Images.** Only V17 and V18 support them. A target without images drops them, which the plan reports as bulk data. V17 does not name its camera, so the default is `camera_1`. Frames are 8-bit grayscale PNG, each decoded and compared with the source pixels before it is attached. The PNG codec becomes a dependency of the `io` crate only, like Parquet.
- **Same-version conversion** covers "a copy without images" (the open item in `layouts/v18-members.md`), with a fast path that copies members unchanged.
- **Migration manifests** (`migrations/vX_to_vY.md`, requirement BL-VA-07) are the human-readable counterpart of the plan: a change table with a lossy column, the rules, and the API impact. One is written per supported transition.
- **Evidence so far:** a standalone converter (not in this repository) converted the 894-layer, 32 GB V17 file of Story14.1.1.1 to a 23.6 GiB V18 file, verified against the source and by independent Python readers. It was neither a library capability nor in the V18 vocabulary, and its output is to be regenerated by the real implementation.

## 8. The machine configuration

The library does not use MCF values (C9). It gives an app what it needs to read the MCF with the MCF library.

- **Member handle** on an opened V18 archive: the member the manifest names, its size, the hash the build recorded, and a check that the member matches it.
- **Bytes** of the member, and a **hook** for the MCF library's `FileSource::with_fapl_hook` together with a **virtual file name**.
- **Spike, 2026-12-09** (`C:\repo\mcf-spike`, not in any repository): the MCF library's reference configuration (6.3 MB) was put in a V18 archive and read back through the hook, which gives HDF5 an in-memory image of the stored member (`H5Pset_fapl_core` and `H5Pset_file_image`). The parse took 160 ms and was identical to parsing the file on disk. It **fails with the archive's own path** and works with a virtual name that names no file.
- **HDF5 binding:** the MCF library pins `hdf5-metno-sys 0.11`, and this repository's lock has 0.12.4. Both link libhdf5, so an app that holds both libraries pins `hdf5-metno 0.12.5` (sys 0.11.4), as clearbox-tauri already does. A CI job should build this library against that pin.
- **Guards:** `no_mcf_dependency` stays. Nothing in this repository names the MCF library.

## 9. Processing: choosing the stage

- Requests (`PositionRequest` and the XY and Z accessors) take an explicit stage to stop at: raw, physical, corrected or shifted. Results already name the stage they reached.
- A **physical-only stage for X and Y** (codes to millimetres without rotation, offset or flips) does not exist yet. Whether it is wanted is open.
- Power conversion from volts to watts is not built.
- The pure functions (`XyCorrection`, `ZConverter`, `shift_channel`) are documented as a public contract, so an app holding a raw payload can call them without a source.

## 10. Phases

| Phase | Work | Exit |
|---|---|---|
| 0 | This plan, reviewed. The open items in section 11 answered. | Reviewed plan. |
| 1 | The raw contract in the Model, `Axis` opened, a read addressed by kind in every adapter, and the V18 reader completed (section 5). | The same raw payload from the V16, V17 and V18 miniatures; V18 returns what it stores. |
| 2 | The neutral writer on the raw contract; V18 implements it (and gets the **Focus** columns, with the reader); the original layer end time. | tauri's sink writes through the facade. |
| 3 | The conversion engine: plan, policy, report, provenance, `.part`, resume, verify, images. Manifests for V16 to V18 and V17 to V18. | A V17 miniature with images converts to V18 and compares equal; the 32 GB file converts. |
| 4 | The MCF member handle and hook. Independent of phases 1 to 3. | The spike's check as a test, on the MCF library's reference configuration. |
| 5 | Stage choice in processing. Independent. | Requests stop at the chosen stage. |
| 6 | A V17 writer and V18 to V17, with parity tests against files tauri writes. | A V18 file converts to V17 and reads equal on the carried data. |

Phases 1, 2, 3 and 6 are in that order. Phases 4 and 5 can go at any point.

## 11. Open items for the owner

1. **The list of V17 attributes that were removed on purpose** (in progress), so no writer carries them and no plan reports them as lost. The owner supplied Vision's audit of 2026-12-09 (which attributes Vision reads and uses). It is input to this list, not the list: 59 used, 22 shown only, 1 logged only, 35 not used. To review together.
2. **The rest of the mapping in section 5.** The axis shape and its JSON names are settled (C11, C16 to C18).
3. **Spot size and a simpler representation (context from the owner, 2026-12-10).** Beam values come from an advanced beam-measurement device that not every customer has. A simpler representation is wanted, one that still lets spot size be determined as Z and Focus move. The translation to a spot size is out of scope here; this is why the data must not lose what is recorded. Facts to weigh, from the V17 miniatures: waists differ by 2 to 3 % between major and minor and Rayleigh lengths by under 0.5 %, so one circular beam built from the means is within about 1.5 % of either axis at defocus up to 4 mm. That holds for these nearly circular beams and says nothing about a strongly elliptical one. Spot size at defocus needs a waist and a Rayleigh length (or a waist, M² and wavelength), so a single Rayleigh length is not enough alone. Vision computes the defocus of each sample from the **recorded Z tracking error** (actual minus commanded Z) plus the waist offset and the thermal shift, so Z movement is in the data (SL2-100 records actual and commanded Z, XY2-100E commanded only); only **Focus** is not recorded yet (C17). Settled: V18 stores both major and minor (C13). Open: what the simple form is. Not a blocker for phase 1.
4. **Encodings (answered by the HAL, section 3a).** Stored codes are signed in both protocols, so the encoding is not a variable. Still open: whether `CapturedEncoding` is then needed on stored streams at all, or only for a raw wire capture (which this library does not hold).
4a. **Raw vs corrected: settled.** Stored actual X/Y are raw bits; the correction is applied on read (owner, 2026-12-10). Only to verify during implementation: that the legacy settings import cannot enable the capture-time hook.
5. **Smoothing.** Kept (C11), per axis, applying to the X and Y actual streams. The kernel is `GAUSSIAN` only for now, and more may be added, so it stays free text with `GAUSSIAN` as the only known name. The unit of its parameter is **microseconds** (owner, 2026-12-10; the files hold `60.0`, and the MCF schema records no unit), so the axis shape carries the unit explicitly.
6. **XY plus focus.** The MCF library's `axis_configuration` allows only "2D", "3D" and "3D+Focus", and "3D+Focus" requires X, Y and Z. A scanner with an f-theta lens and a focus axis cannot be described there. The `Axes` list here has no such limit. This is worth telling the MCF library's owner.
7. **Layer-level fields.** V17's layer start and end times and its two thicknesses against V18's. Not compared yet.
8. **Camera name: settled.** `camera_1` is the default (owner, 2026-12-10). What V18 to V17 does with a second camera is still open.
9. **The PNG dependency in the `io` crate: approved** (owner, 2026-12-10).
10. **The converted file on the Z: share** has laser attributes outside the V18 vocabulary. It is regenerated after phase 3.
11. **V16 as a source.** The general rule is the same as for any source: copy what the file holds, return the rest as null, and let the conversion plan report each loss. What the V16 reader already does (`adapters/v16/parameters.rs`): one global bit resolution (text) is given to each laser's three galvos with an origin note; V16 states no units, so a quantity's unit is unknown; the three offsets (`Actual_Position_Offset`, `Commanded_Position_Offset`, `Laser_Offset`) are never flipped, though their sign is opposite to other versions' (an inference from one machine). Points where V16 differs in **meaning**, decided by the owner on 2026-12-10:
    * **Units: decided.** Write the CDM's usual units (mm, degrees) and mark each as assumed in the conversion report.
    * **The offsets' sign: decided.** Copy the three offsets exactly as recorded and do not flip them. The owner reads the "opposite sign" inference as a misreading of the data or bad entries. The reader's origin note that says so rests on that inference and should be reconsidered (a follow-up in the V16 adapter, outside this plan's phases).
    * **M²: decided.** `Second_Moment_*_At_Waist` maps to V17's `M2_Major/Minor`; `Second_Moment_*_At_Build_Plane` has no home and is reported as lost.
    * **Sample period.** V16 stores text (`10us`); the target gets a number in seconds.
    * **Missing for Vision** (null, reported): beam waist and its offset, thermal threshold and test, light source (wavelength, power limits), the power calibration (V16 has only the formula image), and the correction grid.

## 11a. V17 attribute review (owner, 2026-12-10, in progress)

Input: Vision's audit of 2026-12-09, the V17 miniatures and the V18 fixture. Rule from the owner: **anything Vision uses needs some representation in the LBL, outside the MCF.**

| V17 attribute | Decision |
|---|---|
| `Machine_Serial` | **Carry** (cheap to copy; stored in the LBL as well as the MCF). |
| `Build_Plate_X/Y_Dimension`, `Corner_Radius`, `Thickness` | **Not migrated** to V18 (MCF only). The reader returns null. |
| `Scanner_Offset_Z` | **Carried as `Nominal_Working_Distance`, value copied exactly** (owner: a pure rename; it was never an offset). V17 to V18 copies the number, and the stable reader returns it where Vision's Z conversion (`mm = code x field_size_z / (2^bits - 1) - offset_z`) takes its offset, so Vision's formula is unchanged. The fixture's 670 is simply that build's value. |
| `Sample_Period` | **Carry, one value per build** (owner: the lasers never differ). This is the build-level addition already in `v18.md`. A V18 sample has no timestamp; its time is `Start_Laser_Time + index x Sample_Period` (5.3). |
| `Actual/Commanded_Position_Timing_Offset` | **Carry.** |
| `Communication_Protocol` | **Carry** (see the sign rule below). |
| `Power_Min/Max(_Actual)` | **Carry.** |
| `Beam_Waist_Major/Minor`, `Beam_Waist_Offset_Z`, `M2_Major/Minor`, `Major_Axis_Angle` | **Carry** as recorded (may change later). |
| `Thermal_Lensing_*` | **Carry** (focal-plane shift, threshold and test result, with units). |
| `X_Min/Max`, `Y_Min/Max`, `Grid_Points_X/Y` | **Gone.** They belong to an older sub-group layout; none of the V16/V17 miniatures carries them, and the current 257 x 257 x 2 dataset needs none. |
| `Actual/Commanded_Layer_Thickness`, `Start/End_Layer_Time` | **Not carried as layer attributes** (settled by the owner). Layer thickness cannot be had from recorded data. The laser's `Start/End_Laser_Time` are kept, and the V18 layer record holds `ended_utc` (the writer's clock). Consequence for the reader: Vision's layer duration and recoating time have no layer start to use, so the reader derives what it can from the laser windows and `ended_utc` and returns the rest as null. |
| `Scanner_Field_Size_X/Y/Z` | **Carry** (Z always needs it; X and Y for a laser without a correction grid). |

**How Vision uses them (read from `clearbox_vision` main).**
* *Timing-offset sign* (`process_layer.rs` 94 to 124): the offsets are stored as the scanner card writes them. An SL2-100 card stores the offset **opposite** to the shifter's convention, an XY2-100 card stores it in that convention already (found empirically), so Vision negates the offsets unless the protocol contains `XY2`. The sign is that of the **time shift**, not of any position value.
* *Spot size* (`compute_spot_size.rs`): a radius per axis `w(z) = w0 x sqrt(1 + (dz / zR)^2)` from each axis' own waist and Rayleigh length, and an area `pi x w_major x w_minor`. `dz` is the recorded Z tracking error minus (waist offset + thermal shift). So the major and minor values enter separately, which a single averaged value does not reproduce for an elliptical beam.
* *Thermal lensing*: the **focal-plane shift** moves the commanded focus away from the waist (added to the waist offset, in the computation). The **threshold** and the **test result** only produce a note.
## 12. Risks

| Risk | Mitigation |
|---|---|
| Widening position codes to `i32` hides a width that matters | The captured width is recorded on every stream and the conversion plan reports it. |
| Opening `Axis` breaks consumers that match on it | It is a recorded CDM change with the evolution checklist, and `#[non_exhaustive]`. |
| A 25 GB conversion that fails late | The plan runs first, output goes to `.part`, resume keeps complete layers, and verification runs before the rename. |
| Two V17 writers (the library's and tauri's) disagree | Parity tests read files from both through the library. |
| The raw contract is too narrow for a later version | `S`, the axis kind and `Other` channel kinds are open, and a new version adds a producer, not a new shape. |
