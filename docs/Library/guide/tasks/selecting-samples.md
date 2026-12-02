# Selecting samples

This page shows how to read only some samples of a laser: every n-th sample, only the samples where the laser is on, or only where it is off. Each kept value comes back with its native sample index, so you always know where it was in the file.

## The idea

A **read selection** is a stride on the native sample grid, then a filter on the strided rows by the laser's state. It applies to every channel of the laser alike, so the channels of one laser stay the same length and aligned.

1. **Stride.** Keep the samples at native indices `0, s, 2s, ...`. A stride of `0` is treated as `1`. A stride larger than the column keeps the one sample at index `0`.
2. **Filter.** `StateRows::OnOnly` keeps the strided rows whose state is `1`; `StateRows::OffOnly` keeps the others. **A state above `1` counts as off.** `StateRows::All` keeps every strided row and needs no state.
3. **Native index.** Each kept value carries the row it had in the file. Its place in time is `native index × the laser's sample period`.

The filter looks at the **strided** rows, not at every native row: with a stride of 2, an "on" sample at an odd native index is never seen.

The default selection (`ReadSelection::default()` or `ReadSelection::new()`) keeps everything, and reading with it is the same as a plain `read`.

```mermaid
flowchart LR
    A["Native rows 0..n"] --> B["Stride: keep 0, s, 2s, ..."]
    B --> C{"Filter?"}
    C -->|"All"| D["Strided rows"]
    C -->|"OnOnly / OffOnly"| E["Read the laser state once, keep matching strided rows"]
    D --> F["NativeIndex"]
    E --> F
    F --> G["Cut each channel with the same rows"]
```

## The types

| Type | Purpose |
|---|---|
| `ReadSelection` | What to keep. `new()` keeps everything; `with_stride(u64)` and `with_rows(StateRows)` refine it; `stride()` (never below 1) and `rows()` read it back. |
| `StateRows` | `All` (default), `OnOnly`, `OffOnly`. |
| `NativeIndex` | The native index of each kept row. `Strided { step, len }` when only a stride applied (no list is stored); `Listed(Shared<u64>)` when a filter chose the rows (ascending). Methods: `len`, `is_empty`, `get(i)`, `iter`, `to_vec`. |
| `SelectedColumn` | The result: `values: ColumnData` (at the precision the request asked for) and `native_index: NativeIndex`, one index per value. `len()`, `is_empty()`. |
| `LaserRows` | The rows of one laser in one layer, chosen once. It remembers its `layer()`, `laser()` and `selection()`, and holds the state it read. `native_index(len)` gives the rows below `len`. |

## One channel, or a whole laser

`BuildSource` has three methods for selections. All are provided by the trait, so every source has them.

| Method | Use it for |
|---|---|
| `read_selected(&request, &selection, &context)` | One channel: chooses the rows and cuts the column in one call. |
| `laser_rows(layer, &laser, &selection, &context)` | Choose the rows of a laser **once**. A stride alone reads nothing; a filter reads the laser's state once. |
| `read_rows(&request, &rows, &context)` | Cut one channel with rows from `laser_rows`. |

### Why the rows are chosen once per laser

The rows belong to the laser, not to a channel. `read_selected` chooses them again for every call: with a filter, each call reads the state and passes over it. When you read several channels of one laser (positions X and Y, power, state), call `laser_rows` once and `read_rows` for each channel:

- **The state is read and scanned once**, not once per channel.
- **Every channel's `NativeIndex` shares one list**, so nothing is copied.
- **A request for the state channel itself is not read again**: `LaserRows` holds the state it read.
- **A channel shorter than the state gets the rows that exist in it**, which is a prefix of the list. The channels of a laser stay aligned with their native indices.

## Steps

### Every 10th sample of one channel

```rust
use build_log::{ColumnRequest, ReadContext, ReadSelection};

let request = ColumnRequest::new(layer, Some(laser.clone()), power_key.clone());
let selected = source.read_selected(&request, &ReadSelection::new().with_stride(10), &ReadContext::new())?;
for (value_at, native) in selected.native_index.iter().enumerate() {
    // value `value_at` of `selected.values` was sample `native` in the file
}
```

### Only the laser-on samples of several channels

```rust
use build_log::{BuildSource, ChannelKind, ColumnRequest, Error, LaserKey, LayerId,
                Precision, ReadContext, ReadSelection, SelectedColumn, StateRows};

fn laser_on(source: &dyn BuildSource, layer: LayerId, laser: &LaserKey)
    -> Result<Vec<SelectedColumn>, Error>
{
    let context = ReadContext::new();
    let selection = ReadSelection::new().with_stride(2).with_rows(StateRows::OnOnly);
    let rows = source.laser_rows(layer, laser, &selection, &context)?; // reads the state once

    let detail = source.layer_meta(layer)?;
    let Some(entry) = detail.laser(laser) else { return Ok(Vec::new()) };
    entry.channels.iter()
        .filter(|c| matches!(c.kind, ChannelKind::ActualPosition { .. } | ChannelKind::LaserPower))
        .map(|c| {
            let request = ColumnRequest::new(layer, Some(laser.clone()), c.key.clone())
                .with_precision(Precision::F64);
            source.read_rows(&request, &rows, &context)
        })
        .collect()
}
```

The cut is made on the stored values, and only the kept values are converted to the precision the request asks for.

### Compute rows without a source

`select_rows(&selection, len, state)` is the whole rule as a pure function: given a column of `len` native rows and the laser's state (`None` if it has none), it returns the `NativeIndex` that the selection keeps. It needs no I/O, which makes it convenient for tests and for data you already hold.

```rust
use build_log::{select_rows, ColumnData, ReadSelection, Shared, StateRows};

let state = ColumnData::U8(Shared::new(vec![0, 1, 1, 2, 1, 0]));
let rows = select_rows(&ReadSelection::new().with_rows(StateRows::OnOnly), 6, Some(&state))?;
assert_eq!(rows.to_vec(), vec![1, 2, 4]); // 2 counts as off
```

## The answers at the edges

| Case | Answer |
|---|---|
| No rows in the column | No rows kept. |
| A stride beyond the length | One row, at native index `0`. |
| A filter that no strided row passes | No rows kept. Not an error: you decide whether to skip that laser. |
| A filter, and the laser has no state channel in the layer | `NotPresent`, naming the state. |
| A filter, and the state channel is empty | No rows kept. |
| The state is shorter than the column | Rows past the state's end have no state and are not kept. |
| The state is longer than the column | Its extra rows are ignored. |
| The state is stored as text, a time or a segment table | `Corrupt`. The state must be whole numbers or flags. |
| A request with a range, a time range, or no laser | `InvalidIndex`: a selection is about the whole stream of a laser. |
| `read_rows` with rows chosen for another laser or layer | `InvalidIndex`. |

Every error carries the layer, laser, channel and the operation (`read_selected`, `laser_rows` or `read_rows`).

## Cost

A selection is **read as a whole column and then cut**. A file source decodes the chunks that hold the column either way; the cut keeps only the rows you asked for, so a coarse stride returns a small column from a full read. A filter adds one read of the state, one pass over it, and one copy of the kept values of each channel. With `read_selected` the first two are paid for every channel; with `laser_rows` they are paid once per laser.

The selection rule is checked against vectors produced by a reference implementation, and reproduces them bit for bit, both through `read_selected` and through `laser_rows` with `read_rows`.

## Pitfalls

- **Passing a request with a range.** Selections take the whole stream; drop `with_range`.
- **Expecting odd "on" rows with an even stride.** The filter only sees strided rows.
- **Treating a state of `2` as on.** Only `1` (or `true`) is on.
- **Treating an empty result as an error.** A filter that keeps nothing returns an empty column.
- **Calling `read_selected` in a loop over channels with a filter.** Use `laser_rows` once and `read_rows` per channel.
- **Assuming all channels of a laser have the same length.** A shorter channel gets a prefix of the rows; align by `native_index`, not by position.

## Next

[Events, images and grids](events-images-grids.md): OPC UA events, camera images and correction grids.

## See also

- [Columns and selection](../../reference/model/columns-selection.md): `ReadSelection`, `StateRows`, `NativeIndex`, `SelectedColumn`, `LaserRows`, `select_rows`, and the `BuildSource` selection methods.
- Source: [selection.rs](../../../../rust/model/src/selection.rs), [column.rs](../../../../rust/model/src/column.rs), [read_selection_vectors.rs](../../../../rust/io/tests/read_selection_vectors.rs).
