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

//! The correction grids of a laser, as recorded (IP-24 phase 24B; decision D24-11; requirements V:CP-11 and BL-CD-03): the descriptor that the metadata holds, a request for a grid's values, and the values
//! that come back.
//!
//! * **Layer:** the Model: plain types, no I/O, no HDF5, and nothing that names a group or path of a file. **Group (decision G1):** shared.
//! * **Constructed by:** the library (`CorrectionGrid`, `GridData`); caller options (`GridRequest`).
//! * **Requirement:** V:CP-11 (the correction inputs are complete and explicit), BL-CD-03 (bulk data only through an accessor).
//!
//! # What this module claims, and what it does not
//!
//! * **A grid is described by the metadata and its values are read through [`ColumnSource::read_grid`](crate::ColumnSource::read_grid).** A laser's parameters list its grids
//!   ([`LaserParameters::grids`](crate::LaserParameters::grids)); a request names the laser and the grid by **the name the file spells**, and the whole grid comes back. A grid is about a megabyte,
//!   so there is no range, and nothing is cached.
//! * **The values are as stored**: in the type the file holds them (`float64`, `int32`, ...) and **row-major in the extents as the file stores them**, the last index running fastest. Nothing is
//!   converted, scaled, repaired or interpolated. **A value that is not a number is returned as it is**: the V17 grids are mostly NaN (about 85% of each: what lies outside the field that was
//!   calibrated), and that is what the file holds.
//! * **The library does not interpret a grid.** Which way its axes run, and whether its values are bits or millimetres, are stated by no file before V18's decision Q9, so the descriptor says
//!   [`GridInterpretation::Unrecorded`] and a consumer's corrector decides. A V18 writer now records it ([`GridInterpretation::Recorded`]): it applies Vision's rule
//!   ([`GridMeaning::guess_like_vision`]) while it still has the forward grid, which V18 does not store. **Which grid it is** (the forward grid or the inverse) is what the file's own name says, and `None` where the name says
//!   neither (V16's one grid).
//! * **Two versions put different grids in different shapes**, and the descriptor does not choose between them: V17's are `float64` of 257 by 257 by 2 and V16's `int32` of 2 by 257 by 257, and both are
//!   an element type and a list of extents.
//!
//! The policy guards in `tests/policy_guards.rs` scan this file: every public struct says who builds it, and the type that holds bulk data says `// bulk-container:`.

use crate::channel::NumericType;
use crate::column::ColumnData;
use crate::error::{Error, ErrorKind, Location};
use crate::extra::Dims;
use crate::identity::{ChannelKey, LaserKey};

/// Which grid a file's own name says a grid is. A name that says neither has no role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum GridRole {
    /// The grid that the file names without saying "inverse" (V17's `Correction_Data`).
    Forward,
    /// The grid that the file names as the inverse (V17's `Inverse_Correction_Data`).
    Inverse,
}

/// What a file records about the meaning of a grid: what its nodes run over, what its values are, and the order of its axes.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum GridInterpretation {
    /// No file states it, so the library does not say: the corrector that uses the grid decides (decision D24-11). V16, V17, and V18 written before decision Q9.
    Unrecorded,
    /// The file records it (V18, decision Q9 of `docs/query-and-payload-plan.md`): its writer decided while it had the forward grid, and wrote the answer beside the grid.
    Recorded(GridMeaning),
}

/// What a grid's nodes run over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridNodes {
    /// The galvo codes: both axes run evenly over `-(2^bits - 1) / 2 ..= (2^bits - 1) / 2`.
    GalvoCodes { bits: u32 },
    /// Millimetres over the scanner's field.
    FieldMm,
}

/// What a grid's values are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridValues {
    /// Where the beam lands, in millimetres: channel 0 is X, channel 1 is Y.
    AbsoluteMm,
    /// How far the beam lands from the node, in millimetres: channel 0 is X, channel 1 is Y.
    DisplacementMm,
}

/// Which file axis of a grid runs over X.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridAxisOrder {
    /// File axis 0 runs over X and file axis 1 over Y (every ClearBox file).
    FileAxis0IsX,
}

/// How a writer came to a grid's meaning.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum GridDecision {
    /// Vision's rule, from the forward grid: the bits convention when its largest finite absolute value is above `threshold` (four times the larger field size), the millimetre convention
    /// otherwise. Both numbers are kept so a reader can see how near the decision was.
    VisionGuess {
        forward_max_abs: f64,
        threshold: f64,
    },
    /// Whoever made the grid said so.
    Given,
}

/// The meaning of a grid, as a writer records it (decision Q9).
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct GridMeaning {
    pub nodes: GridNodes,
    pub values: GridValues,
    pub axes: GridAxisOrder,
    pub decided_by: GridDecision,
}

impl GridMeaning {
    /// A meaning that whoever made the grid states, with ClearBox's order of axes.
    pub fn new(nodes: GridNodes, values: GridValues) -> Self {
        GridMeaning {
            nodes,
            values,
            axes: GridAxisOrder::FileAxis0IsX,
            decided_by: GridDecision::Given,
        }
    }

    /// **Vision's rule** (its reader's `read_correction_data_from_3d_dataset`, the library's R2), applied to a laser's **forward** grid: if the largest finite absolute value of `forward` is above
    /// four times the larger of the two field sizes, no millimetre value could be that large, so the grids are in the **bits convention** (the inverse grid's nodes are the galvo codes of `bits`
    /// bits, and its values the beam's absolute position in mm); otherwise they are in the **millimetre convention** (nodes over the field, values displacements). `forward` is the grid's values
    /// in any order; a value that is not a number is not looked at. A threshold that is not a number is above nothing, as in Vision.
    pub fn guess_like_vision(
        forward: &[f64],
        field_size_x_mm: f64,
        field_size_y_mm: f64,
        bits: u32,
    ) -> Self {
        let threshold = field_size_x_mm.abs().max(field_size_y_mm.abs()) * 4.0;
        let mut forward_max_abs = 0.0_f64;
        for v in forward.iter().filter(|v| v.is_finite()) {
            if v.abs() > forward_max_abs {
                forward_max_abs = v.abs();
            }
        }
        let (nodes, values) = if forward_max_abs > threshold {
            (GridNodes::GalvoCodes { bits }, GridValues::AbsoluteMm)
        } else {
            (GridNodes::FieldMm, GridValues::DisplacementMm)
        };
        GridMeaning {
            nodes,
            values,
            axes: GridAxisOrder::FileAxis0IsX,
            decided_by: GridDecision::VisionGuess {
                forward_max_abs,
                threshold,
            },
        }
    }
}

/// A correction grid of a laser, as the metadata describes it: its name, which grid the name says it is, the type it is stored as, and its extents in the order the file stores them.
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CorrectionGrid {
    /// The name the file spells, which is also the key of a request.
    pub name: String,
    /// Which grid the name says it is, if it says.
    pub role: Option<GridRole>,
    /// The type the values are stored as, and returned in.
    pub stored_as: NumericType,
    /// The extents, in the order the file stores them.
    pub extents: Dims,
    /// What the file records of the grid's meaning: nothing, except in V18 written from decision Q9 on.
    pub interpretation: GridInterpretation,
}

impl CorrectionGrid {
    /// A grid whose meaning is unrecorded, which is what every file we hold gives.
    pub fn new(
        name: impl Into<String>,
        role: Option<GridRole>,
        stored_as: NumericType,
        extents: Dims,
    ) -> Self {
        CorrectionGrid {
            name: name.into(),
            role,
            stored_as,
            extents,
            interpretation: GridInterpretation::Unrecorded,
        }
    }

    /// How many values the grid holds: the product of its extents.
    pub fn len(&self) -> u64 {
        self.extents
            .as_slice()
            .iter()
            .fold(1u64, |all, extent| all.saturating_mul(*extent))
    }

    /// Whether the grid holds no value (an extent of zero).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A request for the values of one grid: the laser, and the grid by the name the file spells (the `name` of its [`CorrectionGrid`]).
// constructed-by: caller-options
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct GridRequest {
    pub laser: LaserKey,
    /// The name of the grid, as its descriptor gives it.
    pub grid: String,
}

impl GridRequest {
    pub fn new(laser: LaserKey, grid: impl Into<String>) -> Self {
        GridRequest {
            laser,
            grid: grid.into(),
        }
    }

    /// Where this request points, for an error that must say which grid it was about: the laser, the grid's name as a channel, and the operation `read_grid`.
    pub fn location(&self) -> Location {
        Location::new()
            .with_laser(self.laser.clone())
            .with_channel(ChannelKey::new([self.grid.as_str()]))
            .with_operation("read_grid")
    }
}

/// The values of a grid, as stored: row-major in the extents as the file stores them, in the type the file holds them.
// constructed-by: library
// bulk-container: the typed, shared values of one correction grid
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct GridData {
    /// The extents, in the order the file stores them.
    pub extents: Dims,
    /// The values, as many as the extents hold, the last index running fastest.
    pub values: ColumnData,
}

impl GridData {
    /// The values of a grid. A producer that gets the count wrong is told: `values` must hold exactly the product of `extents`.
    pub fn new(extents: Dims, values: ColumnData) -> Result<GridData, Error> {
        let wanted = extents
            .as_slice()
            .iter()
            .fold(1u64, |all, extent| all.saturating_mul(*extent));
        if values.len() as u64 != wanted {
            return Err(Error::new(ErrorKind::InvalidIndex {
                what: format!(
                    "{} values for a grid of the extents {:?}",
                    values.len(),
                    extents.as_slice()
                ),
            }));
        }
        Ok(GridData { extents, values })
    }

    /// How many values the grid holds.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the grid holds no value.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::column::{ColumnRequest, ColumnSource, InMemorySource, ReadContext, Shared};
    use crate::identity::LayerId;

    fn dims(extents: &[u64]) -> Dims {
        Dims::new(extents).expect("a shape")
    }

    #[test]
    fn vision_s_rule_reads_the_bits_convention_only_above_four_times_the_larger_field_size() {
        // ClearBox's forward grids hold galvo codes (hundreds of thousands); a field of 600 mm puts the threshold at 2400
        let codes =
            GridMeaning::guess_like_vision(&[f64::NAN, -376_323.1, 184_630.6], 600.0, 600.0, 20);
        assert_eq!(codes.nodes, GridNodes::GalvoCodes { bits: 20 });
        assert_eq!(codes.values, GridValues::AbsoluteMm);
        assert_eq!(
            codes.decided_by,
            GridDecision::VisionGuess {
                forward_max_abs: 376_323.1,
                threshold: 2400.0
            }
        );
        // the larger field size by absolute value, and the threshold itself is not above it
        let at = GridMeaning::guess_like_vision(&[2400.0], 100.0, -600.0, 20);
        assert_eq!(at.nodes, GridNodes::FieldMm);
        assert_eq!(at.values, GridValues::DisplacementMm);
        assert_eq!(
            GridMeaning::guess_like_vision(&[2400.5], 100.0, -600.0, 20).nodes,
            GridNodes::GalvoCodes { bits: 20 }
        );
        // a field size that is not a number gives a threshold nothing is above, and a grid of NaN has nothing to look at
        assert_eq!(
            GridMeaning::guess_like_vision(&[1e9], f64::NAN, f64::NAN, 20).nodes,
            GridNodes::FieldMm
        );
        assert_eq!(
            GridMeaning::guess_like_vision(&[f64::NAN], 600.0, 600.0, 20).nodes,
            GridNodes::FieldMm
        );
    }

    fn laser(number: u32) -> LaserKey {
        LaserKey::new("a laser", number)
    }

    #[test]
    fn a_grid_descriptor_says_its_domain_is_unrecorded_and_its_extents_are_the_files() {
        let grid = CorrectionGrid::new(
            "the inverse",
            Some(GridRole::Inverse),
            NumericType::F64,
            dims(&[257, 257, 2]),
        );
        // no file states the domain or the order of the axes, so the descriptor says so and the library interprets nothing
        assert_eq!(grid.interpretation, GridInterpretation::Unrecorded);
        assert_eq!(grid.extents.as_slice(), [257, 257, 2]);
        assert_eq!(grid.len(), 132_098);
        assert!(!grid.is_empty());
        // a grid whose name says neither has no role, and extents in another order are as stored: neither version's shape is the model's
        let other = CorrectionGrid::new(
            "the only grid",
            None,
            NumericType::I32,
            dims(&[2, 257, 257]),
        );
        assert_eq!(other.role, None);
        assert_eq!(other.extents.as_slice(), [2, 257, 257]);
        assert_eq!(other.len(), grid.len());
    }

    #[test]
    fn grid_data_holds_exactly_the_values_its_extents_hold() {
        let values = ColumnData::F64(Shared::new(vec![1.0, f64::NAN, 3.0, 4.0, 5.0, 6.0]));
        let grid = GridData::new(dims(&[2, 3]), values.clone()).expect("six values for 2 by 3");
        assert_eq!(grid.len(), 6);
        match GridData::new(dims(&[2, 4]), values)
            .expect_err("six values for 2 by 4")
            .kind()
        {
            ErrorKind::InvalidIndex { what } => assert!(
                what.contains("6 values") && what.contains("[2, 4]"),
                "{what}"
            ),
            other => panic!("expected InvalidIndex, got {other:?}"),
        }
        // a grid of no value is a grid of an extent of zero
        assert!(
            GridData::new(dims(&[0, 3]), ColumnData::F64(Shared::new(Vec::new())))
                .expect("empty")
                .is_empty()
        );
    }

    #[test]
    fn a_grid_is_a_descriptor_in_the_metadata_and_bulk_through_the_accessor() {
        // the values come back as stored, a NaN included (a NaN is not equal to itself, so the comparison is of the bits)
        let stored = vec![0.5, f64::NAN, -2.0, f64::NAN];
        let mut source = InMemorySource::new();
        source.insert_grid(
            laser(1),
            "the forward",
            GridData::new(dims(&[2, 2]), ColumnData::F64(Shared::new(stored.clone())))
                .expect("a grid"),
        );
        let request = GridRequest::new(laser(1), "the forward");
        let got = source
            .read_grid(&request, &ReadContext::new())
            .expect("the grid");
        assert_eq!(got.extents.as_slice(), [2, 2]);
        match &got.values {
            ColumnData::F64(values) => {
                let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(values.as_slice()), bits(&stored));
            }
            other => panic!("expected float64, got {other:?}"),
        }
        // a grid that the source does not have, and one of another laser, are not present, and the error says which
        for asked in [
            GridRequest::new(laser(1), "the inverse"),
            GridRequest::new(laser(2), "the forward"),
        ] {
            let error = source
                .read_grid(&asked, &ReadContext::new())
                .expect_err("not present");
            assert!(
                matches!(error.kind(), ErrorKind::NotPresent { .. }),
                "{error}"
            );
            assert_eq!(error.location().laser, Some(asked.laser.clone()));
            assert_eq!(error.location().operation.as_deref(), Some("read_grid"));
        }
    }

    #[test]
    fn a_source_that_holds_no_grid_says_so_and_the_columns_are_not_grids() {
        struct NoGrids;
        impl ColumnSource for NoGrids {
            fn read(&self, _: &ColumnRequest, _: &ReadContext) -> Result<ColumnData, Error> {
                Err(Error::new(ErrorKind::NotPresent {
                    what: "a column".into(),
                }))
            }
        }
        let error = NoGrids
            .read_grid(
                &GridRequest::new(laser(1), "the forward"),
                &ReadContext::new(),
            )
            .expect_err("a source written before grids were readable");
        assert!(
            matches!(error.kind(), ErrorKind::UnsupportedInVersion { .. }),
            "{error}"
        );
        // a column of the same name is a column, not a grid
        let mut source = InMemorySource::new();
        source.insert(
            LayerId(1),
            Some(laser(1)),
            ChannelKey::new(["the forward"]),
            ColumnData::F64(Shared::new(vec![1.0])),
        );
        assert!(source
            .read_grid(
                &GridRequest::new(laser(1), "the forward"),
                &ReadContext::new()
            )
            .is_err());
    }
}
