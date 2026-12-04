# Build Log Library documentation

The Build Log Library reads the per-build records of laser powder bed fusion (LPBF) builds. Each record is an HDF5 file, or from V18 on an `.lbl` archive that holds one. The library reads every version of the format through one **Common Data Model** (CDM), and it computes derived values from that model, such as Z in millimetres, corrected X and Y, time-shifted positions and spot size. It is written in Rust.

This documentation has two parts:

- **[Guide](#guide)**: how the library works and how to use it for each task. Read it in order the first time.
- **[Reference](#reference)**: every public type and function, grouped by crate and module. Look things up here.

## Reading paths

| You want to… | Read |
|---|---|
| Understand what the library is | [Overview](guide/01-overview.md), then [Architecture](guide/02-architecture.md), then [Data flow](guide/03-data-flow.md) |
| Use the library in an application | [Getting started](guide/04-getting-started.md), then the [task guides](#task-guides) |
| Work on the library itself | The concept pages above, then the [contributor guides](#contributor-guides) |
| Look up a type or function | The [Reference](#reference) |

## Guide

### Concepts

1. [Overview](guide/01-overview.md): the domain, the entities and a glossary.
2. [Architecture](guide/02-architecture.md): the crates, the layers, the dependency rules and the features.
3. [Data flow](guide/03-data-flow.md): from a path on disk to model values and derived results, stage by stage.
4. [Getting started](guide/04-getting-started.md): adding the dependency, choosing features, building with libhdf5, and opening a first build.

### Task guides

| Task | Page |
|---|---|
| Open a build file or a group inside a file | [Opening a build](guide/tasks/opening-a-build.md) |
| Read the build, its layers, lasers, parameters and context | [Reading metadata](guide/tasks/reading-metadata.md) |
| Read sample columns by index or time range | [Reading columns](guide/tasks/reading-columns.md) |
| Keep every n-th sample, or only the samples where the laser is in a given state | [Selecting samples](guide/tasks/selecting-samples.md) |
| Read OPC UA events, camera images and correction grids | [Events, images and grids](guide/tasks/events-images-grids.md) |
| Find out what is usable and what is wrong in a build | [Availability and validation](guide/tasks/availability-validation.md) |
| Convert Z to millimetres and shift positions in time | [Processing: Z and time](guide/tasks/processing-z-time.md) |
| Correct a laser's X and Y, or read its whole position in one call | [Processing: XY correction](guide/tasks/processing-xy-correction.md) |
| Resolve a beam model and compute spot size | [Processing: beam and spot size](guide/tasks/processing-beam-spot.md) |
| Work with `.lbl` archives (read, seal, unseal, pack, append, check that a file is done) | [Archives](guide/tasks/archives.md) |
| Handle errors | [Errors](guide/tasks/errors.md) |
| Test your own application against the library | [Testing a consumer](guide/tasks/testing-a-consumer.md) |

### Contributor guides

| Topic | Page |
|---|---|
| Workspace, build, test, CI, commits and releases | [Repository and build](guide/contributors/repository-and-build.md) |
| The rules of the Common Data Model and how to change it | [Model rules](guide/contributors/model-rules.md) |
| Dispatch, adapters, the column engine and the HDF5 primitives | [IO internals](guide/contributors/io-internals.md) |
| Adding support for a new file version | [Adding a version](guide/contributors/adding-a-version.md) |
| How processing stages are designed and verified | [Processing internals](guide/contributors/processing-internals.md) |
| Test conventions, guards, test data and conformance | [Testing and conformance](guide/contributors/testing-and-conformance.md) |
| The licence header and the vendored corrector | [Licensing and vendoring](guide/contributors/licensing-and-vendoring.md) |
| What exists and what is not built yet | [Status and roadmap](guide/contributors/status-and-roadmap.md) |

## Reference

See the [Reference index](reference/README.md) for how entries are laid out.

| Crate | Pages |
|---|---|
| `build-log` (the facade) | [Facade](reference/facade.md) |
| `build-log-model` | [Identity, metadata and context](reference/model/identity-meta-context.md) · [Channels, units and time](reference/model/channels-units-time.md) · [Columns and selection](reference/model/columns-selection.md) · [Events, images and grids](reference/model/events-images-grids.md) · [Parameters and overrides](reference/model/params-overrides.md) · [Provenance, quality and extras](reference/model/provenance-quality-extra.md) · [Availability and validation](reference/model/availability-validation.md) · [Capabilities and errors](reference/model/capabilities-errors.md) |
| `build-log-archive` | [Archive](reference/archive.md) |
| `build-log-io` | [IO](reference/io.md) · [IO: V18](reference/io-v18.md) |
| `build-log-processing` | [Calibration, Z conversion and stages](reference/processing/calibration-z-stage.md) · [XY correction](reference/processing/xy-correction.md) · [Position accessors](reference/processing/position-accessors.md) · [Timing offsets and time shift](reference/processing/timing-time-shift.md) · [Beam and spot size](reference/processing/beam-spot-size.md) |

## Conventions in these pages

- **Code names** are in `monospace`. A name without a path is re-exported from the facade crate `build_log`, so `build_log::ColumnRequest` is the model type `ColumnRequest`.
- **Feature gates** are marked like this: *(feature `hdf5`)*. An item without a mark is always available.
- **Source links** point at the file that defines an item. That file is authoritative if it ever disagrees with these pages.
- **Diagrams** use Mermaid and render on GitHub.
- These pages describe workspace version `0.1.0-rc.11`. Parts that are not built yet are listed only in [Status and roadmap](guide/contributors/status-and-roadmap.md).
