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

//! The **Processing layer**: computation derived from Model data (smoothing, corrections, conversions, level of detail).
//!
//! * **Layer:** above the Model, beside the IO layer. It works on Model values only, so it can run without HDF5.
//! * **May depend on:** `build-log-model`. In tests only: `build-log-testkit` and `build-log-conformance`.
//! * **Must not depend on:** `build-log-io` (directly or through another crate) or the `build-log` facade.
//!
//! The architecture guards in `rust/build-log/tests` enforce the rules above.
//!
//! # What is here
//!
//! * [`calibration`]: **the Z calibration of a laser as the file and the user give it** (IP-27 phase 27D): the user's override over the file's value, each with its origin, and **an absent value
//!   reported as absent**. There are no defaults here.
//! * [`correction_inputs`]: **the inputs of the correction of X and Y for one laser** (IP-28 phase L3a): the request, the field sizes, offsets, rotation, bit resolutions and flips with the origin of each,
//!   the narrower-dataset rule, the common resolution (and the mirror rule for a stream that is not given), and the typed reasons a laser cannot be corrected.
//! * [`bits_grid`]: **the correction grid of BitsGrid** (IP-28 phase L3c): the grid read from the file as it is recorded, made usable the way Vision's reader makes it (the axes, the domain, the trimming of its NaN
//!   border), and looked up bilinearly. **What no file states about a grid is answered by the caller's explicit [`GridAssumptions`]**, and a grid that cannot be used says why ([`GridUnusable`]).
//! * [`xy_correction`]: **the correction of X and Y from codes to millimetres, Identity and BitsGrid** (IP-28 phases L3b and L3c): Vision's rotation, scaling, conversion, lookup, offset and flips in Vision's
//!   order, one stream at a time, built from those inputs. The pipeline is the library's; **the arithmetic of the conversion, the scaling and the lookup is the corrector's**, called directly (`tmscanfieldcorrector`) and held by the vectors.
//! * [`xy_access`]: **the correction of a laser's X and Y from a file**, through any `BuildSource` (IP-28 phase L3d): the request goes in, and the library chooses the rows, reads the codes of each stream and, for a
//!   BitsGrid, the grid, and corrects them; the result says **what was applied** ([`Applied`]) or why the laser has none. It decides only what the arithmetic needs and nothing that is Vision's.
//! * [`position_access`]: **a laser's whole position from a file** (IP-28 phase L3e): [`laser_position`] is the X and Y and the Z called once over one choice of the laser's rows, so the three axes are
//!   the same samples and the laser's state is read once; each part keeps its own result, and whether a laser is served whole is the caller's decision.
//! * [`z_access`]: **the Z of a laser from a file, converted to millimetres**, through any `BuildSource` (IP-28 phase L3e): the rows chosen once, each series read and converted with the library's own
//!   conversion; each series has its own outcome, and a Z that cannot be had does not lose the laser's X and Y. **A conversion, not a correction** (decision D28-9).
//! * [`z_conversion`]: **the linear conversion of Z from bits to millimetres**, in Vision's order of operations, built from explicit numbers, with the reason when a series cannot be converted.
//!   Only Z is built.
//! * [`stage`]: **the names of the stages** that a laser's data goes through (raw, physical, corrected, shifted), so that a result can say which it is at (decision D27-21).
//! * [`timing_offsets`]: **the scanner card's timing offsets of a laser** in seconds and in the shifter's convention (IP-27 phase 27F): what the format means (a bare number is native steps,
//!   a text may carry a unit, the sign depends on the galvo protocol) is applied here, and **what the file does not say is reported and answered by the caller's explicit
//!   [`TimingFallbacks`]**.
//! * [`beam_units`]: **the units of the beam's stored values** and how a stored number is brought to the unit the resolver works in: Vision's table and arithmetic, with the caller's unit where the file
//!   states none (IP-27 phase 27H).
//! * [`beam`]: **the beam model of a laser** resolved from its stored values and the user's overrides, with the origin of each value and structured findings; what the file does not say is answered by the
//!   caller's explicit [`BeamAssumptions`] (IP-27 phase 27H, decision D27-23).
//! * [`spot_size`](mod@spot_size): **the spot size** of a laser at every sample: the defocus and the Gaussian-beam kernel, Vision's CPU path to the last bit, with the version of the algorithm (IP-27 phase 27I).
//! * [`spot_size_access`]: **the spot size of a laser from a file**, through any `BuildSource`: the request, the caller's explicit bundle of answers, and the two accessors (IP-27 phase 27J,
//!   decision D27-24).
//! * [`time_shift`]: **the time shift** of a position series by its offset, with the timestamps it needs: Vision's algorithm, to the last bit, behind a stage that shifts only positions.
//! * [`power_access`]: **the power of a laser from a file, converted by a conversion the caller gives**, through any `BuildSource` (IP-30 phase 30D): the rows chosen with the request's selection, the
//!   power read through them and converted; a power that cannot be had says why and does not lose the laser's position. **The conversion is the request's and is required** (decision D30-4).
//! * [`power_conversion`]: **the conversion of a laser's volts to watts** by a conversion the caller gives, an equation, a line or "unchanged": Vision's evaluation, to the last bit, with no default and no
//!   machine in the library (IP-30 phase 30C).
//! * [`smoothing`]: **kernel smoothing and XY velocity** of selected position columns, preserving their native sample indices.
//! * [`layer_query`]: **a layer as a query asks for it, normalized** (`docs/query-and-payload-plan.md`, phase 2): the stages above composed under a named, versioned [`Profile`], in parallel, into one
//!   artifact per laser (positions `f32` in mm, power `f32` in W, state, time `f64` in s) that records what was applied.
//!
//! **The library reports and the caller decides what a report means** (decision D27-18): an absent value is reported as absent, and Vision supplies its own defaults, applies its own rules and
//! decides what a refused series means for a laser. **Amended by Q8 (2026-12-11):** the caller may instead name a profile ([`Profile::vision`]) that answers what the file leaves open; every answer
//! it gives is recorded in the result. The rest of the stages (spot size, decimation and corrections) arrive with their own phases.

#![forbid(unsafe_code)]

pub mod beam;
pub mod beam_units;
pub mod bits_grid;
pub mod calibration;
pub mod correction_inputs;
mod laser_facts;
pub mod layer_query;
pub mod position_access;
pub mod power_access;
pub mod power_conversion;
pub mod smoothing;
pub mod spot_size;
pub mod spot_size_access;
pub mod stage;
pub mod time_shift;
pub mod timing_offsets;
pub mod xy_access;
pub mod xy_correction;
pub mod z_access;
pub mod z_conversion;

pub use beam::{
    resolve_beam, resolve_beam_of, BeamAssumptions, BeamAxis, BeamFinding, BeamInput,
    BeamUnavailable, OneWaistMissing, RecordedBeam, ResolvedBeam, ThermalTest,
};
pub use beam_units::{
    angle_multiplier, convert_angle, convert_length, length_multiplier, wavelength_in_nanometres,
    AngleUnit, LengthUnit,
};
pub use bits_grid::{
    grid_facts, BitsGridLookup, GridAssumptions, GridAxes, GridBounds, GridBoundsOverride,
    GridDomain, GridFacts, GridUnusable, GridValueDomain,
};
pub use calibration::{resolve_z_calibration, Resolved, StoredWidths, ZCalibration};
pub use correction_inputs::{
    resolve_correction_inputs, resolve_xy_calibration, AxisInputs, CalibrationProblem,
    CorrectionAssumptions, CorrectionFinding, CorrectionInputs, CorrectionKind, CorrectionRequest,
    CorrectionUnavailable, PositionStream, PositionStreams, SeriesDepth, StoredXyWidths,
    XyCalibration,
};
pub use layer_query::{
    LaserArtifact, LayerArtifact, LayerQuery, NormalizedReader, PlateXy, Profile, Provenance,
    ARTIFACT_VERSION,
};
pub use position_access::{laser_position, LaserPosition, PositionRequest};
pub use power_access::{convert_power, ConvertedPower, PowerRequest, PowerUnavailable};
pub use power_conversion::{volts_to_watts, PowerConversion, PowerConverter, PowerRefusal};
pub use smoothing::{
    generate_kernel, smooth_column, speed_xy, velocity_column, KernelDirection, KernelOrder,
    KernelShape, SmoothingParams,
};
pub use spot_size::{
    actual_defocus, commanded_defocus, compute_spot_size, propagate, spot_size_from_z, BeamShape,
    SpotKernelInput, SpotSeries, SpotSize, SpotSizeResult, SPOT_SIZE_ALGORITHM_VERSION,
};
pub use spot_size_access::{
    spot_size, spot_size_beam, LaserSpotSize, SpotSizeAssumptions, SpotSizeFinding,
    SpotSizeRequest, SpotSizeUnavailable, UnitlessPeriod, ZAssumptions, ZUsed,
};
pub use stage::Stage;
pub use time_shift::{
    shift_channel, shift_series, timestamps, ShiftRefusal, ShiftedSeries, SHIFT_FIT_N,
};
pub use timing_offsets::{
    apply_override, card_convention, parse_offset_text, resolve_timing, CardConvention,
    OffsetReading, ParsedOffset, RecordedOffset, RecordedTiming, ResolvedOffset, TimingFallbacks,
    TimingResolution, UnknownUnitAs,
};
pub use xy_access::{correct_xy, Applied, CorrectedLaser};
pub use xy_correction::{CorrectedXy, XyCorrection, XyRefusal};
pub use z_access::{
    convert_z, ConvertedZ, ZRequest, ZSamples, ZSeriesAbsent, ZSeriesOutcome, ZUnavailable,
};
pub use z_conversion::{
    bits_to_mm, ZConverter, ZRefusal, ZSeries, MAX_BIT_RESOLUTION, MIN_BIT_RESOLUTION,
};
