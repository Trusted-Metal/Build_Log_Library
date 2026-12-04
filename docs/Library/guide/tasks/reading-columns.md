# Reading columns

This page shows how to read the samples of a channel: the request, the range and the precision you can ask for, the typed result, and how to cancel a read, follow its progress and let the source cache what it decoded.

## The idea

Samples are bulk data, and the only way to them is a **column request**. A request names one column of one stream: a layer, a laser (or none for a build-level channel), a channel, a range and a precision. The source answers with a typed, immutable, shared buffer.

- **A read is synchronous and can be stopped.** You pass a `ReadContext` with a cancel token, an optional progress sink and a cache budget.
- **The result is typed by what is stored.** You get the stored type unless you ask for `F32` or `F64`.
- **Results are shared, not copied.** A `ColumnData` wraps a `Shared<T>`. A slice of it points into the same allocation, so one decoded column can serve several callers.
- **Discovery reads no samples.** Only `read` (and the selection methods built on it) touches sample data.

`read` belongs to the `ColumnSource` trait, which `BuildSource` extends, so you call it on the same source you get from `Opened::source()`.

## The flow of one read

```mermaid
sequenceDiagram
    participant C as Caller
    participant S as Source
    participant K as Block cache
    participant F as File
    C->>S: read(request, context)
    S->>S: check the token, find the dataset
    loop each block of the range
        S->>S: check the token
        S->>K: look up the block
        alt hit
            K-->>S: shared block
        else miss
            S->>F: decode the block
            S->>K: keep it if it fits the budget
        end
        S-->>C: progress(done, total)
    end
    S-->>C: ColumnData (typed, shared)
```

## The request

```rust
#[non_exhaustive] // build it with ColumnRequest::new, not a struct literal
pub struct ColumnRequest {
    pub layer: LayerId,
    pub laser: Option<LaserKey>,
    pub channel: ChannelKey,
    pub range: ColumnRange,
    pub precision: Precision,
}
```

Build it with `ColumnRequest::new(layer, laser, channel)`, which asks for the whole column as stored, then refine it with `with_range` and `with_precision`. `location()` gives the `Location` that an error about the request carries.

### `ColumnRange`

| Variant | Selects |
|---|---|
| `All` (default) | Every value. |
| `Indices(a..b)` | The values at sample indices `a` to `b - 1`. `a..a` is an empty column, not an error. |
| `Time { from, to }` | The values whose time lies in `from..=to` (both ends included), resolved through the laser's segment table. The gaps between segments have no values. |

A range past the stored count, or one that ends before it starts, is `InvalidIndex`, and the message says the stored count.

**Time ranges and files.** The V16, V17 and V18 files store no segment table, so a file-backed source answers a time range with `UnsupportedInVersion`. A time range works on a source that has a segment table, such as an `InMemorySource` given one (see [InMemorySource](#inmemorysource)).

### `Precision`

| Variant | Result |
|---|---|
| `Native` (default) | The values as stored. |
| `F32` | Every number converted to `f32`, rounded to the nearest where it cannot be exact. |
| `F64` | Every number converted to `f64`. |

A column that is already of the asked type is returned as it is, with no copy. A column that is not numbers (text, flags, segments) has no precision: asking for one is `InvalidIndex`. If you need the exact stored value, ask for `Native`.

## The result

### `ColumnData`

One variant per stored type: `I8`, `I16`, `I32`, `I64`, `U8`, `U16`, `U32`, `U64`, `F32`, `F64`, `Bool`, `Text` and `Segments`. Each holds a `Shared<T>`.

| Method | Purpose |
|---|---|
| `len()`, `is_empty()` | How many values. |
| `slice(range)` | The values in `range`, in the same allocation. `None` if outside. |
| `as_i32()`, `as_f32()`, `as_f64()`, `as_segments()` | The values as a slice if the column is that type, else `None`. |
| `with_precision(p)` | The column at another precision, with the rules above. |
| `into_f64_vec()` | The `f64` values as a `Vec` you own: taken back with no copy when nothing else holds the buffer, copied otherwise. `None` if the column is not `F64`. See [Take a buffer back without copying](#take-a-buffer-back-without-copying). |

A file-backed source types the result by the dataset, never by what the metadata says. It reads `int16`, `int32`, `uint64`, `float32`, `float64` and `uint8` datasets as `I16`, `I32`, `U64`, `F32`, `F64` and `U8`. A dataset of another type is `UnsupportedInVersion`, naming the type; one that is not one-dimensional is `Corrupt`. A channel whose dataset has a null dataspace reads as an empty column of its stored type.

**Delta-coded columns are decoded for you.** A V18 position channel may be stored in the delta + zigzag coding: `uint32` values that stand for `int32` positions. The dataset says so in its attributes, and the source decodes it as it reads: you get `I32` with the positions, and the cache keeps decoded blocks. A dataset that names a coding the library does not know is `UnsupportedInVersion`, never read as plain values. See [IO: the V18 adapter](../../reference/io-v18.md#the-delta--zigzag-coding).

The enum is `#[non_exhaustive]`, so a `match` on it needs a `_` arm.

### `Shared<T>`

An immutable run of values in a buffer that many readers share. It is cheap to clone and `Send + Sync` when `T` is.

| Method | Purpose |
|---|---|
| `Shared::new(vec)` | Wraps a vector (for your own sources and tests). The vector is kept as it is: nothing is copied. |
| `as_slice()`, `len()`, `is_empty()` | The values. |
| `slice(range)` | A sub-run in the same allocation; `None` if outside. |
| `holders()` | How many `Shared` values hold this allocation. |
| `try_into_vec()` | The values as a `Vec`, with no copy, when this is the only holder and covers the whole buffer; otherwise `Err` with the `Shared` unchanged. |

## The read context

`ReadContext::new()` (also its `Default`) never cancels, reports nowhere and **lets the source keep nothing**. Add what you need:

| Builder | Effect |
|---|---|
| `with_cancel(token)` | The read checks `token` and stops with `Cancelled` once it fires. |
| `with_progress(Arc<dyn ProgressSink>)` | The read reports `(done, total)` values as it goes. |
| `with_cache_budget(bytes)` | The source may keep up to `bytes` of decoded blocks after the read, for later reads. |

`cache_budget()` returns the budget; the public fields `cancel` and `progress` hold the other two.

### Cancel and progress

- `CancelToken::new()` makes a token that can be cancelled; its clones share one flag. Keep one, pass the other, and call `cancel()` from any thread. `CancelToken::never()` (also the default) cannot be cancelled.
- A `ProgressSink` is any `Fn(u64, u64) + Send + Sync`. It is called on the reading thread, so it must be quick.
- A long read checks the token **before** each block and reports progress **after** it. The in-memory source uses blocks of `CANCEL_CHECK_INTERVAL` (10,000) values; a file source uses the dataset's chunks. The last report equals the total.
- **A cancelled read returns `Cancelled` and no partial column.** `Cancelled` is a caller-class error and is retryable.

### The cache

A file-backed source keeps a cache of decoded blocks (one block is one chunk of the dataset), shared by everyone who reads from that source.

- **The budget bounds what is kept, not what is returned.** A read is served in full whatever the budget. With the default budget of `0`, nothing is kept.
- **A hit is served whatever the budget**, and a range inside one cached block is a slice of that block, with no copy.
- **Least recently used blocks go first.** A block larger than the budget is served and not kept.
- A conversion to `F32` or `F64` is made from the native block and is never kept.
- **A block is decoded once**, even when several threads need it at the same moment. Cancelling one reader never fails another.
- The budget is applied as each read finishes, so readers that share a source should share a budget.

`cache_stats()` returns `Some(CacheStats)` for a source with a cache and `None` for one without (such as `InMemorySource`). `CacheStats` has `hits`, `misses`, `evictions`, `bytes_held` and `budget` (the budget of the read that last changed the cache). Read it before and after a workload to see whether a budget helps.

## Steps

### Read a whole column

```rust
use build_log::{BuildSource, ChannelKind, ColumnRequest, Error, LayerId, ReadContext};

fn first_power(source: &dyn BuildSource, layer: LayerId) -> Result<(), Error> {
    let detail = source.layer_meta(layer)?;
    let Some(laser) = detail.lasers.first() else { return Ok(()) };
    let Some(power) = laser.channels.iter().find(|c| c.kind == ChannelKind::LaserPower) else {
        return Ok(());
    };

    let request = ColumnRequest::new(layer, Some(laser.key.clone()), power.key.clone());
    let column = source.read(&request, &ReadContext::new())?;
    println!("{} values", column.len());
    Ok(())
}
```

### Read a range as `f64`, with cancel, progress and a cache

```rust
use std::sync::Arc;
use build_log::{CancelToken, ColumnRange, Precision, ReadContext};

let token = CancelToken::new();
let context = ReadContext::new()
    .with_cancel(token.clone()) // keep `token` to cancel from another thread
    .with_progress(Arc::new(|done: u64, total: u64| eprintln!("{done}/{total}")))
    .with_cache_budget(64 << 20); // 64 MiB of decoded blocks may stay

let request = request
    .with_range(ColumnRange::Indices(10_000..20_000))
    .with_precision(Precision::F64);
let column = source.read(&request, &context)?;
let values: &[f64] = column.as_f64().expect("asked for F64");
```

### Read in parallel

A source is `Send + Sync` and is used through a shared reference. Put it in an `Arc` and read from as many threads as you like. Results do not depend on the number of threads.

```rust
use std::sync::Arc;
use build_log::BuildSource;

let source: Arc<dyn BuildSource> = Arc::from(opened.into_source());
let handles: Vec<_> = requests.into_iter().map(|request| {
    let source = Arc::clone(&source);
    std::thread::spawn(move || source.read(&request, &build_log::ReadContext::new()))
}).collect();
```

### Take a buffer back without copying

A column that a read has just made is usually the read's own buffer. If you want to change the values in place (convert units, apply a correction), take that buffer back instead of copying it:

```rust
pub fn try_into_vec(self) -> Result<Vec<T>, Shared<T>>   // on Shared<T>
pub fn into_f64_vec(self) -> Option<Vec<f64>>             // on ColumnData
```

| Call | Gives |
|---|---|
| `Shared::try_into_vec` | `Ok(vec)`, the same allocation, when this `Shared` is the only holder **and** covers the whole buffer. `Err(shared)`, unchanged, when anything else holds the buffer (a clone, the cache) or when it is a slice of a larger one. Copy from `Err` with `as_slice().to_vec()`. |
| `ColumnData::into_f64_vec` | For an `F64` column, its own buffer when it can be taken, and a copy when it cannot. `None` for any other variant. |

```rust
use build_log::{ColumnRequest, Precision, ReadContext};

let request = request.with_precision(Precision::F64);
let column = source.read(&request, &ReadContext::new())?;
let mut x: Vec<f64> = column.into_f64_vec().expect("asked for F64");
for v in &mut x {
    *v *= 0.001; // in place: no second buffer
}
```

- **A buffer something else holds is never changed.** The cache, a clone or a slice keeps its values; you get a copy instead. What you do to a buffer you took never reaches a later read, with or without a cache.
- **When is it taken without a copy?** When the read made a buffer of its own: blocks it decoded for itself and did not leave in the cache, a range across several blocks, or a conversion to `F32` or `F64`. A range that lies inside one cached block (kept by this read or an earlier one) is that block's buffer, shared with the cache, and is copied.
- `holders()` tells you how many `Shared` values hold the buffer, if you want to know in advance.

[`column_take_back.rs`](../../../../rust/build-log/tests/column_take_back.rs) shows this through a real file, with and without a cache.

## Time axes and segments

Each laser in each layer has a `TimeAxis` (`LaserLayerMeta::time_axis`). It says exactly as much as the file does, and nothing is derived:

| Field | Meaning |
|---|---|
| `accuracy` | `Measured` (segment or sample times from the capture clock), `Nominal` (a declared sample period), or `Unknown` (only a window and a count, or nothing). |
| `start_meaning` | `RecordingBegan`, `FirstStoredSample` or `Unknown`. |
| `window` | `Option<TimeWindow>`: the span the stream was recorded, `start` and `end`, as written. |
| `stored_samples` | How many samples the stream stores. |
| `period` | The sample period as written (a `Quantity`; its unit only if the file states one). |
| `summary` | `TimeAxisSummary`: `segment_count`, `first_start`, `last_end`, `covered_samples`. |
| `segment_table` | The `ChannelKey` of the column that holds the segment table, if there is one. |

A time is a `TimeValue`: the integer exactly as the file wrote it (`value: i64`), its `unit` and `unit_source`. No file records the unit of a layer time or a laser time, so that unit is unknown, and nothing converts it. `is_comparable_to` says whether two times can be compared as numbers.

**V18 timing is nominal.** A V18 laser has a `period` from the build's `Sample_Period` (seconds) and a `window` whose `start` and `end` are the times of its first and last stored sample (microseconds UTC on the capture computer's clock, read as written with no unit). Every sample between them is stored, so sample `i` is at `start + i × period`, and `accuracy` is `Nominal`. That is a rule you apply, not a per-sample timestamp and not a segment table: the file has no `segment_table`, and a column read with `ColumnRange::Time` is still `UnsupportedInVersion`. Use `Indices` with the index you compute. A laser with no stored samples in a layer has no window. See [IO: the V18 adapter](../../reference/io-v18.md#module-lasers).

A `Segment` is a run of consecutive stored samples: `first_sample`, `samples`, and the times `start` and `end` of its first and last sample, inclusive. Inside a segment the samples are evenly spaced; between segments there is a gap. A segment table is a column (`ColumnData::Segments`), read like any other. Once read:

- `check_segments(&segments)` reports **every** violation: an empty segment, one that ends before it starts or mixes units, and two that overlap.
- `index_range(&segments, &from, &to)` gives the sample indices inside a time range, or `None` when the range lies wholly in a gap, before the first segment or after the last.

## InMemorySource

`InMemorySource` serves columns that are already in memory. It copies in blocks and checks the token and reports progress exactly as a file source does, so it is the reference that file sources are tested against, and the natural source for tests and for data that does not come from a file.

| Method | Adds |
|---|---|
| `new()` | An empty source. |
| `set_build(meta)` | The `BuildMeta` that discovery reports. |
| `insert(layer, laser, channel, data)` | A column. |
| `set_segment_table(layer, laser, channel)` | Which column holds a laser's segment table, so that time ranges resolve. |
| `insert_events`, `insert_image`, `insert_grid` | Event columns, a whole frame, a grid (see [Events, images and grids](events-images-grids.md)). |

Every addition bumps its `revision()`; a read does not.

```rust
use build_log::{ChannelKey, ColumnData, InMemorySource, LaserKey, LayerId, Shared};

let mut source = InMemorySource::new();
source.insert(
    LayerId(1),
    Some(LaserKey::new("1", 1)),
    ChannelKey::new(["power"]),
    ColumnData::F32(Shared::new(vec![0.0, 1.5, 3.0])),
);
```

## Errors

Every error of a read carries the layer, the laser, the channel and the operation `read`.

| `ErrorKind` | When |
|---|---|
| `NotPresent` | The source has no such column (another layer, laser or channel). |
| `InvalidIndex` | The range is outside the column or ends before it starts; a precision was asked for a column that is not numbers; a time range names no laser. |
| `UnsupportedInVersion` | A time range on a file source; a dataset type the engine does not read; a dataset in a coding the engine does not know. |
| `Corrupt` | The dataset is not one-dimensional; a delta-coded dataset with no valid run length. |
| `Cancelled` | The token fired. No partial column is returned. |
| `IoError` (transient) | The result could not be allocated. |

## Pitfalls

- **Forgetting the budget.** `ReadContext::new()` keeps nothing; repeated reads decode again. Give a budget when you will read the same blocks twice.
- **Expecting `F32` to be exact.** A conversion rounds. Ask for `Native` to compare with stored values.
- **Matching `ColumnData` without a wildcard.** The enum is non-exhaustive.
- **Using time ranges on V16, V17 or V18 files.** They have no segment table; use index ranges. For V18, compute the index from the window and the sample period.
- **Reading a V18 position dataset with another HDF5 tool.** h5py or h5dump show the stored `uint32` codes, not the positions. Read through the library.
- **Copying a column you are about to change.** Take it back with `into_f64_vec` or `try_into_vec` instead.
- **Reading several channels of one laser with a filter.** Use the selection methods so the rows are chosen once (see [Selecting samples](selecting-samples.md)).

## Next

[Selecting samples](selecting-samples.md): keep every n-th sample, or only the samples where the laser is in a given state.

## See also

- [Columns and selection](../../reference/model/columns-selection.md): `ColumnRequest`, `ColumnRange`, `Precision`, `ColumnData`, `Shared`, `ReadContext`, `CancelToken`, `ProgressSink`, `CacheStats`, `ColumnSource`, `BuildSource`, `InMemorySource`.
- [Channels, units and time](../../reference/model/channels-units-time.md): `TimeAxis`, `TimeValue`, `Segment`, `check_segments`, `index_range`.
- [IO reference](../../reference/io.md) and [IO: the V18 adapter](../../reference/io-v18.md).
- Source: [column.rs](../../../../rust/model/src/column.rs), [time.rs](../../../../rust/model/src/time.rs), [the column engine](../../../../rust/io/src/columns).
