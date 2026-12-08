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

//! The power code holds no vendor name (IP-30 decisions D30-1 and D30-5; an exit criterion of the plan).
//!
//! The library applies a conversion that the consuming application gives. The rules that name a machine, and the numbers they use when a file is silent, belong to the application: Vision
//! owns them, as any other application that wants defaults owns its own. This test reads the source of the power modules and fails on the name of a machine's maker.
//!
//! **Only the power modules are searched.** A comment of the timing offsets names a galvo protocol's vendor to describe a sign convention; that is not a power default.

use std::path::Path;

/// The power modules of the processing crate, by their path below it. A module that is not built yet is skipped; the first one must be there.
const POWER_MODULES: &[&str] = &["src/power_conversion.rs", "src/power_access.rs"];

/// The names of the makers whose machines Vision has rules for.
const VENDOR_NAMES: &[&str] = &["aconity", "trumpf"];

#[test]
fn the_power_modules_name_no_machine_maker() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut read = 0;
    for relative in POWER_MODULES {
        let path = root.join(relative);
        let Ok(text) = std::fs::read_to_string(&path) else {
            assert_ne!(
                *relative,
                POWER_MODULES[0],
                "the first power module is missing: {}",
                path.display()
            );
            continue;
        };
        read += 1;
        let lower = text.to_lowercase();
        for name in VENDOR_NAMES {
            if let Some(at) = lower.find(name) {
                let line = lower[..at].matches('\n').count() + 1;
                panic!(
                    "{relative}:{line} names {name}: the library holds no machine default (D30-5)"
                );
            }
        }
    }
    assert!(read >= 1, "no power module was read");
}
