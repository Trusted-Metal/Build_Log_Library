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

//! The power of a laser **from a file, converted from volts to watts by a conversion the caller gives**: the accessor (IP-30 phase 30D; decisions D30-1 to D30-6; requirement BL-PR-03).
//!
//! * **Layer:** Processing. It reads through the Model's `BuildSource`, so it runs on any source (a file, an archive, the mock) and needs no HDF5.
//! * **Requirement:** BL-PR-03 (the result says what it was made from; what cannot be made says why).
//!
//! [`convert_power`] takes a [`PowerRequest`] and **does everything that turns a laser's recorded power into the values a consumer shows**: it chooses the laser's rows once with the request's
//! selection (the same selection, so the same rows, as the position accessors take), reads the laser's power through them, and converts them with the conversion the request carries
//! ([`crate::power_conversion`]). It has the shape of [`convert_z`](crate::z_access::convert_z): `Ok(Err(..))` is an expected absence, which a caller shows and goes on from; `Err(..)` is a real
//! failure.
//!
//! # What it decides, and what it does not
//!
//! * **The conversion is the request's, and it is required** (decisions D30-4 and D30-5): the user's override, the file's equation, a machine's fallback and "show the volts as they are" are all
//!   built by the consumer and passed in. **The library chooses none of them and holds no number and no vendor name.** A request that carries [`PowerConversion::Unchanged`] returns the volts as
//!   stored, and says so ([`ConvertedPower::stage`] is [`Stage::Raw`] then, and [`Stage::Physical`] when a conversion was applied).
//! * **The conversion is checked once, before any read** (decision D30-2): a conversion that is refused ([`PowerRefusal`]) is the laser's reason ([`PowerUnavailable::ConversionRefused`]), and
//!   nothing is read. **The library does not repair**: it never falls back to another conversion, and which one to try next is the consumer's policy.
//! * **No cut to a common length.** The power comes back at the length its own column gives through the rows (a stride follows the column, a state filter keeps the rows below it): a power
//!   shorter than the position is **no error**, it is shorter. What that means is Vision's rule (a power whose length differs from the position's is unusable, and its column is NaN).
//! * **No shift** (the time shift moves positions only), **no default**, **no placeholder** for power that is not there, and no decision about what an absent power means for the laser.
//! * **Power is its own accessor** (decision D30-3), served independently of the position: a laser whose power cannot be had still has its X, Y and Z, and the other way round.
//!
//! # Where the facts come from
//!
//! As the other accessors do it: **the one layer that is asked about is read, and no other**. Whether the laser is recorded in the layer, and whether it has a power channel there, is what that
//! layer says.

use std::hash::{Hash, Hasher};

use build_log_model::{
    BuildSource, ChannelDescriptor, ChannelKind, ColumnRequest, EquationKind, Error, ErrorKind,
    LaserKey, LaserRows, LayerId, NativeIndex, Precision, ReadContext, ReadSelection,
    SelectedColumn,
};

use crate::laser_facts::{column_cannot_be_read, lacks_the_state_channel, with_layer_facts};
use crate::power_conversion::{PowerConversion, PowerConverter, PowerRefusal};
use crate::stage::Stage;

// ---------------------------------------------------------------- the request

/// What a conversion asks for, as a value that compares and hashes: the numbers by their bits (so a NaN equals itself, and `-0.0` is not `0.0`, as two requests for different numbers should be).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ConversionKey {
    Equation {
        kind: EquationKind,
        constants: Vec<(String, u64)>,
    },
    Line {
        slope: u64,
        intercept: u64,
    },
    Unchanged,
}

fn conversion_key(conversion: &PowerConversion) -> ConversionKey {
    match conversion {
        PowerConversion::Equation(equation) => ConversionKey::Equation {
            kind: equation.kind.clone(),
            constants: equation
                .constants
                .iter()
                .map(|constant| (constant.name.clone(), constant.value.to_bits()))
                .collect(),
        },
        PowerConversion::Line { slope, intercept } => ConversionKey::Line {
            slope: slope.to_bits(),
            intercept: intercept.to_bits(),
        },
        PowerConversion::Unchanged => ConversionKey::Unchanged,
    }
}

/// The power of one laser in one layer, asked for: an immutable value that compares and hashes (so it can key a cache). Two requests are the same when they ask for the same layer, laser, rows and
/// conversion, **the constants of an equation being compared in the order given** (a request that lists them in another order is another key, and costs a miss and no wrong answer).
// constructed-by: caller-options
#[derive(Debug, Clone)]
pub struct PowerRequest {
    layer: LayerId,
    laser: LaserKey,
    selection: ReadSelection,
    conversion: PowerConversion,
}

impl PowerRequest {
    /// A request for every row of the laser, converted by `conversion`. **The conversion is required:** there is no request without one, and no default for it.
    pub fn new(layer: LayerId, laser: LaserKey, conversion: PowerConversion) -> Self {
        PowerRequest {
            layer,
            laser,
            selection: ReadSelection::new(),
            conversion,
        }
    }

    /// The rows to convert: a stride and which rows of the laser's state to keep. The same selection that the position requests take, so that the power and the position of a laser are the same
    /// rows.
    pub fn with_selection(mut self, selection: ReadSelection) -> Self {
        self.selection = selection;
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

    pub fn conversion(&self) -> &PowerConversion {
        &self.conversion
    }

    fn key(&self) -> (LayerId, &LaserKey, &ReadSelection, ConversionKey) {
        (
            self.layer,
            &self.laser,
            &self.selection,
            conversion_key(&self.conversion),
        )
    }
}

impl PartialEq for PowerRequest {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for PowerRequest {}

impl Hash for PowerRequest {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

// ---------------------------------------------------------------- what comes out

/// Why a laser has no power. An expected absence, with its reason: a caller shows it and goes on with the other lasers.
// open-domain: the reasons grow with the sources and the conversions; a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PowerUnavailable {
    /// The laser is not recorded in the layer.
    LaserNotInLayer,
    /// The request's conversion cannot be evaluated, and the reason is the conversion's own. **Nothing was read.**
    ConversionRefused(PowerRefusal),
    /// The selection keeps only laser-on or only laser-off rows, and the laser has no state channel in the layer to say which they are.
    FilterNeedsState,
    /// The layer records no power channel for the laser. (Vision: the power column is NaN, and the laser's power is marked unavailable.)
    NoChannel,
    /// The power dataset is in the layer and could not be read. `reason` is the source's own account. (Vision: the same, with a note.)
    Unreadable { reason: String },
}

impl std::fmt::Display for PowerUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PowerUnavailable::LaserNotInLayer => f.write_str("the laser is not recorded in the layer"),
            PowerUnavailable::ConversionRefused(refusal) => {
                write!(f, "the power cannot be converted: {refusal}")
            }
            PowerUnavailable::FilterNeedsState => f.write_str(
                "the selection keeps laser-on or laser-off rows and the laser has no state channel in the layer",
            ),
            PowerUnavailable::NoChannel => {
                f.write_str("the layer records no power channel for the laser")
            }
            PowerUnavailable::Unreadable { reason } => {
                write!(f, "the power dataset could not be read: {reason}")
            }
        }
    }
}

impl std::error::Error for PowerUnavailable {}

/// The power of one laser in one layer, converted: the values, the native index of each row, and the conversion they were made with.
// constructed-by: library
// bulk-container: holds the converted values of one laser's power
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertedPower {
    layer: LayerId,
    laser: LaserKey,
    values: Vec<f32>,
    rows: NativeIndex,
    conversion: PowerConversion,
}

impl ConvertedPower {
    pub fn layer(&self) -> LayerId {
        self.layer
    }

    pub fn laser(&self) -> &LaserKey {
        &self.laser
    }

    /// The values, in the order of the rows: **watts when a conversion was applied, and the volts as they were recorded when the conversion was [`PowerConversion::Unchanged`]** (the
    /// [`stage`](ConvertedPower::stage) says which).
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// How many samples the laser's power has.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The native index of each sample: where in the stored column it was.
    pub fn rows(&self) -> &NativeIndex {
        &self.rows
    }

    /// The conversion that the values were made with, as the request gave it: **where it came from (the user, the file, a machine) is the caller's knowledge**, and the library does not guess it.
    pub fn conversion(&self) -> &PowerConversion {
        &self.conversion
    }

    /// The stage these values are at: [`Stage::Physical`] when a conversion was applied, [`Stage::Raw`] when the conversion was [`PowerConversion::Unchanged`] and nothing was converted. Not
    /// shifted in time either way.
    pub fn stage(&self) -> Stage {
        match self.conversion {
            PowerConversion::Unchanged => Stage::Raw,
            _ => Stage::Physical,
        }
    }

    /// The values and their rows, **moved out**: no copy is made.
    pub fn into_parts(self) -> (Vec<f32>, NativeIndex) {
        (self.values, self.rows)
    }
}

// ---------------------------------------------------------------- the accessor

/// The channel of a laser that holds its power.
fn power_channel(channels: &[ChannelDescriptor]) -> Option<&ChannelDescriptor> {
    channels
        .iter()
        .find(|channel| channel.kind == ChannelKind::LaserPower)
}

/// The kept values of a power channel, read through the laser's rows at `f32` (as Vision reads them) and converted straight from the read buffer, with the native index of each. **One new buffer is
/// made, the converted values**: the read's own is only looked at.
fn read_converted(
    source: &dyn BuildSource,
    layer: LayerId,
    laser: &LaserKey,
    channel: &ChannelDescriptor,
    rows: &LaserRows,
    converter: &PowerConverter,
    context: &ReadContext,
) -> Result<(Vec<f32>, NativeIndex), Error> {
    let request = ColumnRequest::new(layer, Some(laser.clone()), channel.key.clone())
        .with_precision(Precision::F32);
    let SelectedColumn {
        values,
        native_index,
        ..
    } = source.read_rows(&request, rows, context)?;
    let volts = values.as_f32().ok_or_else(|| {
        Error::new(ErrorKind::Corrupt {
            detail: "a power read at f32 did not come back as f32".to_string(),
        })
    })?;
    Ok((converter.convert(volts), native_index))
}

/// The power of one laser in one layer, converted by the request's conversion. See the module documentation for what it does and does not decide.
///
/// `Ok(Err(..))` is a laser with no power, with the reason. The checks are in this order, and the first that fails is the reason: the laser is in the layer, the conversion can be evaluated,
/// the selection can be applied to the laser, the layer records a power channel for it, the channel can be read. `Err(..)` is a real failure: a layer or a laser that the build does not hold, a
/// failure of the rows, a read that was cancelled.
pub fn convert_power(
    source: &dyn BuildSource,
    request: &PowerRequest,
    context: &ReadContext,
) -> Result<Result<ConvertedPower, PowerUnavailable>, Error> {
    let (layer, laser) = (request.layer(), request.laser());
    // the power needs no calibration, so only the layer is asked about the laser (the build only for a laser that the layer does not record)
    with_layer_facts(source, layer, laser, |found| {
        let Some(found) = found else {
            return Ok(Err(PowerUnavailable::LaserNotInLayer));
        };

        // the conversion is checked once, before anything is read
        let converter = match PowerConverter::new(request.conversion()) {
            Ok(converter) => converter,
            Err(refusal) => return Ok(Err(PowerUnavailable::ConversionRefused(refusal))),
        };

        // the rows of the laser, chosen once
        let rows = match source.laser_rows(layer, laser, request.selection(), context) {
            Ok(rows) => rows,
            // "needs a state" only when the layer records no state channel for the laser; a state channel that the layer records and whose dataset cannot be read is a failure of the rows,
            // with the source's own reason
            Err(error) if lacks_the_state_channel(&error, found) => {
                return Ok(Err(PowerUnavailable::FilterNeedsState))
            }
            Err(error) => return Err(error),
        };

        let Some(channel) = power_channel(&found.channels) else {
            return Ok(Err(PowerUnavailable::NoChannel));
        };
        let (values, native_index) =
            match read_converted(source, layer, laser, channel, &rows, &converter, context) {
                Ok(read) => read,
                Err(error) if column_cannot_be_read(error.kind()) => {
                    return Ok(Err(PowerUnavailable::Unreadable {
                        reason: error.to_string(),
                    }))
                }
                Err(error) => return Err(error),
            };
        Ok(Ok(ConvertedPower {
            layer,
            laser: laser.clone(),
            values,
            rows: native_index,
            conversion: request.conversion().clone(),
        }))
    })
}
