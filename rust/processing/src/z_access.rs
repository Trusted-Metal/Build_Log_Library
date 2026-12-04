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

//! The Z of a laser **from a file, converted to millimetres**: the accessor (IP-28 phase L3e; decisions D28-9, D28-10 and D27-18; requirement BL-PR-03).
//!
//! * **Layer:** Processing. It reads through the Model's `BuildSource`, so it runs on any source (a file, an archive, the mock) and needs no HDF5.
//! * **Requirement:** BL-PR-03 (the result says what it was made from; what cannot be made says why).
//!
//! **This is a conversion, not a correction.** Z has no grid and no lookup: each code is scaled by the linear conversion of [`crate::z_conversion`] (the corrector's `bits_to_mm`), in every pipeline
//! kind (decision D28-9, `DD`). [`convert_z`] takes a [`ZRequest`] and **does everything that turns a laser's recorded Z codes into millimetres**: it chooses the laser's rows once with the request's
//! selection, resolves the Z calibration (the user's override over the file's value, the caller's answer for what neither gives, the narrower-dataset rule) and a converter for each series, reads
//! the Z codes of each series that was asked for and converts them in place. It has the shape of [`correct_xy`](crate::xy_access::correct_xy) and of the spot-size accessor: `Ok(Err(..))` is an expected
//! absence, which a caller shows and goes on from; `Err(..)` is a real failure.
//!
//! # What it decides, and what it does not (decisions D28-10 and D27-18)
//!
//! * **The numbers of both series are checked, even when only one is asked for** (Vision drops the laser for a bad resolution on a series it does not read): the commanded series first, and the
//!   first refusal is the reason ([`ZUnavailable::ZRefused`]).
//! * **Each series has its own outcome** ([`ZSeriesOutcome`]): converted values with the native index of each row, or why that series has none. **A series that cannot be read does not lose the
//!   laser's other series** (nor, in a caller that also corrects X and Y, the laser's X and Y): a channel that the layer does not record is [`ZSeriesAbsent::NoChannel`], and a Z dataset that is in
//!   the layer and cannot be read ([`ErrorKind::IoError`], [`ErrorKind::Corrupt`] or [`ErrorKind::NotPresent`]) is [`ZSeriesAbsent::Unreadable`], with the reason. **A read that was cancelled is an
//!   outer error**, and so is any failure of what the laser shares (its layer, its rows).
//! * **No cut to a common length.** Each series comes back at the length its own column gives through the rows (a stride follows the column, a state filter keeps the rows below it): a Z shorter than X
//!   and Y is **no error**, it is shorter. What that means is Vision's rule (it uses the first `n` samples when there are `n`, and treats a shorter Z as unusable).
//! * **No shift** (Vision's Tier 1 shifts Z later; the spot-size accessor converts and shifts its own copy), **no default** (what the file lacks is the request's [`ZAssumptions`]), **no placeholder** for
//!   a series that is not there, and no decision about what a refused or absent series means for the laser.
//!
//! # Where the parameters come from
//!
//! As the other accessors do it: **the one layer that is asked about is read, and no other**. The parameters of a laser that the layer records come from the build's overview.

use build_log_model::{
    BuildSource, ChannelDescriptor, Error, ErrorKind, LaserKey, LaserRows, LayerId, NativeIndex,
    ReadContext, ReadSelection, ZCalibrationOverride,
};

use crate::correction_inputs::{PositionStream, PositionStreams};
use crate::laser_facts::{with_facts, LaserFacts, RowsOnce};
use crate::spot_size_access::{read_z, z_channel, z_converters, ZAssumptions, ZUsed};
use crate::stage::Stage;
use crate::z_conversion::{ZConverter, ZRefusal, ZSeries};

// ---------------------------------------------------------------- the request

/// The Z of one laser in one layer, asked for: an immutable value that compares and hashes (so it can key a cache).
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ZRequest {
    layer: LayerId,
    laser: LaserKey,
    selection: ReadSelection,
    z: ZCalibrationOverride,
    streams: PositionStreams,
    assumptions: ZAssumptions,
}

impl ZRequest {
    /// A request for both series and every row of the laser, with no override. **The caller's answers are required:** there is no request without them.
    pub fn new(layer: LayerId, laser: LaserKey, assumptions: ZAssumptions) -> Self {
        ZRequest {
            layer,
            laser,
            selection: ReadSelection::new(),
            z: ZCalibrationOverride::new(),
            streams: PositionStreams::both(),
            assumptions,
        }
    }

    /// The rows to convert: a stride and which rows of the laser's state to keep. The same selection that [`CorrectionRequest::with_selection`](crate::correction_inputs::CorrectionRequest::with_selection)
    /// takes, so that the Z and the X and Y of a laser are the same rows.
    pub fn with_selection(mut self, selection: ReadSelection) -> Self {
        self.selection = selection;
        self
    }

    /// The user's overrides of the Z calibration, **as the user set them**.
    pub fn with_z_override(mut self, overrides: ZCalibrationOverride) -> Self {
        self.z = overrides;
        self
    }

    /// Which series to read and convert (both by default). **The numbers of both are checked whichever are asked for** (see the module documentation).
    pub fn with_streams(mut self, streams: PositionStreams) -> Self {
        self.streams = streams;
        self
    }

    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn laser(&self) -> &LaserKey {
        &self.laser
    }

    pub fn selection(&self) -> &ReadSelection {
        &self.selection
    }

    pub fn z_override(&self) -> &ZCalibrationOverride {
        &self.z
    }

    pub fn streams(&self) -> PositionStreams {
        self.streams
    }

    pub fn assumptions(&self) -> &ZAssumptions {
        &self.assumptions
    }
}

// ---------------------------------------------------------------- what comes out

/// Why a laser has no Z at all. An expected absence, with its reason: a caller shows it and goes on with the other lasers.
// open-domain: the reasons grow with the stages; a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ZUnavailable {
    /// The laser is not recorded in the layer.
    LaserNotInLayer,
    /// The request asks for neither series.
    NoSeriesAsked,
    /// A Z series cannot be converted: a calibration that is not a number, or a bit resolution outside `1..=32`. **Both series are checked, whichever are asked for**, the commanded series first.
    ZRefused { series: ZSeries, refusal: ZRefusal },
    /// The selection keeps only laser-on or only laser-off rows, and the laser has no state channel in the layer to say which they are.
    FilterNeedsState,
}

impl std::fmt::Display for ZUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZUnavailable::LaserNotInLayer => f.write_str("the laser is not recorded in the layer"),
            ZUnavailable::NoSeriesAsked => f.write_str("neither the commanded nor the actual Z was asked for"),
            ZUnavailable::ZRefused { series, refusal } => {
                write!(f, "the {} Z cannot be converted: {refusal}", series_word(*series))
            }
            ZUnavailable::FilterNeedsState => f.write_str(
                "the selection keeps laser-on or laser-off rows and the laser has no state channel in the layer",
            ),
        }
    }
}

impl std::error::Error for ZUnavailable {}

fn series_word(series: ZSeries) -> &'static str {
    match series {
        ZSeries::Commanded => "commanded",
        ZSeries::Actual => "actual",
    }
}

/// Why one Z series has no values, when the laser's other series and its X and Y are not affected.
// open-domain: the reasons grow with the sources; a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ZSeriesAbsent {
    /// The layer records no Z channel of this series for the laser. (Vision: zeros, and no note.)
    NoChannel,
    /// The Z dataset is in the layer and could not be read. `reason` is the source's own account. (Vision: zeros and a note, the laser kept.)
    Unreadable { reason: String },
}

impl std::fmt::Display for ZSeriesAbsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZSeriesAbsent::NoChannel => {
                f.write_str("the layer records no such Z channel for the laser")
            }
            ZSeriesAbsent::Unreadable { reason } => {
                write!(f, "the Z dataset could not be read: {reason}")
            }
        }
    }
}

impl std::error::Error for ZSeriesAbsent {}

/// One Z series in millimetres, with the native index of each row. At the stage [`Stage::Physical`]: converted, not shifted in time.
// constructed-by: library
// bulk-container: the converted values and the native index of the rows they are at
#[derive(Debug, Clone, PartialEq)]
pub struct ZSamples {
    millimetres: Vec<f64>,
    rows: NativeIndex,
}

impl ZSamples {
    /// The values in millimetres, in the order of the rows.
    pub fn values(&self) -> &[f64] {
        &self.millimetres
    }

    /// How many samples the series has.
    pub fn len(&self) -> usize {
        self.millimetres.len()
    }

    pub fn is_empty(&self) -> bool {
        self.millimetres.is_empty()
    }

    /// The native index of each sample: where in the stored column it was.
    pub fn rows(&self) -> &NativeIndex {
        &self.rows
    }

    /// The values and their rows, **moved out**: no copy is made.
    pub fn into_parts(self) -> (Vec<f64>, NativeIndex) {
        (self.millimetres, self.rows)
    }
}

/// What became of one Z series.
// constructed-by: library
// bulk-container: holds the converted values of one series
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ZSeriesOutcome {
    /// The request did not ask for this series.
    NotAsked,
    /// The series, in millimetres.
    Converted(ZSamples),
    /// The series has no values, and why.
    Absent(ZSeriesAbsent),
}

impl ZSeriesOutcome {
    /// The values, if the series was converted.
    pub fn samples(&self) -> Option<&ZSamples> {
        match self {
            ZSeriesOutcome::Converted(samples) => Some(samples),
            _ => None,
        }
    }

    /// Why the series has no values, if it was asked for and has none.
    pub fn absence(&self) -> Option<&ZSeriesAbsent> {
        match self {
            ZSeriesOutcome::Absent(why) => Some(why),
            _ => None,
        }
    }
}

/// The Z of one laser in one layer, converted: each series on its own, and the calibration it was converted with. At the stage [`Stage::Physical`].
// constructed-by: library
// bulk-container: holds the converted values of the two series
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertedZ {
    layer: LayerId,
    laser: LaserKey,
    commanded: ZSeriesOutcome,
    actual: ZSeriesOutcome,
    used: ZUsed,
}

impl ConvertedZ {
    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn laser(&self) -> &LaserKey {
        &self.laser
    }

    /// What became of the commanded series.
    pub fn commanded(&self) -> &ZSeriesOutcome {
        &self.commanded
    }

    /// What became of the actual series.
    pub fn actual(&self) -> &ZSeriesOutcome {
        &self.actual
    }

    /// The stage these values are at: converted to millimetres, not shifted in time.
    pub fn stage(&self) -> Stage {
        Stage::Physical
    }

    /// The calibration the series were converted with, every value with its origin (the user's override, the file, or the caller's answer for what neither gave).
    pub fn used(&self) -> &ZUsed {
        &self.used
    }

    /// The two outcomes, commanded then actual, **moved out**: a caller that keeps the vectors does not copy them.
    pub fn into_outcomes(self) -> (ZSeriesOutcome, ZSeriesOutcome) {
        (self.commanded, self.actual)
    }
}

// ---------------------------------------------------------------- the accessor

fn stream_of(series: ZSeries) -> PositionStream {
    match series {
        ZSeries::Commanded => PositionStream::Commanded,
        ZSeries::Actual => PositionStream::Actual,
    }
}

/// Whether a failed read of one Z column is a column that cannot be read (a series without values), and not a failure of the source or the request.
fn column_cannot_be_read(kind: &ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::IoError { .. } | ErrorKind::Corrupt { .. } | ErrorKind::NotPresent { .. }
    )
}

/// One series: absent when the layer has no channel for it (`channel` is `None`) or its dataset cannot be read; otherwise its codes through the rows, converted in place.
fn convert_series(
    source: &dyn BuildSource,
    layer: LayerId,
    laser: &LaserKey,
    channel: Option<&ChannelDescriptor>,
    converter: &ZConverter,
    rows: &LaserRows,
    context: &ReadContext,
) -> Result<ZSeriesOutcome, Error> {
    let Some(channel) = channel else {
        return Ok(ZSeriesOutcome::Absent(ZSeriesAbsent::NoChannel));
    };
    match read_z(source, layer, laser, channel, rows, context) {
        Ok((mut codes, native_index)) => {
            for code in &mut codes {
                *code = converter.to_mm(*code);
            }
            Ok(ZSeriesOutcome::Converted(ZSamples {
                millimetres: codes,
                rows: native_index,
            }))
        }
        Err(error) if column_cannot_be_read(error.kind()) => {
            Ok(ZSeriesOutcome::Absent(ZSeriesAbsent::Unreadable {
                reason: error.to_string(),
            }))
        }
        Err(error) => Err(error),
    }
}

/// The Z of one laser in one layer, converted to millimetres, for a [`ZRequest`]. See the module documentation for what it does and does not decide.
///
/// `Ok(Err(..))` is a laser with no Z, with the reason. The checks are in this order, and the first that fails is the reason: the laser is in the layer, at least one series is asked for, the Z can be
/// converted (**both series, the commanded one first**), the selection can be applied to the laser. A series that is asked for and cannot be had is **its own outcome**, not a reason for the laser.
/// `Err(..)` is a real failure: a layer or a laser that the build does not hold, a failure of the rows, a read that was cancelled.
pub fn convert_z(
    source: &dyn BuildSource,
    request: &ZRequest,
    context: &ReadContext,
) -> Result<Result<ConvertedZ, ZUnavailable>, Error> {
    let (layer, laser) = (request.layer(), request.laser());
    with_facts(source, layer, laser, |facts| {
        let rows = RowsOnce::new(source, layer, laser, request.selection(), context);
        convert_z_in(source, request, context, facts, &rows)
    })
}

/// [`convert_z`] over the laser's facts and rows that the caller has: **the part of the work that a composite shares with the X and Y** (see [`crate::position_access`]). The checks are in the same
/// order.
pub(crate) fn convert_z_in(
    source: &dyn BuildSource,
    request: &ZRequest,
    context: &ReadContext,
    facts: &LaserFacts<'_>,
    rows_once: &RowsOnce<'_>,
) -> Result<Result<ConvertedZ, ZUnavailable>, Error> {
    let layer = request.layer();
    let laser = request.laser();
    let parameters = facts.parameters;
    let Some(found) = facts.found else {
        return Ok(Err(ZUnavailable::LaserNotInLayer));
    };

    let asked = request.streams();
    if !asked.has(PositionStream::Commanded) && !asked.has(PositionStream::Actual) {
        return Ok(Err(ZUnavailable::NoSeriesAsked));
    }

    // the numbers of both series, whichever are asked for (the mirror of Vision, which refuses a bad resolution on a series it does not read)
    let (used, commanded_converter, actual_converter) = match z_converters(
        parameters,
        &found.channels,
        request.z_override(),
        request.assumptions(),
    ) {
        Ok(done) => done,
        Err((series, refusal)) => return Ok(Err(ZUnavailable::ZRefused { series, refusal })),
    };

    // the rows of the laser, chosen once (by whichever part asks first)
    let rows = match rows_once.get() {
        Ok(rows) => rows,
        Err(error) if matches!(error.kind(), ErrorKind::NotPresent { .. }) => {
            return Ok(Err(ZUnavailable::FilterNeedsState))
        }
        Err(error) => return Err(error),
    };

    let mut outcomes = [ZSeriesOutcome::NotAsked, ZSeriesOutcome::NotAsked];
    for (slot, (series, converter)) in outcomes.iter_mut().zip([
        (ZSeries::Commanded, &commanded_converter),
        (ZSeries::Actual, &actual_converter),
    ]) {
        if asked.has(stream_of(series)) {
            *slot = convert_series(
                source,
                layer,
                laser,
                z_channel(&found.channels, series),
                converter,
                rows,
                context,
            )?;
        }
    }
    let [commanded, actual] = outcomes;
    Ok(Ok(ConvertedZ {
        layer,
        laser: laser.clone(),
        commanded,
        actual,
        used,
    }))
}
