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

//! Checks an `.lbl` archive as a capture does before it deletes its local copy: opens it through the production registry, runs the done check, and prints the verdict, the archive's
//! part and the content's part.
//!
//! `cargo run -p build-log-io --example lbl_check -- [file.lbl]` (default: the library's V18 miniature, `testdata/v18_members.lbl`). The file is only read.

use std::path::PathBuf;

use build_log_io::dispatch::{open, production};
use build_log_testkit::{miniature, miniature_path};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() -> Res<()> {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(|| miniature_path(miniature::V18), PathBuf::from);
    let opened = open(production(), &path)?;
    let done = opened.check_done()?;
    println!("{}", path.display());
    println!(
        "  version {} ({}), {:?}, build {:?}",
        opened.key().as_str(),
        opened.adapter(),
        opened.container(),
        done.outcome
    );
    println!(
        "  done: {}  (file: {:?})",
        if done.is_done() { "yes" } else { "no" },
        done.file
    );
    match &done.archive {
        Some(a) => {
            println!(
                "  archive: final {:?}, {} members checked",
                a.final_state, a.members_checked
            );
            println!("    damaged: {:?}", a.damaged);
            println!("    missing: {:?}", a.missing);
            println!("    skipped: {:?}", a.skipped);
        }
        None => println!("  archive: none (a bare HDF5 file)"),
    }
    match &done.content {
        Some(c) => {
            println!(
                "  content: {} leaves, {} members, {}",
                c.leaves,
                c.members,
                if c.is_ok() { "ok" } else { "NOT OK" }
            );
            println!("    declared root: {:?}", c.declared_root);
            println!("    computed root: {}", c.computed_root);
            println!("    mismatches: {:?}", c.mismatches);
            println!("    outside the root: {:?}", c.outside_root);
        }
        None => println!("  content: not checked by this version"),
    }
    if !done.is_done() {
        std::process::exit(1);
    }
    Ok(())
}
