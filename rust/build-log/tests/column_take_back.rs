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

//! The buffer fix (IP-28 phase L4; decision D28-18): a column that a read has just made is the reader's own, so the position code **takes it back and converts it in place** instead of copying it
//! (`Shared::try_into_vec`, `ColumnData::into_f64_vec`), and what it does to the buffer it took can never reach what a later read gives.
//!
//! Through the real HDF5 source, on a V17 miniature: with every row, with a stride, and with the laser-on rows (a different path in the library: the last two cut the column and convert only the
//! kept rows). The model's own tests hold the rule for the buffer itself (a buffer that something else holds, or a part of one, is never taken); this file holds that the file's reads are the case
//! where it can be taken, and that taking it is safe with and without a cache that keeps the decoded columns.

use build_log::testing::{miniature, miniature_path};
use build_log::{
    open, Axis, ChannelKind, ColumnData, ColumnRequest, Precision, ReadContext, ReadSelection,
    StateRows,
};

fn selections() -> Vec<(&'static str, ReadSelection)> {
    vec![
        ("every row", ReadSelection::new()),
        ("stride 3", ReadSelection::new().with_stride(3)),
        (
            "laser-on rows",
            ReadSelection::new().with_rows(StateRows::OnOnly),
        ),
    ]
}

/// The commanded X of the first laser of the first layer of the March miniature, read at `f64` through `selection`.
fn read_commanded_x(selection: &ReadSelection, context: &ReadContext) -> ColumnData {
    let opened = open(miniature_path(miniature::V17_MARCH)).expect("the miniature opens");
    read_from(&opened, selection, context)
}

fn read_from(
    opened: &build_log::Opened,
    selection: &ReadSelection,
    context: &ReadContext,
) -> ColumnData {
    let source = opened.source();
    let layer = source.layers().expect("the layers")[0];
    let detail = source.layer_meta(layer).expect("the layer");
    let found = detail.lasers.first().expect("a laser");
    let channel = found
        .channels
        .iter()
        .find(|c| c.kind == ChannelKind::CommandedPosition { axis: Axis::X })
        .expect("a commanded X");
    let request = ColumnRequest::new(layer, Some(found.key.clone()), channel.key.clone())
        .with_precision(Precision::F64);
    source
        .read_selected(&request, selection, context)
        .expect("a miniature reads")
        .values
}

#[test]
fn a_position_read_through_the_file_gives_its_own_buffer_with_no_copy() {
    for (label, selection) in selections() {
        let values = read_commanded_x(&selection, &ReadContext::new());
        let seen = values.as_f64().expect("a column at f64");
        let (address, kept) = (seen.as_ptr(), seen.len());
        assert!(kept > 0, "{label}: the selection kept rows");
        let taken = values.into_f64_vec().expect("a column at f64");
        assert_eq!(taken.len(), kept, "{label}");
        assert_eq!(
            taken.as_ptr(),
            address,
            "{label}: the buffer is the read's own, not a copy"
        );
    }
}

#[test]
fn what_is_done_to_a_taken_buffer_never_reaches_a_later_read_even_with_a_cache() {
    let opened = open(miniature_path(miniature::V17_MARCH)).expect("the miniature opens");
    for budget in [0_u64, 1 << 30] {
        let context = ReadContext::new().with_cache_budget(budget);
        for (label, selection) in selections() {
            let first = read_from(&opened, &selection, &context);
            let reference: Vec<u64> = first
                .as_f64()
                .expect("a column at f64")
                .iter()
                .map(|v| v.to_bits())
                .collect();
            // the position code converts in place: here every value is overwritten
            let mut taken = first.into_f64_vec().expect("a column at f64");
            taken.iter_mut().for_each(|v| *v = f64::NAN);
            // and the next read, from the same open file and the same cache, is what the file says
            let again = read_from(&opened, &selection, &context);
            let again: Vec<u64> = again
                .as_f64()
                .expect("a column at f64")
                .iter()
                .map(|v| v.to_bits())
                .collect();
            assert_eq!(
                again, reference,
                "{label}, cache budget {budget}: a later read changed"
            );
        }
    }
}
