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

//! The delta + zigzag coding of an integer column (the "H5PathOptimizer" coding; decision F33 of the V18 format notes).
//!
//! A column stored this way holds `uint32` values that stand for `int32` ones: each value is stored as its change from the one before (the first value of every run of
//! `restart` values is kept as it is, so a run decodes on its own), and each change is zigzagged into an unsigned number. HDF5's shuffle and deflate then compress the small numbers well.
//! The dataset says so itself with two attributes, so that the coding is read from the file and is never guessed: the name of the coding and the length of a run.
//!
//! * **The coding is lossless and checked.** A change that does not fit 32 bits is an error when encoding, and never wraps.
//! * **A coding this reader does not know is refused**, and never read as the plain values it stores (BL-ST-07).
//! * **A read decodes from the start of a run.** [`read_decoded`] reads whole runs from the run that holds the first row asked for, and drops the rows before it, so that
//!   it returns exactly the rows asked for whatever the block of the caller is.
//!
//! The attributes name the coding, not a version of the layout, so they may appear here (BL-ST-13 is about the layout of a version).

use std::ops::Range;

use build_log_model::{Error, ErrorKind, ReadContext};
use hdf5::dataset::Dataset;
use hdf5::types::{FixedAscii, TypeDescriptor};

use super::error::{from_binding, unsupported};
use super::range::{read_blocks, Region};

/// The name of the coding, as the dataset's attribute spells it.
pub const CODING: &str = "delta_zigzag";
/// The attribute that holds the name of the coding.
pub const CODING_ATTRIBUTE: &str = "h5path_encoding";
/// The attribute that holds the number of values in a run (the interval at which the delta restarts).
pub const RESTART_ATTRIBUTE: &str = "h5path_delta_restart_points";

#[inline(always)]
fn zigzag(n: i32) -> u32 {
    let u = n as u32;
    (u << 1) ^ 0u32.wrapping_sub(u >> 31)
}

#[inline(always)]
fn unzigzag(z: u32) -> i32 {
    ((z >> 1) ^ 0u32.wrapping_sub(z & 1)) as i32
}

/// Encodes `values` in runs of `restart` and appends the result to `out`. A change that does not fit 32 bits is an error.
pub fn encode(values: &[i32], restart: usize, out: &mut Vec<u32>) -> Result<(), Error> {
    let restart = restart.max(1);
    out.reserve(values.len());
    for run in values.chunks(restart) {
        let mut previous = 0i32;
        for (i, &value) in run.iter().enumerate() {
            let change = if i == 0 {
                value
            } else {
                let wide = i64::from(value) - i64::from(previous);
                i32::try_from(wide).map_err(|_| {
                    Error::new(ErrorKind::Corrupt {
                        detail: format!(
                            "a change of {wide} between two values does not fit 32 bits"
                        ),
                    })
                })?
            };
            out.push(zigzag(change));
            previous = value;
        }
    }
    Ok(())
}

/// Decodes `stored`, which must start at the start of a run, in runs of `restart`, and appends the values to `out`.
pub fn decode(stored: &[u32], restart: usize, out: &mut Vec<i32>) {
    let restart = restart.max(1);
    out.reserve(stored.len());
    for run in stored.chunks(restart) {
        let mut value = 0i32;
        for (i, &z) in run.iter().enumerate() {
            let change = unzigzag(z);
            value = if i == 0 {
                change
            } else {
                value.wrapping_add(change)
            };
            out.push(value);
        }
    }
}

/// Marks `dataset` as stored in this coding, with runs of `restart` values.
pub fn mark(dataset: &Dataset, restart: usize) -> Result<(), Error> {
    let what = "the attributes of a delta coding";
    let name: FixedAscii<16> = FixedAscii::from_ascii(CODING).map_err(|e| {
        Error::new(ErrorKind::Corrupt {
            detail: e.to_string(),
        })
    })?;
    dataset
        .new_attr::<FixedAscii<16>>()
        .create(CODING_ATTRIBUTE)
        .and_then(|a| a.write_scalar(&name))
        .map_err(|e| from_binding(what, e))?;
    dataset
        .new_attr::<u64>()
        .create(RESTART_ATTRIBUTE)
        .and_then(|a| a.write_scalar(&(restart as u64)))
        .map_err(|e| from_binding(what, e))
}

/// The length of a run if the dataset is stored in this coding, and `None` if it is stored as it is. A dataset that names another coding, or whose run is not a
/// positive whole number, is an error.
pub fn restart_of(dataset: &Dataset) -> Result<Option<usize>, Error> {
    let names = dataset
        .attr_names()
        .map_err(|e| from_binding("the attributes of a dataset", e))?;
    if !names.iter().any(|n| n == CODING_ATTRIBUTE) {
        return Ok(None);
    }
    let name = dataset
        .attr(CODING_ATTRIBUTE)
        .and_then(|a| a.read_scalar::<FixedAscii<64>>())
        .map_err(|e| from_binding("the name of the coding of a dataset", e))?;
    if name.as_str() != CODING {
        return Err(unsupported(format!(
            "a column stored in the coding '{}' (this reader decodes '{CODING}')",
            name.as_str()
        )));
    }
    if !names.iter().any(|n| n == RESTART_ATTRIBUTE) {
        return Err(Error::new(ErrorKind::Corrupt {
            detail: format!(
                "a column stored in the coding '{CODING}' has no '{RESTART_ATTRIBUTE}'"
            ),
        }));
    }
    // the run length is a whole number that is stored as one: a float would be truncated by the read (2.5 would become 2) and change how every run decodes
    let attribute = dataset
        .attr(RESTART_ATTRIBUTE)
        .map_err(|e| from_binding("the run length of a coded dataset", e))?;
    let stored = attribute
        .dtype()
        .and_then(|d| d.to_descriptor())
        .map_err(|e| from_binding("the run length of a coded dataset", e))?;
    let not_an_integer = || {
        Error::new(ErrorKind::Corrupt {
            detail: format!(
                "the run length of a coded column is stored as {stored:?}, and it must be a single whole number"
            ),
        })
    };
    if attribute.ndim() != 0 {
        return Err(not_an_integer());
    }
    let restart = match &stored {
        TypeDescriptor::Unsigned(_) => attribute
            .read_scalar::<u64>()
            .map_err(|e| from_binding("the run length of a coded dataset", e))?,
        TypeDescriptor::Integer(_) => {
            let signed = attribute
                .read_scalar::<i64>()
                .map_err(|e| from_binding("the run length of a coded dataset", e))?;
            u64::try_from(signed).map_err(|_| {
                Error::new(ErrorKind::Corrupt {
                    detail: format!(
                        "the run length of a coded column is {signed}, and it must be a positive number"
                    ),
                })
            })?
        }
        _ => return Err(not_an_integer()),
    };
    match usize::try_from(restart) {
        Ok(r) if r > 0 => Ok(Some(r)),
        _ => Err(Error::new(ErrorKind::Corrupt {
            detail: format!(
                "the run length of a coded column is {restart}, and it must be a positive number"
            ),
        })),
    }
}

/// The values `rows` of a column stored in this coding, decoded. The stored values are read from the start of the run that holds the first row, because a run
/// decodes only from its start, and the rows before `rows.start` are dropped.
pub fn read_decoded(
    dataset: &Dataset,
    rows: Range<usize>,
    restart: usize,
) -> Result<Vec<i32>, Error> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let from = rows.start / restart * restart;
    let mut stored: Vec<u32> = Vec::with_capacity(rows.end - from);
    read_blocks::<u32>(
        dataset,
        &Region::rows(from..rows.end),
        &ReadContext::new(),
        |block| {
            stored.extend(block.values);
            Ok(())
        },
    )?;
    let mut values = Vec::new();
    decode(&stored, restart, &mut values);
    values.drain(..rows.start - from);
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> (std::path::PathBuf, hdf5::File) {
        let path = std::env::temp_dir().join(format!(
            "build-log-io-delta-{name}-{}.h5",
            std::process::id()
        ));
        let file = hdf5::File::create(&path).expect("a file");
        (path, file)
    }

    #[test]
    fn the_worked_example_of_the_format_encodes_as_written() {
        // 100, 102, 99, 99, 105 with a restart after three values: 100 +2 -3 | 99 +6
        let mut out = Vec::new();
        encode(&[100, 102, 99, 99, 105], 3, &mut out).expect("encodes");
        assert_eq!(out, [200, 4, 5, 198, 12]);
        let mut back = Vec::new();
        decode(&out, 3, &mut back);
        assert_eq!(back, [100, 102, 99, 99, 105]);
    }

    #[test]
    fn a_change_that_does_not_fit_32_bits_is_an_error_and_never_wraps() {
        let mut out = Vec::new();
        assert!(encode(&[i32::MIN, i32::MAX], 10, &mut out).is_err());
        // the same two values in different runs need no change between them
        let mut out = Vec::new();
        assert!(encode(&[i32::MIN, i32::MAX], 1, &mut out).is_ok());
    }

    #[test]
    fn every_range_of_a_coded_dataset_reads_the_plain_values() {
        let (path, file) = file("ranges");
        let values: Vec<i32> = (0..2_500i32)
            .map(|i| (i * 37) % 1_001 - 500 + (i / 100) * 7)
            .collect();
        let mut stored = Vec::new();
        encode(&values, 100, &mut stored).expect("encodes");
        let dataset = file
            .new_dataset::<u32>()
            .shape(stored.len())
            .chunk(100)
            .deflate(3)
            .create("x")
            .expect("a dataset");
        dataset.write_raw(&stored).expect("its values");
        mark(&dataset, 100).expect("marked");
        assert_eq!(restart_of(&dataset).expect("read"), Some(100));
        // starts and ends inside runs, on run boundaries, across several runs and the final partial run
        for (a, b) in [
            (0, 2_500),
            (0, 1),
            (99, 101),
            (100, 200),
            (250, 777),
            (2_499, 2_500),
            (2_400, 2_500),
        ] {
            assert_eq!(
                read_decoded(&dataset, a..b, 100).expect("read"),
                values[a..b],
                "{a}..{b}"
            );
        }
        drop(file);
        std::fs::remove_file(path).ok();
    }

    /// A coded dataset with the given run length attribute, whatever its type.
    fn coded_with<T: hdf5::H5Type>(file: &hdf5::File, name: &str, restart: T) -> hdf5::Dataset {
        let dataset = file
            .new_dataset::<u32>()
            .shape(3)
            .create(name)
            .expect("a dataset");
        let coding: FixedAscii<16> = FixedAscii::from_ascii(CODING).expect("ascii");
        dataset
            .new_attr::<FixedAscii<16>>()
            .create(CODING_ATTRIBUTE)
            .expect("attr")
            .write_scalar(&coding)
            .expect("written");
        dataset
            .new_attr::<T>()
            .create(RESTART_ATTRIBUTE)
            .expect("attr")
            .write_scalar(&restart)
            .expect("written");
        dataset
    }

    #[test]
    fn a_run_length_that_is_not_stored_as_a_whole_number_is_refused_and_never_truncated() {
        let (path, file) = file("restart_types");
        // a float would be truncated by the read: 2.5 would decode every run as if it were 2 samples long
        let float = coded_with(&file, "float", 2.5f64);
        assert!(matches!(
            restart_of(&float).unwrap_err().kind(),
            ErrorKind::Corrupt { detail } if detail.contains("whole number")
        ));
        // a signed integer is read when it is positive, and refused when it is not
        let signed = coded_with(&file, "signed", 10_000i32);
        assert_eq!(restart_of(&signed).expect("read"), Some(10_000));
        let negative = coded_with(&file, "negative", -5i32);
        assert!(matches!(
            restart_of(&negative).unwrap_err().kind(),
            ErrorKind::Corrupt { .. }
        ));
        // an unsigned one of any width is the normal case
        let unsigned = coded_with(&file, "unsigned", 10_000u64);
        assert_eq!(restart_of(&unsigned).expect("read"), Some(10_000));
        drop(file);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn a_dataset_without_the_attributes_is_plain_and_an_unknown_coding_is_refused() {
        let (path, file) = file("marks");
        let plain = file
            .new_dataset::<u32>()
            .shape(3)
            .create("plain")
            .expect("a dataset");
        assert_eq!(restart_of(&plain).expect("read"), None);

        let other = file
            .new_dataset::<u32>()
            .shape(3)
            .create("other")
            .expect("a dataset");
        let name: FixedAscii<12> = FixedAscii::from_ascii("some_other_x").expect("ascii");
        other
            .new_attr::<FixedAscii<12>>()
            .create(CODING_ATTRIBUTE)
            .expect("attr")
            .write_scalar(&name)
            .expect("written");
        assert!(matches!(
            restart_of(&other).unwrap_err().kind(),
            ErrorKind::UnsupportedInVersion { .. }
        ));

        // a name stored in a string of another length (another tool's) is read all the same
        let theirs = file
            .new_dataset::<u32>()
            .shape(3)
            .create("theirs")
            .expect("a dataset");
        let name: FixedAscii<12> = FixedAscii::from_ascii(CODING).expect("ascii");
        theirs
            .new_attr::<FixedAscii<12>>()
            .create(CODING_ATTRIBUTE)
            .expect("attr")
            .write_scalar(&name)
            .expect("written");
        assert!(
            matches!(
                restart_of(&theirs).unwrap_err().kind(),
                ErrorKind::Corrupt { .. }
            ),
            "no run length is damage"
        );
        theirs
            .new_attr::<u64>()
            .create(RESTART_ATTRIBUTE)
            .expect("attr")
            .write_scalar(&50_000u64)
            .expect("written");
        assert_eq!(restart_of(&theirs).expect("read"), Some(50_000));
        drop(file);
        std::fs::remove_file(path).ok();
    }
}
