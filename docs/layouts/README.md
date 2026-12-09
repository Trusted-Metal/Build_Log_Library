# docs/layouts/

**One document per file version** describing the on-disk layout: the groups, datasets and attributes, their encodings, and what each means. Each states the date its facts were verified.

- [`v18-members.md`](v18-members.md): V18 (provisional): an `.lbl` archive of per-layer Parquet members, written while the build runs (implemented 2026-12-07).
- [`v18.md`](v18.md): V18's first form, one HDF5 file in a sealed archive (superseded 2026-12-07; its sections on the meaning of the data still hold).

V16 and V17 follow, and the documents are collected and finished with the documentation work (IP-23). Until then, what the Model holds is in [`docs/models/cdm.md`](../models/cdm.md), and a version's names and encodings are in the `layout.rs` of its adapter (`rust/io/src/adapters/`).
