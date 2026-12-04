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

//! The licence is part of the library (the licence of IP-29 decision D29-25, taken over by the library on 2026-12-01): every Rust file of the library's crates starts with the licence
//! header, and `LICENSE` is at the root of the repository. It is the licence that the corrector's release carries.
//!
//! * `every_rust_file_of_the_library_has_the_licence_header` fails and names each file below `rust/` that does not start with the header. **A new file needs it:** copy `HEADER` below, or
//!   the top of any other file.
//! * `the_licence_file_is_there_and_is_the_consortium_licence` fails if `LICENSE` is missing or is not the Consortium Shared-Source licence.
//! * `the_check_names_a_file_without_the_header_and_accepts_every_platforms_line_endings` is the companion of the first: it runs the check on a folder made to break it (the pattern of the
//!   other guards, `docs/test-conventions.md`).
//!
//! The check is `files_without_header`, a function over a folder. **What it covers:** the Rust files below `rust/`, which is where every crate of the library lives. The vendored corrector
//! (`vendor/`) is not checked here: its files come with the header from the corrector's release, and `vendored_corrector.rs` holds them to their hashes. A Rust file outside `rust/` would
//! not be checked; there is none.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use build_log_testkit::repo_root;

/// The header exactly as it starts every file: ten comment lines and a blank line.
const HEADER: &str = concat!(
    "// Copyright (c) 2026 Trusted Metal. All Rights Reserved.\n",
    "//\n",
    "// This source code is licensed under a proprietary Consortium Shared-Source License.\n",
    "//\n",
    "// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly\n",
    "// limited to active corporate members of America Makes in good standing.\n",
    "// Redistribution to the general public or non-members is strictly prohibited.\n",
    "// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.\n",
    "//\n",
    "// See the accompanying LICENSE file for the full terms of this agreement.\n",
    "\n",
);

fn rust_files_below(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("a folder of the library") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            rust_files_below(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// The text of a file with the line endings of every platform made one, and without a byte-order mark.
fn text_of(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .replace("\r\n", "\n")
}

/// How many Rust files lie below `<root>/rust`, and which of them (as `rust/...`, sorted) do not start with the header.
fn files_without_header(root: &Path) -> (usize, Vec<String>) {
    let mut files = Vec::new();
    rust_files_below(&root.join("rust"), &mut files);
    let mut without: Vec<String> = files
        .iter()
        .filter(|f| !text_of(f).starts_with(HEADER))
        .map(|f| {
            f.strip_prefix(root)
                .unwrap_or(f)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    without.sort();
    (files.len(), without)
}

#[test]
fn every_rust_file_of_the_library_has_the_licence_header() {
    let (checked, without) = files_without_header(&repo_root());
    assert!(checked > 100, "only {checked} Rust files were found below rust/: the check is not looking where the crates are");
    assert!(
        without.is_empty(),
        "these files do not start with the licence header (copy it from `HEADER` in rust/testkit/tests/licence_header.rs, or from the top of any other file):\n{}",
        without.join("\n")
    );
}

#[test]
fn the_licence_file_is_there_and_is_the_consortium_licence() {
    let licence = text_of(&repo_root().join("LICENSE"));
    assert!(
        licence.starts_with("CONSORTIUM SHARED-SOURCE AND DERIVATIVE WORKS LICENSE AGREEMENT"),
        "LICENSE does not start with the title of the licence"
    );
    assert!(
        licence.contains("America Makes"),
        "LICENSE does not name the consortium"
    );
}

// ----------------------------------------------------------------------------------------------------------------------------------- the check, made to fail

fn scratch() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "build-log-licence-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a scratch folder");
    dir
}

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("a parent folder")).expect("a folder");
    fs::write(path, content).expect("a file");
}

#[test]
fn the_check_names_a_file_without_the_header_and_accepts_every_platforms_line_endings() {
    let root = scratch();
    // accepted: the header as stored (LF), with Windows line endings, and after a byte-order mark
    write(
        &root,
        "rust/a/src/lib.rs",
        &format!("{HEADER}pub fn a() {{}}\n"),
    );
    write(
        &root,
        "rust/a/src/windows.rs",
        &format!("{}pub fn a() {{}}\r\n", HEADER.replace('\n', "\r\n")),
    );
    write(
        &root,
        "rust/a/src/bom.rs",
        &format!("\u{feff}{HEADER}pub fn a() {{}}\n"),
    );
    // caught: no header, another holder, and the header that is not the first thing in the file
    write(&root, "rust/b/tests/bare.rs", "pub fn b() {}\n");
    write(
        &root,
        "rust/b/tests/other_holder.rs",
        &HEADER.replace("Trusted Metal", "Tailored Alloys"),
    );
    write(
        &root,
        "rust/b/tests/late.rs",
        &format!("\n{HEADER}pub fn b() {{}}\n"),
    );
    // not a Rust file, and a Rust file outside rust/: neither is looked at
    write(&root, "rust/b/README.md", "no header here\n");
    write(&root, "elsewhere/tool.rs", "pub fn c() {}\n");

    let (checked, without) = files_without_header(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        checked, 6,
        "the six Rust files below rust/ are checked and nothing else"
    );
    assert_eq!(
        without,
        [
            "rust/b/tests/bare.rs",
            "rust/b/tests/late.rs",
            "rust/b/tests/other_holder.rs"
        ]
    );
}
