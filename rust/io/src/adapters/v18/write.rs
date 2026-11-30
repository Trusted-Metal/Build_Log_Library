//! The V18 writer: a build, written as it is captured, into the working file of an `.lbl` archive. **Provisional**: the registry's writer surface is IP-08's, so this is the adapter's
//! own writer, which IP-08 will wrap; it holds what the V18 format notes decided about writing, and the benchmarks measured.
//!
//! What it does, and why:
//!
//! * **The laser data is written in whole chunks** (decision F31): the samples of a laser wait in memory until a chunk is full, so that no chunk is written twice and no chunk is
//!   compressed when a dataset closes. The last, partial chunk of a layer is written once, when the layer ends. **The six position channels are delta + zigzag coded** (decision F33,
//!   [`crate::hdf5::delta`]) with the run restarting at every chunk, shuffled and deflated; power and state are deflated without shuffle (on real laser power shuffle makes it larger,
//!   decision F30 as amended).
//! * **Each sensor is one set of columns for the whole build** (decision F29), created when its first record arrives. Records are appended as they arrive and sorted by their source
//!   time **once, at the end, and only for the sensors that received any out of order**. The chunk index (`Ts_Index`) is kept as the records go in and rebuilt by the sort, and
//!   the layer index (`Layer_Index`) is made at the end from the labels.
//! * **A record's layer is a label, kept as recorded** (it is not derived from the time), and 0 means before the build.
//! * **`flush` is mandatory for a crash to be survivable** (decision F32): a file that is killed without a flush may not open at all; with one, it opens and holds everything up to the
//!   flush. It also writes each sensor's partial chunk, so that a crash does not lose every record since the last full chunk.
//!
//! A value's type is the sensor's, fixed by its first non-null record (or by [`BuildWriter::declare_sensor`]); a record of another type is refused, and never converted.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use build_log_model::{Error, ErrorKind, Violation};
use hdf5::types::VarLenUnicode;
use hdf5::{Dataset, File, Group, H5Type};

use super::layout;
use crate::container::create_working_file;
use crate::hdf5::delta;
use crate::hdf5::from_binding;

/// The marker's value: the version of the file.
const FILE_VERSION: i32 = 18;

fn invalid(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::ValidationError {
        violations: vec![Violation::new(what)],
    })
}

/// Turns the binding's result into the library's.
trait Wrap<T> {
    fn w(self) -> Result<T, Error>;
}

impl<T> Wrap<T> for hdf5::Result<T> {
    fn w(self) -> Result<T, Error> {
        self.map_err(|e| from_binding("writing a V18 build", e))
    }
}

/// What a build says about itself, written once when the file is made.
#[derive(Debug, Clone, Default)]
pub struct BuildInfo {
    pub build_id: String,
    pub date: String,
    pub username: String,
    pub alloy: String,
    pub project_id: String,
    pub number_of_parts: i64,
    pub layer_thickness: f64,
    pub layer_thickness_units: String,
    /// The machine configuration the build was captured with: its name, and its hash (a mismatch with the sealed machine configuration is a defect).
    pub source_mcf_name: String,
    pub source_mcf_hash: String,
    /// The software that makes the capture, for example `ClearBox Capture` and `1.0.2-rc.7`.
    pub software_name: String,
    pub software_version: String,
    /// The lasers, each with its sample period in seconds.
    pub lasers: Vec<LaserInfo>,
}

#[derive(Debug, Clone, Copy)]
pub struct LaserInfo {
    pub number: u32,
    pub sample_period_s: f64,
}

/// How the writer lays the data out. The defaults are the ones that the benchmarks measured.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Samples in a chunk of a laser's channel, and the length of a run of the delta coding. 10,000 (about 40 KB of `int32`).
    pub laser_chunk: usize,
    /// Records in a chunk of a sensor's columns. 4,096.
    pub sensor_chunk: usize,
    /// The deflate level. 3: gzip 6 does not leave enough headroom for four lasers at 100 kHz on one writer thread.
    pub gzip: u8,
    /// Write the position channels in the delta coding.
    pub encode: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            laser_chunk: 10_000,
            sensor_chunk: 4_096,
            gzip: 3,
            encode: true,
        }
    }
}

/// Some samples of one laser in one layer, all eight channels, of one length.
#[derive(Debug, Clone, Copy)]
pub struct LaserBlock<'a> {
    /// Actual X, Y, Z, then Commanded X, Y, Z.
    pub positions: [&'a [i32]; 6],
    pub power: &'a [f32],
    pub state: &'a [u8],
}

/// The type of a sensor's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    F64,
    I64,
    Bool,
    Str,
}

impl ValueType {
    fn word(self) -> &'static str {
        match self {
            ValueType::F64 => layout::TYPE_F64,
            ValueType::I64 => layout::TYPE_I64,
            ValueType::Bool => layout::TYPE_BOOL,
            ValueType::Str => layout::TYPE_STR,
        }
    }
}

/// One value of a record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    /// No value: stored as the type's zero with the null flag.
    Null,
    F64(f64),
    I64(i64),
    Bool(bool),
    Str(&'a str),
}

impl Value<'_> {
    fn kind(&self) -> Option<ValueType> {
        match self {
            Value::Null => None,
            Value::F64(_) => Some(ValueType::F64),
            Value::I64(_) => Some(ValueType::I64),
            Value::Bool(_) => Some(ValueType::Bool),
            Value::Str(_) => Some(ValueType::Str),
        }
    }
}

/// One OPC UA record of a sensor.
#[derive(Debug, Clone, Copy)]
pub struct SensorRecord<'a> {
    pub sensor: &'a str,
    /// The layer the machine labelled it with; 0 for before the build.
    pub layer: u32,
    pub source_ts_ns: u64,
    pub server_ts_ns: u64,
    pub quality: u32,
    pub value: Value<'a>,
}

/// An image that is a member of the archive: where it is and what it is, for the index.
#[derive(Debug, Clone)]
pub struct ImageEntry {
    pub layer: u32,
    /// 0 before the exposure, 1 after it.
    pub phase: u8,
    pub camera: String,
    /// The name of the member in the archive.
    pub member: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub crc32: u32,
    pub source_ts_ns: u64,
}

/// An acquisition loss: samples of a laser in a layer that were not recorded.
#[derive(Debug, Clone)]
pub struct LossEntry {
    pub layer: u32,
    pub laser: u32,
    pub from_index: u64,
    pub to_index: u64,
    pub ts_ns: u64,
    pub source: String,
    pub detail: String,
}

// ---------------------------------------------------------------- datasets

#[derive(Clone, Copy)]
struct Filters {
    gzip: u8,
    shuffle: bool,
    fletcher32: bool,
}

/// A chunked dataset that grows from nothing. The chunk cache is about two chunks (decision F31): libhdf5's default of 1 MiB would keep written chunks uncompressed until the dataset
/// closes and compress them all at once.
fn growing<T: H5Type>(
    group: &Group,
    name: &str,
    chunk: usize,
    filters: Filters,
) -> Result<Dataset, Error> {
    let builder = group.new_dataset::<T>().chunk(chunk).shape(0..);
    let builder = if filters.shuffle {
        builder.shuffle()
    } else {
        builder
    };
    let builder = if filters.gzip > 0 {
        builder.deflate(filters.gzip)
    } else {
        builder
    };
    let builder = if filters.fletcher32 {
        builder.fletcher32()
    } else {
        builder
    };
    builder
        .chunk_cache(521, chunk * std::mem::size_of::<T>() * 2, 0.75)
        .create(name)
        .w()
}

/// A dataset of a whole column, for a table that is written once at the end.
fn column<T: H5Type>(group: &Group, name: &str, data: &[T]) -> Result<(), Error> {
    let ds = group
        .new_dataset::<T>()
        .shape(data.len())
        .create(name)
        .w()?;
    if !data.is_empty() {
        ds.write(data).w()?;
    }
    Ok(())
}

fn text_attr(group: &Group, name: &str, value: &str) -> Result<(), Error> {
    let text: VarLenUnicode = value.parse().map_err(|_| {
        invalid(format!(
            "the text of `{name}` holds a character that cannot be stored"
        ))
    })?;
    group
        .new_attr::<VarLenUnicode>()
        .create(name)
        .and_then(|a| a.write_scalar(&text))
        .w()
}

fn scalar_attr<T: H5Type>(group: &Group, name: &str, value: T) -> Result<(), Error> {
    group
        .new_attr::<T>()
        .create(name)
        .and_then(|a| a.write_scalar(&value))
        .w()
}

fn append<T: H5Type>(ds: &Dataset, at: usize, data: &[T]) -> Result<(), Error> {
    ds.resize(at + data.len()).w()?;
    ds.write_slice(data, at..at + data.len()).w()
}

fn child(parent: &Group, name: &str) -> Result<Group, Error> {
    if parent.link_exists(name) {
        parent.group(name).w()
    } else {
        parent.create_group(name).w()
    }
}

// ---------------------------------------------------------------- the laser data

struct LaserState {
    number: u32,
    /// The datasets of the open layer: six positions, power, state.
    open: Vec<Dataset>,
    positions: [Vec<i32>; 6],
    power: Vec<f32>,
    state: Vec<u8>,
    /// Samples written to the datasets of the open layer.
    written: usize,
}

impl LaserState {
    fn new(number: u32) -> Self {
        LaserState {
            number,
            open: Vec::new(),
            positions: Default::default(),
            power: Vec::new(),
            state: Vec::new(),
            written: 0,
        }
    }
}

// ---------------------------------------------------------------- the sensors

struct Columns {
    ts: Dataset,
    server: Dataset,
    value: Dataset,
    quality: Dataset,
    layer: Dataset,
    flags: Dataset,
    index: Dataset,
}

#[derive(Default)]
struct Pending {
    ts: Vec<u64>,
    server: Vec<u64>,
    quality: Vec<u32>,
    layer: Vec<u32>,
    flags: Vec<u8>,
    f: Vec<f64>,
    i: Vec<i64>,
    b: Vec<u8>,
    s: Vec<VarLenUnicode>,
}

struct Sensor {
    group: Group,
    kind: ValueType,
    columns: Columns,
    rows: usize,
    pending: Pending,
    max_ts: u64,
    unsorted: bool,
}

/// The writer of one build.
pub struct BuildWriter {
    file: File,
    path: PathBuf,
    options: Options,
    lasers: Vec<LaserState>,
    sensors: BTreeMap<String, Sensor>,
    declared: BTreeMap<String, ValueType>,
    open_layer: Option<u32>,
    layers_ended: usize,
    clocks: Vec<(u32, u64, u64)>,
    images: Vec<ImageEntry>,
    losses: Vec<LossEntry>,
}

impl BuildWriter {
    /// Creates the working file at `path` (which must not exist) and writes the build level.
    pub fn create(
        path: impl AsRef<Path>,
        info: &BuildInfo,
        options: Options,
    ) -> Result<Self, Error> {
        if options.laser_chunk == 0 || options.sensor_chunk == 0 {
            return Err(invalid("a chunk holds at least one sample"));
        }
        let file = create_working_file(path.as_ref())?;
        let build = file.create_group(layout::MOUNT).w()?;
        scalar_attr(&build, layout::MARKER, FILE_VERSION)?;
        for (name, value) in [
            (layout::BUILD_ID, &info.build_id),
            (layout::DATE, &info.date),
            (layout::USERNAME, &info.username),
            (layout::ALLOY, &info.alloy),
            (layout::PROJECT_ID, &info.project_id),
            (layout::LAYER_THICKNESS_UNITS, &info.layer_thickness_units),
            (layout::SOURCE_MCF_NAME, &info.source_mcf_name),
            (layout::SOURCE_MCF_HASH, &info.source_mcf_hash),
            (layout::CAPTURE_SOFTWARE_NAME, &info.software_name),
            (layout::CAPTURE_SOFTWARE_VERSION, &info.software_version),
        ] {
            text_attr(&build, name, value)?;
        }
        text_attr(
            &build,
            layout::CAPTURE_SOFTWARE,
            &format!("{} v{}", info.software_name, info.software_version),
        )?;
        scalar_attr(&build, layout::NUMBER_OF_PARTS, info.number_of_parts)?;
        scalar_attr(&build, layout::LAYER_THICKNESS, info.layer_thickness)?;
        // a build is not complete until `finish` says so: a file that is left as it is, by a crash, never reads as complete
        scalar_attr(&build, layout::BUILD_COMPLETE, 0u8)?;
        let lasers_group = build.create_group(layout::LASERS).w()?;
        let mut lasers = Vec::new();
        for laser in &info.lasers {
            let group = lasers_group
                .create_group(&format!("{}{}", layout::LASER_PREFIX, laser.number))
                .w()?;
            scalar_attr(&group, layout::SAMPLE_PERIOD, laser.sample_period_s)?;
            group.create_group(layout::MONITORING_DATA).w()?;
            lasers.push(LaserState::new(laser.number));
        }
        Ok(BuildWriter {
            file,
            path: path.as_ref().to_path_buf(),
            options,
            lasers,
            sensors: BTreeMap::new(),
            declared: BTreeMap::new(),
            open_layer: None,
            layers_ended: 0,
            clocks: Vec::new(),
            images: Vec::new(),
            losses: Vec::new(),
        })
    }

    fn mount(&self) -> Result<Group, Error> {
        self.file.group(layout::MOUNT).w()
    }

    fn filters(&self, shuffle: bool) -> Filters {
        Filters {
            gzip: self.options.gzip,
            shuffle,
            fletcher32: true,
        }
    }

    // ---------------------------------------------------------------- the lasers

    /// Starts a layer: makes the datasets of every laser in it. A layer is open until [`BuildWriter::end_layer`].
    pub fn begin_layer(&mut self, layer: u32) -> Result<(), Error> {
        if layer == layout::NO_LAYER {
            return Err(invalid(
                "layer 0 is the label of before the build, not a layer",
            ));
        }
        if let Some(open) = self.open_layer {
            return Err(invalid(format!("layer {open} is still open")));
        }
        let chunk = self.options.laser_chunk;
        let coordinates = self.filters(true);
        let plain = self.filters(false);
        let lasers = child(&self.mount()?, layout::LASERS)?;
        for state in &mut self.lasers {
            let group = lasers
                .group(&format!("{}{}", layout::LASER_PREFIX, state.number))
                .w()?
                .group(layout::MONITORING_DATA)
                .w()?
                .create_group(&format!("{}{layer}", layout::LAYER_PREFIX))
                .w()?;
            state.open.clear();
            for name in layout::POSITIONS {
                if self.options.encode {
                    let ds = growing::<u32>(&group, name, chunk, coordinates)?;
                    delta::mark(&ds, chunk)?;
                    state.open.push(ds);
                } else {
                    state
                        .open
                        .push(growing::<i32>(&group, name, chunk, coordinates)?);
                }
            }
            state
                .open
                .push(growing::<f32>(&group, layout::POWER, chunk, plain)?);
            state
                .open
                .push(growing::<u8>(&group, layout::STATE, chunk, plain)?);
            state.written = 0;
        }
        self.open_layer = Some(layer);
        Ok(())
    }

    /// Samples of one laser in the open layer. They are written in whole chunks as they accumulate.
    pub fn append_laser(&mut self, laser: u32, block: &LaserBlock<'_>) -> Result<(), Error> {
        if self.open_layer.is_none() {
            return Err(invalid("no layer is open"));
        }
        let n = block.power.len();
        if block.state.len() != n || block.positions.iter().any(|p| p.len() != n) {
            return Err(invalid(
                "the channels of a block hold different numbers of samples",
            ));
        }
        let chunk = self.options.laser_chunk;
        let encode = self.options.encode;
        let state = self
            .lasers
            .iter_mut()
            .find(|l| l.number == laser)
            .ok_or_else(|| invalid(format!("the build has no laser {laser}")))?;
        for (buffer, samples) in state.positions.iter_mut().zip(block.positions) {
            buffer.extend_from_slice(samples);
        }
        state.power.extend_from_slice(block.power);
        state.state.extend_from_slice(block.state);
        let ready = state.power.len() / chunk * chunk;
        if ready > 0 {
            write_laser(state, ready, chunk, encode)?;
        }
        Ok(())
    }

    /// Ends the open layer: writes the partial chunk that remains, and the layer's window on the laser's clock (microseconds).
    pub fn end_layer(&mut self, layer: u32, start_us: i64, end_us: i64) -> Result<(), Error> {
        if self.open_layer != Some(layer) {
            return Err(invalid(format!("layer {layer} is not the open layer")));
        }
        let chunk = self.options.laser_chunk;
        let encode = self.options.encode;
        let lasers = child(&self.mount()?, layout::LASERS)?;
        for state in &mut self.lasers {
            let rest = state.power.len();
            if rest > 0 {
                write_laser(state, rest, chunk, encode)?;
            }
            let group = lasers
                .group(&format!("{}{}", layout::LASER_PREFIX, state.number))
                .w()?
                .group(layout::MONITORING_DATA)
                .w()?
                .group(&format!("{}{layer}", layout::LAYER_PREFIX))
                .w()?;
            scalar_attr(&group, layout::START_LASER_TIME, start_us)?;
            scalar_attr(&group, layout::END_LASER_TIME, end_us)?;
            state.open.clear();
        }
        self.open_layer = None;
        self.layers_ended += 1;
        Ok(())
    }

    // ---------------------------------------------------------------- the sensors

    /// Says what type a sensor's values are, before its first record: the only way to start a sensor with a null.
    pub fn declare_sensor(&mut self, name: &str, kind: ValueType) -> Result<(), Error> {
        match self.sensors.get(name) {
            Some(sensor) if sensor.kind != kind => Err(invalid(format!(
                "the sensor `{name}` already holds {:?} values",
                sensor.kind
            ))),
            _ => {
                self.declared.insert(name.to_string(), kind);
                Ok(())
            }
        }
    }

    fn start_sensor(&mut self, name: &str, kind: ValueType) -> Result<(), Error> {
        // a sensor's name is its path: the groups above the sensor are folders, so no sensor can be inside another, and no segment can be empty
        if name
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(invalid(format!(
                "`{name}` is not a sensor name: every `/`-separated part needs a name"
            )));
        }
        for other in self.sensors.keys() {
            if other.starts_with(&format!("{name}/")) || name.starts_with(&format!("{other}/")) {
                return Err(invalid(format!(
                    "the sensor `{name}` would be inside or around the sensor `{other}`"
                )));
            }
        }
        let chunk = self.options.sensor_chunk;
        let filters = self.filters(true);
        let group = child(&child(&self.mount()?, layout::SENSORS)?, name)?;
        text_attr(&group, layout::VALUE_TYPE, kind.word())?;
        let records = group.create_group(layout::SENSOR_RECORDS).w()?;
        let value = match kind {
            ValueType::F64 => growing::<f64>(&records, layout::VALUE, chunk, filters)?,
            ValueType::I64 => growing::<i64>(&records, layout::VALUE, chunk, filters)?,
            ValueType::Bool => growing::<u8>(&records, layout::VALUE, chunk, filters)?,
            // variable-length text lives in the global heap: the filters would only touch the pointers
            ValueType::Str => growing::<VarLenUnicode>(
                &records,
                layout::VALUE,
                chunk,
                Filters {
                    gzip: 0,
                    shuffle: false,
                    fletcher32: false,
                },
            )?,
        };
        let columns = Columns {
            ts: growing::<u64>(&records, layout::SOURCE_TS, chunk, filters)?,
            server: growing::<u64>(&records, layout::SERVER_TS, chunk, filters)?,
            value,
            quality: growing::<u32>(&records, layout::QUALITY, chunk, filters)?,
            layer: growing::<u32>(&records, layout::LAYER, chunk, filters)?,
            flags: growing::<u8>(&records, layout::FLAGS, chunk, filters)?,
            index: growing::<u64>(&records, layout::TS_INDEX, 1024, self.filters(false))?,
        };
        self.sensors.insert(
            name.to_string(),
            Sensor {
                group,
                kind,
                columns,
                rows: 0,
                pending: Pending::default(),
                max_ts: 0,
                unsorted: false,
            },
        );
        Ok(())
    }

    /// One OPC UA record. It is kept until a chunk of its sensor is full.
    pub fn record(&mut self, r: &SensorRecord<'_>) -> Result<(), Error> {
        if !self.sensors.contains_key(r.sensor) {
            let kind = r
                .value
                .kind()
                .or_else(|| self.declared.get(r.sensor).copied())
                .ok_or_else(|| {
                    invalid(format!(
                        "the first record of `{}` is null and its type is not declared",
                        r.sensor
                    ))
                })?;
            self.start_sensor(r.sensor, kind)?;
        }
        let chunk = self.options.sensor_chunk;
        let sensor = self.sensors.get_mut(r.sensor).expect("it was just started");
        if let Some(kind) = r.value.kind() {
            if kind != sensor.kind {
                return Err(invalid(format!(
                    "the sensor `{}` holds {:?} values and a {kind:?} value was given",
                    r.sensor, sensor.kind
                )));
            }
        }
        if r.source_ts_ns < sensor.max_ts {
            sensor.unsorted = true;
        }
        sensor.max_ts = sensor.max_ts.max(r.source_ts_ns);
        let p = &mut sensor.pending;
        p.ts.push(r.source_ts_ns);
        p.server.push(r.server_ts_ns);
        p.quality.push(r.quality);
        p.layer.push(r.layer);
        p.flags.push(if r.value == Value::Null {
            layout::FLAG_NULL
        } else {
            0
        });
        match (sensor.kind, r.value) {
            (ValueType::F64, Value::F64(v)) => p.f.push(v),
            (ValueType::F64, _) => p.f.push(0.0),
            (ValueType::I64, Value::I64(v)) => p.i.push(v),
            (ValueType::I64, _) => p.i.push(0),
            (ValueType::Bool, Value::Bool(v)) => p.b.push(u8::from(v)),
            (ValueType::Bool, _) => p.b.push(0),
            (ValueType::Str, Value::Str(v)) => p
                .s
                .push(v.parse().map_err(|_| {
                    invalid("a text value holds a character that cannot be stored")
                })?),
            (ValueType::Str, _) => p.s.push(VarLenUnicode::default()),
        }
        // whole chunks only, kept aligned with the chunk index even after a partial flush
        loop {
            let room = chunk - sensor.rows % chunk;
            if sensor.pending.ts.len() < room {
                break;
            }
            flush_sensor(sensor, room, chunk)?;
        }
        Ok(())
    }

    // ---------------------------------------------------------------- the rest

    /// What both clocks read at the start of a layer: the laser's (the FPGA's) and the PLC's, in nanoseconds. They share no hardware clock, so this is how a time on one is
    /// related to a time on the other.
    pub fn clock_sample(&mut self, layer: u32, fpga_ns: u64, plc_ns: u64) {
        self.clocks.push((layer, fpga_ns, plc_ns));
    }

    pub fn add_image(&mut self, image: ImageEntry) {
        self.images.push(image);
    }

    pub fn add_loss(&mut self, loss: LossEntry) {
        self.losses.push(loss);
    }

    /// Writes what the sensors hold in partial chunks, and flushes the file to the operating system. **Call it at least once a layer** (decision F32): a file that is killed without
    /// a flush may not open at all, and one that was flushed opens and holds everything up to it.
    pub fn flush(&mut self) -> Result<(), Error> {
        let chunk = self.options.sensor_chunk;
        for sensor in self.sensors.values_mut() {
            let n = sensor.pending.ts.len();
            if n > 0 {
                flush_sensor(sensor, n, chunk)?;
            }
        }
        self.file.flush().w()
    }

    /// Ends the build: sorts the sensors that need it, writes the indexes and the tables, and marks the build complete (or not: a build that ended in a loss or a recovery says so).
    /// Returns the path of the working file, which is ready to be sealed into an archive.
    pub fn finish(mut self, complete: bool) -> Result<PathBuf, Error> {
        if let Some(open) = self.open_layer {
            return Err(invalid(format!("layer {open} is still open")));
        }
        self.flush()?;
        let chunk = self.options.sensor_chunk;
        for sensor in self.sensors.values_mut() {
            if sensor.unsorted {
                sort_sensor(sensor, chunk)?;
            }
            write_layer_index(sensor)?;
        }
        let mount = self.mount()?;
        scalar_attr(&mount, layout::LAYER_QUANTITY, self.layers_ended as i64)?;
        if !self.clocks.is_empty() {
            let g = mount.create_group(layout::CLOCK_OFFSETS).w()?;
            column(
                &g,
                layout::CLOCK_LAYER,
                &self.clocks.iter().map(|c| c.0).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::FPGA_NS,
                &self.clocks.iter().map(|c| c.1).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::PLC_NS,
                &self.clocks.iter().map(|c| c.2).collect::<Vec<_>>(),
            )?;
        }
        if !self.images.is_empty() {
            let g = mount
                .create_group(layout::IMAGES)
                .w()?
                .create_group(layout::IMAGE_INDEX)
                .w()?;
            let text = |f: fn(&ImageEntry) -> &str,
                        images: &[ImageEntry]|
             -> Result<Vec<VarLenUnicode>, Error> {
                images
                    .iter()
                    .map(|i| {
                        f(i).parse().map_err(|_| {
                            invalid("an image name holds a character that cannot be stored")
                        })
                    })
                    .collect()
            };
            let im = &self.images;
            column(
                &g,
                layout::IMAGE_LAYER,
                &im.iter().map(|i| i.layer).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::IMAGE_PHASE,
                &im.iter().map(|i| i.phase).collect::<Vec<_>>(),
            )?;
            column(&g, layout::IMAGE_CAMERA, &text(|i| &i.camera, im)?)?;
            column(&g, layout::IMAGE_MEMBER, &text(|i| &i.member, im)?)?;
            column(
                &g,
                layout::IMAGE_WIDTH,
                &im.iter().map(|i| i.width).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::IMAGE_HEIGHT,
                &im.iter().map(|i| i.height).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::IMAGE_BYTES,
                &im.iter().map(|i| i.bytes).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::IMAGE_CRC32,
                &im.iter().map(|i| i.crc32).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::IMAGE_TS,
                &im.iter().map(|i| i.source_ts_ns).collect::<Vec<_>>(),
            )?;
        }
        if !self.losses.is_empty() {
            let g = mount.create_group(layout::LOSS).w()?;
            let l = &self.losses;
            let text = |f: fn(&LossEntry) -> &str| -> Result<Vec<VarLenUnicode>, Error> {
                l.iter()
                    .map(|e| {
                        f(e).parse().map_err(|_| {
                            invalid("a loss text holds a character that cannot be stored")
                        })
                    })
                    .collect()
            };
            column(
                &g,
                layout::LOSS_LAYER,
                &l.iter().map(|e| e.layer).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::LOSS_LASER,
                &l.iter().map(|e| e.laser).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::LOSS_FROM,
                &l.iter().map(|e| e.from_index).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::LOSS_TO,
                &l.iter().map(|e| e.to_index).collect::<Vec<_>>(),
            )?;
            column(
                &g,
                layout::LOSS_TS,
                &l.iter().map(|e| e.ts_ns).collect::<Vec<_>>(),
            )?;
            column(&g, layout::LOSS_SOURCE, &text(|e| &e.source)?)?;
            column(&g, layout::LOSS_DETAIL, &text(|e| &e.detail)?)?;
        }
        mount
            .attr(layout::BUILD_COMPLETE)
            .w()?
            .write_scalar(&u8::from(complete))
            .w()?;
        self.file.flush().w()?;
        Ok(self.path.clone())
    }
}

/// Writes the first `n` buffered samples of a laser to the datasets of the open layer (`n` is a whole number of chunks unless it is the end of the layer).
fn write_laser(state: &mut LaserState, n: usize, chunk: usize, encode: bool) -> Result<(), Error> {
    let at = state.written;
    for (k, ds) in state.open[..6].iter().enumerate() {
        let samples: Vec<i32> = state.positions[k].drain(..n).collect();
        if encode {
            let mut coded = Vec::with_capacity(n);
            delta::encode(&samples, chunk, &mut coded)?;
            append(ds, at, &coded)?;
        } else {
            append(ds, at, &samples)?;
        }
    }
    let power: Vec<f32> = state.power.drain(..n).collect();
    append(&state.open[6], at, &power)?;
    let flags: Vec<u8> = state.state.drain(..n).collect();
    append(&state.open[7], at, &flags)?;
    state.written += n;
    Ok(())
}

/// Writes the first `n` buffered records of a sensor.
fn flush_sensor(sensor: &mut Sensor, n: usize, chunk: usize) -> Result<(), Error> {
    let at = sensor.rows;
    let c = &sensor.columns;
    let p = &mut sensor.pending;
    append(&c.ts, at, &p.ts[..n])?;
    append(&c.server, at, &p.server[..n])?;
    append(&c.quality, at, &p.quality[..n])?;
    append(&c.layer, at, &p.layer[..n])?;
    append(&c.flags, at, &p.flags[..n])?;
    match sensor.kind {
        ValueType::F64 => append(&c.value, at, &p.f[..n])?,
        ValueType::I64 => append(&c.value, at, &p.i[..n])?,
        ValueType::Bool => append(&c.value, at, &p.b[..n])?,
        ValueType::Str => append(&c.value, at, &p.s[..n])?,
    }
    if at % chunk == 0 {
        append(&c.index, at / chunk, &p.ts[..1])?;
    }
    p.ts.drain(..n);
    p.server.drain(..n);
    p.quality.drain(..n);
    p.layer.drain(..n);
    p.flags.drain(..n);
    match sensor.kind {
        ValueType::F64 => drop(p.f.drain(..n)),
        ValueType::I64 => drop(p.i.drain(..n)),
        ValueType::Bool => drop(p.b.drain(..n)),
        ValueType::Str => drop(p.s.drain(..n)),
    }
    sensor.rows += n;
    Ok(())
}

/// Sorts a sensor's records by source time (a stable sort, so records with one time keep their order) and rebuilds its chunk index.
fn sort_sensor(sensor: &mut Sensor, chunk: usize) -> Result<(), Error> {
    let c = &sensor.columns;
    let ts = c.ts.read_raw::<u64>().w()?;
    let mut order: Vec<usize> = (0..ts.len()).collect();
    order.sort_by_key(|&i| (ts[i], i));
    fn reorder<T: Clone + H5Type>(ds: &Dataset, order: &[usize]) -> Result<(), Error> {
        let all = ds.read_raw::<T>().w()?;
        let sorted: Vec<T> = order.iter().map(|&i| all[i].clone()).collect();
        ds.write(&sorted).w()
    }
    reorder::<u64>(&c.ts, &order)?;
    reorder::<u64>(&c.server, &order)?;
    reorder::<u32>(&c.quality, &order)?;
    reorder::<u32>(&c.layer, &order)?;
    reorder::<u8>(&c.flags, &order)?;
    match sensor.kind {
        ValueType::F64 => reorder::<f64>(&c.value, &order)?,
        ValueType::I64 => reorder::<i64>(&c.value, &order)?,
        ValueType::Bool => reorder::<u8>(&c.value, &order)?,
        ValueType::Str => reorder::<VarLenUnicode>(&c.value, &order)?,
    }
    let sorted = c.ts.read_raw::<u64>().w()?;
    let index: Vec<u64> = sorted.iter().step_by(chunk).copied().collect();
    c.index.resize(index.len()).w()?;
    if !index.is_empty() {
        c.index.write(&index).w()?;
    }
    sensor.unsorted = false;
    Ok(())
}

/// The layer index of a sensor: for each label, its first row, its last row and the number of rows that carry it.
fn write_layer_index(sensor: &Sensor) -> Result<(), Error> {
    let mut seen: BTreeMap<u32, (u64, u64, u64)> = BTreeMap::new();
    let step = 1 << 20;
    let mut at = 0;
    while at < sensor.rows {
        let end = (at + step).min(sensor.rows);
        let labels = sensor.columns.layer.read_slice_1d::<u32, _>(at..end).w()?;
        for (k, label) in labels.iter().enumerate() {
            let row = (at + k) as u64;
            let e = seen.entry(*label).or_insert((row, row, 0));
            e.1 = row;
            e.2 += 1;
        }
        at = end;
    }
    let group = sensor.group.create_group(layout::LAYER_INDEX).w()?;
    column(
        &group,
        layout::INDEX_LAYER,
        &seen.keys().copied().collect::<Vec<_>>(),
    )?;
    column(
        &group,
        layout::FIRST_ROW,
        &seen.values().map(|v| v.0).collect::<Vec<_>>(),
    )?;
    column(
        &group,
        layout::LAST_ROW,
        &seen.values().map(|v| v.1).collect::<Vec<_>>(),
    )?;
    column(
        &group,
        layout::COUNT,
        &seen.values().map(|v| v.2).collect::<Vec<_>>(),
    )
}
