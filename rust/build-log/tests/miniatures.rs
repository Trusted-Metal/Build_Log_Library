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

//! The library's miniatures, for a consumer's own tests (IP-26 phase 26L).
//!
//! * Every named miniature is a file in the folder that `testing::miniature_dir` finds, and the names are the testkit's (the library's own tests use the testkit, so the two lists
//!   cannot drift apart without this test failing).
//! * A consumer can open every miniature but V18's first form through the facade, by the path that `testing::miniature_path` gives.

use build_log::testing::{miniature, miniature_dir, miniature_path};

#[test]
fn every_named_miniature_is_in_the_folder() {
    assert!(
        miniature_dir().is_dir(),
        "{} is not a folder",
        miniature_dir().display()
    );
    for name in miniature::ALL {
        let path = miniature_path(name);
        assert!(path.is_file(), "{} is not a file", path.display());
    }
}

#[test]
fn the_names_are_the_testkits_and_all_lists_them_once() {
    use build_log_testkit::miniature as kit;
    let mut ours = miniature::ALL.to_vec();
    let mut theirs = vec![
        kit::V16,
        kit::V17_MARCH,
        kit::V17_MOCK,
        kit::V17_OCT15,
        kit::V17_TRIGGERED_2026_10_19,
        kit::V17_2026_08_18_IMAGES,
        kit::V17_SPECIAL_LAYERS,
        kit::V18,
        kit::V18_FIRST_FORM,
    ];
    ours.sort_unstable();
    theirs.sort_unstable();
    assert_eq!(
        ours, theirs,
        "the facade's miniatures and the testkit's differ"
    );
    ours.dedup();
    assert_eq!(ours.len(), 9, "a name is listed twice");
    // the folder is the testkit's too
    assert_eq!(miniature_dir(), build_log_testkit::testdata_dir());
}

#[test]
fn a_consumer_opens_every_miniature_but_the_first_form_of_v18_by_its_path() {
    for name in miniature::ALL {
        if name == miniature::V18_FIRST_FORM {
            continue;
        }
        let opened = build_log::open(miniature_path(name))
            .unwrap_or_else(|error| panic!("{name} does not open: {error}"));
        assert!(
            opened.source().overview().is_ok(),
            "{name}: the overview is not read"
        );
    }
}
