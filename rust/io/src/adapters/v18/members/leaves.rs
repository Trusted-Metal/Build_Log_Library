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

//! The content digest of a V18 build of per-layer members (`crate::digest`, section 9 of `docs/layouts/v18-members.md`): what each leaf covers in this layout.
//!
//! * **Samples:** one leaf per channel of each laser member: the SHA-256 of the channel's values as little-endian bytes, in the order of the member, the kept samples only (a laser
//!   that kept none has no member, and no leaf). The writer hashes them as they leave its hold-back; a reader hashes what it decodes.
//! * **Sensor records:** one leaf per chunk, the set of its records (`str sensor | str text | i64 source_ts_ns | u32 layer`, the record as stored).
//! * **The description:** every value of `build/build.json` as it was written, flattened to `path = text` (objects by key, arrays by position, joined by `/`; a number in
//!   decimal, a double as Rust's `{}` prints it, a flag `True` or `False`, null empty), and each laser's stored channels with their types.
//! * **Attachments:** the SHA-256 of each member that is not the build's data or its structure (the machine configuration, the other members of the start, the correction files).

use std::collections::BTreeMap;

use build_log_model::Error;
use sha2::{Digest, Sha256};

use super::super::layout::{self, ChunkEntry, LayerRecord};
use super::pq::corrupt;
use crate::digest::{self, Channel, DType, Leaf, Leaves, Meta, SetHash};

/// The description of the build in `build_json`, the bytes of `build/build.json` as written.
pub(crate) fn meta_of(build_json: &[u8]) -> Result<Meta, Error> {
    let build: layout::BuildJson = serde_json::from_slice(build_json).map_err(|e| {
        corrupt(format!(
            "`{}` is not what it should hold: {e}",
            layout::BUILD_MEMBER
        ))
    })?;
    let attributes = digest::flatten_json(build_json)
        .map_err(|e| corrupt(format!("`{}` is not JSON: {e}", layout::BUILD_MEMBER)))?;
    let mut channels = Vec::new();
    for laser in &build.lasers {
        // the position columns of its axes, or, in a file that has none, its channel names
        for name in &laser.position_columns() {
            channels.push(Channel {
                laser: laser.number,
                key: name.clone(),
                dtype: DType::I32,
                captured_bits: 0,
            });
        }
        channels.push(Channel {
            laser: laser.number,
            key: layout::POWER.to_string(),
            dtype: DType::F32,
            captured_bits: 0,
        });
        channels.push(Channel {
            laser: laser.number,
            key: layout::STATE.to_string(),
            dtype: DType::U8,
            captured_bits: 0,
        });
    }
    Ok(Meta {
        build_id: build.build_id,
        channels,
        attributes,
    })
}

/// The running hashes of the channels of one laser member, fed in the order of the member.
#[derive(Clone, Default)]
pub(crate) struct ChannelHashes {
    positions: [Option<Sha256>; 8],
    power: Sha256,
    state: Sha256,
}

/// Feeds `values` to `hash` as little-endian bytes, a block at a time.
fn feed<const N: usize, T: Copy>(hash: &mut Sha256, values: &[T], bytes: impl Fn(T) -> [u8; N]) {
    let mut buffer = Vec::with_capacity(4096 * N);
    for block in values.chunks(4096) {
        buffer.clear();
        for v in block {
            buffer.extend_from_slice(&bytes(*v));
        }
        hash.update(&buffer);
    }
}

impl ChannelHashes {
    pub fn add(&mut self, positions: &[Option<&[i32]>; 8], power: &[f32], state: &[u8]) {
        for (hash, values) in self.positions.iter_mut().zip(positions) {
            if let Some(values) = values {
                feed(
                    hash.get_or_insert_with(Sha256::new),
                    values,
                    i32::to_le_bytes,
                );
            }
        }
        feed(&mut self.power, power, f32::to_le_bytes);
        self.state.update(state);
    }

    /// The leaves, by channel name, in hex.
    pub fn finish(self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (k, hash) in self.positions.into_iter().enumerate() {
            if let Some(hash) = hash {
                out.insert(
                    layout::POSITIONS[k].to_string(),
                    digest::to_hex(&hash.finalize().into()),
                );
            }
        }
        out.insert(
            layout::POWER.to_string(),
            digest::to_hex(&self.power.finalize().into()),
        );
        out.insert(
            layout::STATE.to_string(),
            digest::to_hex(&self.state.finalize().into()),
        );
        out
    }
}

/// Adds one stored sensor record to a chunk's set.
pub(crate) fn add_record(set: &mut SetHash, sensor: &str, ts: u64, text: &str, layer: u32) {
    set.add_record(sensor, text, ts as i64, layer);
}

fn leaf_of(text: &str, what: &str) -> Result<Leaf, Error> {
    digest::from_hex(text).ok_or_else(|| corrupt(format!("{what} is not a digest: `{text}`")))
}

/// Every leaf the layer records and the end declare: the samples of every laser member and the records of every chunk.
pub(crate) fn declared_leaves(
    records: &[LayerRecord],
    end_chunks: &[ChunkEntry],
) -> Result<Leaves, Error> {
    let mut leaves = Leaves::new();
    for r in records {
        for e in &r.lasers {
            for (channel, hex) in &e.leaves {
                leaves.insert(
                    digest::sample_key(r.layer, e.laser, channel),
                    leaf_of(hex, &format!("the leaf of `{channel}` of `{}`", e.member))?,
                );
            }
        }
    }
    for c in records
        .iter()
        .flat_map(|r| &r.sensor_chunks)
        .chain(end_chunks)
    {
        leaves.insert(
            digest::chunk_key(c.chunk),
            leaf_of(&c.leaf, &format!("the leaf of `{}`", c.member))?,
        );
    }
    Ok(leaves)
}

/// Adds the build-level leaves (the description and the attachments) to `leaves`.
pub(crate) fn add_build_leaves(
    leaves: &mut Leaves,
    meta: &Leaf,
    attachments: &BTreeMap<String, String>,
) -> Result<(), Error> {
    leaves.insert(digest::META.to_string(), *meta);
    for (name, hex) in attachments {
        leaves.insert(
            digest::attachment_key(name),
            leaf_of(hex, &format!("the leaf of `{name}`"))?,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use layout::{AxisJson, BuildJson, LaserJson, StreamJson};

    fn build_json(laser: LaserJson) -> Vec<u8> {
        serde_json::to_vec(&BuildJson {
            build_id: "b".into(),
            date: String::new(),
            username: String::new(),
            alloy: String::new(),
            project_id: String::new(),
            number_of_parts: 1,
            layer_thickness: 0.03,
            layer_thickness_units: "mm".into(),
            source_mcf_name: String::new(),
            source_mcf_hash: String::new(),
            software_name: String::new(),
            software_version: String::new(),
            software: String::new(),
            sample_period_s: 1e-5,
            machine_serial: String::new(),
            lasers: vec![laser],
            sensors: Default::default(),
        })
        .unwrap()
    }

    fn laser(axes: Vec<AxisJson>, channels: Vec<String>) -> LaserJson {
        LaserJson {
            number: 1,
            axes,
            channels,
            attributes: Default::default(),
            corrections: None,
        }
    }

    fn axis(name: &str, actual: bool, commanded: bool) -> AxisJson {
        AxisJson {
            axis: name.into(),
            actual: actual.then(StreamJson::default),
            commanded: commanded.then(StreamJson::default),
            smoothing: None,
        }
    }

    fn declared(build_json: &[u8]) -> Vec<String> {
        meta_of(build_json)
            .unwrap()
            .channels
            .into_iter()
            .map(|c| c.key)
            .collect()
    }

    #[test]
    fn the_metadata_digest_declares_the_position_columns_of_the_axes_and_of_the_first_form() {
        // a file with `Axes` has no `Channels`, and its position columns are still declared
        let with_axes = build_json(laser(
            vec![axis("X", true, true), axis("Focus", true, false)],
            Vec::new(),
        ));
        let names = declared(&with_axes);
        for name in [layout::ACTUAL_X, layout::COMMANDED_X, layout::ACTUAL_FOCUS] {
            assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
        }
        assert!(!names.iter().any(|n| n == layout::COMMANDED_FOCUS));
        // the first form lists them by name
        let first_form = build_json(laser(
            Vec::new(),
            vec![layout::ACTUAL_X.into(), layout::ACTUAL_Y.into()],
        ));
        let names = declared(&first_form);
        assert!(names.iter().any(|n| n == layout::ACTUAL_Y), "{names:?}");
    }
}
