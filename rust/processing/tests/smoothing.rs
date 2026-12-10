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

use build_log_model::{ColumnData, NativeIndex, SelectedColumn, Shared};
use build_log_processing::{
    smooth_column, speed_xy, velocity_column, KernelDirection, KernelShape, SmoothingParams,
};

fn column(values: Vec<f64>, native_index: NativeIndex) -> SelectedColumn {
    SelectedColumn::new(ColumnData::F64(Shared::new(values)), native_index)
}

#[test]
fn selected_columns_can_be_smoothed_differentiated_and_combined_without_new_models() {
    let indices = NativeIndex::Strided { step: 4, len: 200 };
    let x = column(
        (0..200).map(|i| 0.02 * (i * 4) as f64).collect(),
        indices.clone(),
    );
    let y = column(
        (0..200).map(|i| 0.04 * (i * 4) as f64).collect(),
        indices.clone(),
    );
    let params = SmoothingParams::new(
        KernelShape::Gaussian,
        KernelDirection::Bidirectional,
        5.0,
        1.0,
        20,
    );

    let smoothed_x = smooth_column(&x, &params).expect("F64 column smooths");
    let vx = velocity_column(&x, &params, 1e-5).expect("uniform column has velocity");
    let vy = velocity_column(&y, &params, 1e-5).expect("uniform column has velocity");
    let speed = speed_xy(&vx, &vy).expect("velocity indices align");

    assert_eq!(smoothed_x.native_index, indices);
    assert_eq!(smoothed_x.len(), x.len());
    assert_eq!(vx.native_index, vy.native_index);
    assert_eq!(speed.len(), x.len());
    assert!((vx.values.as_f64().unwrap()[50] - 2000.0).abs() < 1e-5);
    assert!((vy.values.as_f64().unwrap()[50] - 4000.0).abs() < 1e-5);
    assert!((speed.values.as_f64().unwrap()[50] - 2000.0_f64.hypot(4000.0)).abs() < 1e-5);
}
