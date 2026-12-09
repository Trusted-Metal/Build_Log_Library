# member-bench: V18 (one HDF5) against per-layer members (Parquet, native chunks)

A benchmark, not part of the library. It answers one question for the live-data design: if each completed layer becomes an
immutable member of a stored ZIP (so it can be read while the build goes on), what does that cost against V18 as it is, one
HDF5 file inside the `.lbl`, in size, write speed and read speed? The first pass (2026-12-03, below) measured laser data only.
[Phase 1](#phase-1-2026-12-04) adds OPC UA records, the archive as the draft spec
([`v18-members.md`](../../docs/layouts/v18-members.md)) lays it out, crash recovery, live readers and Linux.

It is its own Cargo workspace, so its dependencies (Parquet, Arrow, zstd) never reach the library's dependency graph, MSRV,
architecture guards or CI. It reuses `layout_bench`'s generator (copied into `src/layout_bench/` when the example was removed from the library in Phase 2f, and the library pinned to the commit before that, `e6e3ab4`), real-data loader, delta codec and V18 laser writer through
`#[path]` modules, so the V18 side is the same code the earlier benchmarks measured.

## What is compared

| Name | What it is |
|---|---|
| `h5` | V18 as it is: the library's working file, `layout_bench`'s laser writer (10,000-sample chunks, shuffle + deflate 3 on coordinates, deflate 3 on power and state, Fletcher-32), sealed with the library's `seal`. |
| `h5enc` | The same with our delta coding on the six coordinate channels (F33). |
| `pq` | One Parquet file per layer per laser, appended to a stored ZIP64 as the layer ends. Parquet's own encodings: `DELTA_BINARY_PACKED` for coordinates, plain for power, dictionary for state; zstd 3; one row group per member, pages of 10,000 rows. |
| `pq-zstd9` | The same with zstd 9. |
| `native` | One member per layer per laser in a format of our own: our delta coding, a 4-byte shuffle and zlib deflate 3 per 10,000-sample chunk (the bytes HDF5's filters compress), a chunk table and a CRC-32 per chunk. |

Every format is fed the same real layers in 500-sample batches through one timed loop, and writes whole 10,000-sample chunks
as they fill. Member formats close each laser's member when its layer ends and append it; the archive's central directory is
written once, at the end. A consolidated index member (`build/index.bin` in the first pass; `build/index.parquet` from phase
1) holds every member's offset and metadata (Parquet's footer, or the native chunk table), so a reader can go straight to the
data.

## Method

- **Data:** real laser layers from `Story7.5.1.1.h5` (V17, 894 layers, 2 lasers): 41 layers spread across the build, 0.4 to
  5.8 s each (40,012 to 579,943 samples), tiled to 4 lasers at 100 kHz by `layout_bench`'s `real.rs`. 3,000 layers is
  78.8 GB of raw samples, 1.9 hours of laser time.
- **Write:** the time spent in the writer's calls (begin layer, each batch, end layer), as `layout_bench` measures it.
  Headroom is laser time over that time. Three repeats; they agree within about 1%.
- **Read:** R5 (one layer, every laser and channel), R6 (one channel of one laser in one layer), R7 (one channel across the
  build) and a point-cloud scan (X, Y and Z of every laser across the build). R5 and R6 are the best of 3, R7 and the scan one
  pass. Member formats are read without and with the consolidated index.
- **Correctness:** every query returns a checksum, and they agree across all formats; `verify` compares every value of every
  channel, layer and laser of each format with the V18 file: equal, 21,736,859,328 values at 3,000 layers.
- **Live:** `write --realtime` paces the layers in real time while `live` (another process) reads each layer from the growing
  file as soon as it is complete, and records the time from the end of the layer to the decoded data. (The first pass learned
  of new members from a sidecar file the writer kept; from phase 1 the reader walks the archive itself to its layer records.)
- **Machine:** the Windows development machine, local SSD, warm file cache (Windows cannot drop it without admin rights).

```text
cargo build --release
.\run.ps1 -Src C:\path\Story7.5.1.1.h5 -Out C:\temp\mbench\run3000 -Layers 3000 -Repeats 3 -Formats h5,h5enc,pq,pq-zstd9,native
python summarize.py C:\temp\mbench\run3000\results.jsonl
```

(From phase 1, `write` also feeds 35 OPC UA sensors by default; pass `--sensors 0` to repeat the first pass exactly.)

## Results (2026-12-03)

The raw lines are in [`results/`](results).

**Write, 3,000 layers (median of 3)**

| Format | Stored | Ratio | Write MB/s (raw) | Headroom (4 lasers at 100 kHz) | Layer end p50 / p99 / max | End of build |
|---|---|---|---|---|---|---|
| `h5` | 14.26 GB | 5.52× | 166 | 14.3× | 17.8 / 26.8 / 52.6 ms | 6.7 s (seal) |
| `h5enc` | 8.47 GB | 9.31× | 183 | 15.8× | 15.4 / 23.0 / 34.1 ms | 2.0 s (seal) |
| **`pq`** | **7.94 GB** | **9.93×** | **456** | **39.3×** | **3.4 / 7.6 / 38.8 ms** | 0.02 s |
| `pq-zstd9` | 7.75 GB | 10.17× | 156 | 13.5× | 6.5 / 12.1 / 30.3 ms | 0.02 s |
| `native` | 7.85 GB | 10.04× | 299 | 25.7× | 3.3 / 6.7 / 38.2 ms | 0.05 s |

**Read, 3,000 layers (12,000 members)**

| Source | Open | R5 first / middle / last | R6 | R7 scan | Point-cloud scan | Reader peak memory |
|---|---|---|---|---|---|---|
| `h5` | 33.5 ms | 11.2 / 51.6 / 60.7 ms | 1.7 ms | 350 MB/s | 278 MB/s | 187 MB |
| `h5enc` | 5.9 ms | 10.8 / 60.2 / 53.7 ms | 2.0 ms | 375 MB/s | 389 MB/s | 201 MB |
| **`pq`** | 2.9 ms | 12.4 / 40.5 / 51.1 ms | 1.0 ms | **648 MB/s** | **663 MB/s** | **40 MB** |
| `pq` with index | 122 ms | 7.3 / 40.1 / 47.0 ms | 0.8 ms | 707 MB/s | 697 MB/s | 146 MB |
| `pq-zstd9` | 3.2 ms | 10.7 / 47.6 / 49.0 ms | 1.0 ms | 634 MB/s | 624 MB/s | 40 MB |
| `native` | 2.7 ms | 11.4 / 51.3 / 43.7 ms | 1.2 ms | 536 MB/s | 533 MB/s | 17 MB |
| `native` with index | 29.8 ms | 6.3 / 34.1 / 45.7 ms | 1.5 ms | 540 MB/s | 527 MB/s | 97 MB |

**Live, 150 layers in real time (600 members), a second process reading the growing file**

| Format | Member appended after layer end, p50 / p99 / max | Data decoded by the reader after layer end, p50 / p99 / max |
|---|---|---|
| `pq` | 3.8 / 12.5 / 15.9 ms | 31.8 / 105.9 / 128.1 ms |
| `native` | 4.2 / 12.2 / 14.7 ms | 30.2 / 105.4 / 160.0 ms |

V18 has no equivalent: its file cannot be read until it is sealed.

**Compression variants at 600 layers** (`results/2026-12-03_600_layers_variants.jsonl`): Parquet with our delta coding first
(`pqcodec`, byte-stream split + gzip 3) reached 10.00×, no better than Parquet's own delta encoding (`pq-gzip3`, 10.14×), and
slower to write and read. Our delta coding adds nothing on top of Parquet.

## Findings

1. **Parquet with its standard encodings beats V18 encoded on every measure**: 6% smaller (9.93× against 9.31×), 2.5× the
   write speed (39× headroom against 16×), a layer end 4.7× shorter, 1.7× the point-cloud scan speed, and a fifth of the
   reader's memory. zstd 9 buys a further 2% of size for a third of the write speed.
2. **The members are readable as the build goes on**, a few milliseconds after each layer ends, by another process reading the
   growing file; the decoded data is in hand about 30 ms (p50) and at most 160 ms after the layer ended. V18 offers nothing until
   the seal.
3. **Many members are not a read cost.** 12,000 members read at 648 to 707 MB/s across the whole build, faster than the one
   HDF5 file (278 to 389 MB/s). Each member's footer is a small read; the consolidated index removes even that.
4. **The end of the build is free** for members (the directory and index, 0.02 s); V18's seal reads the whole HDF5 data for its
   CRC (6.7 s at 14 GB; it grows with the build).
5. **Standard tools read the result**: the archive is a plain ZIP (Python's `zipfile` tests every CRC, Windows `tar` lists and
   extracts it), and an extracted member opens in pyarrow with plain coordinates. The native format needs our reader.
6. **Our own native format is not worth building**: it is within 1% of Parquet's size and slower to write and read.

## Phase 1 (2026-12-04)

Phase 1 of the plan in `v18-members.md` (section 12): the measurements that settle the draft spec's open items. The raw
lines are in [`results/2026-12-04_phase1_windows.jsonl`](results/2026-12-04_phase1_windows.jsonl) and
[`results/2026-12-04_phase1_linux.jsonl`](results/2026-12-04_phase1_linux.jsonl).

### What changed in the harness

- **The archive is the draft spec's**: `mimetype` first (at byte 38), `lbl-header.json`; per layer each laser's member, the
  sensor chunks closed since the last layer, and the layer record (`build/layers/layer_LLLLL.json`: each member's offset,
  size, SHA-256 and column-chunk CRC-32s, the chunks' statistics, when the layer ended); at the end `build/end.json`,
  `build/index.parquet` (one row per member, with its footer) and the manifest.
- **OPC UA**: 35 sensors at 0.1 to 10 Hz (`layout_bench`'s generator, 0.2% out of order), arriving through the laser time and
  a 30 s recoat per layer (`--recoat-s 30`): 9,975,335 records over 3,000 layers. V18 gets them through `layout_bench`'s
  build-wide layout (`Source_Ts`, `Value` float64, `Layer`, `Ts_Index`, `Layer_Index`, sorted at the end). Members get
  sensor chunks (section 5 of the spec): closed at each layer end or at 65,536 records or 10 s, sorted by sensor, time and
  arrival, `Value` as text.
- **Checksums**: Parquet's Rust writer cannot write page checksums (`parquet` 60 always writes none), so the writer records a
  CRC-32 of each column chunk in the layer record and the index. A reader with `--verify-crc` reads each column chunk it
  needs whole, checks it, and decodes from memory. `--prefetch` does the same without the check.
- **Consolidated sensors** (`--consolidate-sensors`): at the end, one more member, `build/sensors/by_sensor.parquet`, holds
  every record sorted by sensor and time, in row groups of at most 16,384 rows that never span two sensors. A query naming a
  sensor reads it (skipping row groups by their statistics); a time window or a layer label reads the chunks (skipping them
  by the statistics in the index).
- **New commands**: `recover` (cuts an interrupted archive back to its last layer record and finishes it with no `end.json`)
  and `check-source` (every layer and sensor record of a file equals what the writer was given, regenerated independently).
  `live` walks the growing archive's local headers to its layer records; there is no sidecar.
- `phase1.ps1` runs the stages on Windows; `run_linux.ps1` runs `phase1.sh` in Debian bookworm with libhdf5 1.10.8;
  `inspect_archives.py` measures HDF5's sensor storage (h5py) and reads members with pyarrow; `summarize_phase1.py` makes
  the tables.

```text
cargo build --release
.\phase1.ps1 -Src C:\path\Story7.5.1.1.h5 -Out C:\bench\phase1 -Stage main            # 3,000 layers: sizes, reads, verify
.\phase1.ps1 -Src ... -Out ... -Stage consolidated                                    # the same with the consolidated sensors
.\phase1.ps1 -Src ... -Out ... -Stage interleaved -Layers 600                         # timing, 3 alternating rounds
.\phase1.ps1 -Src ... -Out ... -Stage fsync ; .\phase1.ps1 ... -Stage kill ; .\phase1.ps1 ... -Stage readers
.\run_linux.ps1 -Real C:\path\Story7.5.1.1.h5 -Results C:\bench\phase1_linux
python summarize_phase1.py C:\bench\phase1\results.jsonl
```

**The machine throttled** during the 3,000-layer pass (the processor ran at about 90% of its nominal speed, without boost, for
most of it, and at full speed for part of one write), so that pass is used for sizes, correctness and behaviour at scale, not
for timing. Timing comparisons come from the **interleaved** stage: 600 layers, each variant written and read in turn, three
rounds, with the processor's performance recorded for every run (100 to 123% in the runs compared below).

### Results

**Write, 600 layers, interleaved (median of 3 rounds)**

| Variant | Stored | Headroom (rounds) | Layer end p99 |
|---|---|---|---|
| `h5enc` (V18 encoded, build-wide sensors) | 1.69 GB | 15.4× (15.4, 15.4, 15.5) | 21.5 ms |
| **`pq`, consolidated sensors** | **1.61 GB** | **36.5× (36.5, 36.6, 36.4)** | **11.2 ms** |
| `pq`, consolidated, page statistics, float64 sensor values | 1.61 GB | 37.4× in the round at full speed (11.2 and 21.9 in throttled rounds) | |

**Read, 600 layers, interleaved (best ms of 3, or MB/s for a scan; median of 3 rounds)**

| Query | `h5enc` | `pq` page by page | `pq` whole column chunks | **`pq` column chunks + CRC-32** |
|---|---|---|---|---|
| R5 one layer, everything (middle) | 38.5 | 32.1 | 17.3 | **16.2** |
| R6 one channel, one layer | 2.8 | 1.5 | 0.7 | **0.7** |
| R6r 10,000 samples of one channel | 0.2 | 0.1 | 0.1 | **0.1** |
| R7 one channel, whole build | 366 MB/s | 612 MB/s | 1,309 MB/s | **1,347 MB/s** |
| Point cloud (X, Y, Z of every laser) | 389 MB/s | 597 MB/s | 1,361 MB/s | **1,316 MB/s** |
| R2 all sensors, 1 s window (middle) | 11.4 | 0.2 | 0.2 | **0.3** |
| R2 all sensors, 1 min window | 13.3 | 2.0 | 2.0 | **2.1** |
| R2 all sensors, 1 h window | 132.8 | 147.4 | 150.3 | **155.9** |
| R4 one sensor, whole build (0.1 Hz / 10 Hz) | 0.7 / 57.6 | 0.6 / 28.7 | 0.6 / 30.6 | **0.6 / 31.6** |
| R8 the records labelled with one layer | 15.0 | 1.0 | 1.2 | **1.3** |
| Reader peak memory | 180 MB | 169 MB | 159 MB | **170 MB** |

(The sensor rows of the last column were not CRC-checked, and the live readers below did not check sensor chunks; see [Review corrections](#review-corrections-and-a-re-run-2026-12-08), which re-ran them checked.)

**3,000 layers, 9,975,335 sensor records: what is stored**

| | `h5enc` | `pq` (spec) | `pq` + page statistics, float64 values | `pq` + consolidated sensors |
|---|---|---|---|---|
| File | 8.54 GB | 8.06 GB | 8.08 GB | 8.13 GB |
| Laser data | (one HDF5) | 7.92 GB in 12,000 members | 7.95 GB | 7.92 GB |
| Sensor records | 75.6 MB | 92.9 MB in 12,000 chunks | 84.1 MB | 92.9 MB + 66.2 MB consolidated |
| Layer records | | 13.4 MB | 13.4 MB | 13.4 MB |
| Index (with every footer) | | 36.8 MB | 37.3 MB | 37.2 MB |
| End of the build | 9.4 s (close 4.8, of which 4.3 sorting sensors; seal 4.6) | 0.5 s | 0.2 s | 9.3 s (9.0 building the consolidated member) |

**3,000 layers: sensor queries** (`h5enc` read at reduced speed, the members at full speed; the interleaved table above is the
fair comparison, and agrees)

| Query | `h5enc` | `pq` without the consolidated member | `pq` with it |
|---|---|---|---|
| Open | 169 ms | 121 ms | 71 ms |
| R2 1 s / 1 min / 1 h | 13.3 / 15.5 / 133 ms | 1.0 / 9.2 / 501 ms | 0.2 / 2.2 / 162 ms |
| R4 one sensor, whole build (0.1 Hz / 10 Hz) | 2.9 / 331 ms | **7,576 / 7,568 ms** (every chunk) | 1.6 / 178 ms |
| R8 one layer's records | 17.5 ms | 3.5 ms | 1.2 ms |
| Reader peak memory | 474 MB | (1.9 GB: the harness listed sensor names by reading every record; fixed) | 263 MB |

Without the index a reader has no chunk statistics, and every sensor query reads all 12,000 chunks (2.7 to 19 s).

**Correctness**

- `verify`: the V18 file and the members hold the same 21,736,859,328 laser values and 9,975,335 sensor records, read with
  every CRC-32 checked. `check-source`: both member variants equal what the writer was given, sample for sample and record for
  record. The consolidated member's records equal the chunks'.
- A second implementation reads the result: Python's `zipfile` lists the archive, `mimetype` is at byte 38, and pyarrow reads
  the laser members, the sensor chunks, the consolidated member and the index.

**Crash and recovery: 30 random kills** (Windows, `Stop-Process -Force`, 0.1 to 14.6 s into the write, 2 to 248 layers, 10 of
them with `--fsync`)

- 30 of 30 recovered, and every recovered file equals the source (CRC-32s checked).
- Every recovery kept **exactly** the layers whose record the writer had flushed: nothing more was lost than the layer in
  progress. Recovery took 15 ms to 2.6 s (files up to 0.66 GB; it reads the local headers, the layer records and the members'
  footers for the index) and cut at most 0.5 MB.

**fsync at every layer end** (600 layers, two runs each)

| | Headroom | Layer flush p50 / p99 / max |
|---|---|---|
| no fsync | 37.4×, 35.9× | 0 ms |
| fsync | 34.3×, 35.4× | 1.5–3.1 / 4.0–6.3 / 8.9–12.6 ms |

**Live readers** (a real-time writer, 40 layers, each reader reads every layer as its record appears, with CRC-32 checks)

| Readers | Writer's worst lag behind real time | Writer headroom | Record seen after layer end, p50 / p99 | Data decoded after layer end, p50 / p99 (worst reader) |
|---|---|---|---|---|
| 0 | 43 ms | 9.2× | | |
| 1 | 47 ms | 8.6× | 20 / 37 ms | 95 / 236 ms |
| 4 | 37 ms | 8.5× | 21 / 47 ms | 123 / 292 ms |
| 16 | 53 ms | 7.3× | 25 / 47 ms | 259 / 662 ms |

(The machine was throttled for this stage; the headroom here is not comparable with the interleaved table.)

**Linux** (Debian bookworm, libhdf5 1.10.8 as ClearBox Capture's container ships, ext4 on a Docker volume; 1,000 layers,
3,324,077 sensor records; absolute speeds are not comparable with the host's)

| | `h5enc` | `pq` (spec) | `pq` + consolidated sensors |
|---|---|---|---|
| Stored | 2.84 GB | 2.68 GB | 2.70 GB |
| Write headroom | 16.6× | 37.2× | 40.8× |
| Layer end p50 / p99 | 14.5 / 19.4 ms | 5.3 / 13.5 ms | 4.5 / 11.6 ms |
| End of the build | 1.4 s (close and seal) | 0.03 s | 1.1 s |
| R7 / point cloud: page by page | 399 / 398 MB/s | 1,561 / 1,722 MB/s | 2,158 / 1,908 MB/s |
| R7 / point cloud: whole column chunks | | | 2,697 / 2,444 MB/s |
| R7 / point cloud: whole column chunks + CRC-32 | | 2,564 / 2,438 MB/s | **2,735 / 2,667 MB/s** |
| R5 one layer, everything (middle) | 42.0 ms | 13.2 ms | 8.6–11.5 ms |
| R2 all sensors, 1 s / 1 min / 1 h | 10–12 / 14–16 / 83–98 ms | 0.0–0.1 / 0.6–1.0 / 54–67 ms | 0.0–0.2 / 0.6–1.9 / 51–65 ms |
| R4 one sensor, whole build (0.1 Hz / 10 Hz) | 1.1 / 67 ms | 258 / 318 ms (every chunk) | **0.4 / 27–31 ms** |
| R8 one layer's records | 14–15 ms | 0.5–0.6 ms | 0.5–0.7 ms |
| Reader peak memory | 217 MB | 181–203 MB | 212 MB |

- `verify`: V18 and the members hold the same 7,215,213,728 values and 3,324,077 records; the consolidated member equals the
  chunks; `check-source` equal.
- **20 kills** (`SIGKILL`, 0.7 to 14.5 s in, up to 249 layers, 6 with `--fsync`): 20 of 20 recovered exactly the flushed layers
  and equal to the source; recovery 2 to 20 ms.
- **Live readers**: the writer's worst lag 14 to 18 ms with 0, 1, 4 or 16 readers; the worst of 16 readers saw each layer
  record 17 ms (p50; 38 ms p99) after the layer ended and had its data, checked, at 63 ms (p50; 182 ms p99).

Every finding below holds on Linux, most by a wider margin: the members write at 2.2 to 2.5× V18's headroom and scan at 6.9×
its speed with every column chunk checked; every sensor query is faster once the sensors are consolidated, the 1 h window
included.

### Findings

1. **The members still win on laser data with OPC UA in the file**: 5% smaller (1.61 against 1.69 GB), 2.4× the write
   headroom (36.5× against 15.4×), half the layer-end time.
2. **Read each column chunk whole, and check it.** Parquet's reader fetches page by page; reading the needed column chunks in
   one request each doubles the scan speed (612 → 1,309 MB/s; 366 for V18) and halves R5. The CRC-32 over bytes already in
   memory costs nothing measurable. So the spec's checksum is a **CRC-32 per column chunk**, recorded by the writer in the
   layer record and the index, and the library reads column chunks whole and always checks them. (Parquet page checksums are
   not an option: the Rust writer cannot write them.) A range read (R6r) still reads only its pages, unchecked; with CRCs it
   must read its whole column chunk.
3. **Page statistics cost nothing measurable** (0.4% of size, no write or read cost), but none of these queries use them; they
   would let a reader skip pages by value (power, state, a region). Cheap enough to keep on.
4. **Sensor chunks are right for live, wrong for one sensor over the build.** Chunks with statistics in the index answer time
   windows and layer labels faster than V18 (R2 1 s: 0.2 against 9–12 ms; R8: 1 against 13–15 ms), but one sensor over the
   whole build has to read every chunk (7.6 s at 3,000 layers, against 3 to 331 ms). The **consolidated member** written at the
   end fixes that (1.6 / 178 ms, faster than V18's 2.9 / 331 ms) for 66 MB (0.8% of the file) and 9 s at the end of the build,
   which is the price V18 already paid sorting its sensors (4.3 s) and sealing (4.6 s). The 1 h window over all sensors stays
   about V18's speed (138 to 162 against 121 to 141 ms).
5. **Text values cost 10% of sensor storage** against float64 (92.9 against 84.1 MB of chunks); the harness turns every value
   into text when it reads, so it cannot show a read difference. The spec keeps text, as OPC UA values need not be numbers.
6. **The index must carry the chunk statistics.** Without it every sensor query reads every chunk.
7. **A crash loses at most the layer in progress**, confirmed by 30 random kills, each recovered exactly to the last flushed
   layer record. A kill cannot test a power cut: what the OS was handed survives a kill. An fsync at every layer end, which a
   power cut needs, costs 2 to 3 ms (p50) per layer and about 5% of a 36× headroom: **fsync at every layer end**.
8. **Readers do not slow the writer down enough to matter**: with 16 live readers the writer still kept real time (worst lag
   53 ms) and each reader had a layer's data, checked, 0.26 s (p50) after the layer ended.

## Review corrections and a re-run (2026-12-08)

A review of the pull request found six faults in this harness. All six are fixed; this section says what each changed in the recorded results.

| Fault | What it meant | Fixed |
|---|---|---|
| `--verify-crc` did not check sensor data. Sensor chunks and the consolidated sensor member were read without their recorded CRC-32s (the writer had recorded them), in `read`, `verify`, `check-source` and the live reader. | **The sensor rows of the "column chunks + CRC-32" column of the Phase 1 read tables, and the live readers' sensor reads, were not checked.** Laser data always was. | Sensor chunks and the consolidated member are read whole and checked as laser members are (only the row groups a query reads are checked in the consolidated member). A corrupted byte in a chunk or in the consolidated member is now refused, naming the column. |
| `--verify-crc` on a finished file opened without `--index` silently skipped the check (that path has no CRCs). | No recorded run is affected: every `--verify-crc` run passes `--index`. | It is an error now. |
| A malformed CRC list in the index was read as an empty list, which disabled the check. | None recorded. | The JSON error propagates. |
| A range read of `pqcodec` (our delta coding in Parquet) started its decoding at the range, not at the restart point before it. | None recorded: `pqcodec` appears only in the first-pass size comparison, and R6r was not run on it. | The read starts at the restart point and drops the values before the range; R6r on `pqcodec` and `pq` give the same checksum at an offset inside a restart. |
| `run.ps1` and `phase1.ps1` passed paths with spaces to `Start-Process` unquoted. | None recorded (no input or output path had a space). | Each argument is quoted. |
| `run_linux.ps1` put the source file name in the bash command unquoted. | Same. | The name is one quoted shell word. |

**The re-run.** `phase1.ps1 -Stage interleaved -Layers 600` and `-Stage readers`, with the corrected harness, on Windows (results: [`2026-12-08_sensor_crc_windows.jsonl`](results/2026-12-08_sensor_crc_windows.jsonl)). The original input, `Story7.5.1.1.h5`, was not available, so the source is `Story 9.1.12_UpdatedSmoothingTest.h5` (V17, 890 layers, 2 lasers, about 4 s a layer, a file name with spaces). **Its absolute figures are not comparable with the tables above**; compare within the run. The machine ran at 80 to 96% of its nominal speed.

Sensor queries, 600 layers, best of 3 (ms, median of 3 rounds; `pq` is the spec's members with the consolidated sensor member):

| Query | `h5enc` | `pq` page by page | `pq` whole column chunks | **`pq` column chunks + CRC-32 (sensors now checked)** |
|---|---|---|---|---|
| R2 all sensors, 1 s window | 12.2 / 17.0 / 8.6 | 0.2 | 0.2 | **0.1** |
| R2 all sensors, 1 min window | 13.3 / 12.4 / 10.2 | 2.3 / 2.7 / 2.2 | 2.1 / 2.6 / 2.3 | **0.9 / 1.1 / 1.1** |
| R2 all sensors, 1 h window | 132.5 / 125.8 / 122.5 | 147.2 / 154.0 / 149.3 | 157.6 / 158.3 / 156.3 | **89.1 / 83.2 / 88.4** |
| R4 one sensor, whole build (0.1 Hz / 10 Hz) | 0.6 / 64.7 | 0.6 / 38.8 | 0.7 / 35.7 | **0.4 / 32.5** |
| R8 the records of one layer | 19.8 / 15.3 / 13.7 | 1.2 | 1.5 / 1.4 / 1.4 | **0.6 / 0.7 / 0.6** |

(Where three values are given they are the start, middle and end of the build.)

- **Checking sensor data costs nothing measurable; it is faster.** A checked read fetches each column chunk in one request, and the page-by-page reader does not. (The "whole column chunks" column applies that to laser members only; its sensor reads are page by page, as before.) The 1 h window, the one query where V18 was ahead in the first Phase 1 table, is now the members' by about 30%.
- The checked reads return the same checksums as the unchecked ones on every laser and sensor query.
- Live readers, which now check sensor chunks too (writer in real time, 40 layers): the writer kept real time with 0, 1, 4 and 16 readers (worst lag 30 to 49 ms, headroom 15.6 to 17.7×), and the worst reader's data was decoded and checked 83, 81 and 153 ms (p50) after a layer ended with 1, 4 and 16 readers.
- The write headroom was 31.5× against 12.9× for V18 (CPU at 82 to 96%); the files were 3.48 and 3.61 GB.

The Phase 1 conclusions stand. The library's reader checks sensor chunks against the CRC-32s in the layer record and the index. A second review round found that it read a member with an *empty* CRC list unchecked, and that, without the index, it read the consolidated sensor member with no CRCs. Both are fixed: a missing CRC-32 is always an error, and without the index sensor reads come from the chunks.

**A third round (2026-12-08)** found five more, one in this harness and four in the library:

- **`summarize.py` printed the last repeat's layer-end latencies and end-of-build time under a "median of repeats" label.** It takes the median now. The first-pass table (3 repeats, 3,000 layers) had three figures off by a little; they are corrected above: `pq` layer end p50 3.4 ms (was 3.3) and max 38.8 (36.9), `h5enc` end of build 2.0 s (1.8) and layer-end max 34.1 (31.9), `h5` layer-end max 52.6 (46.9), `pq-zstd9` p99 12.1 (12.0) and max 30.3 (26.0), `native` end of build 0.05 s (0.06). No conclusion moves.
- The library's deep check compared the index with the layer records but never the footers the index keeps with the members' own, and a swapped pair of same-typed column names in a kept footer passed every check, since a CRC-32 is of bytes. It compares them now, and a read refuses a column chunk whose recorded CRC-32 is of another column's name.
- The library's reads checked for cancellation only after fetching every column chunk they needed, and decoded batches of 65,536 rows against a contract of 10,000. They check before each chunk and decode batches of 10,000. Reading is no slower: in the bandwidth run at its baseline load (1 KiB images), a consumer had each layer readable 66 and 74 ms (median) after the writer was handed it in two runs, against 71 before, which is the run-to-run spread.
- Sensor reads reported no progress, and laser reads one report at the end. Both report as they decode.

## Caveats

- One machine, Windows, warm cache, local SSD; the target is Linux (libhdf5 1.10.8 in the container). Re-run there before a
  decision is final, as the earlier V18 benchmarks were. (Phase 1 re-ran it there: the findings hold.)
- 41 real layers of one 2-laser build, tiled to 4 lasers and 3,000 layers. Real 4-laser builds may compress differently.
- Integrity on read: V18 checks Fletcher-32 per chunk and the native format a CRC-32 per chunk; the Parquet reader here checks
  nothing per page (the member's ZIP CRC-32 is written but not checked on read). Parquet has optional page checksums; turning
  them on costs some of its read speed. (Phase 1: the Rust writer cannot write page checksums; a CRC-32 per column chunk,
  checked on a whole-chunk read, replaces them at no cost.)
- Deflate is C zlib inside libhdf5 and zlib-rs for the native format and Parquet's gzip; zstd is the C library.
- The consolidated index here decodes every member's footer when it opens (122 ms and 146 MB for 12,000 members). A real
  index would decode a member's metadata on first use.
- Write peak memory (about 1.3 GB for every format) is the benchmark holding the source layers in memory, not the writers.
- Parquet 60 needs Rust 1.88; the library's floor is 1.85.1.
- Not measured in the first pass: OPC UA as a build-wide Parquet stream (phase 2), crash recovery of a member archive, images.
  Phase 1 measured OPC UA (as per-layer chunks and a consolidated member) and crash recovery; images are still not measured.
- Phase 1: the OPC UA records are generated (35 sensors, about 3,300 records a layer with a 30 s recoat), not real; the
  consolidated member is built in memory from every chunk (about 0.4 GB more peak memory at 10 million records), where a
  library would merge in bounded memory; recovery does not build it (an interrupted build has only its chunks).
