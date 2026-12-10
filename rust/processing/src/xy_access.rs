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

//! The correction of a laser's X and Y **from a file**: the accessor (IP-28 phase L3d; decisions D28-3, D28-8 and D27-18; requirement BL-PR-03).
//!
//! * **Layer:** Processing. It reads through the Model's `BuildSource`, so it runs on any source (a file, an archive, the mock) and needs no HDF5.
//! * **Requirement:** BL-PR-03 (the result says what was applied and where each value came from; what cannot be made says why).
//!
//! [`correct_xy`] takes a [`CorrectionRequest`] and **does everything that turns a laser's recorded codes into millimetres**: it chooses the laser's rows once with the request's selection, **reads the
//! X and Y codes of each stream that was asked for** (and, for a BitsGrid, **the correction grid**), resolves the inputs (L3a), builds the correction (L3b and L3c) and corrects each stream. The
//! caller gets the corrected series and **what was applied**, or why the laser has none. It has the shape of the spot-size accessor: `Ok(Err(..))` is an expected absence, which a caller shows and
//! goes on from; `Err(..)` is a real failure (a layer or a laser that the build does not hold, a corrupt file, a failed read, a cancelled one).
//!
//! # What it decides, and what it does not
//!
//! **It decides what the arithmetic needs**, and nothing else:
//!
//! * **A stream is given when it has its X and its Y** channels and rows after the selection; `n` is the shortest of the streams that are given. A stream that is not given is **absent in the
//!   result** (`None`) and takes the other stream's resolution before the common resolution is chosen (the mirror rule, L3b). The accessor does **not** fill it: a placeholder is the caller's.
//! * **The codes are read once** and corrected in place: nothing is read twice, and no copy of a stream is kept.
//! * **A BitsGrid's grid is read from the file**, with the caller's assumptions, unless the caller hands in a lookup it kept from an earlier layer of the same laser (below).
//!
//! **It does not decide what Vision decides** (decision D27-18): no default for a value the file lacks (the request's overrides carry the caller's answers), no fall-back to another pipeline when a
//! grid cannot be used (a BitsGrid whose grid is unusable is [`CorrectionUnavailable::Grid`] with the reason, and **the library never applies another kind than the one asked for**), no
//! placeholder for a stream that was not read, and no choice of what a refused laser means for the layer.
//!
//! # Speed: the grid is read once per laser
//!
//! A grid is about a megabyte. A caller that corrects many layers of one laser **keeps the lookup** that a result gives ([`CorrectedLaser::grid`]) and hands it to the next call: the grid is then not
//! read again. A [`BitsGridLookup`] is cheap to clone (its nodes are shared). The lookup is for **one laser and one set of grid assumptions**; the caller keys its cache by them (a
//! [`CorrectionRequest`] compares and hashes for that purpose), and drops it when the file changes.
//!
//! # Where the parameters come from
//!
//! As the spot-size accessor does it: **the one layer that is asked about is read, and no other**. The parameters of a laser that the layer records come from the build's overview, and the build
//! itself (which reads every layer the first time on a lazy source) is asked only for a laser that the layer does not record or that the overview names under another name of the same number.

use build_log_model::{
    Axis, BuildSource, ChannelDescriptor, ChannelKind, ColumnRequest, Error, ErrorKind, LaserKey,
    LaserParameters, LaserRows, LayerId, Precision, ReadContext, SelectedColumn,
};

use crate::bits_grid::{BitsGridLookup, GridUnusable};
use crate::correction_inputs::{
    resolve_correction_inputs, CorrectionInputs, CorrectionKind, CorrectionRequest,
    CorrectionUnavailable, PositionStream, PositionStreams, StoredXyWidths,
};
use crate::laser_facts::{lacks_the_state_channel, with_facts, LaserFacts, RowsOnce};
use crate::stage::Stage;
use crate::xy_correction::{CorrectedXy, XyCorrection};

/// The overrides of the user that a BitsGrid does not use: it does not rotate the codes and does not scale them by a field size.
const IGNORED_BY_BITS_GRID: [&str; 3] = ["field_size_x_mm", "field_size_y_mm", "rotation_deg"];

/// **What the correction did**, for a caller that shows it (Vision's sidebar): the kind that was applied, and the overrides that the user set and that this kind does not use.
///
/// **The kind is always the one that was asked for:** the library never applies another (it says why it cannot), so there is no "requested" beside it that could differ.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    kind: CorrectionKind,
    ignored_overrides: Vec<&'static str>,
}

impl Applied {
    /// The kind of correction that was applied.
    pub fn kind(&self) -> CorrectionKind {
        self.kind
    }

    /// The names (as [`CorrectionOverride::values`](build_log_model::CorrectionOverride::values) gives them) of the overrides that the user set and that the applied kind does not use: for a
    /// BitsGrid, the field sizes and the rotation. In name order.
    pub fn ignored_overrides(&self) -> &[&'static str] {
        &self.ignored_overrides
    }
}

/// The corrected X and Y of one laser in one layer, with what they were made from. At the stage [`Stage::Corrected`]: the codes have been corrected and converted, and not shifted in time.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectedLaser {
    layer: LayerId,
    laser: LaserKey,
    n: usize,
    commanded: Option<CorrectedXy>,
    actual: Option<CorrectedXy>,
    correction: XyCorrection,
    applied: Applied,
}

impl CorrectedLaser {
    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn laser(&self) -> &LaserKey {
        &self.laser
    }

    /// How many rows each stream that is given has: the shortest of the streams that are given.
    pub fn n(&self) -> usize {
        self.n
    }

    /// The commanded stream, or `None` if it was not asked for or has no X and Y rows after the selection.
    pub fn commanded(&self) -> Option<&CorrectedXy> {
        self.commanded.as_ref()
    }

    /// The actual stream, or `None` if it was not asked for or has no X and Y rows after the selection.
    pub fn actual(&self) -> Option<&CorrectedXy> {
        self.actual.as_ref()
    }

    /// The stage these values are at.
    pub fn stage(&self) -> Stage {
        Stage::Corrected
    }

    /// What was applied.
    pub fn applied(&self) -> &Applied {
        &self.applied
    }

    /// What the correction was made from: every value with its origin, and the findings (the narrower-dataset rule, the mirror rule).
    pub fn inputs(&self) -> &CorrectionInputs {
        self.correction.inputs()
    }

    /// The correction itself, which a caller may apply to more codes.
    pub fn correction(&self) -> &XyCorrection {
        &self.correction
    }

    /// The grid that the codes were looked up in (a BitsGrid), to **keep and hand to the next layer of this laser** (see the module documentation). Cheap to clone.
    pub fn grid(&self) -> Option<&BitsGridLookup> {
        self.correction.grid()
    }

    /// The two streams, **commanded then actual, moved out**: a caller that keeps the vectors does not copy them (the Z has the same, [`ConvertedZ::into_outcomes`](crate::z_access::ConvertedZ::into_outcomes)).
    /// A stream that was not asked for, or has no X and Y rows after the selection, is `None` in its place.
    ///
    /// This consumes the result, so what a caller wants of the rest of it (`n`, `applied`, `inputs`, [`grid`](Self::grid), which of the streams are given) is read **before** it. Each
    /// [`CorrectedXy`] gives its own vectors away in turn with [`CorrectedXy::into_parts`].
    pub fn into_streams(self) -> (Option<CorrectedXy>, Option<CorrectedXy>) {
        (self.commanded, self.actual)
    }
}

fn commanded_kind(axis: Axis) -> ChannelKind {
    ChannelKind::CommandedPosition { axis }
}

fn actual_kind(axis: Axis) -> ChannelKind {
    ChannelKind::ActualPosition { axis }
}

/// The values of a position channel of the laser, at `f64`, through the rows chosen once; `None` if the laser has no such channel in the layer.
fn read_position(
    source: &dyn BuildSource,
    layer: LayerId,
    laser: &LaserKey,
    channels: &[ChannelDescriptor],
    kind: ChannelKind,
    rows: &LaserRows,
    context: &ReadContext,
) -> Result<Option<Vec<f64>>, Error> {
    let Some(channel) = channels.iter().find(|c| c.kind == kind) else {
        return Ok(None);
    };
    let request = ColumnRequest::new(layer, Some(laser.clone()), channel.key.clone())
        .with_precision(Precision::F64);
    let SelectedColumn { values, .. } = source.read_rows(&request, rows, context)?;
    // the column's own buffer when no one else holds it, a copy when something does: the codes are converted in place, and nothing is copied for it
    let codes = values.into_f64_vec().ok_or_else(|| {
        Error::new(ErrorKind::Corrupt {
            detail: "a position read at f64 did not come back as f64".to_string(),
        })
    })?;
    Ok(Some(codes))
}

/// The correction of one laser's X and Y in one layer, for a [`CorrectionRequest`]. See the module documentation for what it does and does not decide.
///
/// `lookup` is a BitsGrid's lookup that the caller kept from an earlier layer **of the same laser and the same grid assumptions**: it is used as it is and the grid is not read. `None` reads the
/// grid. It is ignored for any other kind.
///
/// `Ok(Err(..))` is a laser with no correction, with the reason. The checks are in this order, and the first that fails is the reason: the kind is served, the laser is in the layer, at least one stream is
/// asked for, the selection can be applied to the laser, a stream that was asked for has its X and Y rows, then (for a BitsGrid) the grid can be made, then the numbers are resolved.
/// `Err(..)` is a real failure: a layer or a laser that the build does not hold, a corrupt file, a failed read, or a read that was cancelled.
pub fn correct_xy(
    source: &dyn BuildSource,
    request: &CorrectionRequest,
    lookup: Option<&BitsGridLookup>,
    context: &ReadContext,
) -> Result<Result<CorrectedLaser, CorrectionUnavailable>, Error> {
    // a kind that is not served needs nothing from the file
    let kind = request.assumptions().kind();
    if !kind.is_supported() {
        return Ok(Err(CorrectionUnavailable::NotSupported(kind)));
    }
    let (layer, laser) = (request.layer(), request.laser());
    with_facts(source, layer, laser, |facts| {
        let rows = RowsOnce::new(source, layer, laser, request.selection(), context);
        correct_xy_in(source, request, lookup, context, facts, &rows)
    })
}

/// [`correct_xy`] over the laser's facts and rows that the caller has: **the part of the work that a composite shares with the Z** (see [`crate::position_access`]). The checks are in the same order.
pub(crate) fn correct_xy_in(
    source: &dyn BuildSource,
    request: &CorrectionRequest,
    lookup: Option<&BitsGridLookup>,
    context: &ReadContext,
    facts: &LaserFacts<'_>,
    rows_once: &RowsOnce<'_>,
) -> Result<Result<CorrectedLaser, CorrectionUnavailable>, Error> {
    let assumptions = request.assumptions();
    let kind = assumptions.kind();
    if !kind.is_supported() {
        return Ok(Err(CorrectionUnavailable::NotSupported(kind)));
    }
    let layer = request.layer();
    let laser = request.laser();
    let parameters = facts.parameters;
    let Some(found) = facts.found else {
        return Ok(Err(CorrectionUnavailable::LaserNotInLayer));
    };

    let asked = assumptions.streams();
    if !asked.has(PositionStream::Commanded) && !asked.has(PositionStream::Actual) {
        return Ok(Err(CorrectionUnavailable::NoPositionStream));
    }

    // the rows of the laser, chosen once (by whichever part asks first)
    let rows = match rows_once.get() {
        Ok(rows) => rows,
        // "needs a state" only when the layer records no state channel for the laser; one that it records and cannot be read is a failure of the rows
        Err(error) if lacks_the_state_channel(&error, found) => {
            return Ok(Err(CorrectionUnavailable::FilterNeedsState))
        }
        Err(error) => return Err(error),
    };

    // each stream that was asked for and has both its X and its Y rows is given; the codes are read once
    let mut streams: Vec<(PositionStream, Vec<f64>, Vec<f64>)> = Vec::new();
    for (stream, kind_of) in [
        (
            PositionStream::Commanded,
            commanded_kind as fn(Axis) -> ChannelKind,
        ),
        (PositionStream::Actual, actual_kind),
    ] {
        if !asked.has(stream) {
            continue;
        }
        let x = read_position(
            source,
            layer,
            laser,
            &found.channels,
            kind_of(Axis::X),
            rows,
            context,
        )?;
        let y = read_position(
            source,
            layer,
            laser,
            &found.channels,
            kind_of(Axis::Y),
            rows,
            context,
        )?;
        if let (Some(x), Some(y)) = (x, y) {
            // a stream is given when it has rows of both its X and its Y after the selection
            if x.len().min(y.len()) > 0 {
                streams.push((stream, x, y));
            }
        }
    }
    let Some(n) = streams.iter().map(|(_, x, y)| x.len().min(y.len())).min() else {
        return Ok(Err(CorrectionUnavailable::NoPositionRows));
    };
    let given = PositionStreams::new(
        streams
            .iter()
            .any(|(s, _, _)| *s == PositionStream::Commanded),
        streams.iter().any(|(s, _, _)| *s == PositionStream::Actual),
    );

    // a BitsGrid's grid is made before the numbers are resolved, as Vision's reader makes it
    let lookup = match kind {
        CorrectionKind::BitsGrid => match lookup {
            Some(kept) => Some(kept.clone()),
            None => {
                let Some(grid) = assumptions.grid() else {
                    return Ok(Err(CorrectionUnavailable::Grid(GridUnusable::NotGiven)));
                };
                let empty = LaserParameters::new();
                let file = parameters.unwrap_or(&empty);
                match BitsGridLookup::read(source, laser, file, grid, context) {
                    Ok(lookup) => Some(lookup),
                    Err(reason) => {
                        // a read that was cancelled is not an unusable grid
                        context.check_cancelled()?;
                        return Ok(Err(CorrectionUnavailable::Grid(reason)));
                    }
                }
            }
        },
        _ => None,
    };

    // the numbers, for the streams that are given (the mirror rule)
    let widths = StoredXyWidths::of_channels(&found.channels);
    let effective = (*assumptions).with_streams(given);
    let inputs =
        match resolve_correction_inputs(parameters, &widths, request.overrides(), &effective) {
            Ok(inputs) => inputs,
            Err(unavailable) => return Ok(Err(unavailable)),
        };
    let correction = match lookup {
        Some(lookup) => XyCorrection::with_grid(inputs, lookup),
        None => XyCorrection::new(inputs),
    };
    let correction = match correction {
        Ok(correction) => correction,
        Err(unavailable) => return Ok(Err(unavailable)),
    };

    // each stream, truncated to the shortest and corrected in place
    let mut commanded = None;
    let mut actual = None;
    for (stream, mut x, mut y) in streams {
        x.truncate(n);
        y.truncate(n);
        correction
            .correct_in_place(stream, &mut x, &mut y)
            .expect("the streams were cut to the same length");
        let corrected = Some(CorrectedXy::new(stream, x, y));
        match stream {
            PositionStream::Commanded => commanded = corrected,
            PositionStream::Actual => actual = corrected,
        }
    }

    let ignored_overrides = if kind == CorrectionKind::BitsGrid {
        request
            .overrides()
            .values()
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| IGNORED_BY_BITS_GRID.contains(name))
            .collect()
    } else {
        Vec::new()
    };
    Ok(Ok(CorrectedLaser {
        layer,
        laser: laser.clone(),
        n,
        commanded,
        actual,
        correction,
        applied: Applied {
            kind,
            ignored_overrides,
        },
    }))
}
