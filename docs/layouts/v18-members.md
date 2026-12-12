# V18 build log: per-layer Parquet members

**Status: V18, implemented (Phase 2 of the live data feed, 2026-12-07).** V18 is **redefined before its release** (decision F15: it stays provisional, and is amended in place): the
build's data is no longer one HDF5 file inside the archive but **one immutable Parquet member per laser per layer**, and sensor records in immutable Parquet chunks, appended to the
archive **while the build runs**. The library writes (`adapters::v18::write`), reads (`build_log::open`), follows (`build_log::follow`) and checks (`Opened::check_done`) files of this
form, and no longer reads V18's first form. This document replaces sections 2, 3, 5.3, 5.4, 7.2, 8, 10 and 12 of [`v18.md`](v18.md) (superseded) and, with [`archive.md`](../archive.md)
(container version 2), its container rules; the meaning of the data (what a laser sample, a window, a sensor record and a layer label are) does not change and stays in `v18.md`.
**Why.** A build can exceed 1 TB with its images. Other systems must read each layer as soon as it is recorded, while the build goes on, and nothing may hold a build in memory to make that possible. A V18
file as it was is one HDF5 file that cannot be read until it is sealed. Per-layer members that never change once written can be read by any number of readers while the writer appends, need no
SWMR, and travel byte for byte from the capture to the central service.

**Evidence.** The benchmark in [`tooling/member-bench`](../../tooling/member-bench/README.md) (branch `bench/parquet-layout`), on 3,000 real layers (78.8 GB raw): against V18 as it was (HDF5, delta
coding), Parquet members are 6% smaller, write 2.5× faster (39× real-time headroom for four lasers at 100 kHz), scan 1.7× faster across the build with a fifth of the reader's memory, end the build in
0.02 s instead of a seal, and a second process reads each layer about 30 ms (p50) after it ends. Every value matched V18's.

**Phase 1** (same README, section "Phase 1"), with this spec's archive, 35 OPC UA sensors (10 million records at 3,000 layers), crash recovery, live readers and Linux:
the members stay 5% smaller and write at 2.4× V18's headroom with OPC UA in the file; reading whole column chunks with a CRC-32 check scans at 3.7× V18's speed; 30 random kills each recovered
exactly to the last complete layer; 16 live readers each had a layer's data 0.26 s (p50) after it ended without the writer losing real time; and every sensor query is as fast as V18's or faster
once the sensor records are also consolidated at the end of the build. On Linux (bookworm, libhdf5 1.10.8) every finding held, most by a wider margin (2.2 to 2.5× V18's write headroom, 6.9× its scan
speed with every column chunk checked, 20 of 20 kills recovered exactly).

Marks used below: **decided** (by Richard O'Connell, 2026-12-03 or 2026-12-04), **measured** (settled by the phase 1 measurements), **implemented** (as the library does it, Phase 2),
**proposed** (not built yet; section 12).

Contents: [1. Decisions](#1-decisions) · [2. The archive](#2-the-archive) · [3. Members](#3-members) · [4. Laser members](#4-laser-members) · [5. Sensor chunks](#5-sensor-chunks) ·
[6. Layer records](#6-layer-records) · [7. The life of a file](#7-the-life-of-a-file) · [8. Reading](#8-reading) · [9. Verification](#9-verification) · [10. Crash and recovery](#10-crash-and-recovery) ·
[11. Removing images](#11-removing-images) · [12. Open items](#12-open-items)

---

## 1. Decisions

| # | Decision | Status |
|---|---|---|
| P1 | V18 is redefined before release; there is no V19. `File_Version` stays 18. The archive layout changes, so `lbl_container_version` becomes **2** and a version 1 reader refuses the file instead of misreading it. | decided |
| P2 | The build's data is **Parquet**: one member per laser per layer, written as the samples arrive and closed when the layer ends. No HDF5 in the build's data (the machine configuration member is HDF5 because that is its own format). | decided |
| P3 | **The same format on both sides.** ClearBox Capture writes its local file with the library; the central service writes its copy with the library from the members it receives, byte for byte. | decided |
| P4 | **The library is the only reader** of a build log, finished or in progress. Storage details may change behind it. | decided |
| P5 | Sensor (OPC UA) records are a **build-wide, time-ordered stream** (F29 stands), stored as immutable chunks in arrival order; the layer label stays a column where the source gives it. | decided |
| P6 | Images and the machine configuration are **members of their own**, so they can be extracted with any ZIP tool and images removed to shrink a file (F1, F4 stand). | decided |
| P7 | Content validation is **at least as strict as today**: every value of every member is covered by the content digest, and every member's bytes by a hash. | decided |
| P8 | The library's minimum Rust becomes **1.88** (the Parquet crate's). | decided |
| P9 | A sub-layer live stream is **deferred**; data is available when each layer ends. | decided |
| P10 | Everything in sections 2 to 11 not marked decided: as the library implements it (Phase 2), except what section 12 lists as open. | implemented |

---

## 2. The archive

An `.lbl` is a **stored ZIP64** (members never compressed by the ZIP; Parquet compresses its own pages). Members are appended in order, **never modified, moved or replaced**. The central directory and end
records are written when the build ends; until then the file is a **growing archive** that the library reads by walking its members' local headers (section 8).

```text
build.lbl
├── mimetype                                         first, stored, no extra field: "application/vnd.lbl+zip", sniffable at byte 38 (as before)
├── lbl-header.json                                  second: what this file is (section 3), so a growing file identifies itself
├── machine_configuration/machine_config.h5          the machine configuration ClearBox loaded (F1); found through the header and the manifest
├── machine_configuration/clearbox_runtime_config.json
├── build/build.json                                 the build's identity and its lasers (section 3)
├── build/lasers/laser_<N>/corrections/...           what each laser was calibrated with (section 3)
│
├── build/attachments/batch_000001.json              the attachment record of the start: the machine configuration, other start members and corrections (section 6)
├── build/lasers/laser_1/layer_00001.parquet         ┐
├── build/lasers/laser_2/layer_00001.parquet         │ layer 1: one member per laser that stored samples (section 4)
├── build/sensors/chunk_000001.parquet               │ sensor records that arrived during layer 1 (section 5)
├── build/layers/layer_00001.json                    ┘ the layer record: written last, it makes the layer complete (section 6)
├── build/lasers/laser_1/layer_00002.parquet         ┐
├── ...                                              ┘ layer 2, and so on
│
├── build/end.json                                   how the build ended (section 7); first of the end, so a recovery can tell the build ended
├── build/sensors/by_sensor.parquet                  every sensor record again, by sensor then time, written at the end (or recovery) from the chunks (section 5)
├── build/index.parquet                              every data member, its place, hashes, digests and statistics (section 8)
├── images/<camera>/layer_<NNNNN>/<phase>.png        as before; appended whenever it arrives, between the members above, each batch followed by its
├── build/attachments/batch_<NNNNNN>.json            attachment record (section 6); or after the end (F4)
├── logs/...                                         as before
└── lbl-manifest.json                                the done state (F41), last; then the central directory and end records
```

- Layer and chunk numbers in names are zero-padded (five digits for layers, as images already are; six for chunks), so a listing sorts in order. A layer number above 99,999 is written with more digits.
- **Alignment padding is not needed** (no member is opened by a stock HDF5 library at a fixed offset) and is not written. **implemented**
- **During the build** images and logs are appended as they arrive (`BuildWriter::attach`), a layer open or not, each batch whole and then its attachment record. They sit between the
  build's members; that changes nothing for a reader (it reads only their local headers) or for a copy without images (section 11 copies members either way). **implemented** (Phase 2g)
- After the end, images and logs are added with the existing `append_members` (F41): new members, a new manifest and a new central directory after the end of the file, nothing moved.

---

## 3. Members

| Member | Written | Format | What it holds |
|---|---|---|---|
| `mimetype` | first | text | As before. |
| `lbl-header.json` | second | JSON | `lbl_container_version` (2), `file_version` (18), `build_id`, `created_utc`, `writer` (library and version), and, as `Machine_Config_Member` and `Build_Member`, the names of the machine configuration and build members. A growing file is identified by this, before any manifest exists. |
| `machine_configuration/...` | at the start | as ClearBox has them | Unchanged from V18 (F1). |
| `build/build.json` | at the start | JSON | Everything that was a `/Build` attribute in `v18.md` section 4 **except** `Layer_Quantity` and `Build_Complete` (they are only known at the end and go to `end.json`), under the same names; each laser's number, its attributes (`v18.md` 5.1, same names) and the channels it has (section 6 of `v18.md`); the sensors' calibration as far as it is known at the start. |
| `build/lasers/laser_<N>/corrections/` | at the start | as before | `correction_file` (the `.fc3`, byte for byte; its document attributes in `build.json`), `inverse_correction_data.f64le` (little-endian float64, shape in `build.json`), `Power_Calibration` and its constants in `build.json`. |
| `build/lasers/laser_<N>/layer_<LLLLL>.parquet` | as each layer ends | Parquet | One laser's samples in one layer (section 4). |
| `build/sensors/chunk_<CCCCCC>.parquet` | as records arrive | Parquet | Sensor records in arrival order (section 5). |
| `build/layers/layer_<LLLLL>.json` | after the layer's members | JSON | The layer record (section 6). |
| `build/sensors/by_sensor.parquet` | at the end, or at recovery | Parquet | Every sensor record, sorted by sensor and time (section 5). Derived from the chunks. |
| `build/end.json` | at a clean end | JSON | `Layer_Quantity`, `Build_Complete` (1), the end time, and the build's content root (section 9). **Absent** after a crash. |
| `build/index.parquet` | at the end (or at recovery) | Parquet | One row per data member (section 8). |
| `lbl-manifest.json` | last, and again on every append | JSON | As in F41: `lbl_container_version` 2, `machine_config`, `index`, `final`, `expected`, `created_by`, `created_utc`. The `primary` key is gone (there is no single primary member). |

Names in the JSON members are the names `v18.md` uses for the attributes they replace, so the meaning of every field stays documented in one place. **implemented**

### 3.1 What a laser holds in `build.json`

A laser's entry has its `Number`, its `Axes`, its `Attributes` and its `Corrections`. The build has `Machine_Serial` (the machine's serial number, copied from the machine configuration so that the build log has it on its own; absent when not known) and the one `Sample_Period` (seconds) that every laser shares.

**`Axes`** is the list of the axes the laser's scanner has, and so of its position columns: an entry `X` makes `Actual_X` and `Commanded_X`. Each entry:

```json
{ "Axis": "X",
  "Actual":    { "Bit_Resolution": 18, "Encoding": "TwosComplement" },
  "Commanded": { "Bit_Resolution": 16 },
  "Smoothing": { "Kernel": "GAUSSIAN", "Parameters": 60.0 } }
```

* `Actual` and `Commanded` are present for the streams the machine records, and each says the bits the hardware delivered (`Bit_Resolution`) and how they are read (`Encoding`: `Unsigned`, `TwosComplement` or `OffsetBinary`). A bit resolution is 1 to 32 bits (a position is stored as an int32), and the writer refuses any other. Either may be absent when not known; nothing is guessed. A position is stored signed in both ClearBox protocols, because the capture decodes the wire form before it stores it.
* `Smoothing` applies to the actual position. `Kernel` is text (`GAUSSIAN` is the only one so far) and `Parameters` is in **microseconds**. The library only carries it.
* The axes are `X`, `Y`, `Z` and `Focus`; a laser has the ones its scanner records, and a Focus axis has `Actual_Focus` and `Commanded_Focus` like the others. No capture records a Focus stream yet, so no file we hold has one. The columns are in the order of the actual streams of X, Y, Z, Focus and then the commanded ones, which is the order the three-axis files already have.
* `Channels`, a list of column names, is the form that files made up to ClearBox Capture rc.10 have. It is **read when there are no `Axes`, and never written.** Those files also hold one `Actual_Bit_Resolution` and one `Commanded_Bit_Resolution` for the laser, which the reader gives to each axis the laser has, saying that the value was global.

**`Attributes`** hold these and no others (a writer refuses any other name, so that nothing is added without being discussed). A number's unit is the text of the attribute of the same name with `_units`. The names follow V18's own where it renamed one, and V17's where it did not.

| Attribute | Kind | Meaning |
|---|---|---|
| `Scan_Head_Offset_X`, `Scan_Head_Offset_Y`, `Scan_Head_Rotation` | number + unit | The scan head's offsets and rotation. |
| `Nominal_Working_Distance` | number + unit | The scan head to the build plane. It is V17's `Scanner_Offset_Z` under a better name, **with the value copied**; the Z conversion uses it where V17 used the offset. |
| `Scan_Head_Field_Size_X`, `_Y`, `_Z` | number + unit | The scan field of each axis. |
| `Wavelength` | number + unit | The laser's wavelength. |
| `Power_Min_Actual`, `Power_Max_Actual` | number + unit | The power limits. |
| `Actual_Position_Timing_Offset`, `Commanded_Position_Timing_Offset` | whole number | The scanner card's offsets in samples, as recorded: their unit is not stated, and their sign depends on the protocol (Vision negates them unless the protocol is XY2). |
| `Communication_Protocol` | text | `SL2-100`, `XY2-100` or the text as written; the laser's, shared by its axes. |
| `Beam_Waist_Major`, `Beam_Waist_Minor`, `Beam_Waist_Offset_Z` | number + unit | The beam waist and its offset. |
| `M2_Major`, `M2_Minor` | number | The beam quality. |
| `Major_Axis_Angle` | number + unit | The beam's major axis. |
| `Rayleigh_Length_Major`, `Rayleigh_Length_Minor` | number + unit | Both are stored as recorded. A file that holds the first form's single `Rayleigh_Length` is read as that value for both. |
| `Thermal_Lensing_Focal_Plane_Shift`, `Thermal_Lensing_Threshold` | number + unit | The shift of the focal plane and the threshold of the test. |
| `Thermal_Lensing_Test_Passed` | 0 or 1 | The result of the test. |

Not stored, so a reader returns nothing for it (decisions of `docs/raw-contract-and-conversion.md`, section 11a): the build plate, the layer thickness and the layer's start and end time, the correction grid's extents, and the descriptive attributes that Vision does not use.

### 3.2 What the reader gives of frames, the grid and the power equation

* **Camera frames** are the attachments `images/<camera>/layer_<NNNNN>/pre.png` and `post.png`: grayscale PNG, 8 or 16 bits. Each camera and phase is a **channel of the whole build**, of the kind image: its key is the camera and then the phase (`camera_1`, `Pre_Exposure`; `Post_Exposure` is the other, the names V17 uses), and it is recorded in the layers that have a frame, one in each. A frame's format (rows, columns, the type of a pixel) is read from the header of the channel's first frame, with no pixel read; **a later frame that is stored differently is `Corrupt` when it is read**, because a channel has one format. `read_image` decodes the PNG whole (it has no random access) and cuts the region from it, **as stored**: 8-bit pixels are `u8` and 16-bit pixels `u16`. A channel or a layer without a frame is `NotPresent` and no byte is read.
* **The inverse correction grid** is described in the laser's parameters (`Inverse_Correction_Data`, float64, the extents of its `Shape`) and read whole by `read_grid`, as stored: little-endian, row-major. There is no forward grid in this version, and asking for one is `NotPresent`.
* **What the inverse grid means is recorded beside it** (decision Q9 of `docs/query-and-payload-plan.md`), in `Inverse_Correction_Data/Meaning`, because the forward grid that Vision guesses it from is not stored. **implemented**
  * The writer decides it while it has the forward grid (ClearBox from the machine configuration's grids; a conversion from the V17 file), with Vision's rule: `GridMeaning::guess_like_vision`. If the forward grid's largest finite absolute value is above four times the larger field size, the grids are in the bits convention; otherwise they are in the millimetre convention.
  * The fields:

    | Field | Values |
    |---|---|
    | `Nodes` | `galvo_codes` (with `Bits`: both axes over `±(2^Bits − 1)/2`) or `field_mm` |
    | `Values` | `absolute_mm` or `displacement_mm` |
    | `Axes` | `file_axis_0_is_x` |
    | `Decided_By` | `vision_guess` (with `Forward_Max_Abs` and `Threshold`) or `supplied` (stated by whoever made the grid) |
  * The reader gives it as the grid's `GridInterpretation::Recorded`. A file without it (written before Q9), or with words this version does not know, reads as `Unrecorded`.
  * The meaning is part of `build.json`, so it is in the `meta` leaf of the content digest like every other value.
* **The power equation** is the laser's `Power_Calibration`: `Algorithm_Type` (`LINEAR` or `POLYNOMIAL`; any other text is kept as written, with no constants) and its constants **by the names the file gave them** (`b` and `a`; `c0`, `c1`, and so on), which is what the caller's conversion reads.
* **The metadata digest declares every position column of every laser**, whether the laser lists its `Axes` or, in a file of the first form, its `Channels`., kept as the attachment `build/lasers/laser_<N>/corrections/correction_file`. The laser's parameters keep where it is and what its document says (`Correction_File/Member` and `Correction_File/<attribute>`, each as text); the bytes are read as an attachment.

---

## 4. Laser members

`build/lasers/laser_<N>/layer_<LLLLL>.parquet` holds every stored sample of laser `N` in layer `L`, one row per sample period, in order. A laser that stored no samples in a layer has **no member**
for it (as it had no window in `v18.md` 5.3).

| Column | Parquet type | Meaning (as `v18.md` 5.3) | Encoding |
|---|---|---|---|
| `Actual_X`, `Actual_Y`, `Actual_Z`, `Actual_Focus` | INT32 | measured position, bits; only the axes the machine has | `DELTA_BINARY_PACKED` |
| `Commanded_X`, `Commanded_Y`, `Commanded_Z`, `Commanded_Focus` | INT32 | commanded position, bits; only the axes the machine has | `DELTA_BINARY_PACKED` |
| `Power` | FLOAT | volts | `PLAIN` (a byte-stream split, like HDF5's shuffle, nearly doubles real power) |
| `State` | INT32, logical UINT_8 | 0 off, 1 on | dictionary |

- **One row group** per member; **data pages of at most 10,000 rows** (0.1 s at 100 kHz), the random-access unit, as V18's HDF5 chunks were. **zstd level 3.** The page **offset index** is written, so a
  reader can read a range of samples without the rest of the layer.
- Statistics: min and max per column for the member, and **page-level statistics** (the column index), so a reader can skip pages by value (power, state, a region). They cost 0.4% of size and no
  measurable write or read time. **measured**
- **No Parquet page checksums**: the Rust writer (`parquet` 60) cannot write them. Instead the writer records a **CRC-32 of every column chunk** (its byte range in the member and the CRC) in the layer
  record and the index (sections 6 and 9). **measured**
- The footer's key-value metadata carries `lbl.file_version` (18), `lbl.build_id`, `lbl.layer`, `lbl.laser` (a sensor chunk: `lbl.chunk`), so a member extracted from the archive still says what it is.
- **Trimming.** A capture trims the idle run at the end of a layer only when the layer ends. The writer holds the newest samples of each laser back unencoded (200,000 by default: 2 s at 100 kHz), so a trim within them costs nothing; a longer one decodes the member and writes it again once, at the layer end. **implemented**
- **Our delta coding (F33) is not used**: Parquet's own delta encoding is as small on real data and faster (benchmark, 600-layer variants), and an extracted member then holds plain positions any Parquet
  tool reads. F33's attributes do not exist in this format.
- A sample's time is still `Start_Laser_Time + index × Sample_Period` (`v18.md` 5.3, F39); the bookends are in the layer record.

---

## 5. Sensor chunks

`build/sensors/chunk_<CCCCCC>.parquet` holds sensor records **in the order they arrived**, across all sensors. A chunk is closed when the layer that is being captured ends, or when it reaches
**65,536 records or 10 s** of arrivals during a long layer (**measured**: with 35 sensors and a 30 s recoat, about four chunks a layer of about 830 records each), and is never changed. A record that
arrives late simply lands in a later chunk.

| Column | Parquet type | Meaning (as `v18.md` 7.2) |
|---|---|---|
| `Sensor_Name` | BYTE_ARRAY (UTF-8), dictionary | the flat sensor name (not `Sensor`, which the library's model uses for the kind of an event series) |
| `Source_Ts` | INT64, logical UINT_64 | nanoseconds since the epoch, PLC clock |
| `Value` | BYTE_ARRAY (UTF-8) | the value as text, as before |
| `Layer_Id` | INT32, logical UINT_32 | the layer ClearBox was capturing when the record arrived (F39); 0 before the build |

- Within a chunk the rows are sorted by `Sensor_Name`, then `Source_Ts`, then arrival, so a sensor's records are contiguous and its pages compress and prune well. **implemented**
- Each chunk's min and max of `Source_Ts` and `Layer_Id` are in its footer and in the index, so a time window or a layer's records are found by skipping chunks that cannot hold them.
- `Ts_Index` and `Layer_Index` (`v18.md` 8) are replaced by these statistics and the index. Measured at 3,000 layers (10 million records): a time window over all sensors of 1 s, 1 min and 1 h
  reads in 0.2, 2 and about 150 ms (V18: 9–13, 11–15 and 121–141 ms); the records labelled with one layer in about 1 ms (V18: 13–18 ms). **measured**
- `Value` stays text: float64 would be 10% smaller (84 against 93 MB of chunks at 3,000 layers), but OPC UA values need not be numbers. **measured**

**The consolidated member.** One sensor over the whole build is the query chunks answer worst: every chunk holds every sensor, so it reads all of them (7.6 s at 3,000 layers; V18 3 to 331 ms).
So at the **end of the build** (a clean end, or a recovery) the writer appends `build/sensors/by_sensor.parquet`: every record of every chunk, sorted by `Sensor_Name`, then `Source_Ts`, then arrival, in row groups of at most 16,384 rows that
never span two sensors, with the same columns and encodings as the chunks. Its row groups' statistics (sensor, time, layer) let any Parquet reader go to one sensor; the library uses it for a query that
names a sensor and the chunks for a time window or a layer label. Measured: 66 MB (0.8% of an 8 GB build, smaller than the chunks), 9 s at the end of the build, and one sensor over the build in
1.6 and 178 ms (a 0.1 Hz and a 10 Hz sensor; V18 2.9 and 331 ms). **decided** (2026-12-04)

- It is **derived**: the chunks stay (they are what was shipped live, and the content digest covers them); its records must equal theirs, which the deep pass checks (section 9).
- **Recovery writes it too** (section 10), from the chunks of the layers it keeps, so a recovered file answers the same queries as a finished one. **decided** (2026-12-04)
- A growing file has no consolidated member yet; the library then reads the chunks (their statistics are in the layer records).
- The writer builds it by merging the chunks in bounded memory (the benchmark sorted 10 million records in memory, about 0.4 GB). **implemented**

---

## 6. Layer records

`build/layers/layer_<LLLLL>.json` is written **after** every member of the layer, and is what makes the layer **complete**: a reader reads a layer only once its record exists, so it never meets a member
that is still being written.

```json
{
  "layer": 125,
  "ended_utc": 1795000004250112,
  "lasers": [
    { "laser": 1, "member": "build/lasers/laser_1/layer_00125.parquet", "offset": 1844674, "size": 2716532, "sha256": "…",
      "crcs": [ { "column": "Actual_X", "start": 4, "len": 401233, "crc": 2864512230 }, … ],
      "rows": 412233, "start_laser_time": 1795000000123456, "end_laser_time": 1795000004245786,
      "leaves": { "Actual_X": "…", "Actual_Y": "…", "Commanded_X": "…", "Commanded_Y": "…", "Power": "…", "State": "…" },
      "on_rows": 301877, "bbox": { "Actual_X": [-64688, -21852], "Actual_Y": [ … ] } }
  ],
  "sensor_chunks": [ { "member": "build/sensors/chunk_000431.parquet", "offset": 9921133, "size": 18321, "sha256": "…", "crcs": [ … ],
                       "rows": 1204, "leaf": "…", "source_ts": [ … ], "layer_id": [124, 125],
                       "places": { "Chamber_Oxygen": { "124": 3, "125": 412 }, "Gas_Flow": { "125": 418 } } } ]
}
```

- `offset` is where the member's **data** starts, so a reader goes straight to it without reading the local header.
- `crcs` is the CRC-32 of each column chunk of the member (its column, where it starts in the member and how long it is), so a reader checks every column chunk it reads (section 9). **measured**
- `places` counts a sensor chunk's records by sensor and layer label, so a reader knows which chunks hold a sensor's records of a place (and that a sensor or a place exists) without
  opening any chunk. **implemented** (2026-12-07)
- `ended_utc` is when the layer ended (microseconds since the epoch), for a live reader's latency and for the central service. **implemented**
- `leaves` are the content digest's leaves (section 9) for that member, by channel, computed by the writer as the samples left its hold-back (so a trim is never in them); a
  chunk's `leaf` is the set digest of its records. **implemented** (Phase 2e)
- `on_rows` and `bbox` are a summary for filtering whole layers without opening them (which layers a laser fired in, which layers touch a region). **implemented**
- **Attachment records** (`build/attachments/batch_<NNNNNN>.json`) do for attachments what a layer record does for a layer: written after every member of a batch, each listed as
  `{ "member", "offset", "size", "sha256" }` with the batch number and `attached_utc`, they make the batch complete. A follower sees a batch when its record is whole (section 8), a
  recovery keeps it (section 10), and the digest covers it (section 9). Batch 1 lists the start's attachments. A name under `build/`, the archive's own, or one the file holds already
  is refused, and a refused batch appends nothing. The index has a row of `Member_Kind` 3 for every attachment a record lists. **implemented** (Phase 2g)

---

## 7. The life of a file

1. **Start.** The writer creates the file exclusively, writes `mimetype`, `lbl-header.json`, the machine configuration, the corrections, `build/build.json` and the attachment record
   of the start, and flushes.
2. **Each layer.** Each laser's samples are written into its open Parquet member chunk by chunk as they arrive (in memory, compressed); sensor records are buffered for the current chunk. When the layer
   ends, the writer closes and appends each laser's member, closes and appends the sensor chunk, appends the layer record, and **flushes with an `fsync`**. Measured: the fsync costs 1.5 to 3 ms (p50)
   and at most 13 ms a layer, about 5% of the writer's 36× headroom; it is what makes a layer survive a power cut (a process kill loses nothing the operating system was handed). **measured**
3. **Live.** At any moment the file is a valid prefix: complete members, each layer either complete (its record exists) or in progress (no record yet).
4. **End.** The writer appends `build/end.json` (`Build_Complete` 1, or 0 for a build that stopped; `Layer_Quantity`; the sensor chunks closed after the last layer; and `digest`: the
   digest's `version` (0), the `meta` leaf, the `attachments` leaves by member name, and the `root`), then
   `build/sensors/by_sensor.parquet` (section 5), `build/index.parquet` and `lbl-manifest.json` (not `final` while images or logs are expected),
   then the central directory and end records. From here a ZIP tool lists and extracts the file. There is **no seal pass**: nothing is read back or rewritten (V18's seal read the whole HDF5 data for its
   CRC).
5. **After the end.** Images and logs are appended with `append_members`; the last append sets `final` (F41).

**Disk bandwidth with images (measured 2026-12-08, Windows 11, NVMe SK hynix PC801 on mains power).** The `v18_sample` example in its bandwidth mode (`--layers 100 --exposure-ms 4000 --image-mb 18.4`) writes two lasers
at 100 kHz (about 400,000 samples a laser a layer), eleven OPC UA sensors, and camera frames of 18.4 MiB (5068×5064, the size in the real files) that are random bytes, so nothing can compress them. Every writer call is timed,
and a second thread follows the file as the central service would, reading each layer's samples and each image (checked against its SHA-256) as soon as it is visible. The writer is not paced, so "headroom" is the layer period (5 s) over the writer's time per layer.

| Images a layer | File | Writer time a layer (mean / p95 / max) | Headroom (mean / worst layer) | `end_layer` with fsync (median / max) | Consumer: layer / image readable after hand-over (median) |
|---|---|---|---|---|---|
| 2 × 1 KiB (baseline) | 353 MiB | 109 / 138 / 164 ms | 46× / 30× | 50 / 83 ms | 71 / 22 ms |
| 2 × 18.4 MiB | 4.0 GiB | 183 / 219 / 265 ms | 27× / 19× | 57 / 77 ms | 76 / 52 ms |
| 4 × 18.4 MiB | 7.5 GiB | 228 / 261 / 297 ms | 22× / 17× | 54 / 90 ms | 73 / 75 ms |

- The images are 14.7 MiB/s (four a layer) of a drive that writes 773 MiB/s sequentially with write-through (measured with a 6 GiB file on the same drive), about 2%; the writer's calls ran at 220 to 340 MiB/s while writing.
- Attaching an 18.4 MiB image takes about 30 ms (58 ms for two). `end_layer` and its fsync do not grow with the images: the median stays near 55 ms.
- The consumer reading the whole build as it was written (4.3 GiB and 8.0 GiB) did not slow the writer visibly, and every layer and image was readable within 115 ms of being handed to the writer.
- Every run ended `done`, the digest as declared, nothing damaged or missing.
- **Limits:** one machine, one drive, Windows; the operating system's cache absorbs part of each layer's writes, so this is the writer's cost, not a bound on a slow disk. A Linux production disk, and a network file system, have to be measured where they are deployed (the same command works there).

---

## 8. Reading

- **A finished file** is opened from its central directory and `build/index.parquet`, which gives every data member's offset, size, hashes, digests and statistics; no member is touched until it is read.
- **The index.** One row per data member (laser member, sensor chunk, consolidated sensor member): kind, layer, laser, chunk, name, offset, size, rows, SHA-256, column-chunk CRCs, the chunk's time and
  layer range, and **the member's Parquet footer**, so a member's first read is one request for its column chunks. **decided** (2026-12-04). It holds nothing that is not also in the layer records,
  the members and the central directory; it gathers them into one read. Measured at 3,000 layers: 37 MB (0.45% of the file, about 3 KB a member, of which the footers are about 30 MB); a finished file
  opens in 70 to 120 ms (Windows) or 22 to 25 ms (Linux); footers are decoded on a member's first use, not at open. Without it, sensor queries cannot skip chunks (2.7 s against 0.2 to 1 ms for a 1 s
  window). It is derived, so the deep pass checks it against the layer records and the members (section 9); if they disagree, the file is damaged and the members are the truth. Its columns are
  `Member_Kind` (0 laser member, 1 sensor chunk, 2 consolidated, 3 attachment), `Layer_Number`, `Laser_Number`, `Chunk_Number`, `Member_Name`, `Data_Offset`, `Data_Size`, `Row_Count`, `SHA256`, `Column_CRC32`
  (the layer record's `crcs`, as JSON), `Start_Laser_Time_Us`, `End_Laser_Time_Us`, `Source_Ts_Min`, `Source_Ts_Max`, `Layer_Id_Min`, `Layer_Id_Max`, `Sensor_Places` (a sensor chunk's `places`, as JSON; empty for other members), `Content_Leaves` (the record's `leaves` or `leaf`, as JSON;
  empty for the consolidated member) and `Parquet_Footer`. **implemented**
- **A read can be stopped and followed.** Every read takes a `ReadContext` and does what the Model's contract says of a long read: it checks the cancel token before it fetches each column chunk and after each batch of at most
  `CANCEL_CHECK_INTERVAL` (10,000) rows, and reports its progress after each such batch (rows decoded against the rows it will decode, never going backwards, with a last report that is complete). A sensor
  read over many chunks reports against the rows of all of them. **implemented**
- **Offsets are hints.** An offset in the index or a layer record is where the member was in the file that wrote it. A copy with members removed (section 11), or one whose members were appended in
  another order, has other offsets. Before using an offset the reader checks that the local header just before it names the expected member (one small read); if not, it finds the member by name in
  the central directory, or by walking a growing file. **implemented differently** (Phases 2c and 2d), the library never uses a recorded offset: a finished file's members are placed by
  its central directory and a growing file's by its local headers, which it reads anyway. `member_at` remains for a reader that has neither (for example one that reads a member by
  its index entry alone).
- **A growing file** has no central directory yet. The library walks the local headers from the start (or from the last place it knew), reads each layer record it meets, and exposes the complete
  layers; `refresh` continues from where it stopped. A live source and a finished source return the same model types, so a consumer's code does not change when the build ends.
  **Implemented** (Phase 2d): `build_log::follow(path)` gives a `Following` whose source is a `LiveSource` (a `BuildSource` with `refresh`). A layer is **committed**, and visible, when its
  record is whole, its bytes match the CRC-32 in its local header, it parses, and every member it lists was walked before it with the size it lists; `build/end.json` likewise. Members
  after the last commit are walked again at the next refresh, so a header or record read while it was being written is read again and never taken for damage; if bytes stay wrong,
  `Refresh::stalled` says where. Each refresh that commits something makes a new snapshot and bumps the source's `Revision`; a query keeps the snapshot it started with. When the walk
  meets the central directory the file is finished: the source loads it from its index as `open` does, and follows nothing more (members appended later, such as images, need `open`).
  A file that becomes shorter than it was (a recovery cut it) answers `FileChanged`.
  **Attachments** (Phase 2g): an attachment record is a commit point too, checked the same way; `Refresh::attachments_added` names the batch's members, `LiveSource::attachments` lists
  every visible attachment with its size and SHA-256, and `LiveSource::read_attachment` reads one and checks it against its SHA-256 (`Corrupt` if it differs).
- **Filters.** A request names layers, lasers, channels and a range of samples or a time window (the library's existing `ColumnRequest` shape). Lasers and layers select members (nothing else is read);
  channels select column chunks; a sample range or time window selects pages through the offset index; statistics skip members, chunks or pages that cannot match.
- **Column chunks are read whole and checked.** For each member it reads, the library reads every column chunk it needs in one request, checks its CRC-32 (section 6) and decodes it from memory.
  Measured: twice the speed of Parquet's own page-by-page reads (1,347 against 612 MB/s across the build; V18 366 MB/s), and the check costs nothing measurable. A sample range reads only its pages and
  is not checked, unless the caller asks for the check (which reads its whole column chunks). **measured**
- **Sensor queries.** A query that names a sensor (or wants every record) reads the consolidated member when there is one; a time window or a layer label reads the chunks, skipping them by the
  index's statistics. A finished file without its index (or a growing one) has the chunks' statistics in the layer records. **measured**
- **What the library does today** (Phase 2c, finished files). `dispatch::open` recognises a container v2 archive by `lbl-header.json` and hands it to the V18 adapter's archive
  reader; no HDF5 is involved. At open it reads `build/build.json`, `build/end.json` (absent: a build that did not end) and the index (absent: the layer records), and nothing else. A member's place
  is the central directory's; the offsets the index records are not used for a finished file. Metadata, samples, sensor records and errors are those of V18 as HDF5 for the same capture
  (`rust/io/tests/v18_members_read.rs` compares them). A sample range still reads and checks its whole column chunks and then slices them; reading only its pages is to come. Sensor places are found
  from `places`, then read from the consolidated member's row groups whose statistics hold the sensor and the label, or from the chunks that hold them. **implemented**
- **Sharing.** A reader opens the file for shared read while the writer appends. The library's file guard (which excludes writers on Windows) has a live counterpart for this, `LiveFile`
  (**implemented**): on Windows it shares read, write and delete, so the writer goes on; on **Linux**, the production platform, there are no sharing modes, and what the writer has
  written is visible to a reader on the same machine as soon as its `write` returns, without an `fsync` (which is about power cuts, not other processes). A network file system (NFS,
  SMB) can show a reader a length or bytes late, depending on how it is mounted: follow the file on the machine that writes it. `open` still refuses a file that is being written
  (it has no central directory; on Windows the finished reader also keeps writers out). Measured on Windows:
  16 readers, each reading and checking every layer as its record appeared, had the layer 0.26 s (p50; 0.66 s p99) after it ended and saw its record within 25 ms; the writer kept real time (worst lag
  53 ms). **measured** (Linux: the benchmark README.)

---

## 9. Verification

Three checks, all computed by the writer as it writes and recorded in the file:

| Check | Covers | Recorded in | Proves |
|---|---|---|---|
| **Member hash** | every member's bytes: SHA-256 (and the ZIP's CRC-32) | layer records, `index.parquet` | the bytes of a member are the bytes that were written; on the wire, the central copy's member equals the capture's |
| **Column-chunk CRC** | every column chunk of every Parquet member: CRC-32 of its bytes, with the name of its column | layer records, `index.parquet` | what a reader decodes is what was written, checked on every read at no measurable cost (in place of Parquet page checksums, which the Rust writer cannot write). A read refuses a column chunk with no CRC-32 recorded (an empty list included), one whose recorded column is not the one asked for, and one whose place lies outside its member. |
| **Content digest** | every value: the digest of the live-feed contract (v0), with OPC UA leaves per **chunk** instead of per layer (below) | layer records (`leaves`), `end.json` (root) | the values are the values that were captured, whatever the bytes |

- **The index is checked against the members.** The deep check compares each row of `index.parquet` with the layer records (member, SHA-256, CRC-32s, window, leaves) **and each footer the index keeps with the footer of the member itself**, byte for byte. A reader decodes through the kept footer, which says which column is at which place; a footer that named two columns of one type the other way round would answer for the wrong column and still pass the CRC-32, which is of bytes. **implemented**

- **The library owns the digest** (`build_log_io::digest`, re-exported as `build_log::digest`): version 0 of the contract, whose vectors it reproduces exactly
  (`rust/io/tests/data/digest-v0-vectors.json`). **implemented** (Phase 2e)
- **The leaves of a file of members** (`members/leaves.rs`). **implemented** (Phase 2e)

  | Key | Leaf |
  |---|---|
  | `samples/<layer>/<laser>/<channel>` | SHA-256 of the channel's kept values as little-endian bytes, in sample order; `<channel>` is the V18 name (`Actual_X`, `Power`, `State`, ...). A laser that kept no sample has no member and no leaf. |
  | `sensors/<chunk>` | the set digest of the chunk's records, each `str Sensor_Name \| str Value \| i64 Source_Ts \| u32 Layer_Id` (the record as stored). |
  | `meta` | the contract's encoding of: each laser's stored channels (positions `I32`, `Power` `F32`, `State` `U8`; captured bits 0, which the file does not record), every value of `build/build.json` **as written**, flattened to `path = text` (objects by key, arrays by position, joined by `/`; whole numbers in decimal, other numbers as Rust's `{}` prints the double **nearest the number's text**, flags `True`/`False`, null empty), and `Build_ID`. |
  | `attachments/<member>` | SHA-256 of the member's bytes: the machine configuration, the other members of the start, the lasers' correction files, and every attachment an attachment record lists before the end. |

  The root is the contract's `combine("root", …)` of all of them; a layer's digest (`LayerCheck::digest`) is `combine("layer", …)` of its samples' leaves and the leaves of the chunks
  its record lists.
- **A number's text in the `meta` leaf is exact.** The writer computes the leaf by reading its own `build.json` back, so the leaf is only as good as the parser's doubles. The IO layer reads JSON
  numbers exactly (serde_json's `float_roundtrip`): the double nearest the text, which Rust's `{}` prints as the text the writer wrote. Before 0.1.0-rc.16, a program that did not also link
  the conformance crate read some numbers a unit in the last place away (101.69999694824219 as 101.6999969482422), and a file it wrote carries a `meta` leaf that an exact reader does not
  reproduce: **its deep check fails on `build/build.json`'s description** although every value is intact. Such files (V18 is provisional; only conversions were made with those versions) are
  written again rather than accepted in a second form. **implemented**
- **OPC UA leaves per chunk.** A chunk never changes, so its leaf never changes; a late record lands in a later chunk instead of re-sealing a layer (F23's re-seal is not needed). The leaf is the set
  digest of the contract (order-insensitive). This amends digest v0 in place (nothing has shipped). **implemented**
- **Attachments** (the machine configuration, logs, images) get the leaf reserved for them: the SHA-256 of the member's bytes, keyed by its name (F13, F24). A member appended after the end
  (a late log or image, with `append_members`) is outside the root: the deep check lists it (`ContentCheck::outside_root`), and the archive's check covers its bytes.
- **Done** (F41, unchanged in principle): `Build_Complete` is 1 in `end.json`, the manifest is `final`, and a deep pass re-reads every member, matches every hash, **recomputes every content leaf from the
  decoded values**, recomputes the root and matches `end.json`'s, finds every expected member present or recorded as skipped, and finds the consolidated sensor member's records equal to the
  chunks'. Only then is a local copy deleted. **Implemented** (Phase 2e): `Opened::check_done` gives `Done::content` (a `ContentCheck`), and `Done::is_done` needs it to be ok. The layer records are
  the reference: every member's SHA-256 and leaves against them, the index row by row against them, the consolidated member's records (as one set) against all the chunks'. A member that
  cannot be decoded is a finding, not a failure of the check.
- **A layer as it arrives** (protocol v2's `LayerVerified`): `LiveSource::verify_layer` checks one visible layer's members (their SHA-256 and leaves) against its record. **implemented**
- The SHA-256 of every member costs about 7 s over an 8 GB build (p99 2 ms a member), inside the writer's layer end. **measured**

---

## 10. Crash and recovery

- A file with no end records was **interrupted or is still being written**; the library does not distinguish them (as before).
- **Recovery** (`recover`, by the writer when it restarts, or by a tool): walk the members; keep everything up to the **last complete layer record or attachment record** (or, before the
  first layer, the members of the start), so no image whose record was written is lost; a sensor chunk of the layer in progress that lies before a kept attachment record stays in the
  file and no record lists it (its records were part of the layer that is lost); cut what follows (a member of the layer in progress, or a torn member); then write the consolidated sensor member (section 5), `index.parquet`, a manifest (not final) and the
  central directory, with **no `end.json`**, so the file reads as a build that did not end. **If a whole `end.json` follows the last layer record**, the finish was interrupted after it: recovery keeps
  it and the chunks before it, and writes the rest again, so the build still reads as ended. What a crash loses is at most
  the layer in progress and its sensor records. **measured**: 30 random kills of the writer (0.1 to 14.6 s in, 2 to 248 layers) each recovered exactly the layers whose record had been flushed, and
  every recovered file equalled what the writer was given; recovery took 15 ms to 2.6 s.
- The central service recovers its copy the same way and asks the producer for the members after its last complete layer; the producer resends them from its local file, byte for byte.

---

## 11. Removing images

A **derived** file without images (for transport) is made by copying every member except `images/` into a new archive. Its manifest records `images/` as **skipped**, with the reason and the original
file's content root, so the derived file says what it is and can still be verified for everything it holds. **proposed**

---

## 12. Open items

**Phase 1 measurements: done** (2026-12-04; [`tooling/member-bench`](../../tooling/member-bench/README.md), section "Phase 1"). They settled: page statistics on and page checksums replaced by
column-chunk CRCs (section 4); the sensor chunk limits, text values and the consolidated member (section 5); fsync at every layer end (section 7); whole column chunk reads, sensor query routing and
concurrent readers (section 8); recovery (section 10). The Linux re-run is in the same README.

**Settled by the implementation (Phase 2):** the JSON members (`build.json`, `lbl-header.json`, the layer and attachment records, `end.json`) are the serde types of the adapter's
`layout.rs`; the writer's Parquet settings are pinned in the library (`members::Options`, `pq.rs`); `Sensor_Layout` and F29's swappable writer strategy are gone (the chunks and the
consolidated member are the only layout); the consolidated member is merged with one spill file per sensor, holding one sensor's records at a time.

**Open:**

- **A version-neutral writer surface (IP-08).** Reading and following already go through the registry and the facade (`build_log::open`, `build_log::follow`), so a caller never names a version. Writing does not: V18 is registered `without_writer`, and a caller reaches `adapters::v18::write::BuildWriter` (and `container::append_members`) by name. The writer needs the same shape as the reader: version-neutral input types in the model (the build's description, laser blocks, sensor records, attachments), a facade call that creates a writer for a version through the registry, and a writer trait that V18 implements, so that a writer or its internals can change without a caller noticing. To be done before clearbox-tauri moves to the members writer, in its own pull request.
- **Disk bandwidth on the production hardware.** With images the writer has 22 to 27× headroom on a Windows NVMe (section 7); measure the same on the Linux disk the machine will use, with the file on its real path.
- **Removing images** (section 11) is a copy of every other member into a new archive; the library has no call for it yet.
- **Sample ranges by page.** A sample range reads and checks its whole column chunks and then slices them; reading only its pages through the offset index (section 8) is to come.
- **Filtering whole layers by `on_rows` and `bbox`.** The writer records them; no reader call uses them yet.
- **A column cache** for the members reader (the HDF5 reader had one).
**Superseded (2026-12-07):** in `v18.md`, the HDF5 file (section 3), the delta coding (5.4, F33 as a file feature), `Ts_Index` and `Layer_Index` (8), the working file and seal (2, 10); in
`archive.md`, container version 1 for V18 builds; decisions F30 to F33 (HDF5 filters, chunk cache, flush) as V18 file rules; F16's spool (the local file's immutable members are the resend source).
