// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_line_segments_convert_with_stable_endpoint_identity() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let points: Vec<_> = project
        .document_layer("A", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    let [first, second] = [points[0], points[1]];
    let before = project.document_layer("A", &layer_id).unwrap();
    let first_position = before
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap()
        .position();
    let second_position = before
        .contours()
        .next()
        .unwrap()
        .points()
        .nth(1)
        .unwrap()
        .position();

    let mut new_controls = None;
    let outcome = project
        .edit_document_layer("A", &layer_id, |draft| {
            new_controls = Some(draft.convert_line_to_curve(first, second)?);
            Ok(())
        })
        .unwrap();
    let DocumentEditOutcome::Changed { .. } = outcome else {
        panic!("line conversion reported no canonical change");
    };
    let converted_ids: Vec<_> = project
        .document_layer("A", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    assert_eq!(converted_ids[0], first);
    assert_eq!(converted_ids[3], second);
    assert_eq!(new_controls.unwrap(), [converted_ids[1], converted_ids[2]]);
    let converted = project.document_layer("A", &layer_id).unwrap();
    let converted_points: Vec<_> = converted
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.position())
        .collect();
    let snap = |point: kurbo::Point| {
        kurbo::Point::new(
            runebender::outline::point_ops::snap_to_spacing(
                point.x,
                runebender::outline::point_ops::DEFAULT_GRID_SPACING,
            ),
            runebender::outline::point_ops::snap_to_spacing(
                point.y,
                runebender::outline::point_ops::DEFAULT_GRID_SPACING,
            ),
        )
    };
    assert_eq!(
        converted_points[1],
        snap(first_position.lerp(second_position, 1.0 / 3.0))
    );
    assert_eq!(
        converted_points[2],
        snap(first_position.lerp(second_position, 2.0 / 3.0))
    );

    project
        .edit_document_layer("A", &layer_id, |draft| {
            draft.convert_line_to_curve(second, first)?;
            Ok(())
        })
        .unwrap();
    let final_ids: Vec<_> = project
        .document_layer("A", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    assert_eq!(final_ids[0], first);
    assert_eq!(final_ids[3], second);
    assert_eq!(&final_ids[1..3], &converted_ids[1..3]);

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    let missing = project
        .document_layer("B", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap()
        .id();
    assert_eq!(
        project
            .edit_document_layer("A", &layer_id, |draft| {
                assert_eq!(
                    draft.convert_line_to_curve(first, second),
                    Err(runebender::font::DocumentEditError::NotLineSegment(
                        first, second
                    ))
                );
                assert_eq!(
                    draft.convert_line_to_curve(first, missing),
                    Err(runebender::font::DocumentEditError::MissingPoint(missing))
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision },
        "caught segment-conversion errors changed the canonical document"
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_line_conversion_sets_quadratic_endpoints_to_cubic() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, name: Option<&str>| {
        ContourPoint::new(
            x,
            y,
            typ,
            false,
            name.map(|name| Name::new(name).unwrap()),
            None,
        )
    };
    let mut glyph = Glyph::new("line-kinds");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, None),
            point(90.0, 0.0, PointType::QCurve, Some("open endpoint")),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::QCurve, Some("closing endpoint")),
            point(290.0, 0.0, PointType::Line, None),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("LineKinds.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let ids: Vec<Vec<_>> = project
        .document_layer("line-kinds", &layer_id)
        .unwrap()
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();

    project
        .edit_document_layer("line-kinds", &layer_id, |draft| {
            draft.convert_line_to_curve(ids[0][0], ids[0][1])?;
            draft.convert_line_to_curve(ids[1][1], ids[1][0])?;
            Ok(())
        })
        .unwrap();

    let layer = project.document_layer("line-kinds", &layer_id).unwrap();
    let contours: Vec<_> = layer.contours().collect();
    let open_points: Vec<_> = contours[0].points().collect();
    assert_eq!(open_points[0].id(), ids[0][0]);
    assert_eq!(open_points[3].id(), ids[0][1]);
    assert_eq!(open_points[3].point_type(), LayerPointType::Curve);
    assert_eq!(open_points[3].name(), Some("open endpoint"));
    let open_segments: Vec<_> =
        runebender::outline::glyph_paths::ordinary_contour_to_bezpath(contours[0])
            .segments()
            .collect();
    assert_eq!(open_segments.len(), 1);
    assert!(matches!(open_segments[0], kurbo::PathSeg::Cubic(_)));

    let closing_points: Vec<_> = contours[1].points().collect();
    assert_eq!(closing_points[0].id(), ids[1][0]);
    assert_eq!(closing_points[1].id(), ids[1][1]);
    assert_eq!(closing_points[0].point_type(), LayerPointType::Curve);
    assert_eq!(closing_points[0].name(), Some("closing endpoint"));
    let closing_segments: Vec<_> =
        runebender::outline::glyph_paths::ordinary_contour_to_bezpath(contours[1])
            .segments()
            .collect();
    assert_eq!(closing_segments.len(), 2);
    assert!(matches!(closing_segments[0], kurbo::PathSeg::Line(_)));
    assert!(matches!(closing_segments[1], kurbo::PathSeg::Cubic(_)));
}

#[test]
fn canonical_segment_insertion_preserves_existing_control_identities() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: Option<&str>| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            false,
            label.map(|label| Name::new(label).unwrap()),
            label.map(|label| norad::Identifier::new(label).unwrap()),
        );
        if let Some(label) = label {
            point.replace_lib(object_lib(label));
        }
        point
    };
    let mut glyph = Glyph::new("insert-segments");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, None),
            point(120.0, 0.0, PointType::Line, None),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 100.0, PointType::Move, None),
            point(60.0, 220.0, PointType::OffCurve, Some("quadratic control")),
            point(120.0, 100.0, PointType::QCurve, None),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::Move, None),
            point(240.0, 120.0, PointType::OffCurve, Some("cubic first")),
            point(320.0, 120.0, PointType::OffCurve, Some("cubic second")),
            point(360.0, 0.0, PointType::Curve, None),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(500.0, 0.0, PointType::Curve, Some("closing endpoint")),
            point(620.0, 0.0, PointType::Line, None),
            point(620.0, 120.0, PointType::OffCurve, Some("closing first")),
            point(500.0, 120.0, PointType::OffCurve, Some("closing second")),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(-f64::MAX, 300.0, PointType::Move, None),
            point(f64::MAX, 400.0, PointType::Line, None),
        ],
        None,
    ));
    let original = glyph.clone();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("InsertSegments.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let ids: Vec<Vec<_>> = project
        .document_layer("insert-segments", &layer_id)
        .unwrap()
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();

    let mut inserted = Vec::new();
    project
        .edit_document_layer("insert-segments", &layer_id, |draft| {
            inserted.push(draft.insert_point_on_segment(ids[0][0], ids[0][1], 0.5)?);
            inserted.push(draft.insert_point_on_segment(ids[1][0], ids[1][2], 0.5)?);
            inserted.push(draft.insert_point_on_segment(ids[2][0], ids[2][3], 0.5)?);
            inserted.push(draft.insert_point_on_segment(ids[3][1], ids[3][0], 0.5)?);
            Ok(())
        })
        .unwrap();

    let projected = project
        .encode_ufo_layer("insert-segments", &layer_id)
        .unwrap();
    assert_eq!(projected.contours.len(), 5);
    assert_eq!(
        projected
            .contours
            .iter()
            .take(4)
            .map(|contour| contour.points.len())
            .collect::<Vec<_>>(),
        [3, 5, 7, 7]
    );
    for (contour, before, after) in [
        (1, 1, 1),
        (2, 1, 1),
        (2, 2, 5),
        (3, 0, 0),
        (3, 2, 2),
        (3, 3, 6),
    ] {
        let source = &original.contours[contour].points[before];
        let split = &projected.contours[contour].points[after];
        assert_eq!(split.name, source.name);
        assert_eq!(split.identifier(), source.identifier());
        assert_eq!(split.lib(), source.lib());
    }

    let layer = project
        .document_layer("insert-segments", &layer_id)
        .unwrap();
    let points: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().collect())
        .collect();
    assert_eq!(points[1][1].id(), ids[1][1]);
    assert_eq!(points[1][1].name(), Some("quadratic control"));
    assert_eq!(points[2][1].id(), ids[2][1]);
    assert_eq!(points[2][5].id(), ids[2][2]);
    assert_eq!(points[2][1].name(), Some("cubic first"));
    assert_eq!(points[2][5].name(), Some("cubic second"));
    assert_eq!(points[3][0].id(), ids[3][0]);
    assert_eq!(points[3][2].id(), ids[3][2]);
    assert_eq!(points[3][6].id(), ids[3][3]);
    assert_eq!(points[3][0].name(), Some("closing endpoint"));
    assert_eq!(points[3][2].name(), Some("closing first"));
    assert_eq!(points[3][6].name(), Some("closing second"));
    for inserted in inserted {
        let point = points
            .iter()
            .flatten()
            .find(|point| point.id() == inserted)
            .unwrap();
        assert!(point.name().is_none());
    }
    let live_ids: Vec<_> = points.iter().flatten().map(|point| point.id()).collect();
    assert_eq!(
        live_ids.len(),
        live_ids.iter().collect::<HashSet<_>>().len(),
        "segment insertion duplicated a stable point identity"
    );

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project.edit_document_layer("insert-segments", &layer_id, |draft| {
            draft.insert_point_on_segment(ids[0][0], ids[1][0], 0.5)?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NotDirectSegment(
            ids[0][0], ids[1][0]
        ))
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);

    assert_eq!(
        project
            .edit_document_layer("insert-segments", &layer_id, |draft| {
                assert_eq!(
                    draft.insert_point_on_segment(ids[4][0], ids[4][1], 0.5),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision },
        "caught subdivision overflow committed a partial topology edit"
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_implied_quadratic_insertion_materializes_stable_endpoints() {
    use kurbo::ParamCurve;
    use runebender::font::DocumentSegmentEndpoint;

    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: Option<&str>| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            false,
            label.map(|label| Name::new(label).unwrap()),
            label.map(|label| norad::Identifier::new(label).unwrap()),
        );
        if let Some(label) = label {
            point.replace_lib(object_lib(label));
        }
        point
    };
    let mut glyph = Glyph::new("implied-insertion");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, None),
            point(0.0, 80.0, PointType::OffCurve, Some("open first")),
            point(80.0, 80.0, PointType::OffCurve, Some("open second")),
            point(80.0, 0.0, PointType::QCurve, None),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::OffCurve, Some("closed first")),
            point(280.0, 80.0, PointType::OffCurve, Some("closed second")),
            point(360.0, 0.0, PointType::OffCurve, Some("closed third")),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(-f64::MAX, 200.0, PointType::Move, None),
            point(f64::MAX, 200.0, PointType::OffCurve, None),
            point(f64::MAX, 300.0, PointType::OffCurve, None),
            point(0.0, 300.0, PointType::QCurve, None),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("ImpliedInsertion.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("implied-insertion", &layer_id)
        .unwrap();
    let ids: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let before = runebender::outline::segment_ops::ordinary_layer_segments(layer);
    let open_hit = before[0].clone();
    let closed_hit = before[2].clone();
    let overflow_hit = before[5].clone();
    assert!(matches!(
        open_hit.end,
        DocumentSegmentEndpoint::Implied { .. }
    ));
    assert!(matches!(
        closed_hit.start,
        DocumentSegmentEndpoint::Implied { .. }
    ));
    assert!(matches!(
        closed_hit.end,
        DocumentSegmentEndpoint::Implied { .. }
    ));

    let mut insertions = None;
    project
        .edit_document_layer("implied-insertion", &layer_id, |draft| {
            let open = draft.insert_point_on_quadratic_segment(
                open_hit.start,
                open_hit.controls[0],
                open_hit.end,
                0.5,
            )?;
            let closed = draft.insert_point_on_quadratic_segment(
                closed_hit.start,
                closed_hit.controls[0],
                closed_hit.end,
                0.5,
            )?;
            insertions = Some((open, closed));
            Ok(())
        })
        .unwrap();

    let (open_insertion, closed_insertion) = insertions.unwrap();
    assert_eq!(open_insertion.explicitized_start, None);
    assert!(open_insertion.explicitized_end.is_some());
    assert!(closed_insertion.explicitized_start.is_some());
    assert!(closed_insertion.explicitized_end.is_some());
    let after = runebender::outline::segment_ops::ordinary_layer_segments(
        project
            .document_layer("implied-insertion", &layer_id)
            .unwrap(),
    );
    let split = |segment: &runebender::outline::segment_ops::DocumentSegmentHit| {
        let kurbo::PathSeg::Quad(quad) = segment.seg else {
            panic!("fixture segment was not quadratic");
        };
        [
            kurbo::PathSeg::Quad(quad.subsegment(0.0..0.5)),
            kurbo::PathSeg::Quad(quad.subsegment(0.5..1.0)),
        ]
    };
    let mut expected = Vec::new();
    expected.extend(split(&open_hit));
    expected.push(before[1].seg);
    expected.extend(split(&closed_hit));
    expected.push(before[3].seg);
    expected.push(before[4].seg);
    expected.extend(before[5..].iter().map(|hit| hit.seg));
    assert_eq!(
        after.iter().map(|hit| hit.seg).collect::<Vec<_>>(),
        expected,
        "materializing implied endpoints changed quadratic geometry"
    );

    let layer = project
        .document_layer("implied-insertion", &layer_id)
        .unwrap();
    let points: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().collect())
        .collect();
    assert_eq!(points[0][1].id(), ids[0][1]);
    assert_eq!(points[0][1].name(), Some("open first"));
    assert_eq!(points[1][1].id(), ids[1][0]);
    assert_eq!(points[1][1].name(), Some("closed first"));
    let created = [
        open_insertion.point,
        open_insertion.explicitized_end.unwrap(),
        closed_insertion.point,
        closed_insertion.explicitized_start.unwrap(),
        closed_insertion.explicitized_end.unwrap(),
    ];
    for id in created {
        assert!(points.iter().flatten().any(|point| point.id() == id));
    }

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("implied-insertion", &layer_id, |draft| {
                assert_eq!(
                    draft.insert_point_on_quadratic_segment(
                        overflow_hit.start,
                        overflow_hit.controls[0],
                        overflow_hit.end,
                        0.5,
                    ),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_implied_quadratic_insertion_rejects_stale_segment_identity() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ| ContourPoint::new(x, y, typ, false, None, None);
    let mut glyph = Glyph::new("stale-implied-hit");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(0.0, 128.0, PointType::OffCurve),
            point(128.0, 128.0, PointType::OffCurve),
            point(128.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("StaleImpliedHit.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("stale-implied-hit", &layer_id)
        .unwrap();
    let endpoint = layer
        .contours()
        .next()
        .unwrap()
        .points()
        .nth(3)
        .unwrap()
        .id();
    let stale = runebender::outline::segment_ops::ordinary_layer_segments(layer)
        .into_iter()
        .next()
        .unwrap();

    project
        .edit_document_layer("stale-implied-hit", &layer_id, |draft| {
            assert!(draft.set_point_type(endpoint, LayerPointType::Curve)?);
            Ok(())
        })
        .unwrap();
    let current = runebender::outline::segment_ops::ordinary_layer_segments(
        project
            .document_layer("stale-implied-hit", &layer_id)
            .unwrap(),
    );
    assert_eq!(current.len(), 1);
    assert!(matches!(current[0].seg, kurbo::PathSeg::Cubic(_)));

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("stale-implied-hit", &layer_id, |draft| {
                assert_eq!(
                    draft.insert_point_on_quadratic_segment(
                        stale.start,
                        stale.controls[0],
                        stale.end,
                        0.5,
                    ),
                    Err(runebender::font::DocumentEditError::NotDirectSegment(
                        stale.point_ids()[0],
                        stale.point_ids()[1]
                    ))
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}
