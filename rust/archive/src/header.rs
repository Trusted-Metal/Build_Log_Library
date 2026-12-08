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

//! The header member of an archive of container version 2, `lbl-header.json`: the second member, written when the file is created, so that a file still being written
//! says what it is before it has a manifest or a central directory.

use build_log_model::{Error, ErrorKind};
use serde_json::{json, Map, Value};

/// The name of the header member.
pub const HEADER_MEMBER: &str = "lbl-header.json";

/// The largest header that is believed.
pub(crate) const HEADER_LIMIT: u64 = 1 << 20;

/// What a file of container version 2 says about itself when it is created. The container's keys are typed here; the keys of the file's version (the names of its
/// members, its settings) are kept as they are in [`LblHeader::other`], for the version's adapter.
// constructed-by: caller
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LblHeader {
    /// The version of the archive format (`lbl_container_version`).
    pub container_version: u64,
    /// The version of the build log in the file (`file_version`): which adapter reads it.
    pub file_version: u64,
    /// The build's identity (`build_id`), if the writer knows it.
    pub build_id: Option<String>,
    /// When the file was created (`created_utc`), as text.
    pub created_utc: Option<String>,
    /// What wrote it (`writer`): the library and its version.
    pub writer: Option<String>,
    /// Every other key, as it was written.
    pub other: Map<String, Value>,
}

fn corrupt(detail: impl Into<String>) -> Error {
    Error::new(ErrorKind::Corrupt {
        detail: detail.into(),
    })
}

const KNOWN: [&str; 5] = [
    "lbl_container_version",
    "file_version",
    "build_id",
    "created_utc",
    "writer",
];

impl LblHeader {
    /// A header for a file of `file_version` in container version `container_version`, with nothing else.
    pub fn new(container_version: u64, file_version: u64) -> Self {
        LblHeader {
            container_version,
            file_version,
            build_id: None,
            created_utc: None,
            writer: None,
            other: Map::new(),
        }
    }

    /// Reads a header from its JSON. One that is not an object, has no container or file version, or has a known key of the wrong type, is `Corrupt`.
    pub fn from_json(bytes: &[u8]) -> Result<LblHeader, Error> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|e| corrupt(format!("`{HEADER_MEMBER}` is not JSON: {e}")))?;
        let Value::Object(mut map) = value else {
            return Err(corrupt(format!("`{HEADER_MEMBER}` is not a JSON object")));
        };
        let whole = |key: &str| -> Result<u64, Error> {
            map.get(key)
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    corrupt(format!(
                        "`{HEADER_MEMBER}` has no `{key}` that is a whole number above zero"
                    ))
                })
        };
        let text = |key: &str| -> Result<Option<String>, Error> {
            match map.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(corrupt(format!(
                    "the `{key}` of `{HEADER_MEMBER}` is not text"
                ))),
            }
        };
        let header = LblHeader {
            container_version: whole("lbl_container_version")?,
            file_version: whole("file_version")?,
            build_id: text("build_id")?,
            created_utc: text("created_utc")?,
            writer: text("writer")?,
            other: Map::new(),
        };
        for key in KNOWN {
            map.remove(key);
        }
        Ok(LblHeader {
            other: map,
            ..header
        })
    }

    /// The header as JSON, as a writer stores it. A key of [`LblHeader::other`] that is one of the typed keys is not written twice: the typed field wins.
    pub fn to_json(&self) -> Vec<u8> {
        let mut map = Map::new();
        map.insert(
            "lbl_container_version".into(),
            json!(self.container_version),
        );
        map.insert("file_version".into(), json!(self.file_version));
        for (key, value) in [
            ("build_id", &self.build_id),
            ("created_utc", &self.created_utc),
            ("writer", &self.writer),
        ] {
            if let Some(v) = value {
                map.insert(key.into(), json!(v));
            }
        }
        for (key, value) in &self.other {
            if !KNOWN.contains(&key.as_str()) {
                map.insert(key.clone(), value.clone());
            }
        }
        serde_json::to_vec_pretty(&Value::Object(map)).expect("a JSON value always serializes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_reads_back_what_it_wrote_with_the_keys_of_its_version() {
        let mut header = LblHeader::new(2, 18);
        header.build_id = Some("b-1".into());
        header.created_utc = Some("2026-12-04T15:00:00Z".into());
        header.writer = Some("build-log 0.1".into());
        header
            .other
            .insert("machine_config".into(), json!("machine_configuration/a.h5"));
        assert_eq!(LblHeader::from_json(&header.to_json()).unwrap(), header);
    }

    #[test]
    fn a_header_without_its_versions_or_with_a_key_of_the_wrong_type_is_corrupt() {
        for bad in [
            &br#"{"file_version": 18}"#[..],
            br#"{"lbl_container_version": 2}"#,
            br#"{"lbl_container_version": 0, "file_version": 18}"#,
            br#"{"lbl_container_version": 2, "file_version": "18"}"#,
            br#"{"lbl_container_version": 2, "file_version": 18, "writer": 1}"#,
            br#"[2, 18]"#,
            b"not json",
        ] {
            assert!(
                matches!(
                    LblHeader::from_json(bad).unwrap_err().kind(),
                    ErrorKind::Corrupt { .. }
                ),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
