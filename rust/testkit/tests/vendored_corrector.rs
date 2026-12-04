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

//! The vendored corrector is held to its record (IP-29 decision D29-22; IP-28 phase L1).
//!
//! `vendor/tmscanfieldcorrector/` is a verbatim copy of the apply-only tree of a corrector release. Nobody edits it: `vendor/refresh-corrector.sh` replaces it whole and writes the two files
//! beside it, `vendor/tmscanfieldcorrector.SHA256SUMS` (the SHA-256 of every file in the copy) and `vendor/tmscanfieldcorrector.vendored` (where it came from).
//!
//! * `the_vendored_corrector_matches_its_record` fails if a file of the copy is changed, missing or not listed; if the record disagrees with the crate's own version or is malformed; or if the
//!   library's dependency on it does not say `default-features = false` (the defaults would add the C interface, which holds all of the crate's `unsafe` code, and the ZIP loader); or if
//!   the copy holds the C interface at all (`src/ffi.rs`, `tests/ffi.rs`, an `ffi` feature, a `cdylib` crate type, a `[[test]]` table, a source line that names it), which a corrector
//!   release has left out since `0.1.0-rc.2` (corrector decision D29-32): a code scanner reads this copy, and the library never calls it.
//! * `the_vendored_copy_is_a_release` fails while the copy is **provisional**, that is, taken from a snapshot that is not a released tag yet. It is red on purpose: a provisional copy can be
//!   built on locally, and can never be merged, because the required check cannot pass.
//!
//! The checking is in `verify`, a function over a folder, so the tests below can run it on folders made to be wrong (the pattern of `testdata_checksums.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use build_log_testkit::repo_root;
use sha2::{Digest, Sha256};

const COPY: &str = "vendor/tmscanfieldcorrector";
const SUMS: &str = "vendor/tmscanfieldcorrector.SHA256SUMS";
const RECORD: &str = "vendor/tmscanfieldcorrector.vendored";
const DEPENDENT: &str = "rust/processing/Cargo.toml";

/// What to do about any difference: the copy is never edited.
const REMEDY: &str = "the vendored corrector is read-only: refresh it with vendor/refresh-corrector.sh (see vendor/README.md), never by hand";

fn sha256_hex_of(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// `<64 hex digits>, two spaces, <path with />` per line, as `sha256sum` writes it. A trailing CR is tolerated.
fn parse_sums(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut listed = BTreeMap::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let (hash, name) = line
            .split_once("  ")
            .ok_or_else(|| format!("line {}: expected `<sha256>  <path>`", index + 1))?;
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!(
                "line {}: {hash:?} is not a lower-case SHA-256",
                index + 1
            ));
        }
        if name.is_empty()
            || name.starts_with('/')
            || name.contains('\\')
            || name.split('/').any(|part| part.is_empty() || part == "..")
        {
            return Err(format!(
                "line {}: {name:?} is not a path inside the copy",
                index + 1
            ));
        }
        if listed.insert(name.to_string(), hash.to_string()).is_some() {
            return Err(format!("line {}: {name} is listed twice", index + 1));
        }
    }
    Ok(listed)
}

/// `key = "value"` per line; a line that starts with `#` is a comment.
fn parse_record(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut record = BTreeMap::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once(" = ")
            .ok_or_else(|| format!("line {}: expected `key = \"value\"`", index + 1))?;
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .ok_or_else(|| format!("line {}: the value of {key} is not in quotes", index + 1))?;
        if record.insert(key.to_string(), value.to_string()).is_some() {
            return Err(format!("line {}: {key} is given twice", index + 1));
        }
    }
    Ok(record)
}

/// The files below a folder as paths with `/`, and anything that is neither a file nor a folder (a symbolic link, say).
fn files_below(folder: &Path) -> std::io::Result<(BTreeSet<String>, Vec<String>)> {
    fn walk(
        base: &Path,
        folder: &Path,
        files: &mut BTreeSet<String>,
        odd: &mut Vec<String>,
    ) -> std::io::Result<()> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let path = entry.path();
            let name = path
                .strip_prefix(base)
                .expect("below the base")
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(base, &path, files, odd)?;
            } else if kind.is_file() {
                files.insert(name);
            } else {
                odd.push(name);
            }
        }
        Ok(())
    }
    let (mut files, mut odd) = (BTreeSet::new(), Vec::new());
    walk(folder, folder, &mut files, &mut odd)?;
    Ok((files, odd))
}

fn is_commit(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The first `version = "..."` of a manifest.
fn manifest_version(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim_end_matches('\r'))
        .find_map(|l| {
            l.strip_prefix("version = \"")
                .and_then(|v| v.strip_suffix('"'))
        })
        .map(str::to_string)
}

/// Whether a line of a manifest names the C interface (corrector decision D29-32): an `ffi` key, a `cdylib` crate type, or a `[[test]]` table. TOML allows blanks and tabs before a key
/// or a table header, around `=` and inside `[[ ]]`, and a key may be quoted (`"ffi"`) or dotted (`features.ffi`); each of them is read. A comment (it starts with `#`) names nothing.
fn manifest_line_names_c_interface(line: &str) -> bool {
    let line = line.trim();
    if line.starts_with('#') {
        return false;
    }
    if line.contains("cdylib") {
        return true;
    }
    if let Some(inner) = line.strip_prefix("[[") {
        if inner.split("]]").next().unwrap_or("").trim() == "test" {
            return true;
        }
    }
    if let Some((key, _)) = line.split_once('=') {
        let key = key.trim();
        let key = key
            .strip_prefix("features")
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix('.'))
            .unwrap_or(key)
            .trim_start();
        return key.trim_matches(|c| c == '"' || c == '\'').trim() == "ffi";
    }
    false
}

/// Whether a line of a Rust source names the C interface: `feature = "ffi"` (blanks around the `=` do not matter) or a `mod ffi`. A comment is read like any other line, as the corrector's
/// own check reads it.
fn source_line_names_c_interface(line: &str) -> bool {
    let squeezed: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    if squeezed.contains("feature=\"ffi\"") {
        return true;
    }
    let words: Vec<&str> = line
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect();
    words.windows(2).any(|pair| pair == ["mod", "ffi"])
}

/// What is wrong with the vendored copy under `root`, as lines that say what; empty when it is right.
fn verify(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let copy = root.join(COPY);

    // the copy against the sums
    match fs::read_to_string(root.join(SUMS))
        .map_err(|e| e.to_string())
        .and_then(|t| parse_sums(&t))
    {
        Err(e) => problems.push(format!("{SUMS}: {e}")),
        Ok(listed) => match files_below(&copy) {
            Err(e) => problems.push(format!("{COPY}: {e}")),
            Ok((actual, odd)) => {
                for name in odd {
                    problems.push(format!(
                        "{COPY}/{name} is not a regular file (a symbolic link?)"
                    ));
                }
                for (name, want) in &listed {
                    if !actual.contains(name) {
                        problems.push(format!("{COPY}/{name} is listed in {SUMS} and is missing"));
                    } else {
                        match sha256_hex(&copy.join(name)) {
                            Ok(got) if got == *want => {}
                            Ok(_) => problems.push(format!(
                                "{COPY}/{name} was changed: its SHA-256 is not the one in {SUMS}"
                            )),
                            Err(e) => problems.push(format!("{COPY}/{name}: {e}")),
                        }
                    }
                }
                for name in &actual {
                    if !listed.contains_key(name) {
                        problems.push(format!("{COPY}/{name} is not listed in {SUMS}"));
                    }
                }
                for needed in ["Cargo.toml", "src/lib.rs"] {
                    if !listed.contains_key(needed) {
                        problems.push(format!("{SUMS} does not list {needed}"));
                    }
                }
            }
        },
    }

    // the copy holds no C interface (corrector decision D29-32, from 0.1.0-rc.2): it holds all of the crate's `unsafe` code, the library never calls it, and a code scanner reads this copy
    for file in ["src/ffi.rs", "tests/ffi.rs"] {
        if copy.join(file).exists() {
            problems.push(format!(
                "{COPY}/{file} is the C interface, which a corrector release leaves out: this copy is not such a release"
            ));
        }
    }
    if let Ok(text) = fs::read_to_string(copy.join("Cargo.toml")) {
        for (index, line) in text.lines().enumerate() {
            if manifest_line_names_c_interface(line) {
                problems.push(format!(
                    "{COPY}/Cargo.toml line {} names the C interface: {}",
                    index + 1,
                    line.trim()
                ));
            }
        }
    }
    for folder in ["src", "tests"] {
        if let Ok((names, _)) = files_below(&copy.join(folder)) {
            for name in names.iter().filter(|n| n.ends_with(".rs")) {
                if let Ok(text) = fs::read_to_string(copy.join(folder).join(name)) {
                    for (index, line) in text.lines().enumerate() {
                        if source_line_names_c_interface(line) {
                            problems.push(format!(
                                "{COPY}/{folder}/{name} line {} names the C interface: {}",
                                index + 1,
                                line.trim()
                            ));
                        }
                    }
                }
            }
        }
    }

    // the record against the crate
    match fs::read_to_string(root.join(RECORD))
        .map_err(|e| e.to_string())
        .and_then(|t| parse_record(&t))
    {
        Err(e) => problems.push(format!("{RECORD}: {e}")),
        Ok(record) => {
            let get = |key: &str| record.get(key).map(String::as_str).unwrap_or("");
            if get("crate") != "tmscanfieldcorrector" {
                problems.push(format!(
                    "{RECORD}: crate is {:?}, not \"tmscanfieldcorrector\"",
                    get("crate")
                ));
            }
            let crate_version = fs::read_to_string(copy.join("Cargo.toml"))
                .ok()
                .and_then(|t| manifest_version(&t));
            match &crate_version {
                None => problems.push(format!("{COPY}/Cargo.toml has no version")),
                Some(v) if v != get("version") => problems.push(format!(
                    "{RECORD}: version is {:?} but the copy's Cargo.toml says {v:?}",
                    get("version")
                )),
                Some(_) => {}
            }
            match get("status") {
                "provisional" => {}
                "released" => {
                    let version = get("version");
                    if get("tag") != format!("corrector-v{version}") {
                        problems.push(format!("{RECORD}: a released copy's tag must be corrector-v{version}, not {:?}", get("tag")));
                    }
                    if get("source_tag") != format!("corrector-src-v{version}") {
                        problems.push(format!("{RECORD}: a released copy's source_tag must be corrector-src-v{version}, not {:?}", get("source_tag")));
                    }
                    for key in ["snapshot_commit", "tree", "source_commit"] {
                        if !is_commit(get(key)) {
                            problems.push(format!(
                                "{RECORD}: {key} is not a 40-digit hash: {:?}",
                                get(key)
                            ));
                        }
                    }
                }
                other => problems.push(format!(
                    "{RECORD}: status is {other:?}, not \"released\" or \"provisional\""
                )),
            }
        }
    }

    // the dependency on it
    match fs::read_to_string(root.join(DEPENDENT)) {
        Err(e) => problems.push(format!("{DEPENDENT}: {e}")),
        Ok(text) => match text
            .lines()
            .find(|l| l.trim_start().starts_with("tmscanfieldcorrector"))
        {
            None => problems.push(format!(
                "{DEPENDENT} has no dependency on tmscanfieldcorrector"
            )),
            Some(line) => {
                if !line.contains("path = \"../../vendor/tmscanfieldcorrector\"") {
                    problems.push(format!("{DEPENDENT}: the dependency on tmscanfieldcorrector is not the vendored copy: {line}"));
                }
                if !line.contains("default-features = false") {
                    problems.push(format!("{DEPENDENT}: the dependency on tmscanfieldcorrector must say `default-features = false` (the defaults add the C interface and the ZIP loader): {line}"));
                }
            }
        },
    }

    if !problems.is_empty() {
        problems.push(REMEDY.to_string());
    }
    problems
}

// ---------------------------------------------------------------- the real copy

#[test]
fn the_vendored_corrector_matches_its_record() {
    let problems = verify(&repo_root());
    assert!(
        problems.is_empty(),
        "the vendored corrector is not as its record says:\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_vendored_copy_is_a_release() {
    let text = fs::read_to_string(repo_root().join(RECORD)).expect("the record");
    let record = parse_record(&text).expect("a record");
    assert_eq!(
        record.get("status").map(String::as_str),
        Some("released"),
        "the vendored corrector is PROVISIONAL (taken from a snapshot that is not a released tag): refresh it from the released tag with `vendor/refresh-corrector.sh --tag corrector-v<version>` before this can merge"
    );
}

// ---------------------------------------------------------------- folders made to be wrong

fn scratch() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "build-log-vendored-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch folder");
    dir
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
    fs::write(path, text).expect("a file");
}

/// A small vendored copy that is right in every way, released.
fn good_fixture() -> PathBuf {
    let root = scratch();
    let manifest = "[package]\nname = \"tmscanfieldcorrector\"\nversion = \"0.1.0-rc.1\"\n";
    let lib = "pub fn f() {}\n";
    write(&root, &format!("{COPY}/Cargo.toml"), manifest);
    write(&root, &format!("{COPY}/src/lib.rs"), lib);
    write(
        &root,
        SUMS,
        &format!(
            "{}  Cargo.toml\n{}  src/lib.rs\n",
            sha256_hex_of(manifest.as_bytes()),
            sha256_hex_of(lib.as_bytes())
        ),
    );
    let hash = "0123456789abcdef0123456789abcdef01234567";
    write(
        &root,
        RECORD,
        &format!(
            "# a record\ncrate = \"tmscanfieldcorrector\"\nversion = \"0.1.0-rc.1\"\nstatus = \"released\"\nrepository = \"https://example.invalid/corrector\"\ntag = \"corrector-v0.1.0-rc.1\"\nsnapshot_commit = \"{hash}\"\ntree = \"{hash}\"\nsource_tag = \"corrector-src-v0.1.0-rc.1\"\nsource_commit = \"{hash}\"\n"
        ),
    );
    write(
        &root,
        DEPENDENT,
        "[dependencies]\ntmscanfieldcorrector = { path = \"../../vendor/tmscanfieldcorrector\", default-features = false }\n",
    );
    root
}

fn assert_caught(root: &Path, what: &str, expected: &str) {
    let problems = verify(root);
    assert!(
        problems.iter().any(|p| p.contains(expected)),
        "{what}: wanted a problem that says {expected:?}, got {problems:?}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_right_copy_has_no_problems() {
    let root = good_fixture();
    assert_eq!(verify(&root), Vec::<String>::new());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_changed_file_is_caught() {
    let root = good_fixture();
    write(
        &root,
        &format!("{COPY}/src/lib.rs"),
        "pub fn f() { /* edited */ }\n",
    );
    assert_caught(&root, "an edited file", "src/lib.rs was changed");
}

#[test]
fn a_missing_file_is_caught() {
    let root = good_fixture();
    fs::remove_file(root.join(COPY).join("src/lib.rs")).expect("remove");
    assert_caught(&root, "a missing file", "src/lib.rs is listed in");
}

#[test]
fn an_extra_file_is_caught() {
    let root = good_fixture();
    write(
        &root,
        &format!("{COPY}/src/extra.rs"),
        "// not from the corrector\n",
    );
    assert_caught(&root, "an extra file", "src/extra.rs is not listed");
}

#[test]
fn a_record_that_disagrees_with_the_crates_version_is_caught() {
    let root = good_fixture();
    let record = fs::read_to_string(root.join(RECORD))
        .expect("record")
        .replace("version = \"0.1.0-rc.1\"", "version = \"0.2.0\"");
    write(&root, RECORD, &record);
    assert_caught(&root, "a wrong version", "but the copy's Cargo.toml says");
}

#[test]
fn a_released_record_with_the_wrong_tag_is_caught() {
    let root = good_fixture();
    let record = fs::read_to_string(root.join(RECORD))
        .expect("record")
        .replace(
            "tag = \"corrector-v0.1.0-rc.1\"",
            "tag = \"corrector-v0.9.9\"",
        );
    write(&root, RECORD, &record);
    assert_caught(
        &root,
        "a wrong tag",
        "a released copy's tag must be corrector-v0.1.0-rc.1",
    );
}

#[test]
fn a_dependency_that_turns_the_defaults_on_is_caught() {
    let root = good_fixture();
    write(
        &root,
        DEPENDENT,
        "[dependencies]\ntmscanfieldcorrector = { path = \"../../vendor/tmscanfieldcorrector\" }\n",
    );
    assert_caught(&root, "defaults on", "must say `default-features = false`");
}

#[test]
fn a_dependency_on_something_else_than_the_vendored_copy_is_caught() {
    let root = good_fixture();
    write(&root, DEPENDENT, "[dependencies]\ntmscanfieldcorrector = { git = \"https://example.invalid/x\", default-features = false }\n");
    assert_caught(&root, "another source", "is not the vendored copy");
}

// ---------------------------------------------------------------- the C interface is not part of a release

#[test]
fn the_c_interface_is_recognised_in_every_form_a_manifest_can_write_it() {
    for line in [
        "ffi = []",
        "  ffi = []",
        "\tffi = []",
        "ffi=[]",
        "\"ffi\" = []",
        "'ffi' = []",
        "features.ffi = []",
        "features . ffi = []",
        "crate-type = [\"cdylib\", \"rlib\"]",
        "[[test]]",
        "  [[test]]",
        "[[ test ]]",
        "[[test]] # the tests of the C interface",
    ] {
        assert!(
            manifest_line_names_c_interface(line),
            "not recognised: {line:?}"
        );
    }
}

#[test]
fn a_manifest_line_that_does_not_name_the_c_interface_is_left_alone() {
    for line in [
        "# ffi = []",
        "  # features.ffi = []",
        "affine = []",
        "ffi_helper = []",
        "default = [\"zip\"]",
        "zip = [\"dep:zip\", \"dep:serde\"]",
        "[features]",
        "[[bench]]",
        "crate-type = [\"rlib\"]",
        "required-features = [\"zip\"]",
        "",
    ] {
        assert!(
            !manifest_line_names_c_interface(line),
            "wrongly recognised: {line:?}"
        );
    }
}

#[test]
fn the_c_interface_is_recognised_in_a_source_line() {
    for line in [
        "#[cfg(feature = \"ffi\")]",
        "#[cfg(feature=\"ffi\")]",
        "#[cfg(feature\t=\t\"ffi\")]",
        "#![cfg_attr(not(feature = \"ffi\"), forbid(unsafe_code))]",
        "pub mod ffi;",
        "mod ffi {",
        "pub(crate) mod\tffi;",
        "// mod ffi was here",
    ] {
        assert!(
            source_line_names_c_interface(line),
            "not recognised: {line:?}"
        );
    }
}

#[test]
fn a_source_line_that_does_not_name_the_c_interface_is_left_alone() {
    for line in [
        "pub mod ffi_helpers;",
        "mod affine;",
        "#[cfg(feature = \"zip\")]",
        "pub mod grid;",
        "let ffi_count = 3;",
        "fn f() {}",
        "",
    ] {
        assert!(
            !source_line_names_c_interface(line),
            "wrongly recognised: {line:?}"
        );
    }
}

#[test]
fn a_copy_that_holds_the_c_interface_files_is_caught() {
    let root = good_fixture();
    write(&root, &format!("{COPY}/src/ffi.rs"), "pub fn x() {}\n");
    assert_caught(&root, "src/ffi.rs", "src/ffi.rs is the C interface");
    let root = good_fixture();
    write(&root, &format!("{COPY}/tests/ffi.rs"), "fn x() {}\n");
    assert_caught(&root, "tests/ffi.rs", "tests/ffi.rs is the C interface");
}

#[test]
fn a_copy_whose_manifest_names_the_c_interface_is_caught() {
    let root = good_fixture();
    let manifest = fs::read_to_string(root.join(COPY).join("Cargo.toml")).expect("a manifest");
    write(
        &root,
        &format!("{COPY}/Cargo.toml"),
        &format!("{manifest}[features]\n  ffi = []\n"),
    );
    assert_caught(
        &root,
        "an indented ffi feature",
        "Cargo.toml line 5 names the C interface",
    );
}

#[test]
fn a_copy_with_a_source_that_names_the_c_interface_is_caught() {
    let root = good_fixture();
    write(
        &root,
        &format!("{COPY}/src/lib.rs"),
        "#[cfg(feature\t=\t\"ffi\")]\npub fn f() {}\n",
    );
    assert_caught(
        &root,
        "a tab around the = of feature = \"ffi\"",
        "src/lib.rs line 1 names the C interface",
    );
}
