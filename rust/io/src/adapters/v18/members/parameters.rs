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

//! The parameters of a V18 laser, read into the Model's [`LaserParameters`] (section 3 of `docs/layouts/v18-members.md`; decisions of `docs/raw-contract-and-conversion.md`).
//!
//! * **A laser's `Attributes` are mapped by one table**, the same way V17's are: an attribute, the name the CDM gives its value, and how it is read. A number's unit is the text of the
//!   attribute of the same name with the units suffix, and unknown where there is none.
//! * **Each axis has its own streams' bit resolutions and its smoothing**, from its entry in `Axes`. The protocol is the laser's, and each axis it lists shares it.
//! * **The first form is still read**: one bit resolution for every axis (given to each axis the laser has, and the origin says it was global) and one Rayleigh length (given to
//!   both beam axes, and the origin says so). Nothing is invented where a file holds nothing: the answer is empty.
//! * **A value of the wrong kind is not dropped**: it is not set, and the origin of its name says why.
//!
//! Every name comes from [`super::super::layout`].

use build_log_model::{
    AttrValue, Axis, CapturedEncoding, CapturedWidth, CorrectionGrid, Dims, Equation, EquationKind,
    Error, ErrorKind, ExtraAttribute, GalvoProtocol, GridInterpretation, GridRole, LaserParameters,
    NumericType, Origin, ParameterValue, Quantity, StoredAs, TextCharset, BIT_RESOLUTION_GLOBAL,
    RAYLEIGH_LENGTH_ONE_VALUE,
};

use super::super::layout::{self, JsonAttr, LaserJson};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    /// A number with a unit that the companion attribute states.
    Quantity,
    /// A number that has no unit.
    Plain,
    Whole,
    Flag,
}

pub(super) struct Row {
    pub(super) attribute: &'static str,
    pub(super) name: &'static str,
    pub(super) kind: Kind,
}

const fn row(attribute: &'static str, name: &'static str, kind: Kind) -> Row {
    Row {
        attribute,
        name,
        kind,
    }
}

/// The attributes of a laser, and the name the CDM gives each. Working distance is the V17 scanner's Z offset under its new name.
pub(super) const ROWS: &[Row] = &[
    row(
        layout::SCAN_HEAD_OFFSET_X,
        "scanner.offset_x",
        Kind::Quantity,
    ),
    row(
        layout::SCAN_HEAD_OFFSET_Y,
        "scanner.offset_y",
        Kind::Quantity,
    ),
    row(
        layout::SCAN_HEAD_ROTATION,
        "scanner.rotation",
        Kind::Quantity,
    ),
    row(
        layout::NOMINAL_WORKING_DISTANCE,
        "scanner.offset_z",
        Kind::Quantity,
    ),
    row(
        layout::SCAN_HEAD_FIELD_SIZE_X,
        "scanner.field_size_x",
        Kind::Quantity,
    ),
    row(
        layout::SCAN_HEAD_FIELD_SIZE_Y,
        "scanner.field_size_y",
        Kind::Quantity,
    ),
    row(
        layout::SCAN_HEAD_FIELD_SIZE_Z,
        "scanner.field_size_z",
        Kind::Quantity,
    ),
    row(
        layout::WAVELENGTH,
        "light_source.wavelength",
        Kind::Quantity,
    ),
    row(
        layout::POWER_MIN_ACTUAL,
        "light_source.power_min_actual",
        Kind::Quantity,
    ),
    row(
        layout::POWER_MAX_ACTUAL,
        "light_source.power_max_actual",
        Kind::Quantity,
    ),
    row(
        layout::ACTUAL_POSITION_TIMING_OFFSET,
        "scanner_card.actual_position_timing_offset",
        Kind::Whole,
    ),
    row(
        layout::COMMANDED_POSITION_TIMING_OFFSET,
        "scanner_card.commanded_position_timing_offset",
        Kind::Whole,
    ),
    row(
        layout::BEAM_WAIST_MAJOR,
        "optics.waist_major",
        Kind::Quantity,
    ),
    row(
        layout::BEAM_WAIST_MINOR,
        "optics.waist_minor",
        Kind::Quantity,
    ),
    row(
        layout::BEAM_WAIST_OFFSET_Z,
        "optics.waist_offset_z",
        Kind::Quantity,
    ),
    row(layout::M2_MAJOR, "optics.m2_major", Kind::Plain),
    row(layout::M2_MINOR, "optics.m2_minor", Kind::Plain),
    row(
        layout::MAJOR_AXIS_ANGLE,
        "optics.major_axis_angle",
        Kind::Quantity,
    ),
    row(
        layout::RAYLEIGH_LENGTH_MAJOR,
        "optics.rayleigh_length_major",
        Kind::Quantity,
    ),
    row(
        layout::RAYLEIGH_LENGTH_MINOR,
        "optics.rayleigh_length_minor",
        Kind::Quantity,
    ),
    row(
        layout::THERMAL_LENSING_FOCAL_PLANE_SHIFT,
        "optics.thermal_lensing_focal_plane_shift",
        Kind::Quantity,
    ),
    row(
        layout::THERMAL_LENSING_THRESHOLD,
        "optics.thermal_lensing_threshold",
        Kind::Quantity,
    ),
    row(
        layout::THERMAL_LENSING_TEST_PASSED,
        "optics.thermal_lensing_test_passed",
        Kind::Flag,
    ),
];

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

fn number(value: &JsonAttr) -> Option<f64> {
    match value {
        JsonAttr::Int(v) => Some(*v as f64),
        JsonAttr::Float(v) => Some(*v),
        JsonAttr::Text(_) => None,
    }
}

fn unit_of<'a>(laser: &'a LaserJson, attribute: &str) -> Option<&'a str> {
    match laser
        .attributes
        .get(&format!("{attribute}{}", layout::UNITS_SUFFIX))
    {
        Some(JsonAttr::Text(unit)) => Some(unit.as_str()),
        _ => None,
    }
}

fn value_of(laser: &LaserJson, row: &Row, value: &JsonAttr) -> Result<ParameterValue, Error> {
    let wrong = |what: &str| {
        corrupt(format!(
            "`{}` should be {what}, and is {value:?}",
            row.attribute
        ))
    };
    match row.kind {
        Kind::Quantity => number(value)
            .map(|n| {
                ParameterValue::Quantity(Quantity::from_file(n, unit_of(laser, row.attribute)))
            })
            .ok_or_else(|| wrong("a number")),
        Kind::Plain => number(value)
            .map(ParameterValue::Plain)
            .ok_or_else(|| wrong("a number")),
        Kind::Whole => match value {
            JsonAttr::Int(v) => Ok(ParameterValue::Whole(*v)),
            _ => Err(wrong("a whole number")),
        },
        Kind::Flag => match value {
            JsonAttr::Int(0) => Ok(ParameterValue::Flag(false)),
            JsonAttr::Int(1) => Ok(ParameterValue::Flag(true)),
            _ => Err(wrong("0 or 1")),
        },
    }
}

fn protocol_of(text: &str) -> GalvoProtocol {
    match text {
        layout::PROTOCOL_SL2_100 => GalvoProtocol::Sl2100,
        layout::PROTOCOL_XY2_100 => GalvoProtocol::Xy2100,
        other => GalvoProtocol::Other(other.to_string()),
    }
}

/// The axes a laser's members have, in order: those of its `Axes`, or, in a file that has none, those its position columns say.
fn axes_of(laser: &LaserJson) -> Vec<Axis> {
    if laser.axes.is_empty() {
        let columns = laser.position_columns();
        [Axis::X, Axis::Y, Axis::Z]
            .into_iter()
            .filter(|axis| {
                [true, false].into_iter().any(|actual| {
                    layout::position_column(actual, *axis)
                        .is_some_and(|name| columns.iter().any(|c| c == name))
                })
            })
            .collect()
    } else {
        laser
            .axes
            .iter()
            .filter_map(|entry| layout::axis_from_name(&entry.axis))
            .collect()
    }
}

fn whole(attribute: &str, laser: &LaserJson) -> Option<i64> {
    match laser.attributes.get(attribute) {
        Some(JsonAttr::Int(v)) => Some(*v),
        _ => None,
    }
}

/// The width a stream was captured in, from its entry in `Axes`; in a file that has none, from the first form's one bit resolution, with an encoding that is not known.
pub(crate) fn captured_width(laser: &LaserJson, axis: Axis, actual: bool) -> Option<CapturedWidth> {
    let from_axes = laser
        .axes
        .iter()
        .find(|entry| layout::axis_from_name(&entry.axis) == Some(axis))
        .and_then(|entry| {
            if actual {
                &entry.actual
            } else {
                &entry.commanded
            }
            .as_ref()
        });
    let (bits, encoding) = match from_axes {
        Some(stream) => (
            stream.bit_resolution,
            stream
                .encoding
                .as_deref()
                .map_or(CapturedEncoding::Unknown, layout::encoding_from_name),
        ),
        None if laser.axes.is_empty() => {
            let attribute = if actual {
                layout::LEGACY_ACTUAL_BIT_RESOLUTION
            } else {
                layout::LEGACY_COMMANDED_BIT_RESOLUTION
            };
            (
                whole(attribute, laser).and_then(|v| u8::try_from(v).ok()),
                CapturedEncoding::Unknown,
            )
        }
        None => (None, CapturedEncoding::Unknown),
    };
    // a position is stored as an int32, so a width is 1 to 32 bits
    bits.filter(|b| (1..=32).contains(b))
        .map(|bits| CapturedWidth { bits, encoding })
}

/// The parameters of one laser. `period` is the build's sample period, which every laser shares.
pub(crate) fn parameters_of(laser: &LaserJson, period: Option<Quantity>) -> LaserParameters {
    let mut parameters = LaserParameters::new();
    for row in ROWS {
        let Some(value) = laser.attributes.get(row.attribute) else {
            continue;
        };
        match value_of(laser, row, value).and_then(|v| parameters.set(row.name, v)) {
            Ok(()) => {}
            Err(error) => {
                parameters
                    .origins
                    .record(row.name, Origin::not_read(&error));
            }
        }
    }
    parameters.scanner_card.sample_period = period;

    // the first form held one Rayleigh length for the laser: both beam axes get it
    if let Some(n) = laser
        .attributes
        .get(layout::LEGACY_RAYLEIGH_LENGTH)
        .and_then(number)
    {
        let quantity = Quantity::from_file(n, unit_of(laser, layout::LEGACY_RAYLEIGH_LENGTH));
        for (name, held) in [
            (
                "optics.rayleigh_length_major",
                &mut parameters.optics.rayleigh_length_major,
            ),
            (
                "optics.rayleigh_length_minor",
                &mut parameters.optics.rayleigh_length_minor,
            ),
        ] {
            if held.is_none() {
                *held = Some(quantity.clone());
                parameters
                    .origins
                    .record(name, Origin::Other(RAYLEIGH_LENGTH_ONE_VALUE.to_string()));
            }
        }
    }

    let protocol = match laser.attributes.get(layout::COMMUNICATION_PROTOCOL) {
        Some(JsonAttr::Text(text)) => Some(protocol_of(text)),
        _ => None,
    };
    let legacy_axes = laser.axes.is_empty();
    for axis in axes_of(laser) {
        let galvo = parameters.galvo_mut(axis);
        galvo.protocol = protocol.clone();
        let actual = captured_width(laser, axis, true).map(|w| i64::from(w.bits));
        let commanded = captured_width(laser, axis, false).map(|w| i64::from(w.bits));
        galvo.actual_bit_resolution = actual;
        galvo.commanded_bit_resolution = commanded;
        if let Some(smoothing) = laser
            .axes
            .iter()
            .find(|entry| layout::axis_from_name(&entry.axis) == Some(axis))
            .and_then(|entry| entry.smoothing.as_ref())
        {
            galvo.smoothing_kernel = smoothing.kernel.clone();
            galvo.smoothing_parameters = smoothing.parameters;
        }
        if legacy_axes {
            let prefix = match axis {
                Axis::X => "galvo_x",
                Axis::Y => "galvo_y",
                _ => "galvo_z",
            };
            for (field, given) in [("actual", actual), ("commanded", commanded)] {
                if given.is_some() {
                    parameters.origins.record(
                        format!("{prefix}.{field}_bit_resolution"),
                        Origin::Other(BIT_RESOLUTION_GLOBAL.to_string()),
                    );
                }
            }
        }
    }
    parameters.light_source.volts_to_watts = laser
        .corrections
        .as_ref()
        .and_then(|c| c.power.as_ref())
        .and_then(equation_of);
    if let Some(corrections) = &laser.corrections {
        if let Some(file) = &corrections.correction_file {
            keep_correction_file(file, &mut parameters);
        }
        if let Some(inverse) = &corrections.inverse {
            let extents: Vec<u64> = inverse.shape.iter().map(|n| *n as u64).collect();
            if let Ok(extents) = Dims::new(&extents) {
                let mut grid = CorrectionGrid::new(
                    layout::GRID_INVERSE,
                    Some(GridRole::Inverse),
                    NumericType::F64,
                    extents,
                );
                // a meaning in words this version does not know is unrecorded, as before decision Q9
                if let Some(meaning) = inverse.meaning.as_ref().and_then(|m| m.meaning()) {
                    grid.interpretation = GridInterpretation::Recorded(meaning);
                }
                parameters.grids.push(grid);
            }
        }
    }
    parameters
}

/// How a power in volts becomes watts: the algorithm the calibration names, with its constants by name. An algorithm the Model has no name for is kept as written, with no
/// constants (their names mean nothing to this library), as V17's is.
fn equation_of(power: &layout::PowerCalibrationJson) -> Option<Equation> {
    let kind = match power.attributes.get(layout::ALGORITHM_TYPE)? {
        JsonAttr::Text(text) => match text.as_str() {
            layout::ALGORITHM_LINEAR => EquationKind::Linear,
            layout::ALGORITHM_POLYNOMIAL => EquationKind::Polynomial,
            other => EquationKind::Other(other.to_string()),
        },
        _ => return None,
    };
    let named = !matches!(kind, EquationKind::Other(_));
    let mut equation = Equation::new(kind);
    if named {
        for (name, value) in &power.constants {
            equation = equation.with_constant(name.clone(), *value);
        }
    }
    Some(equation)
}

/// The correction file is bytes, kept as an attachment of the archive; what the parameters keep of it is where it is and what its document says. Every value is kept as text.
fn keep_correction_file(file: &layout::CorrectionFileJson, parameters: &mut LaserParameters) {
    let text = |value: String| {
        ExtraAttribute::new(
            AttrValue::Text(vec![value]),
            StoredAs::variable_text(Some(TextCharset::Utf8)),
        )
    };
    let _ = parameters.extra.set_attribute(
        layout::CORRECTION_FILE_MEMBER_KEY,
        text(file.member.clone()),
    );
    for (key, value) in &file.attributes {
        let shown = match value {
            JsonAttr::Int(v) => v.to_string(),
            JsonAttr::Float(v) => v.to_string(),
            JsonAttr::Text(v) => v.clone(),
        };
        let _ = parameters
            .extra
            .set_attribute(layout::correction_file_attribute(key), text(shown));
    }
}
