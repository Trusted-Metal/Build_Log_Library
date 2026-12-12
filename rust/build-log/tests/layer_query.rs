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

//! The normalized layer (`build_log_processing::layer_query`, `docs/query-and-payload-plan.md` phase 2) on the miniatures: the same shape from every version, positions equal to the stages it
//! composes, rows and times that follow the query's selection, and a layer asked for again that is the one kept.

use std::sync::Arc;

mod vision_adapter;

use build_log::testing::{miniature, miniature_path};
use build_log::{
    open, Axis, BuildSource, ChannelKind, GridRole, LayerId, ReadContext, ReadSelection, StateRows,
    TimingOverride,
};
use build_log_processing::{
    correct_xy, resolve_timing, shift_series, timestamps, CorrectionAssumptions, CorrectionKind,
    CorrectionRequest, LaserArtifact, LayerQuery, NormalizedReader, PositionStream,
    PositionStreams, Profile, RecordedTiming, TimingFallbacks, ARTIFACT_VERSION,
};

/// The miniatures the library opens, with their first two layers.
fn each_layer(mut check: impl FnMut(&str, &dyn BuildSource, LayerId)) {
    for name in miniature::ALL
        .into_iter()
        .filter(|n| *n != miniature::V18_FIRST_FORM)
    {
        let opened = open(miniature_path(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let source = opened.source();
        for layer in source.layers().unwrap().into_iter().take(2) {
            check(name, source, layer);
        }
    }
}

#[test]
fn every_version_reads_as_one_shape_of_equal_columns_timed_from_the_layer_start() {
    let mut lasers = 0;
    each_layer(|name, source, layer| {
        let reader = NormalizedReader::new(source, Profile::vision());
        let artifact = reader
            .layer(layer, &LayerQuery::new(), &ReadContext::new())
            .unwrap_or_else(|e| panic!("{name} {layer:?}: {e}"));
        for l in &artifact.lasers {
            let at = format!("{name} {layer:?} laser {}", l.laser.number);
            lasers += 1;
            assert!(l.n > 0, "{at}");
            assert_eq!(l.rows.len(), l.n, "{at}: rows");
            assert_eq!(l.time_s.len(), l.n, "{at}: time");
            for xy in [&l.commanded, &l.actual].into_iter().flatten() {
                assert_eq!(
                    (xy.x_mm.len(), xy.y_mm.len()),
                    (l.n, l.n),
                    "{at}: positions"
                );
            }
            if let Some(p) = &l.power_w {
                assert_eq!(p.len(), l.n, "{at}: power");
            }
            // every row is kept, so row i is at i periods from the start
            let t = l.time_s.as_slice();
            assert_eq!(t[0], 0.0, "{at}");
            assert!(
                t.iter()
                    .enumerate()
                    .all(|(i, t)| *t == i as f64 * l.period_s),
                "{at}: time"
            );
            assert_eq!(l.provenance.artifact_version, ARTIFACT_VERSION);
            assert_eq!(l.provenance.profile, Profile::vision());
        }
    });
    assert!(lasers > 0, "the miniatures have lasers with rows");
}

/// The positions the stages give for one stream (corrected as the artifact says it was, shifted by the stream's offset), narrowed to `f32`.
fn composed(
    source: &dyn BuildSource,
    layer: LayerId,
    l: &LaserArtifact,
    stream: PositionStream,
) -> Option<(Vec<f32>, Vec<f32>)> {
    let parameters = source.laser_parameters(&l.laser).unwrap();
    let streams = PositionStreams::new(
        stream == PositionStream::Commanded,
        stream == PositionStream::Actual,
    );
    let kind = l.provenance.correction?;
    let mut assumptions = CorrectionAssumptions::new(kind).with_streams(streams);
    if kind == CorrectionKind::BitsGrid {
        let p = parameters.as_ref().unwrap();
        let has_forward = p.grids.iter().any(|g| g.role == Some(GridRole::Forward));
        let field = |q: &Option<build_log::Quantity>| q.as_ref().map_or(400.0, |q| q.value);
        let bits = p
            .galvo_x
            .actual_bit_resolution
            .and_then(|b| u32::try_from(b).ok())
            .filter(|b| (1..=32).contains(b))
            .unwrap_or(20);
        let values = if has_forward {
            build_log_processing::GridValueDomain::GuessLikeVision {
                field_size_x_mm: field(&p.scanner.field_size_x),
                field_size_y_mm: field(&p.scanner.field_size_y),
            }
        } else {
            build_log_processing::GridValueDomain::Bits
        };
        assumptions = assumptions.with_grid(build_log_processing::GridAssumptions::new(
            values,
            GridRole::Inverse,
            build_log_processing::GridAxes::FileAxis0IsX,
            build_log_processing::GridDomain::SymmetricBits { bits },
        ));
    }
    // Vision's defaults where the file is silent, from the adapter that holds Vision's rules for the vector tests
    let request = CorrectionRequest::new(layer, l.laser.clone(), assumptions).with_override(
        vision_adapter::vision_xy_override(
            &build_log::CorrectionOverride::new(),
            parameters.as_ref(),
        ),
    );
    let corrected = correct_xy(source, &request, None, &ReadContext::new())
        .unwrap()
        .ok()?;
    let xy = match stream {
        PositionStream::Commanded => corrected.commanded()?,
        PositionStream::Actual => corrected.actual()?,
    };
    let timing = resolve_timing(
        &RecordedTiming::from_parameters(parameters.as_ref()).with_native_period_s(l.period_s),
        &TimingOverride::new(),
        &TimingFallbacks {
            sample_period_s: 1e-5,
            absent_offset_s: 0.0,
            unparsed_offset_s: 0.0,
            unknown_unit: build_log_processing::UnknownUnitAs::Steps,
            unrecognised_protocol: build_log_processing::CardConvention::OppositeToShifter,
        },
    );
    let times = timestamps(&l.rows, 0.0, l.period_s);
    let kind = |axis| match stream {
        PositionStream::Commanded => ChannelKind::CommandedPosition { axis },
        PositionStream::Actual => ChannelKind::ActualPosition { axis },
    };
    let shifted = |axis, v: &[f64]| -> Vec<f32> {
        let v = &v[..l.n];
        let out = shift_series(&timing, &kind(axis), &times, v)
            .map_or_else(|_| v.to_vec(), |s| s.into_values());
        out.into_iter().map(|x| x as f32).collect()
    };
    Some((shifted(Axis::X, xy.x_mm()), shifted(Axis::Y, xy.y_mm())))
}

#[test]
fn positions_are_the_stages_corrected_and_shifted_then_narrowed_to_f32() {
    let mut streams = 0;
    each_layer(|name, source, layer| {
        let reader = NormalizedReader::new(source, Profile::vision());
        let artifact = reader
            .layer(layer, &LayerQuery::new(), &ReadContext::new())
            .unwrap();
        for l in &artifact.lasers {
            for (stream, got) in [
                (PositionStream::Commanded, &l.commanded),
                (PositionStream::Actual, &l.actual),
            ] {
                let Some(got) = got else { continue };
                let (x, y) = composed(source, layer, l, stream)
                    .unwrap_or_else(|| panic!("{name}: the stages give {stream:?}"));
                let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
                assert_eq!(
                    bits(got.x_mm.as_slice()),
                    bits(&x),
                    "{name} {layer:?} laser {} {stream:?} X",
                    l.laser.number
                );
                assert_eq!(
                    bits(got.y_mm.as_slice()),
                    bits(&y),
                    "{name} {layer:?} laser {} {stream:?} Y",
                    l.laser.number
                );
                streams += 1;
            }
        }
    });
    assert!(streams > 0);
}

#[test]
fn a_state_filter_keeps_its_rows_and_times_each_by_its_native_index() {
    let opened = open(miniature_path(miniature::V17_MARCH)).unwrap();
    let source = opened.source();
    let layer = source.layers().unwrap()[0];
    let reader = NormalizedReader::new(source, Profile::vision());
    let all = reader
        .layer(layer, &LayerQuery::new(), &ReadContext::new())
        .unwrap();
    let on = reader
        .layer(
            layer,
            &LayerQuery::new().with_selection(ReadSelection::new().with_rows(StateRows::OnOnly)),
            &ReadContext::new(),
        )
        .unwrap();
    let mut checked = 0;
    for (a, o) in all.lasers.iter().zip(&on.lasers) {
        let state = a.state.as_ref().unwrap();
        let rows: Vec<u64> = o.rows.iter().collect();
        let want: Vec<u64> = (0..a.n as u64)
            .filter(|i| state.as_slice()[*i as usize] != 0)
            .collect();
        assert_eq!(rows, want, "laser {}", a.laser.number);
        assert!(o.state.as_ref().unwrap().as_slice().iter().all(|s| *s != 0));
        assert!(o
            .time_s
            .as_slice()
            .iter()
            .zip(&rows)
            .all(|(t, r)| *t == *r as f64 * o.period_s));
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn a_layer_asked_for_again_is_the_one_kept_within_the_budget() {
    let opened = open(miniature_path(miniature::V18)).unwrap();
    let source = opened.source();
    let layer = source.layers().unwrap()[0];
    let query = LayerQuery::new();
    let kept = NormalizedReader::new(source, Profile::vision()).with_budget(64 << 20);
    let first = kept.layer(layer, &query, &ReadContext::new()).unwrap();
    assert!(Arc::ptr_eq(
        &first,
        &kept.layer(layer, &query, &ReadContext::new()).unwrap()
    ));
    // another query is another layer
    let commanded = query
        .clone()
        .with_streams(PositionStreams::new(true, false));
    assert!(!Arc::ptr_eq(
        &first,
        &kept.layer(layer, &commanded, &ReadContext::new()).unwrap()
    ));
    // with no budget nothing is kept, and the layer made again is equal
    let unkept = NormalizedReader::new(source, Profile::vision());
    let again = unkept.layer(layer, &query, &ReadContext::new()).unwrap();
    assert!(!Arc::ptr_eq(
        &again,
        &unkept.layer(layer, &query, &ReadContext::new()).unwrap()
    ));
    assert_eq!(*again, *first);
}

#[test]
fn a_reader_that_owns_its_source_reads_as_one_that_borrows_it() {
    let path = miniature_path(miniature::V17_MARCH);
    let opened = open(&path).unwrap();
    let layer = opened.source().layers().unwrap()[0];
    let borrowed = NormalizedReader::new(opened.source(), Profile::vision())
        .layer(layer, &LayerQuery::new(), &ReadContext::new())
        .unwrap();
    let owning = NormalizedReader::owning(
        Arc::from(open(&path).unwrap().into_source()),
        Profile::vision(),
    );
    assert_eq!(
        *owning
            .layer(layer, &LayerQuery::new(), &ReadContext::new())
            .unwrap(),
        *borrowed
    );
}

#[test]
fn hdf5_versions_say_their_reads_do_not_overlap_and_v18_says_they_do() {
    for (name, parallel) in [
        (miniature::V16, false),
        (miniature::V17_MARCH, false),
        (miniature::V18, true),
    ] {
        let opened = open(miniature_path(name)).unwrap();
        assert_eq!(opened.source().reads_in_parallel(), parallel, "{name}");
    }
}

#[test]
fn a_file_with_no_forward_grid_says_its_grid_was_taken_as_bits() {
    each_layer(|name, source, layer| {
        let reader = NormalizedReader::new(source, Profile::vision());
        for l in &reader
            .layer(layer, &LayerQuery::new(), &ReadContext::new())
            .unwrap()
            .lasers
        {
            let p = source
                .laser_parameters(&l.laser)
                .unwrap()
                .unwrap_or_default();
            let has = |role| p.grids.iter().any(|g| g.role == Some(role));
            let said = l
                .provenance
                .notes
                .iter()
                .any(|n| n.contains("taken as bits-domain"));
            assert_eq!(
                said,
                has(GridRole::Inverse) && !has(GridRole::Forward),
                "{name} laser {}",
                l.laser.number
            );
        }
    });
}
