// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn contour_paths_preserve_open_lines_and_implied_quadratics() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ| ContourPoint::new(x, y, typ, false, None, None);
    let mut glyph = Glyph::new("paths");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line),
            point(100.0, 0.0, PointType::Line),
            point(100.0, 100.0, PointType::Line),
            point(0.0, 100.0, PointType::Line),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(150.0, 0.0, PointType::Move),
            point(250.0, 100.0, PointType::Line),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(300.0, 0.0, PointType::Line),
            point(350.0, 100.0, PointType::OffCurve),
            point(425.0, 125.0, PointType::OffCurve),
            point(475.0, 100.0, PointType::OffCurve),
            point(500.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(600.0, 0.0, PointType::OffCurve),
            point(700.0, 100.0, PointType::OffCurve),
            point(800.0, 0.0, PointType::OffCurve),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    font.default_layer_mut().insert_glyph(Glyph::new("empty"));
    let project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Paths.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();

    let canonical = runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(
        project.document_layer("paths", &layer_id).unwrap(),
    );
    let open_line = [
        kurbo::PathEl::MoveTo((150.0, 0.0).into()),
        kurbo::PathEl::LineTo((250.0, 100.0).into()),
        kurbo::PathEl::MoveTo((300.0, 0.0).into()),
    ];
    assert!(
        canonical
            .elements()
            .windows(open_line.len())
            .any(|path| path == open_line),
        "the next contour must start without closing the open line"
    );
    let curve_contours = runebender::analysis::curve::ordinary_cubics_from_layer(
        project.document_layer("paths", &layer_id).unwrap(),
    );
    assert_eq!(
        curve_contours.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![4, 1, 4, 3],
        "canonical curve analysis changed line, open, quadratic, or implied contours"
    );
    assert_eq!(curve_contours[0][0].p0, kurbo::Point::new(0.0, 0.0));
    assert_eq!(curve_contours[0][0].p3, kurbo::Point::new(100.0, 0.0));
    assert!(curve_contours[0][0].straight);
    assert_eq!(curve_contours[2][0].p0, kurbo::Point::new(300.0, 0.0));
    assert_eq!(curve_contours[2][3].p3, kurbo::Point::new(300.0, 0.0));
    assert!(!curve_contours[2][0].straight);
    assert_eq!(
        canonical
            .elements()
            .iter()
            .filter(|element| matches!(element, kurbo::PathEl::QuadTo(_, _)))
            .count(),
        6,
        "explicit and implied quadratic segments were not preserved"
    );
    assert!(
        runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(
            project.document_layer("empty", &layer_id).unwrap(),
        )
        .is_empty(),
        "empty canonical glyph produced a path"
    );

    let document_layer = project.document_layer("paths", &layer_id).unwrap();
    let canonical_segments =
        runebender::outline::segment_ops::ordinary_layer_segments(document_layer);
    let drawn_segments: Vec<_> = canonical.segments().collect();
    assert_eq!(
        canonical_segments
            .iter()
            .map(|segment| segment.seg)
            .collect::<Vec<_>>(),
        drawn_segments,
        "canonical hit-test segments diverged from the drawn path"
    );
    assert!(canonical_segments.iter().any(|segment| matches!(
        segment.end,
        runebender::outline::segment_ops::DocumentSegmentEndpoint::Implied { .. }
    )));
    let first_contour_ids: Vec<_> = document_layer
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    let (canonical_hit, canonical_t) =
        runebender::outline::segment_ops::nearest_ordinary_layer_segment_with_t(
            document_layer,
            kurbo::Point::new(50.0, -2.0),
            5.0,
        )
        .unwrap();
    assert!(matches!(canonical_hit.seg, kurbo::PathSeg::Line(_)));
    assert_eq!(canonical_hit.point_ids(), first_contour_ids[..2]);
    assert!((canonical_t - 0.5).abs() < 0.05);
    assert!(
        runebender::outline::segment_ops::ordinary_layer_segments(
            project.document_layer("empty", &layer_id).unwrap(),
        )
        .is_empty(),
        "empty canonical glyph produced hit-test segments"
    );
}

#[test]
fn canonical_hit_testing_matches_implied_quadratic_geometry_and_identities() {
    use runebender::outline::segment_ops::DocumentSegmentEndpoint;

    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ| ContourPoint::new(x, y, typ, false, None, None);
    let mut glyph = Glyph::new("quadratic-hits");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(0.0, 100.0, PointType::OffCurve),
            point(100.0, 100.0, PointType::OffCurve),
            point(100.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::OffCurve),
            point(300.0, 100.0, PointType::OffCurve),
            point(400.0, 0.0, PointType::OffCurve),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("QuadraticHits.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("quadratic-hits", &layer_id).unwrap();
    let contour_ids: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();

    let drawn = runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(layer);
    let hits = runebender::outline::segment_ops::ordinary_layer_segments(layer);
    assert_eq!(
        hits.iter().map(|hit| hit.seg).collect::<Vec<_>>(),
        drawn.segments().collect::<Vec<_>>(),
        "hit-test geometry must exactly match the drawn quadratic path"
    );
    assert_eq!(hits.len(), 5, "quadratic segments were omitted");

    let chain_join = DocumentSegmentEndpoint::Implied {
        first_control: contour_ids[0][1],
        second_control: contour_ids[0][2],
    };
    assert_eq!(hits[0].end, chain_join);
    assert_eq!(hits[1].start, chain_join);
    assert_eq!(hits[0].controls, [contour_ids[0][1]]);
    assert_eq!(hits[1].controls, [contour_ids[0][2]]);
    let (join_hit, _) = runebender::outline::segment_ops::nearest_ordinary_layer_segment_with_t(
        layer,
        kurbo::Point::new(50.0, 100.0),
        1.0,
    )
    .expect("the implied quadratic join must be hit-testable");
    assert!(join_hit.start == chain_join || join_hit.end == chain_join);

    let all_off_curve = &hits[2..];
    assert_eq!(all_off_curve.len(), 3);
    assert!(all_off_curve.iter().all(|hit| {
        matches!(hit.start, DocumentSegmentEndpoint::Implied { .. })
            && matches!(hit.end, DocumentSegmentEndpoint::Implied { .. })
    }));
    assert_eq!(all_off_curve[0].controls, [contour_ids[1][0]]);
    assert_eq!(
        all_off_curve[0].start,
        DocumentSegmentEndpoint::Implied {
            first_control: contour_ids[1][2],
            second_control: contour_ids[1][0],
        }
    );
    assert_eq!(
        all_off_curve[0].end,
        DocumentSegmentEndpoint::Implied {
            first_control: contour_ids[1][0],
            second_control: contour_ids[1][1],
        }
    );
}

#[test]
fn component_resolution_preserves_geometry_and_reports_broken_graphs() {
    let (_scratch, mut project) = fixture();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let source = project.encode_ufo_source(SourceId(0)).unwrap();
    let expected = codec_glyph_path(&source, source.get_glyph("C").unwrap());
    let resolved = runebender::outline::glyph_paths::ordinary_layer_to_bezpath(
        project.document_layer("C", &layer_id).unwrap(),
        |name| project.document_layer(name, &layer_id),
    )
    .unwrap();
    assert_eq!(resolved, expected, "canonical component outline changed");
    assert_eq!(
        project
            .document_layer_path(&GlyphLayerAddress {
                glyph: "C".into(),
                layer: layer_id.clone(),
            })
            .unwrap(),
        expected,
        "Project component-inclusive path query changed geometry"
    );
    let layer = project.document_layer("C", &layer_id).unwrap();
    let component_ids: Vec<_> = layer.components().map(|component| component.id()).collect();
    let resolved_components = runebender::outline::component_ops::resolved_document_components(
        layer,
        |name| project.document_layer(name, &layer_id),
        |name| {
            project
                .document_glyph(name)
                .map(|glyph| {
                    glyph
                        .layer_ids()
                        .filter(|layer| layer.source == layer_id.source)
                        .filter_map(|layer| glyph.layer(layer))
                        .collect()
                })
                .unwrap_or_default()
        },
    )
    .unwrap();
    assert_eq!(
        resolved_components
            .iter()
            .map(|component| component.id)
            .collect::<Vec<_>>(),
        component_ids,
        "top-level component identity was lost during resolution"
    );
    let mut component_path = kurbo::BezPath::new();
    for component in &resolved_components {
        component_path.extend(component.path.elements().iter().copied());
        assert!(
            !component.contours.is_empty(),
            "every fixture component should resolve for decomposition"
        );
    }
    assert_eq!(component_path, resolved);

    let proposal_layer = project
        .add_glyph_layer("C", &layer_id, "proposal.components")
        .expect("component user copies into a proposal layer");
    assert!(project.document_layer("B", &proposal_layer).is_none());
    assert_eq!(
        project
            .document_layer_path(&GlyphLayerAddress {
                glyph: "C".into(),
                layer: proposal_layer,
            })
            .unwrap(),
        expected,
        "proposal-layer components fall back to the same source's default layer"
    );

    let scratch = tempfile::tempdir().unwrap();
    let component = |name: &str| {
        Component::new(
            Name::new(name).unwrap(),
            norad::AffineTransform::default(),
            None,
        )
    };
    let mut missing = Glyph::new("missing-user");
    missing.components.push(component("absent"));
    let mut cycle_a = Glyph::new("cycle-a");
    cycle_a.components.push(component("cycle-b"));
    let mut cycle_b = Glyph::new("cycle-b");
    cycle_b.components.push(component("cycle-a"));
    let mut font = Font::new();
    for glyph in [missing, cycle_a, cycle_b] {
        font.default_layer_mut().insert_glyph(glyph);
    }
    let broken = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Broken.ufo"),
    ))
    .expect("valid source fixture");
    let broken_layer = broken.document_source(SourceId(0)).unwrap().default_layer();
    assert_eq!(
        runebender::outline::glyph_paths::ordinary_layer_to_bezpath(
            broken
                .document_layer("missing-user", &broken_layer)
                .unwrap(),
            |name| broken.document_layer(name, &broken_layer),
        ),
        Err(runebender::outline::glyph_paths::ComponentResolveError::Missing("absent".into()))
    );
    assert_eq!(
        runebender::outline::glyph_paths::ordinary_layer_to_bezpath(
            broken.document_layer("cycle-a", &broken_layer).unwrap(),
            |name| broken.document_layer(name, &broken_layer),
        ),
        Err(
            runebender::outline::glyph_paths::ComponentResolveError::Cycle(vec![
                "cycle-a".into(),
                "cycle-b".into(),
                "cycle-a".into(),
            ])
        )
    );
}

#[test]
fn layer_measurements_match_path_measurements() {
    let (_scratch, project, _fonts) = adversarial_fixture();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("A", &layer_id).unwrap();
    let glyph = project.encode_ufo_layer("A", &layer_id).unwrap();
    let paths: Vec<_> = layer
        .contours()
        .map(runebender::outline::path::Path::from_document_contour)
        .collect();

    let canonical = runebender::analysis::measure::ordinary_layer_measurements(layer);
    let path_measurements = runebender::analysis::measure::glyph_measurements(&paths);
    assert_eq!(canonical.len(), path_measurements.len());
    assert!(
        canonical
            .iter()
            .all(|measurement| path_measurements.contains(measurement))
    );
    assert_eq!(
        runebender::analysis::measure::ordinary_layer_side_bearings(layer),
        runebender::analysis::measure::side_bearings(&paths, glyph.width),
        "canonical side-bearing inputs changed results"
    );
}

#[test]
fn canonical_measurements_do_not_close_open_contours() {
    let scratch = tempfile::tempdir().unwrap();
    let contour = |first_type| {
        Contour::new(
            vec![
                ContourPoint::new(0.0, 0.0, first_type, false, None, None),
                ContourPoint::new(100.0, 0.0, PointType::Line, false, None, None),
                ContourPoint::new(100.0, 100.0, PointType::Line, false, None, None),
            ],
            None,
        )
    };
    let mut open = Glyph::new("open");
    open.contours.push(contour(PointType::Move));
    let mut closed = Glyph::new("closed");
    closed.contours.push(contour(PointType::Line));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(open);
    font.default_layer_mut().insert_glyph(closed);
    let project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Measure.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let segment_lengths = |name| {
        runebender::analysis::measure::ordinary_layer_measurements(
            project.document_layer(name, &layer_id).unwrap(),
        )
        .into_iter()
        .filter(|measurement| {
            measurement.kind == runebender::analysis::measure::MeasureKind::Segment
        })
        .map(|measurement| measurement.length)
        .collect::<Vec<_>>()
    };

    assert_eq!(segment_lengths("open"), [100, 100]);
    assert_eq!(segment_lengths("closed"), [100, 141, 100]);
}

#[test]
fn canonical_point_roles_keep_contour_closure_coherent() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ| ContourPoint::new(x, y, typ, false, None, None);
    let mut glyph = Glyph::new("closure");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(100.0, 0.0, PointType::Line),
            point(100.0, 100.0, PointType::Line),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::Line),
            point(300.0, 0.0, PointType::Line),
            point(300.0, 100.0, PointType::Line),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("ContourClosure.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("closure", &layer_id).unwrap();
    let contours: Vec<_> = layer.contours().collect();
    let open_first = contours[0].points().next().unwrap().id();
    let open_second = contours[0].points().nth(1).unwrap().id();
    let closed_first = contours[1].points().next().unwrap().id();

    project
        .edit_document_layer("closure", &layer_id, |draft| {
            assert!(draft.set_point_type(open_first, LayerPointType::Line)?);
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .document_layer("closure", &layer_id)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .is_closed(),
        "removing the initial move did not close the canonical contour"
    );

    project
        .edit_document_layer("closure", &layer_id, |draft| {
            assert!(draft.set_point_type(closed_first, LayerPointType::Move)?);
            Ok(())
        })
        .unwrap();
    assert!(
        !project
            .document_layer("closure", &layer_id)
            .unwrap()
            .contours()
            .nth(1)
            .unwrap()
            .is_closed(),
        "setting the initial move did not open the canonical contour"
    );
    let projected = project.encode_ufo_layer("closure", &layer_id).unwrap();
    assert_eq!(
        runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(
            project.document_layer("closure", &layer_id).unwrap(),
        ),
        codec_contours_path(&projected),
        "canonical and projected closure semantics diverged"
    );

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project.edit_document_layer("closure", &layer_id, |draft| {
            draft.set_point_type(open_second, LayerPointType::Move)?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NonInitialMove(
            open_second
        ))
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);

    assert_eq!(
        project
            .edit_document_layer("closure", &layer_id, |draft| {
                assert!(draft.set_point_type(open_first, LayerPointType::Move)?);
                assert!(draft.set_point_type(open_first, LayerPointType::Line)?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision },
        "change-then-restore closure edit unexpectedly committed"
    );
}
