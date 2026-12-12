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

//! V18's side of the version-neutral writer (IP-08): the registry's [`WriterFn`] for V18 and the [`BuildWrite`] it makes.
//!
//! * **The Model's description is mapped onto what the V18 writer takes**: a [`BuildSpec`] onto the [`BuildInfo`] and the start, a laser's [`LaserParameters`] onto its attributes, **by the
//!   same table the reader uses** ([`super::parameters::ROWS`], read the other way), so what is written is what is read back.
//! * **What V18 has no place for is reported**, by the name of the parameter and the laser, and never dropped silently: it is in [`BuildWrite::not_written`] from the start and in the report at the end.
//! * **What V18 cannot store is refused**, before a file is made: an axis it has no columns for, a stream given twice, a parameter of the wrong kind for its name.
//! * **A block is checked against the laser's description**: the streams given are exactly the streams the laser has, and the channels of one length.

use std::path::Path;

use build_log_archive::{ExpectedMember, MemberSource, SealMember};
use build_log_model::{
    Axis, BuildSpec, BuildWrite, CapturedEncoding, CapturedWidth, Equation, EquationKind, Error,
    ErrorKind, ExpectedItem, FinishSpec, LaserKey, LaserParameters, LayerEnd, LayerId,
    ParameterValue, Quantity, RawBlock, SensorRecord, Violation, WriteMember, WriteOptions,
    WriteReport, WriteSource,
};

use super::super::input::{
    Attr, AxisInfo, BuildInfo, Calibration, CorrectionSet, LaserBlock, LaserInfo, LaserWindow,
    PositionChannels, PowerCalibration, SmoothingInfo, StreamInfo,
};
use super::super::layout;
use super::parameters::{Kind, ROWS};
use super::{BuildWriter, Finish, Options, Start};

fn refuse(why: impl Into<String>) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(why.into())],
    })
}

/// The registry's writer for V18: creates the archive at `path` and writes the start.
pub(crate) fn create(
    path: &Path,
    spec: &BuildSpec,
    options: &WriteOptions,
) -> Result<Box<dyn BuildWrite>, Error> {
    let mut not_written = Vec::new();
    let mut lasers = Vec::new();
    let mut slots = Vec::new();
    for laser in &spec.lasers {
        let (info, skipped) = laser_info(laser)?;
        not_written.extend(skipped);
        slots.push(Slot {
            key: laser.key.clone(),
            channels: info.channels(),
        });
        lasers.push(info);
    }
    let layer_thickness = spec
        .layer_thickness
        .as_ref()
        .map(|q| (q.value as f32, unit_text(q)));
    let info = BuildInfo {
        build_id: spec.identity.build_id.clone().unwrap_or_default(),
        date: spec.identity.date.clone().unwrap_or_default(),
        username: spec.identity.username.clone().unwrap_or_default(),
        alloy: spec.identity.alloy.clone().unwrap_or_default(),
        project_id: spec.identity.project_id.clone().unwrap_or_default(),
        // an absent count is 0; a count that is there and does not fit is refused, and not written as something else
        number_of_parts: spec
            .identity
            .part_count
            .map(i32::try_from)
            .transpose()
            .map_err(|_| refuse("the part count does not fit V18's Number_of_Parts"))?
            .unwrap_or(0),
        layer_thickness: layer_thickness.as_ref().map_or(0.0, |(v, _)| *v),
        layer_thickness_units: layer_thickness.and_then(|(_, u)| u).unwrap_or_default(),
        source_mcf_name: spec.identity.source_mcf_name.clone().unwrap_or_default(),
        source_mcf_hash: spec.identity.source_mcf_hash.clone().unwrap_or_default(),
        software_name: spec.software_name.clone(),
        software_version: spec.software_version.clone(),
        machine_serial: spec.machine_serial.clone().unwrap_or_default(),
        sample_period_s: spec.sample_period_s,
        lasers,
    };
    let start = Start {
        machine_config: spec.machine_config.as_ref().map(seal_member),
        members: spec.members.iter().map(seal_member).collect(),
        sensors: spec
            .sensors
            .iter()
            .map(|(name, c)| {
                (
                    name.clone(),
                    Calibration {
                        output_units: c.output_units.clone(),
                    },
                )
            })
            .collect(),
    };
    let defaults = Options::default();
    let writer_options = Options {
        sync_each_layer: options.sync_each_layer,
        trim_holdback: options.trim_holdback.unwrap_or(defaults.trim_holdback),
        ..defaults
    };
    let inner = BuildWriter::create(path, &info, &start, writer_options)?;
    Ok(Box::new(Neutral {
        inner,
        slots,
        not_written,
    }))
}

fn unit_text(q: &Quantity) -> Option<String> {
    q.unit.spelling.clone().or_else(|| q.unit.id.clone())
}

fn seal_member(m: &WriteMember) -> SealMember {
    SealMember {
        name: m.name.clone(),
        source: match &m.source {
            WriteSource::Bytes(bytes) => MemberSource::Bytes(bytes.clone()),
            WriteSource::File(path) => MemberSource::File(path.clone()),
        },
    }
}

fn stream_info(
    stream: &Option<build_log_model::StreamSpec>,
    fallback_bits: Option<i64>,
) -> Option<StreamInfo> {
    let stream = stream.as_ref()?;
    let captured: Option<CapturedWidth> = stream.captured;
    Some(StreamInfo {
        bit_resolution: captured
            .map(|c| c.bits)
            .or_else(|| fallback_bits.and_then(|b| u8::try_from(b).ok())),
        encoding: captured
            .map(|c| c.encoding)
            .filter(|e| *e != CapturedEncoding::Unknown),
    })
}

/// Whether a parameter is written by something other than the attribute table: the build's sample period, and an axis's bit resolutions, smoothing and protocol **when that axis, and for a
/// bit resolution that stream, is written**. A value of an axis or stream that is not written is not handled: it is reported, and never lost silently.
fn is_handled_elsewhere(name: &str, axes: &[AxisInfo]) -> bool {
    if name == "scanner_card.sample_period" {
        return true;
    }
    let axis = [
        ("galvo_x", Axis::X),
        ("galvo_y", Axis::Y),
        ("galvo_z", Axis::Z),
        ("galvo_focus", Axis::Focus),
    ]
    .into_iter()
    .find_map(|(galvo, axis)| {
        name.strip_prefix(galvo)
            .and_then(|rest| rest.strip_prefix('.'))
            .map(|field| (axis, field))
    });
    let Some((axis, field)) = axis else {
        return false;
    };
    let Some(entry) = axes.iter().find(|a| a.axis == axis) else {
        return false;
    };
    match field {
        "actual_bit_resolution" => entry.actual.is_some(),
        "commanded_bit_resolution" => entry.commanded.is_some(),
        "smoothing_kernel" | "smoothing_parameters" | "protocol" => true,
        _ => false,
    }
}

fn attr_of(kind: Kind, value: &ParameterValue) -> Option<(Attr, Option<String>)> {
    match (kind, value) {
        (Kind::Quantity, ParameterValue::Quantity(q)) => Some((Attr::Float(q.value), unit_text(q))),
        (Kind::Plain, ParameterValue::Plain(n)) => Some((Attr::Float(*n), None)),
        (Kind::Quantity, ParameterValue::Plain(n)) => Some((Attr::Float(*n), None)),
        (Kind::Whole, ParameterValue::Whole(n)) => Some((Attr::Int(i32::try_from(*n).ok()?), None)),
        (Kind::Flag, ParameterValue::Flag(b)) => Some((Attr::Int(i32::from(*b)), None)),
        _ => None,
    }
}

/// The attributes of a laser, and the names of the parameters V18 has no place for.
type Written = (Vec<(String, Attr)>, Vec<String>);

/// The attributes of a laser from its parameters, by the reader's own table, and the names of the values it has no place for.
fn attributes(
    parameters: &LaserParameters,
    number: u32,
    axes: &[AxisInfo],
) -> Result<Written, Error> {
    let mut attributes = Vec::new();
    let mut skipped = Vec::new();
    for (name, value) in parameters.values() {
        if is_handled_elsewhere(&name, axes) {
            continue;
        }
        let Some(row) = ROWS.iter().find(|row| row.name == name) else {
            skipped.push(format!("laser {number}: {name}"));
            continue;
        };
        let (attr, unit) = attr_of(row.kind, &value).ok_or_else(|| {
            refuse(format!(
                "laser {number}: `{name}` is {value:?}, which `{}` cannot hold",
                row.attribute
            ))
        })?;
        attributes.push((row.attribute.to_string(), attr));
        if let Some(unit) = unit {
            attributes.push((
                format!("{}{}", row.attribute, layout::UNITS_SUFFIX),
                Attr::Text(unit),
            ));
        }
    }
    // the protocol is one value for the laser, which every axis it writes shares: axes that name different protocols cannot be stored as one, and are refused
    let mut protocols: Vec<build_log_model::GalvoProtocol> = Vec::new();
    for entry in axes {
        if let Some(protocol) = &parameters.galvo(entry.axis).protocol {
            if !protocols.contains(protocol) {
                protocols.push(protocol.clone());
            }
        }
    }
    if protocols.len() > 1 {
        return Err(refuse(format!(
            "laser {number}: its axes name different protocols ({protocols:?}), and V18 stores one protocol for a laser"
        )));
    }
    if let Some(protocol) = protocols.pop() {
        use build_log_model::GalvoProtocol as P;
        let text = match protocol {
            P::Sl2100 => layout::PROTOCOL_SL2_100.to_string(),
            P::Xy2100 => layout::PROTOCOL_XY2_100.to_string(),
            P::Other(text) => text,
            _ => String::new(),
        };
        if !text.is_empty() {
            attributes.push((layout::COMMUNICATION_PROTOCOL.to_string(), Attr::Text(text)));
        }
    }
    Ok((attributes, skipped))
}

/// How an equation reads, for the calibration's `Algorithm_Equation` text.
fn equation_text(equation: &Equation) -> String {
    match &equation.kind {
        EquationKind::Linear => layout::EQUATION_LINEAR_TEXT.to_string(),
        EquationKind::Polynomial => {
            let mut text = String::from(layout::EQUATION_POLYNOMIAL_FIRST);
            for k in 1..equation.constants.len() {
                text.push_str(&if k == 1 {
                    " + c1*V".to_string()
                } else {
                    format!(" + c{k}*V^{k}")
                });
            }
            text
        }
        _ => String::new(),
    }
}

fn power_calibration(equation: &Equation) -> PowerCalibration {
    let (kind, named) = match &equation.kind {
        EquationKind::Linear => (layout::ALGORITHM_LINEAR.to_string(), true),
        EquationKind::Polynomial => (layout::ALGORITHM_POLYNOMIAL.to_string(), true),
        EquationKind::Other(text) => (text.clone(), false),
        _ => (String::new(), false),
    };
    let mut attributes = vec![(layout::ALGORITHM_TYPE.to_string(), Attr::Text(kind))];
    let text = equation_text(equation);
    if !text.is_empty() {
        attributes.push((layout::ALGORITHM_EQUATION.to_string(), Attr::Text(text)));
    }
    attributes.push((
        layout::INPUT_UNITS.to_string(),
        Attr::Text(layout::VOLTS.into()),
    ));
    attributes.push((
        layout::OUTPUT_UNITS.to_string(),
        Attr::Text(layout::WATTS.into()),
    ));
    PowerCalibration {
        attributes,
        constants: if named {
            equation
                .constants
                .iter()
                .map(|c| (c.name.clone(), c.value))
                .collect()
        } else {
            Vec::new()
        },
    }
}

fn laser_info(laser: &build_log_model::LaserSpec) -> Result<(LaserInfo, Vec<String>), Error> {
    let number = laser.key.number;
    let mut axes = Vec::new();
    for entry in &laser.axes {
        let Some(name) = layout::axis_name(entry.axis) else {
            return Err(refuse(format!(
                "laser {number} has the axis {:?}, which V18 has no columns for",
                entry.axis
            )));
        };
        if axes.iter().any(|a: &AxisInfo| a.axis == entry.axis) {
            return Err(refuse(format!("laser {number} has the axis {name} twice")));
        }
        let galvo = laser.parameters.galvo(entry.axis);
        // a width that stands in for one the spec does not give is checked before it is narrowed: a value that does not fit is refused, and not dropped
        for (stream, bits) in [
            (&entry.actual, galvo.actual_bit_resolution),
            (&entry.commanded, galvo.commanded_bit_resolution),
        ] {
            if stream.as_ref().is_some_and(|s| s.captured.is_none())
                && bits.is_some_and(|b| !(1..=32).contains(&b))
            {
                return Err(refuse(format!(
                    "laser {number}: the axis {name} has a bit resolution outside 1 to 32"
                )));
            }
        }
        let smoothing = entry
            .smoothing
            .as_ref()
            .map(|s| (s.kernel.clone(), s.parameters))
            .or_else(|| {
                (galvo.smoothing_kernel.is_some() || galvo.smoothing_parameters.is_some())
                    .then(|| (galvo.smoothing_kernel.clone(), galvo.smoothing_parameters))
            });
        axes.push(AxisInfo {
            axis: entry.axis,
            actual: stream_info(&entry.actual, galvo.actual_bit_resolution),
            commanded: stream_info(&entry.commanded, galvo.commanded_bit_resolution),
            smoothing: smoothing.map(|(kernel, parameters)| SmoothingInfo { kernel, parameters }),
        });
    }
    let (attributes, mut skipped) = attributes(&laser.parameters, number, &axes)?;
    // what V18 keeps beside the numbers: the grid, the file, and the equation
    let power = laser.parameters.light_source.volts_to_watts.as_ref();
    let corrections = if laser.corrections.is_some() || power.is_some() {
        let c = laser.corrections.as_ref();
        let (inverse, inverse_shape) = match c.and_then(|c| c.inverse.as_ref()) {
            Some(grid) => {
                let build_log_model::ColumnData::F64(values) = &grid.values else {
                    return Err(refuse(format!(
                        "laser {number}: the inverse grid is not float64, which is how V18 stores it"
                    )));
                };
                let extents = grid.extents.as_slice();
                let [a, b, d] = extents else {
                    return Err(refuse(format!(
                        "laser {number}: the inverse grid has {} extents, and V18 stores three",
                        extents.len()
                    )));
                };
                (
                    values.as_slice().to_vec(),
                    [*a as usize, *b as usize, *d as usize],
                )
            }
            None => (Vec::new(), [0; 3]),
        };
        Some(CorrectionSet {
            file: c.map(|c| c.file.clone()).unwrap_or_default(),
            file_attributes: c
                .map(|c| {
                    c.file_attributes
                        .iter()
                        .map(|(k, v)| (k.clone(), Attr::Text(v.clone())))
                        .collect()
                })
                .unwrap_or_default(),
            inverse,
            inverse_shape,
            inverse_meaning: c.and_then(|c| c.inverse_meaning),
            power: power.map(power_calibration),
        })
    } else {
        None
    };
    for grid in &laser.parameters.grids {
        if grid.name != layout::GRID_INVERSE {
            skipped.push(format!("laser {number}: the grid `{}`", grid.name));
        }
    }
    let mut info = LaserInfo::new(
        number,
        PositionChannels {
            actual: [false; 4],
            commanded: [false; 4],
        },
    );
    info.axes = axes;
    info.attributes = attributes;
    info.corrections = corrections;
    Ok((info, skipped))
}

struct Slot {
    key: LaserKey,
    channels: PositionChannels,
}

/// The writer the registry gives for V18.
struct Neutral {
    inner: BuildWriter,
    slots: Vec<Slot>,
    not_written: Vec<String>,
}

impl Neutral {
    fn slot(&self, laser: &LaserKey) -> Result<&Slot, Error> {
        self.slots
            .iter()
            .find(|s| s.key.number == laser.number)
            .ok_or_else(|| refuse(format!("the build has no laser {}", laser.number)))
    }
}

impl BuildWrite for Neutral {
    fn path(&self) -> &Path {
        self.inner.path()
    }

    fn not_written(&self) -> &[String] {
        &self.not_written
    }

    fn begin_layer(&mut self, layer: LayerId) -> Result<(), Error> {
        self.inner.begin_layer(layer.0)
    }

    fn append(&mut self, block: &RawBlock<'_>) -> Result<(), Error> {
        let number = block.laser.number;
        let channels = self.slot(block.laser)?.channels;
        let mut positions: [Option<&[i32]>; 8] = [None; 8];
        for (index, entry) in block.axes.iter().enumerate() {
            // an axis is given once, whether or not its samples are: a second entry would replace the first's streams before they were checked
            if block.axes[..index]
                .iter()
                .any(|other| other.axis == entry.axis)
            {
                return Err(refuse(format!(
                    "laser {number}: a block gave the axis {:?} twice",
                    entry.axis
                )));
            }
            let Some(k) = layout::AXES.iter().position(|a| *a == entry.axis) else {
                return Err(refuse(format!(
                    "laser {number}: a block gave the axis {:?}, which V18 has no columns for",
                    entry.axis
                )));
            };
            positions[k] = entry.actual;
            positions[k + 4] = entry.commanded;
        }
        for (k, samples) in positions.iter().enumerate() {
            if samples.is_some() != channels.has(k) {
                return Err(refuse(format!(
                    "laser {number}: the streams of a block are not the streams the laser was described with"
                )));
            }
        }
        self.inner.append_laser(
            number,
            &LaserBlock {
                positions,
                power: block.power,
                state: block.state,
            },
        )
    }

    fn discard_trailing(&mut self, laser: &LaserKey, n: usize) -> Result<(), Error> {
        self.slot(laser)?;
        self.inner.discard_trailing(laser.number, n)
    }

    fn end_layer(&mut self, end: &LayerEnd) -> Result<(), Error> {
        for w in &end.windows {
            self.slot(&w.laser)?;
        }
        let windows: Vec<LaserWindow> = end
            .windows
            .iter()
            .map(|w| LaserWindow {
                laser: w.laser.number,
                start_us: w.start_us,
                end_us: w.end_us,
            })
            .collect();
        self.inner
            .end_layer_at(end.layer.0, &windows, end.ended_utc)
    }

    fn record(&mut self, record: &SensorRecord<'_>) -> Result<(), Error> {
        self.inner.record(&super::super::input::SensorRecord {
            sensor: record.sensor,
            layer: record.layer,
            source_ts_ns: record.source_ts_ns,
            value: record.value,
        })
    }

    fn attach(&mut self, members: &[WriteMember]) -> Result<(), Error> {
        let members: Vec<SealMember> = members.iter().map(seal_member).collect();
        self.inner.attach(&members)
    }

    fn finish(self: Box<Self>, complete: bool, finish: &FinishSpec) -> Result<WriteReport, Error> {
        let Neutral {
            inner, not_written, ..
        } = *self;
        let report = inner.finish(
            complete,
            &Finish {
                final_archive: finish.final_archive,
                expected: finish.expected.iter().map(expected_member).collect(),
            },
        )?;
        let mut out = WriteReport::new(report.path);
        out.layers = report.layers;
        out.complete = report.complete;
        out.members = report.members;
        out.archive_len = report.archive_len;
        out.not_written = not_written;
        Ok(out)
    }
}

fn expected_member(item: &ExpectedItem) -> ExpectedMember {
    match &item.skipped {
        None => ExpectedMember::present(item.name.clone()),
        Some(reason) => ExpectedMember::skipped(item.name.clone(), reason.clone()),
    }
}
