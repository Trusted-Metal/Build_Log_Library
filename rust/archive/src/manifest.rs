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

//! The manifest member of an archive, `lbl-manifest.json`: what the archive says about itself. A reader trusts the archive's own directory and the HDF5 file for what they say; the manifest only names which member is which.

use build_log_model::{Error, ErrorKind};
use serde_json::{json, Map, Value};

/// The name of the manifest member.
pub const MANIFEST_MEMBER: &str = "lbl-manifest.json";

/// The newest version of the archive format that this crate reads and writes: 2, the archive of per-layer members that grows as the build runs (docs/layouts/v18-members.md). A reader refuses an archive of a newer one.
pub const CONTAINER_VERSION: u64 = 2;

/// The first version, whose build is one HDF5 member sealed in at the end, and what a manifest without a version is. It goes when the HDF5-based V18 does.
pub(crate) const CONTAINER_VERSION_1: u64 = 1;

/// What the manifest says. Every key is optional but the version; keys that are not known are ignored by a reader and are not kept.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Manifest {
    /// The version of the archive format (`lbl_container_version`).
    pub container_version: u64,
    /// The member that holds the build's HDF5 file (`primary`). Absent: the first `*.h5` member that is not the machine configuration.
    pub primary: Option<String>,
    /// The member that holds the build's index (`index`), in container version 2.
    pub index: Option<String>,
    /// The member that holds the machine configuration file (`machine_config`). Absent: a member named `machine_config.h5`. This library never reads it.
    pub machine_config: Option<String>,
    /// The version of the build's file, as a hint (`schema_version`): the authority is the HDF5 file's own marker.
    pub schema_version: Option<i64>,
    /// The names of the other members (`attachments`).
    pub attachments: Vec<String>,
    /// What wrote the archive (`created_by`).
    pub created_by: Option<String>,
    /// When it was written, as text (`created_utc`).
    pub created_utc: Option<String>,
    /// Whether the archive is final (`final`): `Some(false)` while members may still be appended, `Some(true)` once the last append has said that nothing more will come. `None`: the archive does not say (one written before the done state existed).
    pub final_state: Option<bool>,
    /// The members the writer expects (`expected`): each is present, or skipped with a reason.
    pub expected: Vec<ExpectedMember>,
}

/// A member, or a folder of members, that the writer expects the archive to hold, and what became of it.
// constructed-by: library
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExpectedMember {
    /// A member's name, or a folder's, which ends in `/` and stands for any member under it (`images/`).
    pub name: String,
    /// `None`: expected to be present. `Some(reason)`: it was skipped, and why (a build never fails because an attachment is missing, too large or unreadable).
    pub skipped: Option<String>,
}

impl ExpectedMember {
    /// A member that is expected to be in the archive.
    pub fn present(name: impl Into<String>) -> Self {
        ExpectedMember {
            name: name.into(),
            skipped: None,
        }
    }

    /// A member that was expected and skipped, with the reason.
    pub fn skipped(name: impl Into<String>, reason: impl Into<String>) -> Self {
        ExpectedMember {
            name: name.into(),
            skipped: Some(reason.into()),
        }
    }

    /// Whether `member` is this expectation: the same name, or under it when it names a folder.
    pub fn covers(&self, member: &str) -> bool {
        if self.name.ends_with('/') {
            member.starts_with(&self.name)
        } else {
            member == self.name
        }
    }
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest {
            container_version: CONTAINER_VERSION_1,
            primary: None,
            index: None,
            machine_config: None,
            schema_version: None,
            attachments: Vec::new(),
            created_by: None,
            created_utc: None,
            final_state: None,
            expected: Vec::new(),
        }
    }
}

fn corrupt(detail: impl Into<String>) -> Error {
    Error::new(ErrorKind::Corrupt {
        detail: detail.into(),
    })
}

impl Manifest {
    /// An empty manifest of `container_version`.
    pub fn new(container_version: u64) -> Self {
        Manifest {
            container_version,
            ..Manifest::default()
        }
    }

    /// Reads a manifest from its JSON. A manifest that is not an object, or whose known keys have the wrong type, is `Corrupt`.
    pub fn from_json(bytes: &[u8]) -> Result<Manifest, Error> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|e| corrupt(format!("the manifest is not JSON: {e}")))?;
        let Value::Object(map) = value else {
            return Err(corrupt("the manifest is not a JSON object"));
        };
        let text = |key: &str| -> Result<Option<String>, Error> {
            match map.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(corrupt(format!("the manifest's `{key}` is not text"))),
            }
        };
        let container_version = match map.get("lbl_container_version") {
            None => CONTAINER_VERSION_1,
            Some(v) => v.as_u64().filter(|n| *n > 0).ok_or_else(|| {
                corrupt("the manifest's `lbl_container_version` is not a whole number above zero")
            })?,
        };
        let schema_version =
            match map.get("schema_version") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_i64().ok_or_else(|| {
                    corrupt("the manifest's `schema_version` is not a whole number")
                })?),
            };
        let attachments = match map.get("attachments") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_string).ok_or_else(|| {
                        corrupt("the manifest's `attachments` holds something that is not text")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err(corrupt("the manifest's `attachments` is not a list")),
        };
        let final_state = match map.get("final") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return Err(corrupt("the manifest's `final` is not true or false")),
        };
        let expected = match map.get("expected") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    let object = item
                        .as_object()
                        .ok_or_else(|| corrupt("the manifest's `expected` holds something that is not an object"))?;
                    let name = object
                        .get("name")
                        .and_then(Value::as_str)
                        .ok_or_else(|| corrupt("an entry of the manifest's `expected` has no name"))?;
                    match object.get("status").and_then(Value::as_str) {
                        Some("present") => Ok(ExpectedMember::present(name)),
                        Some("skipped") => match object.get("reason").and_then(Value::as_str) {
                            Some(reason) if !reason.trim().is_empty() => {
                                Ok(ExpectedMember::skipped(name, reason))
                            }
                            _ => Err(corrupt(format!(
                                "`{name}` is skipped in the manifest's `expected` without a reason (text that says why)"
                            ))),
                        },
                        _ => Err(corrupt(format!(
                            "the status of `{name}` in the manifest's `expected` is not `present` or `skipped`"
                        ))),
                    }
                })
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err(corrupt("the manifest's `expected` is not a list")),
        };
        Ok(Manifest {
            container_version,
            primary: text("primary")?,
            index: text("index")?,
            machine_config: text("machine_config")?,
            schema_version,
            attachments,
            created_by: text("created_by")?,
            created_utc: text("created_utc")?,
            final_state,
            expected,
        })
    }

    /// The manifest as JSON, as a writer stores it.
    pub fn to_json(&self) -> Vec<u8> {
        let mut map = Map::new();
        map.insert(
            "lbl_container_version".into(),
            json!(self.container_version),
        );
        map.insert("schema".into(), json!("lbl.buildlog"));
        if let Some(v) = &self.primary {
            map.insert("primary".into(), json!(v));
        }
        if let Some(v) = &self.index {
            map.insert("index".into(), json!(v));
        }
        if let Some(v) = &self.machine_config {
            map.insert("machine_config".into(), json!(v));
        }
        if let Some(v) = self.schema_version {
            map.insert("schema_version".into(), json!(v));
        }
        map.insert("attachments".into(), json!(self.attachments));
        if let Some(v) = &self.created_by {
            map.insert("created_by".into(), json!(v));
        }
        if let Some(v) = &self.created_utc {
            map.insert("created_utc".into(), json!(v));
        }
        if let Some(v) = self.final_state {
            map.insert("final".into(), json!(v));
        }
        if !self.expected.is_empty() {
            let items: Vec<Value> = self
                .expected
                .iter()
                .map(|e| match &e.skipped {
                    None => json!({"name": e.name, "status": "present"}),
                    Some(reason) => {
                        json!({"name": e.name, "status": "skipped", "reason": reason})
                    }
                })
                .collect();
            map.insert("expected".into(), Value::Array(items));
        }
        serde_json::to_vec_pretty(&Value::Object(map)).expect("a JSON value always serializes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_reads_back_what_it_wrote() {
        let manifest = Manifest {
            primary: Some("build.h5".into()),
            index: Some("build/index.parquet".into()),
            machine_config: Some("machine_config.h5".into()),
            schema_version: Some(18),
            attachments: vec!["logs/capture.log".into()],
            created_by: Some("test".into()),
            created_utc: Some("2026-11-13T15:28:13Z".into()),
            final_state: Some(true),
            expected: vec![
                ExpectedMember::present("images/"),
                ExpectedMember::skipped("logs/fpga/1.log", "too large"),
            ],
            ..Manifest::default()
        };
        assert_eq!(Manifest::from_json(&manifest.to_json()).unwrap(), manifest);
    }

    #[test]
    fn a_skipped_expectation_without_a_reason_is_corrupt() {
        for bad in [
            &br#"{"expected":[{"name":"a.log","status":"skipped"}]}"#[..],
            br#"{"expected":[{"name":"a.log","status":"skipped","reason":""}]}"#,
            br#"{"expected":[{"name":"a.log","status":"skipped","reason":"  "}]}"#,
            br#"{"expected":[{"name":"a.log","status":"skipped","reason":5}]}"#,
        ] {
            assert!(
                matches!(
                    Manifest::from_json(bad).unwrap_err().kind(),
                    ErrorKind::Corrupt { .. }
                ),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        assert!(Manifest::from_json(
            br#"{"expected":[{"name":"a.log","status":"skipped","reason":"too large"}]}"#
        )
        .is_ok());
    }

    #[test]
    fn an_expectation_covers_its_name_or_a_folder() {
        assert!(ExpectedMember::present("a/b.log").covers("a/b.log"));
        assert!(!ExpectedMember::present("a/b.log").covers("a/b.log.gz"));
        assert!(ExpectedMember::present("images/").covers("images/camera_1/layer_00001/pre.png"));
        assert!(!ExpectedMember::present("images/").covers("imagesx/a"));
    }

    #[test]
    fn unknown_keys_are_ignored_and_a_missing_version_is_the_first() {
        let m = Manifest::from_json(br#"{"primary":"b.h5","something_new":{"a":1}}"#).unwrap();
        assert_eq!(m.container_version, 1);
        assert_eq!(m.primary.as_deref(), Some("b.h5"));
    }

    #[test]
    fn a_manifest_with_a_key_of_the_wrong_type_is_corrupt() {
        for bad in [
            &br#"[1]"#[..],
            br#"{"primary": 3}"#,
            br#"{"lbl_container_version": 0}"#,
            br#"{"attachments": "x"}"#,
            br#"{"attachments": [1]}"#,
            br#"{"final": "yes"}"#,
            br#"{"expected": {"name": "a"}}"#,
            br#"{"expected": [{"name": "a", "status": "maybe"}]}"#,
            b"not json",
        ] {
            let error = Manifest::from_json(bad).unwrap_err();
            assert!(
                matches!(error.kind(), ErrorKind::Corrupt { .. }),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
