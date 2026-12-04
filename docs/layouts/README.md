# docs/layouts/

**One document per file version** describing the on-disk layout: the groups, datasets and attributes, their encodings, and what each means. Each states the date its facts were verified.

- [`v18.md`](v18.md): V18 (provisional; verified 2026-12-01).
- [`v18-members.md`](v18-members.md): V18 redefined as per-layer Parquet members in a growing archive (draft for review, 2026-12-04).

V16 and V17 follow, and the documents are collected and finished with the documentation work (IP-23). Until then, what the Model holds is in [`docs/models/cdm.md`](../models/cdm.md), and a version's names and encodings are in the `layout.rs` of its adapter (`rust/io/src/adapters/`).
