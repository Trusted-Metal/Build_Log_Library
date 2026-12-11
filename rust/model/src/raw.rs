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

//! The raw contract: what a version holds of one laser in one layer, **as captured**, in one shape for every version (decisions C1 to C4 of
//! `docs/raw-contract-and-conversion.md`).
//!
//! * **Layer:** the Model: plain types, no I/O, no HDF5, and nothing that names a group or path of a file. **Group:** streams and telemetry.
//! * **Constructed by:** the library ([`BuildSource::read_raw_laser`]); a writer builds the same types from what it captured.
//! * **Requirement:** the stable interface across versions (BL-VA).
//!
//! # What this module claims, and what it does not
//!
//! * **Raw is as captured.** Position codes, power in volts, laser state, the window of the samples: no correction, no unit conversion, no time shift. What a
//!   consumer does with them is the processing crate's business, and it asks for a stage.
//! * **Streams are found by kind, not by name.** A version spells its channels as it likes (`Laser_Power` in V17, `Power` in V18); the descriptor's
//!   [`ChannelKind`] says what a channel is, and that is what this reads by.
//! * **A scanner has the axes it has.** The list holds an axis only if one of its streams was recorded in the layer: an XY scanner has two entries, an XYZ
//!   one three, and a scanner with a focus axis four. Nothing assumes three.
//! * **Positions are widened to `i32`**, whatever width they were stored in (V17 stores a 16-bit commanded position of the XY2-100E as an `i16`). The width the
//!   hardware delivered is the stream's [`CapturedWidth`]: the bit resolution the file records for the axis, with an encoding that stays unknown until a file
//!   says (nothing is guessed).
//! * **Where a version does not hold something, the answer is `None`**, and that is not an error.

use crate::channel::{Axis, CapturedEncoding, CapturedWidth, ChannelKind};
use crate::column::{BuildSource, ColumnData, ColumnRequest, ReadContext, Shared};
use crate::error::{Error, ErrorKind, Location};
use crate::identity::{LaserKey, LayerId, Presence};
use crate::time::TimeWindow;
use crate::units::Quantity;

/// One recorded stream of a laser in a layer: its values as stored (widened where it is a position) and the width the hardware delivered them in.
// constructed-by: library
// bulk-container: the shared, immutable buffer that holds the values of one stream
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RawStream<T> {
    pub values: Shared<T>,
    /// The bit resolution (and encoding, where known) of the stream as captured. `None` where the file does not record it.
    pub captured: Option<CapturedWidth>,
}

impl<T> RawStream<T> {
    pub fn new(values: Shared<T>, captured: Option<CapturedWidth>) -> Self {
        RawStream { values, captured }
    }
}

/// How an axis's actual position is smoothed, as the file holds it. The library only carries it: another team processes it. The kernel is free text
/// (`GAUSSIAN` is the only one that exists, and more may come) and the parameter is in microseconds.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Smoothing {
    pub kernel: Option<String>,
    pub parameters: Option<f64>,
}

/// One axis of a laser's scanner: an actual and a commanded stream, each with its own captured width, and the axis's smoothing.
// constructed-by: library
// bulk-container: holds the streams of one axis
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RawAxis {
    pub axis: Axis,
    pub actual: Option<RawStream<i32>>,
    pub commanded: Option<RawStream<i32>>,
    pub smoothing: Option<Smoothing>,
}

impl RawAxis {
    pub fn new(axis: Axis) -> Self {
        RawAxis {
            axis,
            actual: None,
            commanded: None,
            smoothing: None,
        }
    }
}

/// What a version holds of one laser in one layer, as captured: the axes the scanner has, the laser's power (volts) and state, and when and how often it was
/// sampled.
// constructed-by: library
// bulk-container: holds the streams of one laser in one layer
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RawLaser {
    pub layer: LayerId,
    pub laser: LaserKey,
    /// The first and last stored sample, as the version gives them.
    pub window: Option<TimeWindow>,
    /// The sample period, where the version gives one.
    pub period: Option<Quantity>,
    /// The scanner's axes, in the order X, Y, Z, Focus: only those with a recorded stream.
    pub axes: Vec<RawAxis>,
    /// The power of the laser in volts.
    pub power: Option<RawStream<f32>>,
    /// Whether the laser is on, as stored.
    pub state: Option<RawStream<u8>>,
}

impl RawLaser {
    pub fn new(layer: LayerId, laser: LaserKey) -> Self {
        RawLaser {
            layer,
            laser,
            window: None,
            period: None,
            axes: Vec::new(),
            power: None,
            state: None,
        }
    }

    /// The entry of one axis, if the scanner recorded it.
    pub fn axis(&self, axis: Axis) -> Option<&RawAxis> {
        self.axes.iter().find(|entry| entry.axis == axis)
    }
}

fn axis_rank(axis: Axis) -> u8 {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
        Axis::Focus => 3,
    }
}

fn located(error: Error, layer: LayerId, laser: &LaserKey) -> Error {
    error.at(Location::new()
        .with_layer(layer)
        .with_laser(laser.clone())
        .with_operation("read_raw_laser"))
}

/// Widens the values of a position column to `i32`. A column of a type that cannot be a position (a float, a 64-bit integer, text) is `Corrupt`: it is not
/// widened to something else.
fn widen_positions(data: &ColumnData) -> Result<Shared<i32>, String> {
    match data {
        ColumnData::I32(values) => Ok(values.clone()),
        ColumnData::I16(values) => Ok(Shared::new(
            values.as_slice().iter().map(|v| i32::from(*v)).collect(),
        )),
        ColumnData::I8(values) => Ok(Shared::new(
            values.as_slice().iter().map(|v| i32::from(*v)).collect(),
        )),
        ColumnData::U16(values) => Ok(Shared::new(
            values.as_slice().iter().map(|v| i32::from(*v)).collect(),
        )),
        ColumnData::U8(values) => Ok(Shared::new(
            values.as_slice().iter().map(|v| i32::from(*v)).collect(),
        )),
        _ => Err("a position column that is not a whole number of at most 32 bits".to_string()),
    }
}

fn recorded(presence: Option<&Presence>) -> bool {
    // a stream that is in the file and holds no sample is recorded: it is an empty stream, which is not the same as one the file does not have
    matches!(
        presence,
        Some(Presence::Recorded { .. }) | Some(Presence::RecordedEmpty)
    )
}

/// The raw contract for one laser in one layer, read through the source's own columns and the descriptors of its channels. Provided for every source by
/// [`BuildSource::read_raw_laser`]: no adapter has its own.
///
/// Errors: `InvalidIndex` for a laser the build does not have or a layer in which it has nothing, `Corrupt` for a column that cannot be what its kind says, and
/// what [`ColumnSource::read`](crate::ColumnSource::read) gives for a column. Every error carries the layer, the laser and the operation `read_raw_laser`.
pub fn read_raw_laser<B: BuildSource + ?Sized>(
    source: &B,
    layer: LayerId,
    laser: &LaserKey,
    context: &ReadContext,
) -> Result<RawLaser, Error> {
    // what the layer records of the laser, and no more of the build: reading one laser must not walk every layer (a followed file reads each new layer as it completes)
    let detail = source
        .layer_meta(layer)
        .map_err(|e| located(e, layer, laser))?;
    let found = detail.laser(laser).ok_or_else(|| {
        located(
            Error::new(ErrorKind::InvalidIndex {
                what: "a laser that the layer does not record".to_string(),
            }),
            layer,
            laser,
        )
    })?;
    let in_layer = &found.entry;
    let parameters = source
        .laser_parameters(laser)
        .map_err(|e| located(e, layer, laser))?;
    let mut raw = RawLaser::new(layer, laser.clone());
    raw.window = in_layer.time_axis.window.clone();
    raw.period = in_layer.time_axis.period.clone();

    for descriptor in &found.channels {
        if !recorded(descriptor.presence.get(layer)) {
            continue;
        }
        let request = ColumnRequest::new(layer, Some(laser.clone()), descriptor.key.clone());
        match &descriptor.kind {
            ChannelKind::ActualPosition { axis } | ChannelKind::CommandedPosition { axis } => {
                let actual = matches!(descriptor.kind, ChannelKind::ActualPosition { .. });
                let data = source
                    .read(&request, context)
                    .map_err(|e| located(e, layer, laser))?;
                let values = widen_positions(&data).map_err(|detail| {
                    located(
                        Error::new(ErrorKind::Corrupt {
                            detail: format!("`{}` is {detail}", descriptor.key),
                        }),
                        layer,
                        laser,
                    )
                })?;
                let galvo = parameters.as_ref().map(|p| p.galvo(*axis));
                let bits = galvo
                    .and_then(|g| {
                        if actual {
                            g.actual_bit_resolution
                        } else {
                            g.commanded_bit_resolution
                        }
                    })
                    .and_then(|bits| u8::try_from(bits).ok())
                    .filter(|bits| (1..=64).contains(bits));
                let captured = descriptor.captured_width.or_else(|| {
                    bits.map(|bits| CapturedWidth {
                        bits,
                        encoding: CapturedEncoding::Unknown,
                    })
                });
                let position = match raw.axes.iter().position(|entry| entry.axis == *axis) {
                    Some(at) => at,
                    None => {
                        let mut entry = RawAxis::new(*axis);
                        entry.smoothing = galvo.and_then(|g| {
                            (g.smoothing_kernel.is_some() || g.smoothing_parameters.is_some()).then(
                                || Smoothing {
                                    kernel: g.smoothing_kernel.clone(),
                                    parameters: g.smoothing_parameters,
                                },
                            )
                        });
                        raw.axes.push(entry);
                        raw.axes.len() - 1
                    }
                };
                let stream = Some(RawStream::new(values, captured));
                if actual {
                    raw.axes[position].actual = stream;
                } else {
                    raw.axes[position].commanded = stream;
                }
            }
            ChannelKind::LaserPower => {
                let data = source
                    .read(&request, context)
                    .map_err(|e| located(e, layer, laser))?;
                let ColumnData::F32(values) = data else {
                    return Err(located(
                        Error::new(ErrorKind::Corrupt {
                            detail: format!(
                                "the laser power `{}` is not 32-bit floats",
                                descriptor.key
                            ),
                        }),
                        layer,
                        laser,
                    ));
                };
                raw.power = Some(RawStream::new(values, descriptor.captured_width));
            }
            ChannelKind::LaserState => {
                let data = source
                    .read(&request, context)
                    .map_err(|e| located(e, layer, laser))?;
                let ColumnData::U8(values) = data else {
                    return Err(located(
                        Error::new(ErrorKind::Corrupt {
                            detail: format!("the laser state `{}` is not bytes", descriptor.key),
                        }),
                        layer,
                        laser,
                    ));
                };
                raw.state = Some(RawStream::new(values, descriptor.captured_width));
            }
            _ => {}
        }
    }
    raw.axes.sort_by_key(|entry| axis_rank(entry.axis));
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{ChannelDType, ChannelDescriptor, ClockClass, EnumLabels, NumericType};
    use crate::column::InMemorySource;
    use crate::error::ErrorClass;
    use crate::identity::ChannelKey;
    use crate::meta::{BuildIdentity, BuildMeta, LaserLayerMeta, LaserMeta};
    use crate::params::LaserParameters;

    const LAYER: LayerId = LayerId(1);

    fn laser() -> LaserKey {
        LaserKey::new("1", 1)
    }

    fn key(name: &str) -> ChannelKey {
        ChannelKey::new([name])
    }

    fn ints(values: &[i32]) -> ColumnData {
        ColumnData::I32(Shared::new(values.to_vec()))
    }

    /// A build with one laser in layer 1 and the given channels (name, kind, stored column), under whatever spelling the caller likes.
    fn source(
        parameters: Option<LaserParameters>,
        channels: Vec<(&str, ChannelKind, ColumnData)>,
    ) -> InMemorySource {
        let mut build = BuildMeta::new(BuildIdentity {
            build_id: Some("b".into()),
            date: None,
            username: None,
            alloy: None,
            part_count: None,
            project_id: None,
            source_mcf_name: None,
            source_mcf_hash: None,
        });
        let mut meta = LaserMeta::new(laser());
        meta.parameters = parameters;
        meta.layers
            .insert(LAYER, LaserLayerMeta::new(Presence::from_count(3)));
        let mut source = InMemorySource::new();
        for (name, kind, data) in channels {
            let dtype = match &kind {
                ChannelKind::LaserState => ChannelDType::Enum {
                    labels: EnumLabels::Unknown,
                },
                _ => ChannelDType::Numeric(NumericType::I32),
            };
            let mut descriptor =
                ChannelDescriptor::new(key(name), kind, ClockClass::LaserSynchronous, dtype);
            descriptor
                .presence
                .insert(LAYER, Presence::from_count(data.len() as u64));
            meta.channels.push(descriptor);
            source.insert(LAYER, Some(laser()), key(name), data);
        }
        build.add_laser(meta);
        build.synthesise_missing_layers();
        source.set_build(build);
        source
    }

    fn read(source: &InMemorySource) -> Result<RawLaser, Error> {
        source.read_raw_laser(LAYER, &laser(), &ReadContext::new())
    }

    #[test]
    fn channels_are_found_by_kind_whatever_the_version_calls_them() {
        let values = |scale: i32| ints(&[scale, 2 * scale, 3 * scale]);
        // two versions spell the power and the state differently: the same raw laser comes out of both
        let spelled = |power: &str, state: &str| {
            source(
                None,
                vec![
                    (
                        "ax",
                        ChannelKind::ActualPosition { axis: Axis::X },
                        values(1),
                    ),
                    (
                        "cx",
                        ChannelKind::CommandedPosition { axis: Axis::X },
                        values(2),
                    ),
                    (
                        power,
                        ChannelKind::LaserPower,
                        ColumnData::F32(Shared::new(vec![0.5, 1.0, 1.5])),
                    ),
                    (
                        state,
                        ChannelKind::LaserState,
                        ColumnData::U8(Shared::new(vec![0, 1, 1])),
                    ),
                ],
            )
        };
        let one = read(&spelled("power_one", "state_one")).unwrap();
        let two = read(&spelled("power_two", "state_two")).unwrap();
        assert_eq!(one, two);
        assert_eq!(one.power.unwrap().values.as_slice(), [0.5, 1.0, 1.5]);
        assert_eq!(one.state.unwrap().values.as_slice(), [0, 1, 1]);
    }

    #[test]
    fn a_scanner_has_the_axes_it_recorded_in_the_order_x_y_z_focus() {
        let position = |axis| ChannelKind::ActualPosition { axis };
        let xy = read(&source(
            None,
            vec![
                ("ay", position(Axis::Y), ints(&[1, 2, 3])),
                ("ax", position(Axis::X), ints(&[1, 2, 3])),
            ],
        ))
        .unwrap();
        let order = |raw: &RawLaser| raw.axes.iter().map(|a| a.axis).collect::<Vec<_>>();
        assert_eq!(order(&xy), [Axis::X, Axis::Y]);
        assert!(xy.axis(Axis::Z).is_none());

        // a scanner with a focus axis and no Z has just the three it recorded, and no stream is invented
        let focus = read(&source(
            None,
            vec![
                ("f", position(Axis::Focus), ints(&[7, 8, 9])),
                ("ay", position(Axis::Y), ints(&[1, 2, 3])),
                ("ax", position(Axis::X), ints(&[1, 2, 3])),
            ],
        ))
        .unwrap();
        assert_eq!(order(&focus), [Axis::X, Axis::Y, Axis::Focus]);
        let entry = focus.axis(Axis::Focus).unwrap();
        assert!(entry.commanded.is_none());
        assert_eq!(entry.actual.as_ref().unwrap().values.as_slice(), [7, 8, 9]);
    }

    #[test]
    fn positions_stored_narrow_are_widened_and_say_the_width_they_were_captured_in() {
        let mut parameters = LaserParameters::new();
        parameters.galvo_x.actual_bit_resolution = Some(18);
        parameters.galvo_x.commanded_bit_resolution = Some(16);
        parameters.galvo_x.smoothing_kernel = Some("GAUSSIAN".to_string());
        parameters.galvo_x.smoothing_parameters = Some(60.0);
        let raw = read(&source(
            Some(parameters),
            vec![
                (
                    "ax",
                    ChannelKind::ActualPosition { axis: Axis::X },
                    ints(&[-131_072, 0, 131_071]),
                ),
                (
                    "cx",
                    ChannelKind::CommandedPosition { axis: Axis::X },
                    // the XY2-100E's commanded position is 16 bits, and V17 stores it as an `i16`
                    ColumnData::I16(Shared::new(vec![-32_768, 0, 32_767])),
                ),
            ],
        ))
        .unwrap();
        let x = raw.axis(Axis::X).unwrap();
        let commanded = x.commanded.as_ref().unwrap();
        assert_eq!(commanded.values.as_slice(), [-32_768, 0, 32_767]);
        assert_eq!(
            commanded.captured,
            Some(CapturedWidth {
                bits: 16,
                encoding: CapturedEncoding::Unknown
            })
        );
        assert_eq!(x.actual.as_ref().unwrap().captured.unwrap().bits, 18);
        assert_eq!(
            x.smoothing,
            Some(Smoothing {
                kernel: Some("GAUSSIAN".to_string()),
                parameters: Some(60.0)
            })
        );
    }

    #[test]
    fn a_file_that_records_no_width_gives_none_and_not_a_guess() {
        let raw = read(&source(
            None,
            vec![(
                "ax",
                ChannelKind::ActualPosition { axis: Axis::X },
                ints(&[1, 2, 3]),
            )],
        ))
        .unwrap();
        let x = raw.axis(Axis::X).unwrap();
        assert_eq!(x.actual.as_ref().unwrap().captured, None);
        assert_eq!(x.smoothing, None);
    }

    #[test]
    fn a_column_that_cannot_be_what_its_kind_says_is_corrupt_and_names_where() {
        let float = ColumnData::F32(Shared::new(vec![0.5, 1.0, 1.5]));
        let error = read(&source(
            None,
            vec![(
                "ax",
                ChannelKind::ActualPosition { axis: Axis::X },
                float.clone(),
            )],
        ))
        .unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Corrupt { .. }));
        assert_eq!(error.location().layer, Some(LAYER));
        assert_eq!(
            error.location().operation.as_deref(),
            Some("read_raw_laser")
        );

        let power_as_ints = read(&source(
            None,
            vec![("p", ChannelKind::LaserPower, ints(&[1, 2, 3]))],
        ))
        .unwrap_err();
        assert!(matches!(power_as_ints.kind(), ErrorKind::Corrupt { .. }));
    }

    #[test]
    fn a_stream_that_is_recorded_and_empty_is_there_and_empty() {
        // a laser that stored nothing in a layer (V16 keeps one in every layer) still has its streams, with no sample
        let raw = read(&source(
            None,
            vec![
                (
                    "ax",
                    ChannelKind::ActualPosition { axis: Axis::X },
                    ints(&[]),
                ),
                (
                    "p",
                    ChannelKind::LaserPower,
                    ColumnData::F32(Shared::new(Vec::new())),
                ),
            ],
        ))
        .unwrap();
        let x = raw.axis(Axis::X).expect("the axis is recorded");
        assert_eq!(x.actual.as_ref().unwrap().values.len(), 0);
        assert_eq!(raw.power.as_ref().unwrap().values.len(), 0);
        assert!(raw.state.is_none());
    }
    #[test]
    fn a_laser_or_a_layer_the_build_does_not_have_is_an_invalid_index() {
        let source = source(None, vec![]);
        let missing_laser = source
            .read_raw_laser(LAYER, &LaserKey::new("9", 9), &ReadContext::new())
            .unwrap_err();
        assert_eq!(missing_laser.class(), ErrorClass::Caller);
        assert!(matches!(
            missing_laser.kind(),
            ErrorKind::InvalidIndex { .. }
        ));
        let missing_layer = source
            .read_raw_laser(LayerId(9), &laser(), &ReadContext::new())
            .unwrap_err();
        assert!(matches!(
            missing_layer.kind(),
            ErrorKind::InvalidIndex { .. }
        ));
    }
}
