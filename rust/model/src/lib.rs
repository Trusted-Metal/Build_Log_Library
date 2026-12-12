// Copyright (c) 2026 Trusted Metal. All Rights Reserved.
//
// This source code is licensed under a proprietary Consortium Shared-Source License.
//
// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly
// limited to active corporate members of America Makes in good standing.
// Redistribution to the general public or non-members is strictly prohibited.
// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.
//
// See the accompanying LICENSE file for the full terms of this agreement.

//! The Common Data Model of the Build Log Library: plain Rust types for a build, its layers, lasers and channels, and the requests that reach their samples.
//!
//! The types are version-neutral: the adapter of each file version fills them, and no type names a group or an attribute of any file. `docs/models/cdm.md`
//! has the map of the modules and the rules for changing them. The read surface (the names, types, errors and request shapes that Vision's trial read V16 and V17 through) was frozen on
//! 2026-11-05 (decision D24-20): an additive change is logged, and a change to a frozen item needs a recorded decision. Still provisional: the query tier (not built), sensors and the V18-only fields.
//!
//! * **Layer:** the Model, the bottom of the library. Plain data types, no I/O.
//! * **May depend on:** no other crate of this workspace (in tests only: `build-log-testkit`), and **no HDF5**. It must build for `wasm32`.
//! * **Who depends on it:** every other layer, and the `build-log` facade, which re-exports it at its root.

#![forbid(unsafe_code)]

// The Common Data Model (IP-02): one module per concept, in the layout of the plan's Appendix A. Consumers never name a module, because every public type is
// re-exported from the crate root (BL-AR-03). The policy guards in `tests/policy_guards.rs` read each of these files.
mod availability;
mod capabilities;
mod channel;
mod column;
mod context;
mod error;
mod event_columns;
mod events;
mod extra;
mod grids;
mod identity;
mod image_regions;
mod json;
mod meta;
mod overrides;
mod overview;
mod params;
mod provenance;
mod quality;
mod raw;
mod selection;
mod time;
mod units;
mod validation;
mod write;

// The Common Data Model, re-exported from the root: consumers never name a module (BL-AR-03).
pub use availability::{
    availability_of, AvailabilityCounts, AvailabilityReport, Item, ItemAvailability, ItemKind,
};
pub use capabilities::{
    Capabilities, ContainerKind, Direction, Feature, VersionReport, CDM_VERSION,
};
pub use channel::{
    Axis, CapturedEncoding, CapturedWidth, ChannelDType, ChannelDescriptor, ChannelKind,
    ClockClass, EnumLabel, EnumLabels, ImageFormat, NumericType, Renderability,
};
pub use column::{
    BuildSource, CacheStats, CancelToken, ColumnData, ColumnRange, ColumnRequest, ColumnSource,
    InMemorySource, Precision, ProgressSink, ReadContext, Revision, Shared, CANCEL_CHECK_INTERVAL,
};
pub use context::{BuildContext, BuildPlate, PLATE_AS_AXES, PLATE_AS_DIMENSION};
pub use error::{Error, ErrorClass, ErrorKind, Location, Violation};
pub use event_columns::{EventColumns, EventPlace, EventRequest, TypedValues};
pub use events::{EventDataType, EventKind, EventPart, EventSeries};
pub use extra::{
    AttrShape, AttrValue, Dims, Extra, ExtraAttribute, NodeKind, StoredAs, StoredClass,
    TextCharset, TextPadding, UnknownNode, MAX_ATTRIBUTE_BYTES, MAX_DIMS,
};
pub use grids::{
    CorrectionGrid, GridAxisOrder, GridData, GridDecision, GridInterpretation, GridMeaning,
    GridNodes, GridRequest, GridRole, GridValues,
};
pub use identity::{Availability, ByLayer, ChannelKey, LaserKey, LayerId, Presence};
pub use image_regions::{ImageData, ImageRegion, ImageRequest};
pub use meta::{BuildIdentity, BuildMeta, LaserLayerMeta, LaserMeta, LayerMeta};
pub use overrides::{CorrectionOverride, SpotSizeOverride, TimingOverride, ZCalibrationOverride};
pub use overview::{BuildOverview, LaserInLayer, LaserOverview, LayerDetail};
pub use params::{
    Equation, EquationKind, GalvoParameters, GalvoProtocol, LaserParameters, LightSourceParameters,
    NamedConstant, OpticalTrainParameters, ParameterValue, ScannerCardParameters,
    ScannerParameters, BIT_RESOLUTION_GLOBAL, RAYLEIGH_LENGTH_ONE_VALUE,
    SCAN_HEAD_OFFSET_SIGN_OPPOSITE,
};
pub use provenance::{JoinStatus, NotReadCause, Origin, Origins, Provenance};
pub use quality::{Outcome, QualityRecord};
pub use raw::{read_raw_laser, RawAxis, RawLaser, RawStream, Smoothing};
pub use selection::{
    select_rows, LaserRows, NativeIndex, ReadSelection, SelectedColumn, StateRows,
};
pub use time::{
    check_segments, index_range, Accuracy, Instant, Segment, StartMeaning, TimeAnchor, TimeAxis,
    TimeAxisSummary, TimeValue, TimeWindow,
};
pub use units::{parse_embedded, Dimension, Quantity, Unit, UnitSource};
pub use validation::{
    validate_build, Finding, FindingCode, Severity, ValidationCounts, ValidationReport,
};
pub use write::{
    AxisBlock, AxisSpec, BuildSpec, BuildWrite, CorrectionSpec, ExpectedItem, FinishSpec,
    LaserSpec, LayerEnd, LayerWindow, RawBlock, RecordValue, SensorRecord, SensorSpec, StreamSpec,
    WriteMember, WriteOptions, WriteReport, WriteSource, WriterFn,
};
