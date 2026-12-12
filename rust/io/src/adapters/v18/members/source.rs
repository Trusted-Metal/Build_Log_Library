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

//! The source of a build of per-layer members, finished or growing: its metadata (read lazily through [`super::walk`]), its samples and its sensors' records, with **the answers
//! and the errors of V18 as HDF5** for the same requests: a column the build does not have is `NotPresent` with the same words, a range outside a column `InvalidIndex` with its
//! length, a time range `UnsupportedInVersion`, and every error carries the request's location.
//!
//! **Snapshots.** What the source answers comes from one [`Snapshot`]: the contents, the metadata over them and the reports, all of one moment of the file. A finished file has one;
//! a growing one gets a new one each time [`MembersSource::refresh`] finds more (`super::live`), and a query that is running keeps the one it started with.

use std::sync::{Arc, Mutex, OnceLock, RwLock};

use arrow_array::{Array, Float32Array, Int32Array, RecordBatch, UInt8Array};
use build_log_archive::{FileArchive, ReadAt};
use build_log_model::{
    availability_of, validate_build, AvailabilityReport, BuildMeta, BuildOverview, BuildSource,
    CacheStats, ColumnData, ColumnRange, ColumnRequest, ColumnSource, Dims, Error, ErrorKind,
    EventColumns, EventRequest, GridData, GridRequest, ImageData, ImageRequest, LaserKey,
    LaserParameters, LayerDetail, LayerId, Location, Presence, Quantity, ReadContext, Revision,
    Shared, ValidationReport,
};

use super::super::layout;
use super::super::KEY;
use super::contents::{Contents, FileBytes, LaserPart};
use super::live::Follow;
use super::read::{read_columns, Scan};
use super::walk::MembersWalk;
use crate::columns::{Cache, Held, Key};
use crate::toolkit::meta::Meta;

fn not_present(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::NotPresent { what: what.into() })
}

/// The bytes of a finished archive, read through its guarded file.
struct ArchiveBytes(Arc<FileArchive>);

impl ReadAt for ArchiveBytes {
    fn len(&self) -> std::io::Result<u64> {
        self.0.reader().len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.reader().read_at(offset, buf)
    }

    fn is_modified(&self) -> bool {
        self.0.is_modified()
    }
}

/// What the source answers from: one moment of the file.
pub(super) struct Snapshot {
    pub contents: Arc<Contents>,
    meta: Arc<Meta>,
    pub revision: Revision,
    validation: OnceLock<Arc<ValidationReport>>,
    availability: OnceLock<Arc<AvailabilityReport>>,
}

impl Snapshot {
    pub fn new(
        contents: Contents,
        revision: Revision,
        bytes: FileBytes,
    ) -> Result<Arc<Snapshot>, Error> {
        let contents = Arc::new(contents);
        let meta = Meta::lazy(Arc::new(MembersWalk::new(Arc::clone(&contents), bytes)))?;
        Ok(Arc::new(Snapshot {
            contents,
            meta,
            revision,
            validation: OnceLock::new(),
            availability: OnceLock::new(),
        }))
    }

    fn validation(&self) -> Result<Arc<ValidationReport>, Error> {
        if let Some(report) = self.validation.get() {
            return Ok(Arc::clone(report));
        }
        let build = self.meta.build()?;
        Ok(Arc::clone(
            self.validation
                .get_or_init(|| Arc::new(validate_build(&build))),
        ))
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

/// A build of members, read from its finished archive, or followed while its writer appends to it.
pub struct MembersSource {
    pub(super) bytes: FileBytes,
    pub(super) state: RwLock<Arc<Snapshot>>,
    /// How a growing file is followed; `None` for a finished one, which does not change.
    pub(super) follow: Option<Mutex<Follow>>,
    /// The decoded columns it has served, as much as each read's budget allows (decision D06-5: one cache for each open file). A laser's member in a layer is written whole and
    /// never changes, so a column is one block, and its key's generation is **the member's offset in the file**: a growing file's new members never meet an old block.
    pub(super) cache: Cache,
}

impl MembersSource {
    /// Opens the build in a finished `archive`: loads its build level and its index, and reads no layer.
    pub fn open(archive: Arc<FileArchive>) -> Result<Self, Error> {
        let index = archive
            .manifest()
            .index
            .clone()
            .unwrap_or_else(|| layout::INDEX_MEMBER.to_string());
        let contents = Contents::of_finished(archive.reader(), archive.members(), Some(&index))?;
        let bytes: FileBytes = Arc::new(ArchiveBytes(archive));
        let state = Snapshot::new(contents, Revision::default(), Arc::clone(&bytes))?;
        Ok(MembersSource {
            bytes,
            state: RwLock::new(state),
            follow: None,
            cache: Cache::new(),
        })
    }

    /// The snapshot that queries answer from now.
    pub(super) fn state(&self) -> Arc<Snapshot> {
        Arc::clone(&self.state.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// The whole column `name` of the laser's member `part`, as stored: from the cache, or decoded (and kept if the context's budget allows). Readers of the same column at once
    /// decode it once (the cache's fill). `length` is the rows the layer record gives the member, which the decoded column must have.
    fn whole_column(
        &self,
        request: &ColumnRequest,
        name: &str,
        part: &LaserPart,
        length: usize,
        context: &ReadContext,
    ) -> Result<ColumnData, Error> {
        let decode = || -> Result<ColumnData, Error> {
            let mut scan = Scan::new();
            let batches =
                read_columns(&self.bytes, &part.place, &[name], None, context, &mut scan)?;
            scan.finish(context);
            let whole = gather(&batches, name)?.unwrap_or_else(|| empty(name));
            if whole.len() != length {
                return Err(Error::new(ErrorKind::Corrupt {
                    detail: format!(
                        "`{}` holds {} values of `{name}`, and its layer record says {length}",
                        part.place.member,
                        whole.len()
                    ),
                }));
            }
            Ok(whole)
        };
        let key = Key {
            layer: request.layer,
            laser: request.laser.clone(),
            channel: request.channel.clone(),
            block: 0,
            generation: part.place.offset,
        };
        // a value is at least a byte: a column that cannot fit even so is not registered, and one that turns out larger is decoded and not kept
        let held =
            self.cache
                .block(&key, context, context.cache_budget(), length as u64, || {
                    let whole = decode()?;
                    Held::of_column(&whole).ok_or_else(|| {
                        Error::new(ErrorKind::Corrupt {
                            detail: format!("the column `{name}` is not stored as it should be"),
                        })
                    })
                })?;
        match held {
            Some(held) => {
                // served from the cache or by another reader's decode: the read is still reported complete, as a read that decodes is
                context.report(length as u64, length as u64);
                Ok(held.to_column())
            }
            None => decode(),
        }
    }

    /// Checks the members of `layer`, as of the snapshot queries answer from now: each one's bytes against its SHA-256, and each leaf of the content digest recomputed from the
    /// decoded values against the one recorded. It reads the whole layer. `InvalidIndex` for a layer the build does not hold (yet).
    pub fn verify_layer(&self, layer: LayerId) -> Result<crate::digest::LayerCheck, Error> {
        self.check_file()?;
        let state = self.state();
        if !state.contents.layers.contains(&layer.0) {
            return Err(Error::new(ErrorKind::InvalidIndex {
                what: "a layer that the build does not hold (yet)".to_string(),
            })
            .at(Location::new().with_layer(layer).with_operation("verify")));
        }
        super::verify::check_layer(
            self.bytes.as_ref(),
            &state.contents,
            layer.0,
            &ReadContext::new(),
        )
        .map_err(|e| e.at(Location::new().with_layer(layer).with_operation("verify")))
    }

    /// The attachments as of the snapshot queries answer from now, by name.
    pub fn attachments(&self) -> Vec<crate::live::Attachment> {
        self.state()
            .contents
            .attachments
            .values()
            .map(|p| crate::live::Attachment {
                name: p.member.clone(),
                size: p.size,
                sha256: p.sha256.clone(),
            })
            .collect()
    }

    /// The bytes of an attachment, checked against its recorded SHA-256.
    pub fn read_attachment(&self, name: &str) -> Result<Vec<u8>, Error> {
        self.check_file()?;
        let state = self.state();
        let place = state
            .contents
            .attachments
            .get(name)
            .ok_or_else(|| not_present(format!("the attachment `{name}`")))?;
        let mut bytes = vec![0u8; place.size as usize];
        self.bytes
            .read_exact_at(place.offset, &mut bytes)
            .map_err(|e| super::pq::parquet_error(&format!("reading `{name}`"), e))?;
        if super::pq::sha256_hex(&bytes) != place.sha256 {
            return Err(Error::new(ErrorKind::Corrupt {
                detail: format!("the bytes of `{name}` do not match the SHA-256 recorded for it"),
            }));
        }
        Ok(bytes)
    }

    /// For a followed file: `FileChanged` if it became shorter than it was, so that what was read from it may be gone.
    pub(super) fn check_file(&self) -> Result<(), Error> {
        if self.follow.is_some() && self.bytes.is_modified() {
            return Err(Error::new(ErrorKind::FileChanged {
                detail: "the file being followed became shorter than it was: it was cut or written over; follow it again".to_string(),
            }));
        }
        Ok(())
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
            self.check_file()?;
            let state = self.state();
            let (name, part) = state.locate(request)?;
            let length = part.map_or(0, |p| p.rows) as usize;
            let range = resolve(&request.range, length)?;
            let Some(part) = part else {
                return empty(&name).with_precision(request.precision);
            };
            let whole = self.whole_column(request, &name, part, length, context)?;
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
        (|| {
            self.check_file()?;
            let state = self.state();
            super::sensors::read_events(&self.bytes, &state.contents, request, context)
        })()
        .map_err(|error| error.at(request.location()))
    }

    fn read_image(
        &self,
        request: &ImageRequest,
        context: &ReadContext,
    ) -> Result<ImageData, Error> {
        (|| {
            context.check_cancelled()?;
            self.check_file()?;
            let build = self.state().meta.build()?;
            let (member, format) = super::images::locate(&build, request)?;
            let png = self.read_attachment(&member).map_err(|e| match e.kind() {
                // the metadata says the frame is recorded, and the file does not hold it
                ErrorKind::NotPresent { .. } => Error::new(ErrorKind::Corrupt {
                    detail: format!(
                        "the metadata says `{member}` is recorded, and the file has no such member"
                    ),
                }),
                _ => e,
            })?;
            super::images::decode(&png, request, &format, context)
        })()
        .map_err(|error| error.at(request.location()))
    }

    fn read_grid(&self, request: &GridRequest, context: &ReadContext) -> Result<GridData, Error> {
        (|| {
            context.check_cancelled()?;
            self.check_file()?;
            let state = self.state();
            let inverse = state
                .contents
                .build
                .lasers
                .iter()
                .find(|laser| laser.number == request.laser.number)
                .ok_or_else(|| not_present("the laser"))?
                .corrections
                .as_ref()
                .and_then(|c| c.inverse.as_ref())
                .filter(|_| request.grid == layout::GRID_INVERSE)
                .ok_or_else(|| not_present("the grid of this laser"))?;
            let extents: Vec<u64> = inverse.shape.iter().map(|n| *n as u64).collect();
            // the shape comes from uild.json: its count and its size in bytes are checked, not trusted
            let wanted = extents
                .iter()
                .try_fold(1u64, |count, extent| count.checked_mul(*extent))
                .filter(|count| *count <= u64::MAX / 8)
                .ok_or_else(|| {
                    Error::new(ErrorKind::Corrupt {
                        detail: format!("the grid shape {extents:?} is too large"),
                    })
                })?;
            let bytes = self.read_attachment(&inverse.member)?;
            if bytes.len() as u64 != wanted * 8 {
                return Err(Error::new(ErrorKind::Corrupt {
                    detail: format!(
                        "`{}` holds {} bytes, and a grid of {extents:?} float64 values is {}",
                        inverse.member,
                        bytes.len(),
                        wanted * 8
                    ),
                }));
            }
            let values = bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| f64::from_le_bytes(*b))
                .collect();
            GridData::new(Dims::new(&extents)?, ColumnData::F64(Shared::new(values)))
        })()
        .map_err(|error| error.at(request.location()))
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        Some(self.cache.stats())
    }
}

impl BuildSource for MembersSource {
    /// A laser's calibration is in `build.json`, so it is read from there: no layer and no frame is walked, which a followed file would otherwise redo at every refresh.
    fn laser_parameters(&self, laser: &LaserKey) -> Result<Option<LaserParameters>, Error> {
        let state = self.state();
        let build = &state.contents.build;
        Ok(build
            .lasers
            .iter()
            .find(|found| found.number == laser.number)
            .map(|found| {
                let period = Quantity::from_file(build.sample_period_s, Some("s"));
                super::parameters::parameters_of(found, Some(period))
            }))
    }

    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.state().meta.build()
    }

    fn revision(&self) -> Result<Revision, Error> {
        Ok(self.state().revision)
    }

    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        Ok(self.state().meta.overview())
    }

    fn layer_meta(&self, layer: LayerId) -> Result<Arc<LayerDetail>, Error> {
        match self.state().meta.layer(layer)? {
            Some(detail) => Ok(detail),
            None => Err(Error::new(ErrorKind::InvalidIndex {
                what: "a layer that the build does not hold".to_string(),
            })
            .at(Location::new().with_layer(layer).with_operation("discover"))),
        }
    }

    fn layers(&self) -> Result<Vec<LayerId>, Error> {
        Ok(self.state().meta.overview().layers.clone())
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
        self.state().validation()
    }

    fn availability(&self) -> Result<Arc<AvailabilityReport>, Error> {
        let state = self.state();
        if let Some(report) = state.availability.get() {
            return Ok(Arc::clone(report));
        }
        let validation = state.validation()?;
        let build = state.meta.build()?;
        // every channel of a member is one this reader reads
        Ok(Arc::clone(state.availability.get_or_init(|| {
            Arc::new(availability_of(&build, &validation, &|_| None))
        })))
    }
}
