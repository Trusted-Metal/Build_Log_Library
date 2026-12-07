//! What a finished archive of per-layer members holds, loaded once when it is opened: `build/build.json`, `build/end.json` if the build ended, and from the index every data member's
//! place, its CRCs and its footer. **The central directory is the authority on where a member is**: an offset the index records is a hint, and the directory's is used.
//!
//! A file without an index (a recovery that was itself interrupted) is read from its layer records instead.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use arrow_array::{
    Array, BinaryArray, Int64Array, StringArray, UInt32Array, UInt64Array, UInt8Array,
};
use build_log_archive::{FileArchive, Member};
use build_log_model::Error;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use super::super::layout::{self, BuildJson, ColumnCrc, EndJson, LayerRecord};
use super::pq::{corrupt, parquet_error};

/// The largest JSON member that is believed (the build level, a layer record, the end).
const JSON_LIMIT: u64 = 64 << 20;
/// The largest index that is believed.
const INDEX_LIMIT: u64 = 1 << 32;

/// A Parquet member: where its data is, its column chunks' CRCs, and its footer if the index kept it.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub member: String,
    pub offset: u64,
    pub size: u64,
    pub crcs: Vec<ColumnCrc>,
    pub footer: Option<Arc<Vec<u8>>>,
}

/// One laser's member in one layer.
#[derive(Debug, Clone)]
pub(crate) struct LaserPart {
    pub place: Place,
    pub rows: u64,
    pub start_us: i64,
    pub end_us: i64,
}

/// One sensor chunk.
#[derive(Debug, Clone)]
pub(crate) struct ChunkPart {
    pub place: Place,
    pub places: BTreeMap<String, BTreeMap<u32, u64>>,
}

/// What the archive holds.
#[derive(Debug)]
pub(crate) struct Contents {
    pub build: BuildJson,
    pub end: Option<EndJson>,
    /// Every layer that has a record, in order.
    pub layers: BTreeSet<u32>,
    pub lasers: BTreeMap<(u32, u32), LaserPart>,
    /// The sensor chunks, in the order they were written (the order the records arrived in).
    pub chunks: Vec<ChunkPart>,
    pub by_sensor: Option<Place>,
}

fn read_json<T: serde::de::DeserializeOwned>(
    archive: &FileArchive,
    member: &Member,
) -> Result<T, Error> {
    let bytes = archive.read_member(member, JSON_LIMIT)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| corrupt(format!("`{}` is not what it should hold: {e}", member.name)))
}

impl Contents {
    /// Loads what a finished archive holds.
    pub fn of_archive(archive: &FileArchive) -> Result<Contents, Error> {
        let by_name: HashMap<&str, &Member> = archive
            .members()
            .iter()
            .map(|m| (m.name.as_str(), m))
            .collect();
        let build_member = by_name
            .get(layout::BUILD_MEMBER)
            .ok_or_else(|| corrupt(format!("the archive has no `{}`", layout::BUILD_MEMBER)))?;
        let build: BuildJson = read_json(archive, build_member)?;
        let end: Option<EndJson> = match by_name.get(layout::END_MEMBER) {
            Some(m) => Some(read_json(archive, m)?),
            None => None,
        };
        let layers: BTreeSet<u32> = archive
            .members()
            .iter()
            .filter_map(|m| layout::layer_of_record(&m.name))
            .collect();
        let index_name = archive
            .manifest()
            .index
            .clone()
            .unwrap_or_else(|| layout::INDEX_MEMBER.to_string());
        let mut contents = Contents {
            build,
            end,
            layers,
            lasers: BTreeMap::new(),
            chunks: Vec::new(),
            by_sensor: None,
        };
        match by_name.get(index_name.as_str()) {
            Some(index) => contents.load_index(archive, index, &by_name)?,
            None => contents.load_records(archive, &by_name)?,
        }
        Ok(contents)
    }

    /// A member's place: the directory's offset and size, with the CRCs and the footer that were recorded for it.
    fn place(
        by_name: &HashMap<&str, &Member>,
        name: &str,
        crcs: Vec<ColumnCrc>,
        footer: Option<Arc<Vec<u8>>>,
    ) -> Result<Place, Error> {
        let m = by_name
            .get(name)
            .ok_or_else(|| corrupt(format!("`{name}` is listed and is not in the archive")))?;
        Ok(Place {
            member: name.to_string(),
            offset: m.data_offset,
            size: m.size,
            crcs,
            footer,
        })
    }

    fn load_index(
        &mut self,
        archive: &FileArchive,
        index: &Member,
        by_name: &HashMap<&str, &Member>,
    ) -> Result<(), Error> {
        let bytes = archive.read_member(index, INDEX_LIMIT)?;
        let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(bytes))
            .and_then(|b| b.with_batch_size(1 << 16).build())
            .map_err(|e| parquet_error("reading the index", e))?;
        for batch in reader {
            let batch = batch.map_err(|e| parquet_error("reading the index", e))?;
            macro_rules! column {
                ($name:expr, $t:ty) => {
                    batch
                        .column_by_name($name)
                        .and_then(|c| c.as_any().downcast_ref::<$t>())
                        .ok_or_else(|| {
                            corrupt(format!(
                                "the index has no column `{}` of the type it should be",
                                $name
                            ))
                        })?
                };
            }
            let kind = column!(layout::INDEX_KIND, UInt8Array);
            let layer = column!(layout::INDEX_LAYER, UInt32Array);
            let laser = column!(layout::INDEX_LASER, UInt32Array);
            let name = column!(layout::INDEX_NAME, StringArray);
            let rows = column!(layout::INDEX_ROWS, UInt64Array);
            let crcs = column!(layout::INDEX_CRCS, StringArray);
            let start = column!(layout::INDEX_START, Int64Array);
            let end = column!(layout::INDEX_END, Int64Array);
            let footer = column!(layout::INDEX_FOOTER, BinaryArray);
            let places = column!(layout::INDEX_PLACES, StringArray);
            for i in 0..batch.num_rows() {
                let crc_list: Vec<ColumnCrc> =
                    serde_json::from_str(crcs.value(i)).map_err(|e| {
                        corrupt(format!("the index's CRCs of `{}`: {e}", name.value(i)))
                    })?;
                let kept = footer.value(i);
                let kept = (!kept.is_empty()).then(|| Arc::new(kept.to_vec()));
                let place = Self::place(by_name, name.value(i), crc_list, kept)?;
                match kind.value(i) {
                    layout::KIND_LASER => {
                        self.lasers.insert(
                            (layer.value(i), laser.value(i)),
                            LaserPart {
                                place,
                                rows: rows.value(i),
                                start_us: start.value(i),
                                end_us: end.value(i),
                            },
                        );
                    }
                    layout::KIND_CHUNK => {
                        let places = serde_json::from_str(places.value(i)).map_err(|e| {
                            corrupt(format!("the index's places of `{}`: {e}", name.value(i)))
                        })?;
                        self.chunks.push(ChunkPart { place, places });
                    }
                    layout::KIND_BY_SENSOR => self.by_sensor = Some(place),
                    other => {
                        return Err(corrupt(format!(
                            "the index has a row of kind {other}, which this reader does not know"
                        )))
                    }
                }
            }
        }
        Ok(())
    }

    fn load_records(
        &mut self,
        archive: &FileArchive,
        by_name: &HashMap<&str, &Member>,
    ) -> Result<(), Error> {
        for m in archive.members() {
            if layout::layer_of_record(&m.name).is_none() {
                continue;
            }
            let record: LayerRecord = read_json(archive, m)?;
            for e in record.lasers {
                let place = Self::place(by_name, &e.member, e.crcs, None)?;
                self.lasers.insert(
                    (record.layer, e.laser),
                    LaserPart {
                        place,
                        rows: e.rows,
                        start_us: e.start_laser_time,
                        end_us: e.end_laser_time,
                    },
                );
            }
            for c in record.sensor_chunks {
                let place = Self::place(by_name, &c.member, c.crcs, None)?;
                self.chunks.push(ChunkPart {
                    place,
                    places: c.places,
                });
            }
        }
        if let Some(end) = &self.end {
            for c in end.sensor_chunks.clone() {
                let place = Self::place(by_name, &c.member, c.crcs, None)?;
                self.chunks.push(ChunkPart {
                    place,
                    places: c.places,
                });
            }
        }
        if let Some(m) = by_name.get(layout::BY_SENSOR_MEMBER) {
            self.by_sensor = Some(Place {
                member: m.name.clone(),
                offset: m.data_offset,
                size: m.size,
                crcs: Vec::new(),
                footer: None,
            });
        }
        Ok(())
    }
}
