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

//! The library's content digest (`build_log_io::digest`) reproduces **version 0 of the live feed's contract exactly**: the vectors in `tests/data/digest-v0-vectors.json` are the
//! contract's own (`clearbox-tauri/tools/feed-ingest-prototype/conformance/digest-vectors.json`), which its TypeScript reference and the capture's Rust producer also pass.

use std::collections::BTreeMap;

use build_log_io::adapters::v18::input::RecordValue;
use build_log_io::digest::{
    encode_record, from_hex, layer_digest, layer_records_key, meta_leaf, root, sample_key, sha256,
    to_hex, Channel, DType, Leaves, Meta, SetHash, META,
};
use serde_json::Value;

fn vectors() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("digest-v0-vectors.json");
    serde_json::from_str(&std::fs::read_to_string(&path).expect("the vectors")).expect("JSON")
}

fn s(v: &Value) -> String {
    v.as_str().expect("text").to_string()
}

/// 64-bit integers are decimal strings in the file; small ones are numbers.
fn n<T: std::str::FromStr>(v: &Value) -> T
where
    T::Err: std::fmt::Debug,
{
    match v {
        Value::String(x) => x.parse().unwrap(),
        other => other.to_string().parse().unwrap(),
    }
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn base64(text: &str) -> Vec<u8> {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        acc = (acc << 6) | A.iter().position(|a| *a == c).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// The text the library stores for a value in the vectors' JSON form (`t`, `v`).
fn text_of(v: &Value) -> String {
    let bytes;
    let value = match v["t"].as_str().unwrap() {
        "null" => RecordValue::Null,
        "bool" => RecordValue::Bool(v["v"].as_bool().unwrap()),
        "i64" => RecordValue::I64(n(&v["v"])),
        // a double is the 16 hex digits of its 8 little-endian bytes
        "f64" => RecordValue::F64(f64::from_le_bytes(
            hex(v["v"].as_str().unwrap()).try_into().unwrap(),
        )),
        "str" => return s(&v["v"]),
        "bytes" => {
            bytes = base64(v["v"].as_str().unwrap());
            RecordValue::Bytes(&bytes)
        }
        other => panic!("a value of type {other}"),
    };
    value.text()
}

fn dtype(name: &str) -> DType {
    match name {
        "U8" => DType::U8,
        "I16" => DType::I16,
        "I32" => DType::I32,
        "F32" => DType::F32,
        "U64" => DType::U64,
        "F64" => DType::F64,
        other => panic!("a dtype {other}"),
    }
}

fn hexed(leaves: &Leaves) -> BTreeMap<String, String> {
    leaves.iter().map(|(k, l)| (k.clone(), to_hex(l))).collect()
}

fn expected(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, x)| (k.clone(), s(x)))
        .collect()
}

#[test]
fn the_digest_reproduces_the_vectors_of_version_0_of_the_contract() {
    let v = vectors();
    assert_eq!(v["version"], 0);
    let meta = Meta {
        build_id: s(&v["meta"]["build_id"]),
        channels: v["meta"]["channels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| Channel {
                laser: n(&c["laser"]),
                key: s(&c["key"]),
                dtype: dtype(c["dtype"].as_str().unwrap()),
                captured_bits: n(&c["captured_bits"]),
            })
            .collect(),
        attributes: expected(&v["meta"]["attributes"]),
    };
    let width = |laser: u32, key: &str| {
        meta.channels
            .iter()
            .find(|c| c.laser == laser && c.key == key)
            .expect("a channel of the description")
            .dtype
            .width()
    };

    // samples: the concatenation of a channel's blocks, limited to the kept samples of its laser in its layer
    let mut columns: BTreeMap<(u32, u32, String), Vec<u8>> = BTreeMap::new();
    for sample in v["samples"].as_array().unwrap() {
        let key = (
            n(&sample["layer"]),
            n(&sample["laser"]),
            s(&sample["channel"]),
        );
        for block in sample["blocks_hex"].as_array().unwrap() {
            columns
                .entry(key.clone())
                .or_default()
                .extend(hex(block.as_str().unwrap()));
        }
    }
    let kept = |layer: u32, laser: u32| -> Option<usize> {
        v["stored_samples"]
            .get(layer.to_string())?
            .get(laser.to_string())
            .map(n)
    };
    let mut leaves = Leaves::new();
    let mut untrimmed = BTreeMap::new();
    leaves.insert(META.to_string(), meta_leaf(&meta));
    for ((layer, laser, channel), bytes) in &columns {
        let key = sample_key(*layer, *laser, channel);
        let end = kept(*layer, *laser).map_or(bytes.len(), |k| k * width(*laser, channel));
        if end != bytes.len() {
            untrimmed.insert(key.clone(), to_hex(&sha256(bytes)));
        }
        // a laser trimmed to nothing still has its leaves: the hash of no bytes
        leaves.insert(key, sha256(&bytes[..end]));
    }

    // records: encoded as stored, and a set per layer
    let mut sets: BTreeMap<u32, SetHash> = BTreeMap::new();
    let encoded: Vec<String> = v["opcua"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let (name, text, ts, layer) = (
                s(&r["node_id"]),
                text_of(r),
                n(&r["source_ts_ns"]),
                n(&r["layer"]),
            );
            sets.entry(layer)
                .or_default()
                .add_record(&name, &text, ts, layer);
            encode_record(&name, &text, ts, layer)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        })
        .collect();
    let want_encoded: Vec<String> = v["expected"]["opcua_encoded_hex"]
        .as_array()
        .unwrap()
        .iter()
        .map(s)
        .collect();
    assert_eq!(encoded, want_encoded);
    for (layer, set) in &sets {
        leaves.insert(layer_records_key(*layer), set.leaf());
    }

    assert_eq!(hexed(&leaves), expected(&v["expected"]["leaves"]));
    assert_eq!(untrimmed, expected(&v["expected"]["untrimmed_leaves"]));
    let layers: BTreeMap<String, String> = expected(&v["expected"]["layer_digests"])
        .keys()
        .map(|l| {
            (
                l.clone(),
                to_hex(&layer_digest(&leaves, l.parse().unwrap())),
            )
        })
        .collect();
    assert_eq!(layers, expected(&v["expected"]["layer_digests"]));
    assert_eq!(to_hex(&root(&leaves)), s(&v["expected"]["root"]));
    assert_eq!(from_hex(&to_hex(&root(&leaves))), Some(root(&leaves)));
}

#[test]
fn the_text_the_library_stores_is_the_canonical_text_and_a_set_has_no_order() {
    let v = vectors();
    for case in v["canonical_text"].as_array().unwrap() {
        assert_eq!(text_of(case), s(&case["text"]), "{case}");
    }
    for group in v["opcua_same_leaf"].as_array().unwrap() {
        // each record of a group gives the same leaf on its own: what the digest does not cover (quality, server time, the value's type) does not change it
        let records: Vec<&Value> = group["records"].as_array().unwrap().iter().collect();
        for r in &records {
            let mut one = SetHash::default();
            one.add_record(
                &s(&r["node_id"]),
                &text_of(r),
                n(&r["source_ts_ns"]),
                n(&r["layer"]),
            );
            assert_eq!(to_hex(&one.leaf()), s(&group["leaf"]), "{r}");
        }
        let mut forward = SetHash::default();
        let mut backward = SetHash::default();
        for r in &records {
            forward.add_record(
                &s(&r["node_id"]),
                &text_of(r),
                n(&r["source_ts_ns"]),
                n(&r["layer"]),
            );
        }
        for r in records.iter().rev() {
            backward.add_record(
                &s(&r["node_id"]),
                &text_of(r),
                n(&r["source_ts_ns"]),
                n(&r["layer"]),
            );
        }
        assert_eq!(forward.leaf(), backward.leaf());
        // a set merged from two halves is the set of all
        let (mut a, mut b) = (SetHash::default(), SetHash::default());
        for (i, r) in records.iter().enumerate() {
            let set = if i % 2 == 0 { &mut a } else { &mut b };
            set.add_record(
                &s(&r["node_id"]),
                &text_of(r),
                n(&r["source_ts_ns"]),
                n(&r["layer"]),
            );
        }
        a.merge(&b);
        assert_eq!(a, forward);
    }
}
