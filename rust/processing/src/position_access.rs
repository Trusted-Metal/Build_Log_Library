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

//! A laser's **whole position from a file**: its X and Y corrected, its Z converted, **on the same rows** (IP-28 phase L3e; decisions D28-9, D28-10 and D28-15; requirement BL-PR-03).
//!
//! * **Layer:** Processing. It reads through the Model's `BuildSource`, so it runs on any source (a file, an archive, the mock) and needs no HDF5.
//! * **Requirement:** BL-PR-03 (the result says what was applied and where each value came from; what cannot be made says why).
//!
//! [`laser_position`] is [`correct_xy`](crate::xy_access::correct_xy) and [`convert_z`](crate::z_access::convert_z) **called once, over one choice of the laser's rows**. A consumer that wants a
//! laser's position asks once and holds one library type, [`LaserPosition`], instead of composing two results itself.
//!
//! # What the composite adds, and what it leaves alone
//!
//! * **The rows are chosen once.** The X, the Y and the Z of a laser are the same samples because they are cut with the same rows. Asked separately, each accessor would choose them, and a selection
//!   that filters on the laser's state would read the state twice; here it is read once, whichever part asks first. **The same selection serves both parts** (a [`PositionRequest`] has one), so
//!   the two cannot disagree.
//! * **The layer and the laser's parameters are looked up once.**
//! * **Each part keeps its own result.** The X and Y are `Ok(CorrectedLaser)` or the reason they cannot be made; the Z is `Ok(ConvertedZ)` or its reason. **A laser whose X and Y cannot be made
//!   still has its Z, and the other way round.** Whether such a laser is served whole is **not** the library's to say (decisions D28-9 and D28-12): Vision takes the three axes of a laser from the
//!   library or from its own path, and decides by looking at both parts.
//! * **What is shared fails together.** A layer that the build does not hold, a read that was cancelled, or a failure of the rows (or of a read of the X and Y) is an error of the whole call: the
//!   laser has no position to speak of. A laser that the layer does not record, or a selection that needs a state the laser lacks, is an absence **of each part** (the two say the same thing in
//!   their own words).
//! * **The streams asked for are the same for both parts** (the request has one), and each part otherwise decides what it always decides: see the two accessors.

use build_log_model::{
    BuildSource, CorrectionOverride, Error, LaserKey, LayerId, ReadContext, ReadSelection,
    ZCalibrationOverride,
};

use crate::bits_grid::BitsGridLookup;
use crate::correction_inputs::{
    CorrectionAssumptions, CorrectionRequest, CorrectionUnavailable, PositionStreams,
};
use crate::laser_facts::{with_facts, RowsOnce};
use crate::spot_size_access::ZAssumptions;
use crate::xy_access::{correct_xy_in, CorrectedLaser};
use crate::z_access::{convert_z_in, ConvertedZ, ZRequest, ZUnavailable};

/// The position of one laser in one layer, asked for: an immutable value that compares and hashes (so it can key a cache). It holds **what the two parts share** (the layer, the laser, the
/// selection and the streams) once, and what each part needs on its own.
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PositionRequest {
    layer: LayerId,
    laser: LaserKey,
    selection: ReadSelection,
    streams: PositionStreams,
    correction: CorrectionAssumptions,
    overrides: CorrectionOverride,
    z_assumptions: ZAssumptions,
    z_override: ZCalibrationOverride,
}

impl PositionRequest {
    /// A request for both streams and every row of the laser, with no override. **The caller's answers are required for both parts:** there is no request without them. The streams of
    /// `correction` are replaced by the request's own (see [`with_streams`](Self::with_streams)).
    pub fn new(
        layer: LayerId,
        laser: LaserKey,
        correction: CorrectionAssumptions,
        z: ZAssumptions,
    ) -> Self {
        PositionRequest {
            layer,
            laser,
            selection: ReadSelection::new(),
            streams: PositionStreams::both(),
            correction,
            overrides: CorrectionOverride::new(),
            z_assumptions: z,
            z_override: ZCalibrationOverride::new(),
        }
    }

    /// The rows: a stride and which rows of the laser's state to keep. **One selection for both parts**, so that they are the same samples.
    pub fn with_selection(mut self, selection: ReadSelection) -> Self {
        self.selection = selection;
        self
    }

    /// Which streams (commanded and actual) to read, **for the X and Y and for the Z alike**.
    pub fn with_streams(mut self, streams: PositionStreams) -> Self {
        self.streams = streams;
        self
    }

    /// The user's overrides of the X and Y correction, **as the user set them**.
    pub fn with_override(mut self, overrides: CorrectionOverride) -> Self {
        self.overrides = overrides;
        self
    }

    /// The user's overrides of the Z calibration, **as the user set them**.
    pub fn with_z_override(mut self, overrides: ZCalibrationOverride) -> Self {
        self.z_override = overrides;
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

    pub fn streams(&self) -> PositionStreams {
        self.streams
    }

    /// The request of the X and Y part: this request's laser, selection, streams and overrides, with the caller's assumptions of the correction.
    pub fn correction_request(&self) -> CorrectionRequest {
        CorrectionRequest::new(
            self.layer,
            self.laser.clone(),
            self.correction.with_streams(self.streams),
        )
        .with_selection(self.selection)
        .with_override(self.overrides.clone())
    }

    /// The request of the Z part: this request's laser, selection and streams, with the user's Z overrides and the caller's Z assumptions.
    pub fn z_request(&self) -> ZRequest {
        ZRequest::new(self.layer, self.laser.clone(), self.z_assumptions)
            .with_selection(self.selection)
            .with_z_override(self.z_override.clone())
            .with_streams(self.streams)
    }
}

/// The position of one laser in one layer: its corrected X and Y and its converted Z, **each with its own result**. At the stages [`Stage::Corrected`](crate::stage::Stage::Corrected) (the X and Y)
/// and [`Stage::Physical`](crate::stage::Stage::Physical) (the Z): not shifted in time.
// constructed-by: library
// bulk-container: holds the corrected X and Y and the converted Z of a laser
#[derive(Debug, Clone, PartialEq)]
pub struct LaserPosition {
    layer: LayerId,
    laser: LaserKey,
    xy: Result<CorrectedLaser, CorrectionUnavailable>,
    z: Result<ConvertedZ, ZUnavailable>,
}

impl LaserPosition {
    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn laser(&self) -> &LaserKey {
        &self.laser
    }

    /// The corrected X and Y, or why they cannot be made.
    pub fn xy(&self) -> &Result<CorrectedLaser, CorrectionUnavailable> {
        &self.xy
    }

    /// The converted Z, or why it cannot be made.
    pub fn z(&self) -> &Result<ConvertedZ, ZUnavailable> {
        &self.z
    }

    /// The two parts, X and Y then Z, **moved out**: a caller that keeps the vectors does not copy them.
    #[allow(clippy::type_complexity)]
    pub fn into_parts(
        self,
    ) -> (
        Result<CorrectedLaser, CorrectionUnavailable>,
        Result<ConvertedZ, ZUnavailable>,
    ) {
        (self.xy, self.z)
    }
}

/// The position of one laser in one layer, for a [`PositionRequest`]: the corrected X and Y and the converted Z, **cut with the same rows, chosen once**. See the module documentation.
///
/// `lookup` is a BitsGrid's lookup that the caller kept from an earlier layer of the same laser (see [`correct_xy`](crate::xy_access::correct_xy)); `None` reads the grid.
///
/// `Err(..)` is a real failure of what the parts share, or of the X and Y; each part's own absences are in the result. A layer that the build does not hold is an error.
pub fn laser_position(
    source: &dyn BuildSource,
    request: &PositionRequest,
    lookup: Option<&BitsGridLookup>,
    context: &ReadContext,
) -> Result<LaserPosition, Error> {
    let (layer, laser) = (request.layer(), request.laser());
    let xy_request = request.correction_request();
    let z_request = request.z_request();
    with_facts(source, layer, laser, |facts| {
        let rows = RowsOnce::new(source, layer, laser, request.selection(), context);
        let xy = correct_xy_in(source, &xy_request, lookup, context, facts, &rows)?;
        let z = convert_z_in(source, &z_request, context, facts, &rows)?;
        Ok(LaserPosition {
            layer,
            laser: laser.clone(),
            xy,
            z,
        })
    })
}
