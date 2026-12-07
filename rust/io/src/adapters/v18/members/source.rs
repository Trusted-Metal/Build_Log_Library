//! The source of a finished build of per-layer members: its metadata (read lazily through [`super::walk`]), its samples and its sensors' records, with **the answers and the errors
//! of V18 as HDF5** for the same requests: a column the build does not have is `NotPresent` with the same words, a range outside a column `InvalidIndex` with its length, a time range
//! `UnsupportedInVersion`, and every error carries the request's location.

use std::sync::{Arc, OnceLock};

use arrow_array::{Array, Float32Array, Int32Array, RecordBatch, UInt8Array};
use build_log_archive::FileArchive;
use build_log_model::{
    availability_of, validate_build, AvailabilityReport, BuildMeta, BuildOverview, BuildSource,
    ColumnData, ColumnRange, ColumnRequest, ColumnSource, Error, ErrorKind, EventColumns,
    EventRequest, LaserKey, LayerDetail, LayerId, Location, Presence, ReadContext, Revision,
    Shared, ValidationReport,
};

use super::super::layout;
use super::super::KEY;
use super::contents::{Contents, LaserPart};
use super::read::read_columns;
use super::walk::MembersWalk;
use crate::toolkit::meta::Meta;

fn not_present(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::NotPresent { what: what.into() })
}

/// A build of members, read from its finished archive.
pub struct MembersSource {
    archive: Arc<FileArchive>,
    contents: Arc<Contents>,
    meta: Arc<Meta>,
    validation: OnceLock<Arc<ValidationReport>>,
    availability: OnceLock<Arc<AvailabilityReport>>,
}

impl MembersSource {
    /// Opens the build in `archive`: loads its build level and its index, and reads no layer.
    pub fn open(archive: Arc<FileArchive>) -> Result<Self, Error> {
        let contents = Arc::new(Contents::of_archive(&archive)?);
        let meta = Meta::lazy(Arc::new(MembersWalk::new(Arc::clone(&contents))))?;
        Ok(MembersSource {
            archive,
            contents,
            meta,
            validation: OnceLock::new(),
            availability: OnceLock::new(),
        })
    }

    /// The metadata, with what has been read of it.
    pub fn meta(&self) -> &Arc<Meta> {
        &self.meta
    }

    /// Where the column a request names is: its channel's name, and the laser's member in the layer (`None` for a laser that stored nothing there, whose channels are recorded and
    /// empty). The answers are the column engine's locator's.
    fn locate(&self, request: &ColumnRequest) -> Result<(String, Option<&LaserPart>), Error> {
        let Some(laser_key) = &request.laser else {
            return Err(not_present(
                "a column of the build and not of a laser (V18 has none that `read` serves)",
            ));
        };
        let detail = self
            .meta
            .layer(request.layer)?
            .ok_or_else(|| not_present("the layer"))?;
        let laser = detail
            .laser(laser_key)
            .ok_or_else(|| not_present("the laser in this layer"))?;
        let channel = laser
            .channels
            .iter()
            .find(|c| c.key == request.channel)
            .ok_or_else(|| not_present("the channel of this laser in this layer"))?;
        match channel.presence.get(request.layer) {
            Some(Presence::Recorded { .. }) | Some(Presence::RecordedEmpty) => {}
            _ => return Err(not_present("the channel in this layer")),
        }
        let name = channel
            .key
            .name()
            .ok_or_else(|| not_present("the channel"))?
            .to_string();
        Ok((
            name,
            self.contents
                .lasers
                .get(&(request.layer.0, laser_key.number)),
        ))
    }
}

/// An empty column of the type a channel is stored as.
fn empty(name: &str) -> ColumnData {
    if name == layout::POWER {
        ColumnData::F32(Shared::new(Vec::new()))
    } else if name == layout::STATE {
        ColumnData::U8(Shared::new(Vec::new()))
    } else {
        ColumnData::I32(Shared::new(Vec::new()))
    }
}
/// The values of one column across `batches`, typed as stored.
fn gather(batches: &[RecordBatch], name: &str) -> Result<Option<ColumnData>, Error> {
    macro_rules! take {
        ($t:ty, $variant:ident) => {{
            let mut out = Vec::new();
            for b in batches {
                let column = b
                    .column_by_name(name)
                    .ok_or_else(|| not_present("the channel"))?;
                let values = column.as_any().downcast_ref::<$t>().ok_or_else(|| {
                    Error::new(ErrorKind::Corrupt {
                        detail: format!("the column `{name}` is not stored as it should be"),
                    })
                })?;
                out.extend_from_slice(values.values());
            }
            Some(ColumnData::$variant(Shared::new(out)))
        }};
    }
    Ok(if batches.is_empty() {
        None
    } else if name == layout::POWER {
        take!(Float32Array, F32)
    } else if name == layout::STATE {
        take!(UInt8Array, U8)
    } else {
        take!(Int32Array, I32)
    })
}

/// The values a range selects of a column of `length` values, as the column engine says.
fn resolve(range: &ColumnRange, length: usize) -> Result<std::ops::Range<usize>, Error> {
    match range {
        ColumnRange::All => Ok(0..length),
        ColumnRange::Indices(r) => {
            if r.start > r.end || r.end > length as u64 {
                return Err(Error::new(ErrorKind::InvalidIndex {
                    what: format!(
                        "the indices {}..{} are outside a column of {length} values",
                        r.start, r.end
                    ),
                }));
            }
            Ok(r.start as usize..r.end as usize)
        }
        ColumnRange::Time { .. } => Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: KEY.to_string(),
            feature: "a time range (it needs a segment table, and these files store none)"
                .to_string(),
        })),
        _ => Err(Error::new(ErrorKind::UnsupportedInVersion {
            version: KEY.to_string(),
            feature: "a kind of range that this reader does not know".to_string(),
        })),
    }
}

impl ColumnSource for MembersSource {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        (|| {
            context.check_cancelled()?;
            let (name, part) = self.locate(request)?;
            let length = part.map_or(0, |p| p.rows) as usize;
            let range = resolve(&request.range, length)?;
            let Some(part) = part else {
                return empty(&name).with_precision(request.precision);
            };
            let batches =
                read_columns(&self.archive, &part.place, &[name.as_str()], None, context)?;
            let whole = gather(&batches, &name)?.unwrap_or_else(|| empty(&name));
            if whole.len() != length {
                return Err(Error::new(ErrorKind::Corrupt {
                    detail: format!(
                        "`{}` holds {} values of `{name}`, and its layer record says {length}",
                        part.place.member,
                        whole.len()
                    ),
                }));
            }
            if let Some(progress) = &context.progress {
                progress.report(length as u64, length as u64);
            }
            let cut = if range == (0..length) {
                whole
            } else {
                whole
                    .slice(range)
                    .expect("the range was checked against the column")
            };
            cut.with_precision(request.precision)
        })()
        .map_err(|error| error.at(request.location()))
    }
    fn read_events(
        &self,
        request: &EventRequest,
        context: &ReadContext,
    ) -> Result<EventColumns, Error> {
        super::sensors::read_events(&self.archive, &self.contents, request, context)
            .map_err(|error| error.at(request.location()))
    }
}

impl BuildSource for MembersSource {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.meta.build()
    }

    fn revision(&self) -> Result<Revision, Error> {
        // a finished file does not grow
        Ok(Revision::default())
    }

    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        Ok(self.meta.overview())
    }

    fn layer_meta(&self, layer: LayerId) -> Result<Arc<LayerDetail>, Error> {
        match self.meta.layer(layer)? {
            Some(detail) => Ok(detail),
            None => Err(Error::new(ErrorKind::InvalidIndex {
                what: "a layer that the build does not hold".to_string(),
            })
            .at(Location::new().with_layer(layer).with_operation("discover"))),
        }
    }

    fn layers(&self) -> Result<Vec<LayerId>, Error> {
        Ok(self.meta.overview().layers.clone())
    }

    fn lasers_in_layer(&self, layer: LayerId) -> Result<Vec<LaserKey>, Error> {
        Ok(self
            .layer_meta(layer)?
            .lasers
            .iter()
            .map(|l| l.key.clone())
            .collect())
    }

    fn validate(&self) -> Result<Arc<ValidationReport>, Error> {
        if let Some(report) = self.validation.get() {
            return Ok(Arc::clone(report));
        }
        let build = self.meta.build()?;
        Ok(Arc::clone(
            self.validation
                .get_or_init(|| Arc::new(validate_build(&build))),
        ))
    }

    fn availability(&self) -> Result<Arc<AvailabilityReport>, Error> {
        if let Some(report) = self.availability.get() {
            return Ok(Arc::clone(report));
        }
        let validation = self.validate()?;
        let build = self.meta.build()?;
        // every channel of a member is one this reader reads
        Ok(Arc::clone(self.availability.get_or_init(|| {
            Arc::new(availability_of(&build, &validation, &|_| None))
        })))
    }
}
