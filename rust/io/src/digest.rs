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

//! The **content digest** of a build (version 0): what the live feed's contract (`clearbox-tauri/docs/LIVE_FEED_INGEST_CONTRACT.md`) defined, now owned by the library. It is
//! defined over **content** (sample values, sensor records, metadata, attachments' bytes) and never over files, compression or a file format, so two files that store the same
//! content differently have the same digest. Its vectors (`tests/data/digest-v0-vectors.json`, the contract's) reproduce exactly (`tests/digest_v0.rs`).
//!
//! * **Leaves** are SHA-256 digests keyed by text: [`sample_key`] (one channel of one laser in one layer: the hash of its values' little-endian bytes), [`chunk_key`] (one sensor
//!   chunk: the [`SetHash`] leaf of its records, which has no order), [`attachment_key`] (a member that is not the build's data: the SHA-256 of its bytes), and [`META`] (the
//!   build's description, [`encode_meta`]). The contract's `opcua/<layer>` leaves (records by the layer they name) are [`layer_records_key`]; a file of per-layer members stores
//!   records in immutable chunks instead, and so has a leaf per chunk (an amendment of version 0 in place: nothing had shipped).
//! * **The root** is [`combine`] of every leaf, in byte-wise order of their keys. A layer's digest is [`combine`] of its own leaves, for reports.
//!
//! All integers are little-endian; `str` is a `u32` byte length and the UTF-8 bytes.

use std::collections::BTreeMap;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The version of the digest this module implements.
pub const VERSION: u32 = 0;
/// The domain of every hash this version makes, so that two versions can never give the same hash for different rules.
const DOMAIN: &str = "clearbox-feed-digest-v0";

/// One leaf: a SHA-256 digest.
pub type Leaf = [u8; 32];

/// Leaves by key. A `BTreeMap<String, _>` iterates in byte-wise order of the keys' UTF-8, which is the order the digest is defined in.
pub type Leaves = BTreeMap<String, Leaf>;

/// The key of the build's description.
pub const META: &str = "meta";

/// The key of one channel of one laser in one layer: `samples/<layer>/<laser>/<channel>`, decimal and unpadded.
pub fn sample_key(layer: u32, laser: u32, channel: &str) -> String {
    format!("samples/{layer}/{laser}/{channel}")
}

/// The key of the records that name one layer (the contract's form, for a store that keeps records by layer): `opcua/<layer>`.
pub fn layer_records_key(layer: u32) -> String {
    format!("opcua/{layer}")
}

/// The key of one sensor chunk: `sensors/<chunk>`, decimal and unpadded.
pub fn chunk_key(chunk: u32) -> String {
    format!("sensors/{chunk}")
}

/// The key of an attachment, by its member's name: `attachments/<name>`.
pub fn attachment_key(name: &str) -> String {
    format!("attachments/{name}")
}

/// The layer a leaf belongs to, for a layer's digest: `samples/<layer>/...` or `opcua/<layer>`.
pub fn layer_of_key(key: &str) -> Option<u32> {
    let rest = key
        .strip_prefix("samples/")
        .or_else(|| key.strip_prefix("opcua/"))?;
    let layer = rest.split('/').next()?;
    if layer.is_empty() || !layer.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    layer.parse().ok()
}

/// A leaf as lowercase hex, as files and reports write it.
pub fn to_hex(leaf: &Leaf) -> String {
    leaf.iter().map(|b| format!("{b:02x}")).collect()
}

/// A leaf from 64 hex digits; `None` for anything else.
pub fn from_hex(text: &str) -> Option<Leaf> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> Leaf {
    Sha256::digest(bytes).into()
}

/// The type of a channel's values, by the code the encoding uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DType {
    U8,
    I16,
    I32,
    F32,
    U64,
    F64,
}

impl DType {
    pub fn code(self) -> u32 {
        match self {
            DType::U8 => 1,
            DType::I16 => 2,
            DType::I32 => 3,
            DType::F32 => 4,
            DType::U64 => 5,
            DType::F64 => 6,
        }
    }

    /// Bytes per value.
    pub fn width(self) -> usize {
        match self {
            DType::U8 => 1,
            DType::I16 => 2,
            DType::I32 | DType::F32 => 4,
            DType::U64 | DType::F64 => 8,
        }
    }
}

/// One channel in the build's description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub laser: u32,
    pub key: String,
    pub dtype: DType,
    /// How many bits the hardware captured, or 0 if the file does not say.
    pub captured_bits: u32,
}

/// The build's description: what the [`META`] leaf covers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub build_id: String,
    pub channels: Vec<Channel>,
    pub attributes: BTreeMap<String, String>,
}

struct Encoder(Vec<u8>);

impl Encoder {
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    fn str(&mut self, s: &str) -> &mut Self {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
        self
    }
}

/// The encoding of the build's description: the channels sorted by laser then key (`u32 laser | str key | u32 dtype | u32 captured_bits`), the attributes sorted by key
/// (`str key | str value`), each list after its `u32` count, then `str build_id`.
pub fn encode_meta(meta: &Meta) -> Vec<u8> {
    let mut e = Encoder(Vec::new());
    let mut channels: Vec<&Channel> = meta.channels.iter().collect();
    channels.sort_by(|a, b| {
        a.laser
            .cmp(&b.laser)
            .then_with(|| a.key.as_bytes().cmp(b.key.as_bytes()))
    });
    e.u32(channels.len() as u32);
    for c in channels {
        e.u32(c.laser)
            .str(&c.key)
            .u32(c.dtype.code())
            .u32(c.captured_bits);
    }
    e.u32(meta.attributes.len() as u32);
    for (k, v) in &meta.attributes {
        e.str(k).str(v);
    }
    e.str(&meta.build_id);
    e.0
}

/// Flattens a JSON value to `path = text`.
fn flatten_into(path: &str, value: &Value, out: &mut BTreeMap<String, String>) {
    let join = |key: &str| {
        if path.is_empty() {
            key.to_string()
        } else {
            format!("{path}/{key}")
        }
    };
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                flatten_into(&join(k), v, out);
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                flatten_into(&join(&i.to_string()), v, out);
            }
        }
        Value::Null => {
            out.insert(path.to_string(), String::new());
        }
        Value::Bool(b) => {
            out.insert(
                path.to_string(),
                if *b { "True" } else { "False" }.to_string(),
            );
        }
        Value::Number(n) => {
            let text = match (n.as_u64(), n.as_i64(), n.as_f64()) {
                (Some(u), _, _) => u.to_string(),
                (None, Some(i), _) => i.to_string(),
                (None, None, Some(f)) => f.to_string(),
                _ => n.to_string(),
            };
            out.insert(path.to_string(), text);
        }
        Value::String(s) => {
            out.insert(path.to_string(), s.clone());
        }
    }
}

/// Every value of a JSON document as `path = text`: objects by key, arrays by position, joined by `/`; a whole number in decimal, any other number as Rust's `{}` prints a
/// double, a flag `True` or `False`, null as the empty text, text as itself. A description that is a JSON document is described so in [`Meta::attributes`].
pub fn flatten_json(bytes: &[u8]) -> Result<BTreeMap<String, String>, serde_json::Error> {
    let value: Value = serde_json::from_slice(bytes)?;
    let mut out = BTreeMap::new();
    flatten_into("", &value, &mut out);
    Ok(out)
}

/// The [`META`] leaf.
pub fn meta_leaf(meta: &Meta) -> Leaf {
    sha256(&encode_meta(meta))
}

/// The encoding of one sensor record: `str sensor | str text | i64 source_ts_ns | u32 layer`, the record as the file stores it (its value as the text the file keeps).
pub fn encode_record(sensor: &str, text: &str, source_ts_ns: i64, layer: u32) -> Vec<u8> {
    let mut e = Encoder(Vec::new());
    e.str(sensor).str(text);
    e.0.extend_from_slice(&source_ts_ns.to_le_bytes());
    e.u32(layer);
    e.0
}

/// The digest of a set of records, which has no order: how many there are, and the sum of their SHA-256 digests modulo 2^256 (each read as a little-endian number). A record
/// that arrives late only adds to it; it detects a record lost, duplicated, damaged or different. It is an integrity check, not a defence against someone who chooses the records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SetHash {
    count: u64,
    sum: [u64; 4],
}

impl SetHash {
    /// Adds a record by its encoding.
    pub fn add_record(&mut self, sensor: &str, text: &str, source_ts_ns: i64, layer: u32) {
        self.add(&sha256(&encode_record(sensor, text, source_ts_ns, layer)));
    }

    /// Adds a record by its SHA-256 digest.
    pub fn add(&mut self, record_hash: &Leaf) {
        self.count += 1;
        let mut carry = false;
        for (i, limb) in self.sum.iter_mut().enumerate() {
            let add =
                u64::from_le_bytes(record_hash[i * 8..i * 8 + 8].try_into().expect("8 bytes"));
            let (a, c1) = limb.overflowing_add(add);
            let (b, c2) = a.overflowing_add(u64::from(carry));
            *limb = b;
            carry = c1 || c2;
        }
    }

    /// Adds every record of another set.
    pub fn merge(&mut self, other: &SetHash) {
        self.count += other.count;
        let mut carry = false;
        for (limb, add) in self.sum.iter_mut().zip(other.sum) {
            let (a, c1) = limb.overflowing_add(add);
            let (b, c2) = a.overflowing_add(u64::from(carry));
            *limb = b;
            carry = c1 || c2;
        }
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// The leaf: `SHA-256(domain "/set\0" | u64 count | sum)`.
    pub fn leaf(&self) -> Leaf {
        let mut h = Sha256::new();
        h.update(format!("{DOMAIN}/set\0").as_bytes());
        h.update(self.count.to_le_bytes());
        for limb in self.sum {
            h.update(limb.to_le_bytes());
        }
        h.finalize().into()
    }
}

/// What [`combine`] makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combine {
    /// The root of a build: every leaf.
    Root,
    /// The digest of one layer: its leaves.
    Layer,
}

/// `SHA-256(domain "/" kind "\0" | for each leaf in key order: u32 key length | key | leaf)`.
pub fn combine(kind: Combine, leaves: &Leaves) -> Leaf {
    let kind = match kind {
        Combine::Root => "root",
        Combine::Layer => "layer",
    };
    let mut h = Sha256::new();
    h.update(format!("{DOMAIN}/{kind}\0").as_bytes());
    for (key, leaf) in leaves {
        h.update((key.len() as u32).to_le_bytes());
        h.update(key.as_bytes());
        h.update(leaf);
    }
    h.finalize().into()
}

/// The root of a build.
pub fn root(leaves: &Leaves) -> Leaf {
    combine(Combine::Root, leaves)
}

/// The digest of one layer: its leaves only.
pub fn layer_digest(leaves: &Leaves, layer: u32) -> Leaf {
    let own: Leaves = leaves
        .iter()
        .filter(|(k, _)| layer_of_key(k) == Some(layer))
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    combine(Combine::Layer, &own)
}

/// The deep check of a build's content: every member's bytes, every leaf recomputed from the decoded values, the root, and the derived parts of the file against what they are
/// derived from. Each finding names what it is about.
// constructed-by: library
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContentCheck {
    /// The root the file declares (in hex); `None` if it declares none (a build that did not end).
    pub declared_root: Option<String>,
    /// The root computed from the content (in hex).
    pub computed_root: String,
    /// How many leaves were recomputed.
    pub leaves: usize,
    /// How many members' bytes were hashed.
    pub members: usize,
    /// What does not match, each naming the member or leaf.
    pub mismatches: Vec<String>,
    /// Members the root does not cover (appended after the end of the build, such as late images): their bytes are checked by the archive, not by the digest.
    pub outside_root: Vec<String>,
}

/// The check of one layer's members: each member's bytes against its SHA-256, and each leaf recomputed from the decoded values against the one its record declares.
// constructed-by: library
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerCheck {
    pub layer: u32,
    /// How many leaves were recomputed.
    pub leaves: usize,
    /// How many members' bytes were hashed.
    pub members: usize,
    /// The layer's digest ([`Combine::Layer`] of its computed leaves: its samples and the chunks its record lists), in hex, for reports.
    pub digest: String,
    /// What does not match, each naming the member or leaf.
    pub mismatches: Vec<String>,
}

impl LayerCheck {
    pub fn is_ok(&self) -> bool {
        self.mismatches.is_empty()
    }
}

impl ContentCheck {
    /// Whether the content is what the file declares: a declared root equal to the computed one, and nothing that does not match.
    pub fn is_ok(&self) -> bool {
        self.mismatches.is_empty()
            && self.declared_root.as_deref() == Some(self.computed_root.as_str())
    }
}
