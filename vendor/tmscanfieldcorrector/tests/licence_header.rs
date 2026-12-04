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

//! The licence is part of the crate (IP-29, pull request 7): every Rust file of `src/` and `tests/` starts with the licence header, and `LICENSE` is there.
//!
//! The release of this crate is a tree that holds `LICENSE`, `src/` and `tests/` and nothing of the repository around it, so the check is made on the crate's own files. It therefore also runs
//! on the snapshot that a consumer takes, and shows that the artifact carries its licence. A new file needs the header: copy `HEADER` below, or the top of any other file.

use std::fs;
use std::path::{Path, PathBuf};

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
    for entry in fs::read_dir(folder).expect("a folder of the crate") {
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
    text.strip_prefix('\u{feff}').unwrap_or(&text).replace("\r\n", "\n")
}

#[test]
fn every_rust_file_of_the_crate_has_the_licence_header() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for folder in ["src", "tests"] {
        rust_files_below(&root.join(folder), &mut files);
    }
    assert!(files.len() > 1, "no Rust files were found below {}", root.display());
    let without: Vec<String> = files
        .iter()
        .filter(|f| !text_of(f).starts_with(HEADER))
        .map(|f| f.strip_prefix(root).unwrap_or(f).display().to_string())
        .collect();
    assert!(
        without.is_empty(),
        "these files do not start with the licence header (copy it from `HEADER` in tests/licence_header.rs, or from the top of any other file):\n{}",
        without.join("\n")
    );
}

#[test]
fn the_licence_file_is_there_and_is_the_consortium_licence() {
    let licence = text_of(&Path::new(env!("CARGO_MANIFEST_DIR")).join("LICENSE"));
    assert!(licence.starts_with("CONSORTIUM SHARED-SOURCE AND DERIVATIVE WORKS LICENSE AGREEMENT"), "LICENSE does not start with the title of the licence");
    assert!(licence.contains("America Makes"), "LICENSE does not name the consortium");
}
