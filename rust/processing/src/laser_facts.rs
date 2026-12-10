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

//! What every accessor of a laser's samples needs first, **and that the composite shares between its two parts** (IP-28 phase L3e, decision D28-15).
//!
//! * **Layer:** Processing, private to the crate. It reads through the Model's `BuildSource`.
//!
//! * [`with_facts`]: what the one layer that is asked about says of the laser (whether it records it, and its channels) and the laser's parameters from the build's overview, **with no other layer
//!   walked**. A body runs over them, so they are read once for however many parts need them.
//! * [`with_layer_facts`]: the same without the parameters, for an accessor that needs no calibration (the power). **It asks for no overview and no build for a laser that the layer records**, so
//!   a laser whose calibration the overview names by another name of the same number does not make a lazy source read every layer, and a damaged layer elsewhere does not fail the request.
//! * [`RowsOnce`]: the laser's rows, **chosen the first time a part asks and kept for the next**. The rows are what makes the X, the Y and the Z of a laser the same samples; choosing them reads the
//!   laser's state when the selection filters on it, so a composite that chose them once for its two parts reads the state once.

use std::cell::OnceCell;

use build_log_model::{
    BuildSource, ChannelKind, Error, ErrorKind, LaserInLayer, LaserKey, LaserParameters, LaserRows,
    LayerId, ReadContext, ReadSelection,
};

use crate::spot_size_access::parameters_in;

/// What the layer and the overview say of one laser.
pub(crate) struct LaserFacts<'a> {
    /// The laser as the layer records it (its channels), or `None` if the layer does not record it.
    pub(crate) found: Option<&'a LaserInLayer>,
    /// The laser's parameters, or `None` for a laser with no snapshot.
    pub(crate) parameters: Option<&'a LaserParameters>,
}

/// Runs `body` over what the layer and the overview say of `laser`. **The one layer that is asked about is read, and no other:** the parameters of a laser that the layer records come from the
/// build's overview, and the build itself (which reads every layer the first time on a lazy source) is asked only for a laser that the layer does not record (see
/// [`parameters_in`]). A layer that the build does not hold is an error.
pub(crate) fn with_facts<R>(
    source: &dyn BuildSource,
    layer: LayerId,
    laser: &LaserKey,
    body: impl FnOnce(&LaserFacts<'_>) -> Result<R, Error>,
) -> Result<R, Error> {
    let detail = source.layer_meta(layer)?;
    let found = detail
        .lasers
        .iter()
        .find(|candidate| &candidate.key == laser);
    let overview = source.overview()?;
    let own_parameters = parameters_in(source, &overview, laser, found.is_some())?;
    let facts = LaserFacts {
        found,
        parameters: own_parameters.as_deref(),
    };
    body(&facts)
}

/// Runs `body` over the laser as the one layer that is asked about records it (`None` if it does not), **and over nothing else**: no parameters are resolved, so no overview is asked for and the
/// build is not asked for a laser that the layer records. **Only a laser that the layer does not record asks the build**, which says whether the laser is recorded in another layer (an absence, for
/// the body to report) or not at all (an error), as [`with_facts`] does. A layer that the build does not hold is an error.
pub(crate) fn with_layer_facts<R>(
    source: &dyn BuildSource,
    layer: LayerId,
    laser: &LaserKey,
    body: impl FnOnce(Option<&LaserInLayer>) -> Result<R, Error>,
) -> Result<R, Error> {
    let detail = source.layer_meta(layer)?;
    let found = detail
        .lasers
        .iter()
        .find(|candidate| &candidate.key == laser);
    if found.is_none() {
        let overview = source.overview()?;
        parameters_in(source, &overview, laser, false)?;
    }
    body(found)
}

/// Whether a failed read of one column is a column that cannot be read (a series or a channel without values, and the laser's other values still good), and not a failure of the source or the
/// request: a dataset that is in the layer and cannot be read ([`ErrorKind::IoError`], [`ErrorKind::Corrupt`] or [`ErrorKind::NotPresent`]). **A read that was cancelled, a source that is closed
/// and a budget that is exceeded are not** (they stop the whole read), and so is anything else.
pub(crate) fn column_cannot_be_read(kind: &ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::IoError { .. } | ErrorKind::Corrupt { .. } | ErrorKind::NotPresent { .. }
    )
}

/// Whether a failure to choose a laser's rows means that the laser has **no state channel in the layer**, which a selection that filters on the state needs: the source says that the state is
/// not present **and** the layer records no state channel for the laser. **A state channel that the layer records, and whose dataset cannot be read, is a failure of the rows**: the source's own
/// error is the answer for the caller to see, and it is not this.
pub(crate) fn lacks_the_state_channel(error: &Error, found: &LaserInLayer) -> bool {
    matches!(error.kind(), ErrorKind::NotPresent { .. })
        && !found
            .channels
            .iter()
            .any(|channel| channel.kind == ChannelKind::LaserState)
}

/// A laser's rows for a selection, chosen **once**: on the first [`get`](RowsOnce::get) and never again, whichever and however many parts ask. The error of a choice that failed is kept too,
/// so every part sees the same outcome.
pub(crate) struct RowsOnce<'a> {
    source: &'a dyn BuildSource,
    layer: LayerId,
    laser: &'a LaserKey,
    selection: &'a ReadSelection,
    context: &'a ReadContext,
    chosen: OnceCell<Result<LaserRows, Error>>,
}

impl<'a> RowsOnce<'a> {
    pub(crate) fn new(
        source: &'a dyn BuildSource,
        layer: LayerId,
        laser: &'a LaserKey,
        selection: &'a ReadSelection,
        context: &'a ReadContext,
    ) -> Self {
        RowsOnce {
            source,
            layer,
            laser,
            selection,
            context,
            chosen: OnceCell::new(),
        }
    }

    /// The rows, chosen by the first call and kept for the next, or the error that the choice gave.
    pub(crate) fn get(&self) -> Result<&LaserRows, Error> {
        self.chosen
            .get_or_init(|| {
                self.source
                    .laser_rows(self.layer, self.laser, self.selection, self.context)
            })
            .as_ref()
            .map_err(Error::clone)
    }
}
