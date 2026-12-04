# member-bench: V18 (one HDF5) against per-layer members (Parquet, native chunks)

A benchmark, not part of the library. It answers one question for the live-data design: if each completed layer becomes an
immutable member of a stored ZIP (so it can be read while the build goes on), what does that cost against V18 as it is, one
HDF5 file inside the `.lbl`, in size, write speed and read speed? Laser data only; OPC UA is phase 2.

It is its own Cargo workspace, so its dependencies (Parquet, Arrow, zstd) never reach the library's dependency graph, MSRV,
architecture guards or CI. It reuses `layout_bench`'s generator, real-data loader, delta codec and V18 laser writer through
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
written once, at the end. A consolidated index member (`build/index.bin`) holds every member's offset and metadata (Parquet's
footer, or the native chunk table), so a reader can go straight to the data.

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
- **Live:** `write --realtime --sidecar` paces the layers in real time while `live` (another process) reads each member from the
  growing file as soon as it is announced, and records the time from the end of the layer to the decoded data.
- **Machine:** the Windows development machine, local SSD, warm file cache (Windows cannot drop it without admin rights).

```text
cargo build --release
.\run.ps1 -Src C:\path\Story7.5.1.1.h5 -Out C:\temp\mbench\run3000 -Layers 3000 -Repeats 3 -Formats h5,h5enc,pq,pq-zstd9,native
python summarize.py C:\temp\mbench\run3000\results.jsonl
```

## Results (2026-12-03)

The raw lines are in [`results/`](results).

**Write, 3,000 layers (median of 3)**

| Format | Stored | Ratio | Write MB/s (raw) | Headroom (4 lasers at 100 kHz) | Layer end p50 / p99 / max | End of build |
|---|---|---|---|---|---|---|
| `h5` | 14.26 GB | 5.52× | 166 | 14.3× | 17.8 / 26.8 / 46.9 ms | 6.7 s (seal) |
| `h5enc` | 8.47 GB | 9.31× | 183 | 15.8× | 15.4 / 23.0 / 31.9 ms | 1.8 s (seal) |
| **`pq`** | **7.94 GB** | **9.93×** | **456** | **39.3×** | **3.3 / 7.6 / 36.9 ms** | 0.02 s |
| `pq-zstd9` | 7.75 GB | 10.17× | 156 | 13.5× | 6.5 / 12.0 / 26.0 ms | 0.02 s |
| `native` | 7.85 GB | 10.04× | 299 | 25.7× | 3.3 / 6.7 / 38.2 ms | 0.06 s |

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

## Caveats

- One machine, Windows, warm cache, local SSD; the target is Linux (libhdf5 1.10.8 in the container). Re-run there before a
  decision is final, as the earlier V18 benchmarks were.
- 41 real layers of one 2-laser build, tiled to 4 lasers and 3,000 layers. Real 4-laser builds may compress differently.
- Integrity on read: V18 checks Fletcher-32 per chunk and the native format a CRC-32 per chunk; the Parquet reader here checks
  nothing per page (the member's ZIP CRC-32 is written but not checked on read). Parquet has optional page checksums; turning
  them on costs some of its read speed.
- Deflate is C zlib inside libhdf5 and zlib-rs for the native format and Parquet's gzip; zstd is the C library.
- The consolidated index here decodes every member's footer when it opens (122 ms and 146 MB for 12,000 members). A real
  index would decode a member's metadata on first use.
- Write peak memory (about 1.3 GB for every format) is the benchmark holding the source layers in memory, not the writers.
- Parquet 60 needs Rust 1.88; the library's floor is 1.85.1.
- Not measured: OPC UA as a build-wide Parquet stream (phase 2), crash recovery of a member archive, images.
