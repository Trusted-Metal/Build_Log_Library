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

#![cfg(feature = "processing")]

use build_log::{processing, ColumnData, NativeIndex, SelectedColumn, Shared};

#[test]
fn facade_processing_feature_exposes_smoothing_on_cdm_columns() {
    let input = SelectedColumn::new(
        ColumnData::F64(Shared::new(vec![2.0, 4.0, 6.0])),
        NativeIndex::Strided { step: 1, len: 3 },
    );
    let result = processing::smooth_column(&input, &processing::SmoothingParams::default())
        .expect("facade exposes smoothing");
    assert_eq!(result.len(), 3);
    assert_eq!(result.native_index, input.native_index);
}
