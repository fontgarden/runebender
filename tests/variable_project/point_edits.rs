// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_selection_transform_matches_legacy_geometry_atomically() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("A", &layer_id).unwrap();
    let point_ids: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let selected_ids = [point_ids[0][0], point_ids[1][1]];
    let transform = kurbo::Affine::rotate(std::f64::consts::FRAC_PI_2)
        * kurbo::Affine::scale_non_uniform(-1.0, 0.5);
    let mut expected = project.encode_ufo_layer("A", &layer_id).unwrap();
    let first = kurbo::Point::new(
        expected.contours[0].points[0].x,
        expected.contours[0].points[0].y,
    );
    let second = kurbo::Point::new(
        expected.contours[1].points[1].x,
        expected.contours[1].points[1].y,
    );
    let center = first.midpoint(second);
    let expected_transform = kurbo::Affine::translate(center.to_vec2())
        * transform
        * kurbo::Affine::translate(-center.to_vec2());
    for (contour, point) in [(0, 0), (1, 1)] {
        let source = &mut expected.contours[contour].points[point];
        let moved = expected_transform * kurbo::Point::new(source.x, source.y);
        source.x = moved.x;
        source.y = moved.y;
    }

    let changed = project
        .edit_document_layer("A", &layer_id, |draft| {
            assert!(draft.transform_points(&selected_ids, transform)?);
            Ok(())
        })
        .unwrap();
    assert!(matches!(changed, DocumentEditOutcome::Changed { .. }));
    assert_eq!(
        project.encode_ufo_layer("A", &layer_id).unwrap(),
        expected,
        "canonical selection transform changed geometry"
    );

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
        project.edit_document_layer("A", &layer_id, |draft| {
            draft.transform_points(&[missing], kurbo::Affine::IDENTITY)?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::MissingPoint(missing))
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project.edit_document_layer("A", &layer_id, |draft| {
            draft.transform_points(
                &selected_ids,
                kurbo::Affine::new([1.0, 0.0, 0.0, 1.0, f64::NAN, 0.0]),
            )?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NonFinite)
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project.edit_document_layer("A", &layer_id, |draft| {
            draft.transform_points(&[], kurbo::Affine::scale(f64::MAX))?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NonFinite)
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project
            .edit_document_layer("A", &layer_id, |draft| {
                assert!(!draft.transform_points(&[], kurbo::Affine::IDENTITY)?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
}

#[test]
fn canonical_point_drag_matches_legacy_handle_behavior_atomically() {
    fn curve_glyph(name: &str) -> Glyph {
        let point = |x, y, typ, smooth| ContourPoint::new(x, y, typ, smooth, None, None);
        let mut glyph = Glyph::new(name);
        glyph.contours.push(Contour::new(
            vec![
                point(0.0, 0.0, PointType::Curve, false),
                point(20.0, 0.0, PointType::OffCurve, false),
                point(101.0, 20.0, PointType::OffCurve, false),
                point(100.0, 100.0, PointType::Curve, true),
                point(101.0, 180.0, PointType::OffCurve, false),
                point(20.0, 200.0, PointType::OffCurve, false),
                point(0.0, 200.0, PointType::Curve, false),
                point(-20.0, 100.0, PointType::OffCurve, false),
                point(-20.0, 50.0, PointType::OffCurve, false),
            ],
            None,
        ));
        glyph
    }

    let scratch = Scratch::new();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(curve_glyph("drag"));
    font.default_layer_mut().insert_glyph(glyph("other", 0.0));
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.0.join("PointDrag.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let point_ids: Vec<_> = project
        .document_layer("drag", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    let selected = point_ids[3];
    let originals = project
        .document_layer("drag", &layer_id)
        .unwrap()
        .point_drag_origins(&[selected], false)
        .unwrap();
    assert_eq!(originals.len(), 3, "carried handle origins were omitted");
    let initial = project.encode_ufo_layer("drag", &layer_id).unwrap();

    project
        .edit_document_layer("drag", &layer_id, |draft| {
            assert!(draft.translate_points(
                &[selected],
                &originals,
                kurbo::Vec2::new(1.0, 0.0),
                false,
            )?);
            Ok(())
        })
        .unwrap();
    let first_drag = project.encode_ufo_layer("drag", &layer_id).unwrap();
    assert_eq!(first_drag.contours[0].points[3].x, 101.0);

    project
        .edit_document_layer("drag", &layer_id, |draft| {
            assert!(draft.translate_points(
                &[selected],
                &originals,
                kurbo::Vec2::new(2.0, 0.0),
                false,
            )?);
            Ok(())
        })
        .unwrap();
    let projected = project.encode_ufo_layer("drag", &layer_id).unwrap();
    assert_eq!(projected.contours[0].points[2].x, 103.0);
    assert_eq!(projected.contours[0].points[3].x, 102.0);
    assert_eq!(projected.contours[0].points[4].x, 103.0);

    let selected_handle = point_ids[4];
    project
        .edit_document_layer("drag", &layer_id, |draft| {
            assert!(draft.translate_points(
                &[selected_handle],
                &[],
                kurbo::Vec2::new(20.0, 20.0),
                false,
            )?);
            Ok(())
        })
        .unwrap();
    let projected = project.encode_ufo_layer("drag", &layer_id).unwrap();
    let points = &projected.contours[0].points;
    let incoming = kurbo::Vec2::new(points[4].x - points[3].x, points[4].y - points[3].y);
    let outgoing = kurbo::Vec2::new(points[2].x - points[3].x, points[2].y - points[3].y);
    assert!(incoming.dot(outgoing) < 0.0);
    assert!(incoming.cross(outgoing).abs() / (incoming.hypot() * outgoing.hypot()) < 0.05);
    assert_eq!(
        project
            .document_layer("drag", &layer_id)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        point_ids,
        "point drag replaced stable canonical identities"
    );

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    let missing = project
        .document_layer("other", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap()
        .id();
    let mut overflow_origins = originals.clone();
    overflow_origins
        .iter_mut()
        .find(|(id, _)| *id == selected)
        .unwrap()
        .1 = kurbo::Point::new(f64::MAX, 0.0);
    assert_eq!(
        project
            .edit_document_layer("drag", &layer_id, |draft| {
                assert_eq!(
                    draft.translate_points(&[missing], &[], kurbo::Vec2::new(10.0, 0.0), false,),
                    Err(runebender::font::DocumentEditError::MissingPoint(missing))
                );
                assert_eq!(
                    draft.translate_points(
                        &[selected],
                        &[(
                            selected,
                            kurbo::Point::new(
                                initial.contours[0].points[3].x,
                                initial.contours[0].points[3].y,
                            ),
                        )],
                        kurbo::Vec2::new(2.0, 0.0),
                        false,
                    ),
                    Err(runebender::font::DocumentEditError::MissingDragOrigin(
                        point_ids[2]
                    ))
                );
                assert_eq!(
                    draft.translate_points(
                        &[selected],
                        &overflow_origins,
                        kurbo::Vec2::new(f64::MAX, 0.0),
                        false,
                    ),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                assert_eq!(
                    draft.translate_points(
                        &[selected],
                        &[],
                        kurbo::Vec2::new(f64::NAN, 0.0),
                        false,
                    ),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision },
        "caught point-drag errors leaked a partial draft mutation"
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_smoothing_and_sidebearing_shift_match_legacy_geometry_atomically() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("A", &layer_id).unwrap();
    let point_ids: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let selected = [point_ids[0][0], point_ids[1][1]];
    let mut expected = project.encode_ufo_layer("A", &layer_id).unwrap();
    expected.contours[0].points[0].smooth = !expected.contours[0].points[0].smooth;
    expected.contours[1].points[1].smooth = !expected.contours[1].points[1].smooth;
    project
        .edit_document_layer("A", &layer_id, |draft| {
            assert!(draft.toggle_smooth_points(&selected)?);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        project.encode_ufo_layer("A", &layer_id).unwrap(),
        expected,
        "canonical smooth toggles diverged from the existing editor operation"
    );

    let width = expected.width;
    let components = expected.components.clone();
    for contour in &mut expected.contours {
        for point in &mut contour.points {
            point.x += 17.25;
        }
    }
    for anchor in &mut expected.anchors {
        anchor.x += 17.25;
    }
    project
        .edit_document_layer("A", &layer_id, |draft| {
            assert!(draft.shift_points_and_anchors_x(17.25)?);
            Ok(())
        })
        .unwrap();
    let projected = project.encode_ufo_layer("A", &layer_id).unwrap();
    assert_eq!(
        projected, expected,
        "canonical left-sidebearing shift changed the wrong geometry"
    );
    assert_eq!(projected.width, width, "sidebearing shift changed advance");
    assert_eq!(
        projected.components, components,
        "sidebearing shift changed component transforms"
    );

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
    let last = point_ids[1][1];
    let last_position = project
        .document_layer("A", &layer_id)
        .unwrap()
        .contours()
        .nth(1)
        .unwrap()
        .points()
        .nth(1)
        .unwrap()
        .position();
    assert_eq!(
        project
            .edit_document_layer("A", &layer_id, |draft| {
                assert_eq!(
                    draft.toggle_smooth_points(&[selected[0], missing]),
                    Err(runebender::font::DocumentEditError::MissingPoint(missing))
                );
                assert!(
                    draft.set_point_position(last, kurbo::Point::new(f64::MAX, last_position.y),)?
                );
                assert_eq!(
                    draft.shift_points_and_anchors_x(f64::MAX),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                assert!(draft.set_point_position(last, last_position)?);
                assert_eq!(
                    draft.shift_points_and_anchors_x(f64::NAN),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                assert!(!draft.toggle_smooth_points(&[])?);
                assert!(!draft.shift_points_and_anchors_x(0.0)?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision },
        "caught smoothing or sidebearing errors leaked a partial mutation"
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}
