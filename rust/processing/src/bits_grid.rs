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

//! The correction grid of BitsGrid (IP-28 phase L3c): **the grid is located and read from the file as it is recorded, made usable the way Vision's reader makes it, and looked up bilinearly.**
//!
//! * **Layer:** Processing. It reads through the Model's `ColumnSource` and works on Model values, so it runs without HDF5.
//! * **Requirement:** BL-PR-03 (a value says where it came from; what cannot be produced says why).
//!
//! # Who does what
//!
//! **The library reads the grid and applies the rules; the caller gives every number that fills a gap.** There are **no defaults here**: a caller gives **assumptions** (decision D28-3) for what no file
//! states (decision D24-11: the descriptor of a grid says [`GridInterpretation::Unrecorded`](build_log_model::GridInterpretation::Unrecorded)), and each is a final answer, never a hint to substitute
//! something: whether the values are bits or millimetres, which of the laser's grids holds the lookup, which way its axes run, and how many bits its codes cover. The lookup itself, the trimming
//! of the grid and the bilinear interpolation are **the corrector's**, called directly (`sanitize_grid`, `Grid`, `interpolate_pair`).
//!
//! # Vision's rules, applied here
//!
//! These are the rules of Vision's reader and adapter (`read_correction_data_from_3d_dataset`, `build_grid_from_correction_data`), and Vision is the oracle (decision D27-31): the library mirrors them,
//! operation for operation, because the order of the floating-point operations decides the last bit.
//!
//! 0. **Bits or millimetres (R2, [`GridValueDomain::GuessLikeVision`]).** Nothing in the file says whether a grid is in the bits domain, so Vision **guesses it from the numbers**: the grid is in the bits
//!    domain if the largest finite absolute value of the **forward** grid is greater than **four times the larger of two field sizes**, and in millimetres otherwise. The library carries the guess
//!    over as Vision has it (decision D28-7) and **as an explicit assumption**, so that it is visible and can be changed in one place; **the two field sizes are the caller's** (Vision's reader uses the
//!    file's, and 400 where the file records none). **A grid in the millimetre domain is not served by this version** and is [`GridUnusable::NotInBitsDomain`]: the caller runs its own path. A caller
//!    that knows says [`GridValueDomain::Bits`] and no guess is made.
//! 1. **The lookup is the grid whose role is `assumptions.lookup()`**, the inverse in Vision's files (R3). With the guess, the forward grid must be there (Vision's reader enters through it), have two
//!    channels over two axes, and have the same extents as the lookup.
//! 2. **The values are made into `f64`** whatever type the file stores them in, as Vision's `read_raw::<f64>()` does.
//! 3. **The axes (R4, [`GridAxes::FileAxis0IsX`]).** File axis 0 is the X code and axis 1 the Y code; channel 0 is X in millimetres and channel 1 is Y. Vision moves the values into the layout of the
//!    corrector's sanitiser (`forward[row = file axis 1][column = file axis 0]`) and its adapter moves them back, **so the lookup grid has the file's own order**. The sanitiser works in the moved layout, and
//!    so does this module, so that the corner cells it fills agree to the last bit.
//! 4. **The domain (R5, [`GridDomain::SymmetricBits`]).** Both axes run over `-(2^n - 1) / 2 ..= (2^n - 1) / 2`, **`n` being the caller's** (Vision's reader uses X's actual bit resolution as the file
//!    records it, and 20 when the file records none or one outside `1..=32`; the application works that out). The sanitiser trims the NaN border and the bounds follow the trimmed grid.
//! 5. **The user's bounds (R5)** replace the bounds **after** the trimming, one at a time ([`GridBoundsOverride`]).
//! 6. **Any failure gives no grid**, and the library says why ([`GridUnusable`]) where Vision only logs it: the caller turns the reason into its own words.
//!
//! [`grid_facts`] reports what the guess looks at (the largest finite value and how many are finite), for a caller that wants to show it.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use build_log_model::{
    ColumnSource, CorrectionGrid, Error, GridData, GridRequest, GridRole, LaserKey,
    LaserParameters, Precision, ReadContext,
};
use tmscanfieldcorrector::interpolate::interpolate_pair;
use tmscanfieldcorrector::{sanitize_grid, Dim2, Grid, Limits, RawGrid};

/// The smallest and the largest number of bits a grid's codes may cover: the range of a galvo's resolution, which the rest of the correction uses too.
const BITS: std::ops::RangeInclusive<u32> = 1..=32;

/// Which way the axes of a recorded grid run.
// open-domain: no file states it, so a consumer may need another reading than Vision's (the Vision team may yet change it), and one is added without breaking a match
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridAxes {
    /// File axis 0 is the X code and axis 1 the Y code; channel 0 is X in millimetres and channel 1 is Y (Vision's reader and adapter, rule R4). **On Vision's files the X millimetres this gives follow
    /// the Y code**, as Vision's own results do: the library reproduces that and says so.
    FileAxis0IsX,
}

/// How many bits the codes of a grid cover.
// open-domain: the form is Vision's today (R5), and another is added without breaking a match
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GridDomain {
    /// Both axes run over the symmetric signed range `-(2^bits - 1) / 2 ..= (2^bits - 1) / 2`. **The number of bits is the caller's**, in `1..=32` (a grid whose domain is given outside it is
    /// [`GridUnusable::BitsOutOfRange`]). The library does not read a resolution from the file for it and substitutes nothing.
    SymmetricBits { bits: u32 },
}

/// What the values of a grid are: the bits domain, which BitsGrid serves, or millimetres, which this version does not.
// open-domain: the guess is Vision's today (R2), and another is added without breaking a match
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum GridValueDomain {
    /// The caller says the grid is in the bits domain: its values are absolute scanner millimetres at the nodes of a grid over the codes. No guess is made, and the forward grid is not looked at.
    Bits,
    /// **Vision's guess (R2):** the grid is in the bits domain if the largest finite absolute value of the forward grid is greater than four times the larger of the two field sizes given here, and in
    /// millimetres otherwise. **The field sizes are the caller's**: Vision's reader uses the scanner's as the file records them, and 400 for one it does not record.
    GuessLikeVision {
        field_size_x_mm: f64,
        field_size_y_mm: f64,
    },
}

impl GridValueDomain {
    fn key(&self) -> (u8, u64, u64) {
        match self {
            GridValueDomain::Bits => (0, 0, 0),
            GridValueDomain::GuessLikeVision {
                field_size_x_mm,
                field_size_y_mm,
            } => (1, field_size_x_mm.to_bits(), field_size_y_mm.to_bits()),
        }
    }
}

// the bits are compared, so a request that holds field sizes can key a cache (a NaN equals itself)
impl PartialEq for GridValueDomain {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for GridValueDomain {}

impl Hash for GridValueDomain {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// The four bounds of a grid's domain, in codes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridBounds {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

/// The bounds the user sets, each on its own: a bound that is set replaces the one the grid has **after** the NaN border was trimmed; one that is not set stays.
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, Default)]
pub struct GridBoundsOverride {
    pub x_min: Option<f64>,
    pub x_max: Option<f64>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
}

impl GridBoundsOverride {
    /// No bound is set.
    pub fn new() -> Self {
        GridBoundsOverride::default()
    }

    fn key(&self) -> [Option<u64>; 4] {
        let bits = |v: Option<f64>| v.map(f64::to_bits);
        [
            bits(self.x_min),
            bits(self.x_max),
            bits(self.y_min),
            bits(self.y_max),
        ]
    }

    fn apply(&self, bounds: GridBounds) -> GridBounds {
        GridBounds {
            x_min: self.x_min.unwrap_or(bounds.x_min),
            x_max: self.x_max.unwrap_or(bounds.x_max),
            y_min: self.y_min.unwrap_or(bounds.y_min),
            y_max: self.y_max.unwrap_or(bounds.y_max),
        }
    }
}

// the bits are compared, so a request that holds bounds can key a cache (a NaN bound equals itself)
impl PartialEq for GridBoundsOverride {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for GridBoundsOverride {}

impl Hash for GridBoundsOverride {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// **What no file states about a grid, answered by the caller** (decision D28-3): whether its values are bits or millimetres, which of the laser's grids holds the lookup, which way its axes run, how
/// many bits its codes cover, and the user's bounds. **There is no default: the caller says, and every number is its own.**
// constructed-by: caller-options
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GridAssumptions {
    values: GridValueDomain,
    lookup: GridRole,
    axes: GridAxes,
    domain: GridDomain,
    bounds: GridBoundsOverride,
}

impl GridAssumptions {
    pub fn new(
        values: GridValueDomain,
        lookup: GridRole,
        axes: GridAxes,
        domain: GridDomain,
    ) -> Self {
        GridAssumptions {
            values,
            lookup,
            axes,
            domain,
            bounds: GridBoundsOverride::new(),
        }
    }

    /// The user's bounds, which replace the grid's after its border was trimmed.
    pub fn with_bounds(mut self, bounds: GridBoundsOverride) -> Self {
        self.bounds = bounds;
        self
    }

    /// Whether the values are bits or millimetres: said, or guessed the way Vision does.
    pub fn values(&self) -> GridValueDomain {
        self.values
    }

    pub fn lookup(&self) -> GridRole {
        self.lookup
    }

    pub fn axes(&self) -> GridAxes {
        self.axes
    }

    pub fn domain(&self) -> GridDomain {
        self.domain
    }

    pub fn bounds(&self) -> &GridBoundsOverride {
        &self.bounds
    }
}

/// Why a grid cannot be used. **The library says why, and the caller says it in its own words**: Vision only logs the reason and treats the grid as absent.
// open-domain: the reasons grow with what the corrector can refuse, and a consumer matches on the ones it knows
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum GridUnusable {
    /// BitsGrid needs a grid and none was given (the correction was built without one, or the request holds no grid assumptions).
    NotGiven,
    /// The laser has no grid with the role that is needed (the lookup's, and with the guess also the forward grid).
    NoSuchGrid { role: GridRole },
    /// **Vision's guess says the grid is in the millimetre domain**, which this version does not serve: the caller runs its own path. `max_abs_finite` is the largest finite absolute value of the forward
    /// grid and `threshold` the value it had to exceed (four times the larger field size).
    NotInBitsDomain { max_abs_finite: f64, threshold: f64 },
    /// The lookup grid does not have the extents of the forward grid (Vision's reader requires it).
    ShapeMismatch { forward: Vec<u64>, lookup: Vec<u64> },
    /// The domain was given a number of bits outside `1..=32`.
    BitsOutOfRange { bits: u32 },
    /// The source could not give the grid's values; `reason` is its error.
    Unreadable { reason: String },
    /// The grid is not `(n, m, 2)`: two channels over two axes, as Vision's reader requires.
    WrongShape { extents: Vec<u64> },
    /// The grid holds no node.
    Empty,
    /// The corrector cannot make the grid usable (it trims a NaN border and fills corner cells, and refuses what it cannot repair); `reason` is its message.
    NotRepairable { reason: String },
    /// The corrector's lookup refuses the grid's shape or domain; `reason` is its message.
    Refused { reason: String },
}

impl fmt::Display for GridUnusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GridUnusable::NotGiven => write!(
                f,
                "a bits grid needs a correction grid and none was given"
            ),
            GridUnusable::NoSuchGrid { role } => {
                write!(f, "the laser has no {role:?} correction grid")
            }
            GridUnusable::NotInBitsDomain {
                max_abs_finite,
                threshold,
            } => write!(
                f,
                "the correction grid is in the millimetre domain (its largest value is {max_abs_finite}, not above {threshold}), which a bits grid does not serve"
            ),
            GridUnusable::ShapeMismatch { forward, lookup } => write!(
                f,
                "the lookup grid has the extents {lookup:?} and the forward grid {forward:?}: they must be the same"
            ),
            GridUnusable::BitsOutOfRange { bits } => {
                write!(f, "the grid's domain covers {bits} bits, which is outside 1..=32")
            }
            GridUnusable::Unreadable { reason } => {
                write!(f, "the correction grid cannot be read: {reason}")
            }
            GridUnusable::WrongShape { extents } => write!(
                f,
                "the correction grid has the extents {extents:?}, and a bits grid needs two axes of nodes and two channels"
            ),
            GridUnusable::Empty => write!(f, "the correction grid holds no node"),
            GridUnusable::NotRepairable { reason } => {
                write!(f, "the correction grid cannot be made usable: {reason}")
            }
            GridUnusable::Refused { reason } => {
                write!(f, "the correction grid is refused: {reason}")
            }
        }
    }
}

impl std::error::Error for GridUnusable {}

/// **What the guess looks at, and what a caller may want to show:** the grid's name, role and extents, how many of its values are finite, and the largest finite absolute value (0 when there is none).
// constructed-by: library
#[derive(Debug, Clone, PartialEq)]
pub struct GridFacts {
    name: String,
    role: Option<GridRole>,
    extents: Vec<u64>,
    finite_values: u64,
    max_abs_finite: f64,
}

impl GridFacts {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn role(&self) -> Option<GridRole> {
        self.role
    }

    /// The extents, in the order the file stores them.
    pub fn extents(&self) -> &[u64] {
        &self.extents
    }

    /// How many of the grid's values are finite.
    pub fn finite_values(&self) -> u64 {
        self.finite_values
    }

    /// The largest absolute value among the finite ones, as `f64`; 0 when none is finite.
    pub fn max_abs_finite(&self) -> f64 {
        self.max_abs_finite
    }
}

/// The values of a grid as `f64`, whatever type the file stores them in (Vision's `read_raw::<f64>()`).
fn values_as_f64(data: &GridData) -> Result<Vec<f64>, Error> {
    let converted = data.values.clone().with_precision(Precision::F64)?;
    Ok(converted.as_f64().map(<[f64]>::to_vec).unwrap_or_default())
}

/// The facts of one of a laser's grids: read whole, and not kept. (`source` is any column source, a `&dyn BuildSource` included.)
pub fn grid_facts<S: ColumnSource + ?Sized>(
    source: &S,
    laser: &LaserKey,
    grid: &CorrectionGrid,
    context: &ReadContext,
) -> Result<GridFacts, Error> {
    let data = source.read_grid(&GridRequest::new(laser.clone(), grid.name.clone()), context)?;
    let values = values_as_f64(&data)?;
    let mut finite_values = 0u64;
    let mut max_abs_finite = 0.0_f64;
    for v in values.iter().filter(|v| v.is_finite()) {
        finite_values += 1;
        let a = v.abs();
        if a > max_abs_finite {
            max_abs_finite = a;
        }
    }
    Ok(GridFacts {
        name: grid.name.clone(),
        role: grid.role,
        extents: data.extents.as_slice().to_vec(),
        finite_values,
        max_abs_finite,
    })
}

/// **The lookup of a bits grid:** the corrector's grid over the codes, whose two channels are the X and Y millimetres of the scanner (before the offset), built the way Vision's adapter builds it.
// constructed-by: library
#[derive(Clone)]
pub struct BitsGridLookup {
    /// Shared, so that cloning a lookup (a cached one handed to every layer of a laser) copies no node.
    grid: Arc<Grid<f64, Dim2>>,
    bounds: GridBounds,
    rows: usize,
    cols: usize,
    /// `(rows, columns)` of the grid as it was read, when the NaN border was trimmed.
    trimmed_from: Option<(usize, usize)>,
}

impl fmt::Debug for BitsGridLookup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BitsGridLookup")
            .field("rows", &self.rows)
            .field("cols", &self.cols)
            .field("bounds", &self.bounds)
            .field("trimmed_from", &self.trimmed_from)
            .finish_non_exhaustive()
    }
}

// the grid has no equality of its own: two lookups are equal when they have the same shape, the same bounds and the same values, to the bit
impl PartialEq for BitsGridLookup {
    fn eq(&self, other: &Self) -> bool {
        let limits = |g: &Grid<f64, Dim2>| {
            g.domain_limits()
                .map(|l| (l.low.to_bits(), l.high.to_bits()))
        };
        self.grid.domain_shape() == other.grid.domain_shape()
            && limits(&self.grid) == limits(&other.grid)
            && self.trimmed_from == other.trimmed_from
            && self.grid.flat_data().iter().map(|v| v.to_bits()).eq(other
                .grid
                .flat_data()
                .iter()
                .map(|v| v.to_bits()))
    }
}

impl BitsGridLookup {
    /// **Reads the laser's lookup grid from the source and makes it usable** (the rules of the module documentation). `parameters` is the laser's snapshot: it lists the laser's grids.
    ///
    /// With [`GridValueDomain::GuessLikeVision`] the checks come in **the order of Vision's reader**: the forward grid must be there and have two channels over two axes, the guess is made from its
    /// values, a grid in the millimetre domain stops here, and then the lookup grid must be there and have the forward grid's extents.
    pub fn read<S: ColumnSource + ?Sized>(
        source: &S,
        laser: &LaserKey,
        parameters: &LaserParameters,
        assumptions: &GridAssumptions,
        context: &ReadContext,
    ) -> Result<BitsGridLookup, GridUnusable> {
        let find = |role: GridRole| parameters.grids.iter().find(|g| g.role == Some(role));
        let lookup_role = assumptions.lookup();
        let mut forward_extents = None;
        if let GridValueDomain::GuessLikeVision {
            field_size_x_mm,
            field_size_y_mm,
        } = assumptions.values()
        {
            let forward = find(GridRole::Forward).ok_or(GridUnusable::NoSuchGrid {
                role: GridRole::Forward,
            })?;
            let extents = forward.extents.as_slice();
            if !matches!(extents, [_, _, 2]) {
                return Err(GridUnusable::WrongShape {
                    extents: extents.to_vec(),
                });
            }
            let facts = grid_facts(source, laser, forward, context).map_err(|e| {
                GridUnusable::Unreadable {
                    reason: e.to_string(),
                }
            })?;
            // R2, in Vision's operations: the larger field size (by absolute value) times 4, and the largest finite absolute value compared with it
            let threshold = field_size_x_mm.abs().max(field_size_y_mm.abs()) * 4.0;
            // `>` and not the negation of `<=`: with a threshold that is not a number nothing is above it, and the grid is not in the bits domain, as in Vision
            let is_bits = facts.max_abs_finite() > threshold;
            if !is_bits {
                return Err(GridUnusable::NotInBitsDomain {
                    max_abs_finite: facts.max_abs_finite(),
                    threshold,
                });
            }
            forward_extents = Some(extents.to_vec());
        }

        let descriptor = find(lookup_role).ok_or(GridUnusable::NoSuchGrid { role: lookup_role })?;
        if let Some(forward) = forward_extents {
            if forward.as_slice() != descriptor.extents.as_slice() {
                return Err(GridUnusable::ShapeMismatch {
                    forward,
                    lookup: descriptor.extents.as_slice().to_vec(),
                });
            }
        }
        let data = source
            .read_grid(
                &GridRequest::new(laser.clone(), descriptor.name.clone()),
                context,
            )
            .map_err(|e| GridUnusable::Unreadable {
                reason: e.to_string(),
            })?;
        BitsGridLookup::from_file_layout(&data, assumptions)
    }

    /// **The lookup of a grid as the file stores it:** `data` is `(n0, n1, 2)` in the file's order. The guess is not made here (the caller has made it, or says the values are bits).
    pub fn from_file_layout(
        data: &GridData,
        assumptions: &GridAssumptions,
    ) -> Result<BitsGridLookup, GridUnusable> {
        let GridDomain::SymmetricBits { bits } = assumptions.domain();
        if !BITS.contains(&bits) {
            return Err(GridUnusable::BitsOutOfRange { bits });
        }
        let extents = data.extents.as_slice();
        let &[n0, n1, 2] = extents else {
            return Err(GridUnusable::WrongShape {
                extents: extents.to_vec(),
            });
        };
        let (n0, n1) = (n0 as usize, n1 as usize);
        let flat = values_as_f64(data).map_err(|e| GridUnusable::Unreadable {
            reason: e.to_string(),
        })?;
        if flat.len() != n0 * n1 * 2 {
            return Err(GridUnusable::WrongShape {
                extents: extents.to_vec(),
            });
        }

        // R4: into the sanitiser's layout, row = file axis 1 and column = file axis 0
        let (rows, cols) = match assumptions.axes() {
            GridAxes::FileAxis0IsX => (n1, n0),
        };
        let mut forward_x = vec![vec![0.0_f64; cols]; rows];
        let mut forward_y = vec![vec![0.0_f64; cols]; rows];
        for i in 0..n0 {
            for j in 0..n1 {
                let base = (i * n1 + j) * 2;
                forward_x[j][i] = flat[base];
                forward_y[j][i] = flat[base + 1];
            }
        }

        // R5: the domain, from the caller's number of bits
        let half = ((1_u64 << bits) - 1) as f64 / 2.0;

        // the inverse arrays are zero-filled: the lookup is the one grid, as in Vision's reader
        let zeros = vec![vec![0.0_f64; cols]; rows];
        let sanitised = sanitize_grid(RawGrid {
            forward_x,
            forward_y,
            inverse_x: zeros.clone(),
            inverse_y: zeros,
            x_min: -half,
            x_max: half,
            y_min: -half,
            y_max: half,
        })
        .map_err(|e| GridUnusable::NotRepairable {
            reason: e.to_string(),
        })?;
        let trimmed_from = sanitised.was_trimmed().then_some(sanitised.original_shape);
        let mut lookup = BitsGridLookup::from_nodes(
            &sanitised.forward_x,
            &sanitised.forward_y,
            GridBounds {
                x_min: sanitised.x_min,
                x_max: sanitised.x_max,
                y_min: sanitised.y_min,
                y_max: sanitised.y_max,
            },
            assumptions.bounds(),
        )?;
        lookup.trimmed_from = trimmed_from;
        Ok(lookup)
    }

    /// **The lookup of nodes that are already usable,** in the layout of the corrector's sanitiser: `x_mm[row][column]` and `y_mm[row][column]` with row = the Y index and column = the X index, absolute
    /// scanner millimetres at each node, over the domain `bounds` (in codes) with the user's `overrides` replacing the bounds one at a time. This is Vision's adapter, `build_grid_from_correction_data`
    /// for a grid in the bits domain.
    pub fn from_nodes(
        x_mm: &[Vec<f64>],
        y_mm: &[Vec<f64>],
        bounds: GridBounds,
        overrides: &GridBoundsOverride,
    ) -> Result<BitsGridLookup, GridUnusable> {
        let rows = x_mm.len();
        let cols = x_mm.first().map_or(0, Vec::len);
        if rows == 0 || cols == 0 {
            return Err(GridUnusable::Empty);
        }
        let same_shape =
            |nodes: &[Vec<f64>]| nodes.len() == rows && nodes.iter().all(|r| r.len() == cols);
        if !same_shape(x_mm) || !same_shape(y_mm) {
            return Err(GridUnusable::Refused {
                reason: "the X and Y nodes are not of the same shape".to_string(),
            });
        }
        let bounds = overrides.apply(bounds);
        let mut grid = Grid::<f64, Dim2>::new(
            [cols, rows],
            [
                Limits {
                    low: bounds.x_min,
                    high: bounds.x_max,
                },
                Limits {
                    low: bounds.y_min,
                    high: bounds.y_max,
                },
            ],
        )
        .map_err(|e| GridUnusable::Refused {
            reason: e.to_string(),
        })?;
        for x_index in 0..cols {
            for y_index in 0..rows {
                grid.set([x_index, y_index, 0], x_mm[y_index][x_index]);
                grid.set([x_index, y_index, 1], y_mm[y_index][x_index]);
            }
        }
        Ok(BitsGridLookup {
            grid: Arc::new(grid),
            bounds,
            rows,
            cols,
            trimmed_from: None,
        })
    }

    /// The scanner millimetres (before the offset) at the codes `(x, y)`, bilinear, **extrapolated linearly outside the grid**, as Vision's pipeline does.
    pub fn lookup(&self, x_code: f64, y_code: f64) -> (f64, f64) {
        let at = interpolate_pair([x_code, y_code], &*self.grid, 0, 1);
        (at[0], at[1])
    }

    /// The bounds of the domain in use: the grid's after the trimming, with the user's bounds over them.
    pub fn bounds(&self) -> GridBounds {
        self.bounds
    }

    /// The rows (Y index) of the grid in use.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The columns (X index) of the grid in use.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// `(rows, columns)` of the grid as it was read, if its NaN border was trimmed.
    pub fn trimmed_from(&self) -> Option<(usize, usize)> {
        self.trimmed_from
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_log_model::{ColumnData, Dims, InMemorySource, NumericType, Shared};

    fn laser() -> LaserKey {
        LaserKey::new("a laser", 1)
    }

    fn dims(extents: &[u64]) -> Dims {
        Dims::new(extents).expect("a shape")
    }

    /// A grid in the file's layout: `(n0, n1, 2)`, the value at `(i, j, channel)` given by `f`.
    fn file_grid(n0: usize, n1: usize, f: impl Fn(usize, usize, usize) -> f64) -> GridData {
        let mut values = Vec::with_capacity(n0 * n1 * 2);
        for i in 0..n0 {
            for j in 0..n1 {
                for channel in 0..2 {
                    values.push(f(i, j, channel));
                }
            }
        }
        GridData::new(
            dims(&[n0 as u64, n1 as u64, 2]),
            ColumnData::F64(Shared::new(values)),
        )
        .expect("a grid")
    }

    fn assumptions(values: GridValueDomain, bits: u32) -> GridAssumptions {
        GridAssumptions::new(
            values,
            GridRole::Inverse,
            GridAxes::FileAxis0IsX,
            GridDomain::SymmetricBits { bits },
        )
    }

    /// The caller says the values are bits and the codes cover 3 bits, so they run over -3.5 ..= 3.5 on both axes.
    fn small() -> GridAssumptions {
        assumptions(GridValueDomain::Bits, 3)
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }

    #[test]
    fn the_lookup_grid_has_the_files_own_order_axis_0_is_the_x_code_and_channel_0_is_x() {
        // 5 nodes along file axis 0 (X code), 4 along axis 1 (Y code); the value says which node it is
        let data = file_grid(5, 4, |i, j, channel| {
            if channel == 0 {
                (100 * i + j) as f64
            } else {
                -((100 * i + j) as f64)
            }
        });
        let lookup = BitsGridLookup::from_file_layout(&data, &small()).expect("a usable grid");
        assert_eq!(
            (lookup.rows(), lookup.cols()),
            (4, 5),
            "rows follow file axis 1 and columns file axis 0"
        );
        let (step_x, step_y) = (7.0 / 4.0, 7.0 / 3.0);
        for i in 0..5 {
            for j in 0..4 {
                let (x_code, y_code) = (-3.5 + i as f64 * step_x, -3.5 + j as f64 * step_y);
                let (x_mm, y_mm) = lookup.lookup(x_code, y_code);
                close(x_mm, (100 * i + j) as f64);
                close(y_mm, -((100 * i + j) as f64));
            }
        }
    }

    #[test]
    fn a_code_between_nodes_is_interpolated_and_one_outside_the_grid_is_extrapolated_linearly() {
        // a grid that is the plane x_mm = 10 * x_code, y_mm = 20 * y_code
        let (step, half) = (7.0 / 3.0, 3.5);
        let data = file_grid(4, 4, |i, j, channel| {
            if channel == 0 {
                10.0 * (-half + i as f64 * step)
            } else {
                20.0 * (-half + j as f64 * step)
            }
        });
        let lookup = BitsGridLookup::from_file_layout(&data, &small()).expect("usable");
        let (x, y) = lookup.lookup(0.3, -1.1);
        close(x, 3.0);
        close(y, -22.0);
        // outside the domain: the plane continues, there is no clamping
        let (x, y) = lookup.lookup(100.0, -100.0);
        close(x, 1000.0);
        close(y, -2000.0);
    }

    #[test]
    fn the_domain_is_the_callers_number_of_bits_and_a_number_outside_1_to_32_is_refused_and_never_a_panic(
    ) {
        let data = file_grid(3, 3, |i, j, _| (i + j) as f64);
        let bounds = |bits: u32| {
            let b =
                BitsGridLookup::from_file_layout(&data, &assumptions(GridValueDomain::Bits, bits))
                    .expect("usable")
                    .bounds();
            (b.x_min, b.x_max, b.y_min, b.y_max)
        };
        assert_eq!(bounds(4), (-7.5, 7.5, -7.5, 7.5), "4 bits: +-(2^4 - 1) / 2");
        assert_eq!(bounds(32).1, 2_147_483_647.5, "32 bits");
        for bits in [0, 33, 64, 200] {
            assert_eq!(
                BitsGridLookup::from_file_layout(&data, &assumptions(GridValueDomain::Bits, bits))
                    .expect_err("out of range"),
                GridUnusable::BitsOutOfRange { bits }
            );
        }
    }

    #[test]
    fn a_nan_border_is_trimmed_and_the_bounds_follow_the_trimmed_grid() {
        // 7 x 6 nodes, the outer ring is NaN: the finite grid is 5 x 4
        let data = file_grid(7, 6, |i, j, channel| {
            if i == 0 || j == 0 || i == 6 || j == 5 {
                f64::NAN
            } else {
                (10 * i + j) as f64 + channel as f64 / 2.0
            }
        });
        let lookup = BitsGridLookup::from_file_layout(&data, &small()).expect("usable");
        assert_eq!(
            lookup.trimmed_from(),
            Some((6, 7)),
            "(rows, columns) as read"
        );
        assert_eq!((lookup.rows(), lookup.cols()), (4, 5));
        let b = lookup.bounds();
        // one column is gone on each side of X (7 nodes over 7 codes: a step of 7/6) and one row on each side of Y (6 nodes: a step of 7/5)
        close(b.x_min, -3.5 + 7.0 / 6.0);
        close(b.x_max, 3.5 - 7.0 / 6.0);
        close(b.y_min, -3.5 + 7.0 / 5.0);
        close(b.y_max, 3.5 - 7.0 / 5.0);
    }

    #[test]
    fn the_users_bounds_replace_the_trimmed_ones_one_at_a_time() {
        let data = file_grid(4, 4, |i, j, channel| (i * 4 + j) as f64 + channel as f64);
        let plain = BitsGridLookup::from_file_layout(&data, &small()).expect("usable");
        let user = GridBoundsOverride {
            x_max: Some(5.0),
            y_min: Some(-9.0),
            ..GridBoundsOverride::new()
        };
        let set =
            BitsGridLookup::from_file_layout(&data, &small().with_bounds(user)).expect("usable");
        let (a, b) = (plain.bounds(), set.bounds());
        assert_eq!(
            (b.x_min, b.x_max, b.y_min, b.y_max),
            (a.x_min, 5.0, -9.0, a.y_max)
        );
        assert_ne!(
            plain, set,
            "the same nodes over another domain are another lookup"
        );
    }

    #[test]
    fn a_grid_that_cannot_be_used_says_why_and_never_panics() {
        // not two channels
        let three = GridData::new(
            dims(&[4, 4, 3]),
            ColumnData::F64(Shared::new(vec![0.0; 48])),
        )
        .expect("a grid");
        assert_eq!(
            BitsGridLookup::from_file_layout(&three, &small()).expect_err("three channels"),
            GridUnusable::WrongShape {
                extents: vec![4, 4, 3]
            }
        );
        // not three extents
        let flat = GridData::new(dims(&[16]), ColumnData::F64(Shared::new(vec![0.0; 16])))
            .expect("a grid");
        assert!(matches!(
            BitsGridLookup::from_file_layout(&flat, &small()),
            Err(GridUnusable::WrongShape { .. })
        ));
        // a single column: the corrector's sanitiser or its lookup refuses it
        let one_column = file_grid(1, 4, |i, j, _| (i + j) as f64);
        assert!(matches!(
            BitsGridLookup::from_file_layout(&one_column, &small()),
            Err(GridUnusable::NotRepairable { .. } | GridUnusable::Refused { .. })
        ));
        // nothing finite
        let nothing = file_grid(4, 4, |_, _, _| f64::NAN);
        assert!(matches!(
            BitsGridLookup::from_file_layout(&nothing, &small()),
            Err(GridUnusable::NotRepairable { .. })
        ));
        // nodes that are given as they are: none, ragged, and a lookup the corrector refuses
        let bounds = GridBounds {
            x_min: -1.0,
            x_max: 1.0,
            y_min: -1.0,
            y_max: 1.0,
        };
        let none = BitsGridLookup::from_nodes(&[], &[], bounds, &GridBoundsOverride::new());
        assert_eq!(none.expect_err("no node"), GridUnusable::Empty);
        let ragged = vec![vec![0.0, 1.0], vec![0.0]];
        assert!(matches!(
            BitsGridLookup::from_nodes(&ragged, &ragged, bounds, &GridBoundsOverride::new()),
            Err(GridUnusable::Refused { .. })
        ));
        let one_row = vec![vec![0.0, 1.0, 2.0]];
        assert!(matches!(
            BitsGridLookup::from_nodes(&one_row, &one_row, bounds, &GridBoundsOverride::new()),
            Err(GridUnusable::Refused { reason }) if reason.contains("must be >= 2")
        ));
    }

    /// A laser with the forward and the inverse grid, both `(4, 4, 2)`; the forward grid's values are `forward_scale` times the node's index sum.
    fn laser_with_grids(forward_scale: f64) -> (InMemorySource, LaserParameters) {
        let forward = file_grid(4, 4, |i, j, _| forward_scale * (i + j) as f64);
        let inverse = file_grid(4, 4, |i, j, channel| {
            (10 * i + j) as f64 + channel as f64 / 4.0
        });
        let mut source = InMemorySource::new();
        source.insert_grid(laser(), "Correction_Data", forward);
        source.insert_grid(laser(), "Inverse_Correction_Data", inverse);
        let mut parameters = LaserParameters::new();
        parameters.grids = vec![
            CorrectionGrid::new(
                "Correction_Data",
                Some(GridRole::Forward),
                NumericType::F64,
                dims(&[4, 4, 2]),
            ),
            CorrectionGrid::new(
                "Inverse_Correction_Data",
                Some(GridRole::Inverse),
                NumericType::F64,
                dims(&[4, 4, 2]),
            ),
        ];
        (source, parameters)
    }

    fn read(
        source: &InMemorySource,
        parameters: &LaserParameters,
        a: &GridAssumptions,
    ) -> Result<BitsGridLookup, GridUnusable> {
        BitsGridLookup::read(source, &laser(), parameters, a, &ReadContext::new())
    }

    #[test]
    fn the_lookup_is_the_grid_with_the_role_the_assumptions_name() {
        let (source, parameters) = laser_with_grids(1000.0);
        let direct = {
            let inverse = file_grid(4, 4, |i, j, channel| {
                (10 * i + j) as f64 + channel as f64 / 4.0
            });
            BitsGridLookup::from_file_layout(&inverse, &small()).expect("usable")
        };
        assert_eq!(
            read(&source, &parameters, &small()).expect("the inverse is read"),
            direct
        );
        // the forward grid is the lookup when the assumptions say so
        let forward = GridAssumptions::new(
            GridValueDomain::Bits,
            GridRole::Forward,
            GridAxes::FileAxis0IsX,
            GridDomain::SymmetricBits { bits: 3 },
        );
        assert_ne!(
            read(&source, &parameters, &forward).expect("usable"),
            direct
        );
        // a laser without the grid says so
        let mut bare = LaserParameters::new();
        bare.grids = vec![parameters.grids[0].clone()];
        assert_eq!(
            read(&source, &bare, &small()).expect_err("no inverse"),
            GridUnusable::NoSuchGrid {
                role: GridRole::Inverse
            }
        );
    }

    #[test]
    fn the_guess_is_vision_s_the_bits_domain_when_the_largest_forward_value_is_above_four_times_the_larger_field_size(
    ) {
        // the forward grid's largest value is 6 * scale; the larger field size is 600 (by absolute value, so -700 counts as 700)
        let guess = |x: f64, y: f64| {
            assumptions(
                GridValueDomain::GuessLikeVision {
                    field_size_x_mm: x,
                    field_size_y_mm: y,
                },
                3,
            )
        };
        let (source, parameters) = laser_with_grids(1000.0); // largest 6000
        assert!(
            read(&source, &parameters, &guess(600.0, 600.0)).is_ok(),
            "6000 is above 2400"
        );
        // the larger of the two counts, whichever axis it is on and whatever its sign
        assert!(
            read(&source, &parameters, &guess(100.0, -1400.0)).is_ok(),
            "6000 is above 4 * 1400 = 5600"
        );
        let refused =
            read(&source, &parameters, &guess(100.0, -1600.0)).expect_err("6000 is not above 6400");
        assert_eq!(
            refused,
            GridUnusable::NotInBitsDomain {
                max_abs_finite: 6000.0,
                threshold: 6400.0
            }
        );
        // not above: a value equal to the threshold is a millimetre grid
        let (equal, parameters) = laser_with_grids(100.0); // largest 600
        assert!(
            matches!(
                read(&equal, &parameters, &guess(150.0, 0.0)),
                Err(GridUnusable::NotInBitsDomain { .. })
            ),
            "600 is not above 4 * 150"
        );
        assert!(read(&equal, &parameters, &guess(149.0, 0.0)).is_ok());
        // a grid of millimetre displacements is not served
        let (small_values, parameters) = laser_with_grids(0.001);
        assert!(matches!(
            read(&small_values, &parameters, &guess(600.0, 600.0)),
            Err(GridUnusable::NotInBitsDomain { .. })
        ));
        // the caller who knows says so, and the forward grid is not looked at
        assert!(read(&small_values, &parameters, &small()).is_ok());
    }

    #[test]
    fn with_the_guess_the_forward_grid_must_be_there_have_two_channels_and_the_lookups_extents_in_vision_s_order(
    ) {
        let guess = assumptions(
            GridValueDomain::GuessLikeVision {
                field_size_x_mm: 600.0,
                field_size_y_mm: 600.0,
            },
            3,
        );
        let (source, parameters) = laser_with_grids(1000.0);
        // no forward grid: Vision's reader enters through it
        let mut no_forward = parameters.clone();
        no_forward
            .grids
            .retain(|g| g.role != Some(GridRole::Forward));
        assert_eq!(
            read(&source, &no_forward, &guess).expect_err("no forward"),
            GridUnusable::NoSuchGrid {
                role: GridRole::Forward
            }
        );
        // no inverse grid, in a grid that is in the bits domain: no lookup
        let mut no_inverse = parameters.clone();
        no_inverse
            .grids
            .retain(|g| g.role != Some(GridRole::Inverse));
        assert_eq!(
            read(&source, &no_inverse, &guess).expect_err("no inverse"),
            GridUnusable::NoSuchGrid {
                role: GridRole::Inverse
            }
        );
        // but a millimetre grid is judged before the lookup is asked for, as in Vision's reader
        let (millimetres, parameters_mm) = laser_with_grids(0.001);
        let mut no_inverse_mm = parameters_mm.clone();
        no_inverse_mm
            .grids
            .retain(|g| g.role != Some(GridRole::Inverse));
        assert!(matches!(
            read(&millimetres, &no_inverse_mm, &guess),
            Err(GridUnusable::NotInBitsDomain { .. })
        ));
        // a forward grid that is not (n, m, 2)
        let mut odd = parameters.clone();
        odd.grids[0] = CorrectionGrid::new(
            "Correction_Data",
            Some(GridRole::Forward),
            NumericType::F64,
            dims(&[4, 4, 3]),
        );
        assert_eq!(
            read(&source, &odd, &guess).expect_err("three channels"),
            GridUnusable::WrongShape {
                extents: vec![4, 4, 3]
            }
        );
        // an inverse grid of other extents than the forward grid's
        let mut other = parameters.clone();
        other.grids[1] = CorrectionGrid::new(
            "Inverse_Correction_Data",
            Some(GridRole::Inverse),
            NumericType::F64,
            dims(&[4, 5, 2]),
        );
        assert_eq!(
            read(&source, &other, &guess).expect_err("other extents"),
            GridUnusable::ShapeMismatch {
                forward: vec![4, 4, 2],
                lookup: vec![4, 5, 2]
            }
        );
    }

    #[test]
    fn the_facts_ignore_what_is_not_a_number_and_a_grid_with_nothing_finite_has_a_maximum_of_zero()
    {
        let mut source = InMemorySource::new();
        let data = file_grid(3, 3, |i, j, channel| {
            if i == 0 {
                f64::NAN
            } else {
                -((i + 2 * j) as f64) - channel as f64
            }
        });
        source.insert_grid(laser(), "g", data);
        source.insert_grid(laser(), "none", file_grid(2, 2, |_, _, _| f64::INFINITY));
        let described = |name: &str| {
            CorrectionGrid::new(
                name,
                Some(GridRole::Forward),
                NumericType::F64,
                dims(&[3, 3, 2]),
            )
        };
        let facts =
            grid_facts(&source, &laser(), &described("g"), &ReadContext::new()).expect("facts");
        assert_eq!(
            (facts.name(), facts.role(), facts.extents()),
            ("g", Some(GridRole::Forward), &[3u64, 3, 2][..])
        );
        assert_eq!(
            facts.finite_values(),
            12,
            "two of the three planes are finite, two channels each"
        );
        assert_eq!(
            facts.max_abs_finite(),
            7.0,
            "the largest absolute value, whatever its sign"
        );
        let none =
            grid_facts(&source, &laser(), &described("none"), &ReadContext::new()).expect("facts");
        assert_eq!((none.finite_values(), none.max_abs_finite()), (0, 0.0));
    }

    #[test]
    fn assumptions_that_hold_numbers_compare_and_hash_by_their_bits() {
        use std::collections::hash_map::DefaultHasher;
        let hash = |a: &GridAssumptions| {
            let mut h = DefaultHasher::new();
            a.hash(&mut h);
            h.finish()
        };
        let user = GridBoundsOverride {
            x_min: Some(f64::NAN),
            ..GridBoundsOverride::new()
        };
        let guess = |x: f64| {
            assumptions(
                GridValueDomain::GuessLikeVision {
                    field_size_x_mm: x,
                    field_size_y_mm: 400.0,
                },
                20,
            )
            .with_bounds(user)
        };
        let (a, b) = (guess(f64::NAN), guess(f64::NAN));
        assert_eq!(
            (a, hash(&a)),
            (b, hash(&b)),
            "a NaN equals itself, so a request can key a cache"
        );
        assert_ne!(guess(600.0), guess(601.0));
        assert_ne!(
            guess(600.0),
            assumptions(GridValueDomain::Bits, 20).with_bounds(user)
        );
    }
}
