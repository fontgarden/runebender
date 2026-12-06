// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_pen_builds_closed_contours_with_stable_new_identities() {
    let scratch = tempfile::tempdir().unwrap();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("pen"));
    let mut project =
        Project::from_source(SourceInput::from_font(font, scratch.path().join("Pen.ufo")))
            .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();

    let mut identities = None;
    let outcome = project
        .edit_document_layer("pen", &layer_id, |draft| {
            let (contour, start) = draft.start_contour(kurbo::Point::new(0.0, 0.0))?;
            let line = draft.append_contour_segment(
                contour,
                None,
                kurbo::Point::new(100.0, 0.0),
                false,
            )?;
            let curve = draft.append_contour_segment(
                contour,
                Some([
                    kurbo::Point::new(130.0, 40.0),
                    kurbo::Point::new(130.0, 80.0),
                ]),
                kurbo::Point::new(100.0, 120.0),
                true,
            )?;
            assert!(draft.close_contour(contour, None)?.is_empty());
            let (curved_close_contour, curved_close_start) =
                draft.start_contour(kurbo::Point::new(200.0, 0.0))?;
            let curved_close_line = draft.append_contour_segment(
                curved_close_contour,
                None,
                kurbo::Point::new(300.0, 0.0),
                false,
            )?;
            let closing_controls = draft.close_contour(
                curved_close_contour,
                Some([
                    kurbo::Point::new(300.0, 100.0),
                    kurbo::Point::new(200.0, 100.0),
                ]),
            )?;
            identities = Some((
                contour,
                start,
                line,
                curve,
                curved_close_contour,
                curved_close_start,
                curved_close_line,
                closing_controls,
            ));
            Ok(())
        })
        .unwrap();
    let DocumentEditOutcome::Changed { change, .. } = outcome else {
        panic!("canonical pen edit did not commit");
    };
    assert!(change.geometry_changed());

    let (
        contour_id,
        start_id,
        line_ids,
        curve_ids,
        curved_close_contour_id,
        curved_close_start_id,
        curved_close_line_ids,
        closing_control_ids,
    ) = identities.unwrap();
    assert_eq!(line_ids.len(), 1);
    assert_eq!(curve_ids.len(), 3);
    let layer = project.document_layer("pen", &layer_id).unwrap();
    let contour = layer.contours().next().unwrap();
    assert_eq!(contour.id(), contour_id);
    assert!(contour.is_closed());
    assert_eq!(
        contour.points().map(|point| point.id()).collect::<Vec<_>>(),
        [vec![start_id], line_ids.clone(), curve_ids.clone(),].concat()
    );
    assert!(contour.points().all(|point| point.name().is_none()));
    let curved_close = layer.contours().nth(1).unwrap();
    assert_eq!(curved_close.id(), curved_close_contour_id);
    assert!(curved_close.is_closed());
    assert_eq!(closing_control_ids.len(), 2);
    assert_eq!(
        curved_close
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        [
            vec![curved_close_start_id],
            curved_close_line_ids.clone(),
            closing_control_ids,
        ]
        .concat()
    );

    let projected = project.encode_ufo_layer("pen", &layer_id).unwrap();
    assert_eq!(
        projected.contours[0]
            .points
            .iter()
            .map(|point| (point.x, point.y, point.typ, point.smooth))
            .collect::<Vec<_>>(),
        [
            (0.0, 0.0, PointType::Line, false),
            (100.0, 0.0, PointType::Line, false),
            (130.0, 40.0, PointType::OffCurve, false),
            (130.0, 80.0, PointType::OffCurve, false),
            (100.0, 120.0, PointType::Curve, true),
        ]
    );
    assert_eq!(projected.contours[1].points.len(), 4);

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project.edit_document_layer("pen", &layer_id, |draft| {
            draft.close_contour(contour_id, None)?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NotOpenContour(
            contour_id
        ))
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_hyper_pen_uses_stable_typed_contours() {
    let scratch = tempfile::tempdir().unwrap();
    let mut font = Font::new();
    font.default_layer_mut()
        .insert_glyph(Glyph::new("hyper-pen"));
    let source_path = scratch.path().join("HyperPen.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();

    let mut identities = None;
    project
        .edit_document_layer("hyper-pen", &layer_id, |draft| {
            let (contour, start) = draft.start_hyper_contour(kurbo::Point::new(0.0, 0.0))?;
            let smooth = draft.append_hyper_point(contour, kurbo::Point::new(200.0, 0.0), false)?;
            let corner =
                draft.append_hyper_point(contour, kurbo::Point::new(200.0, 200.0), true)?;
            draft.close_hyper_contour(contour)?;
            identities = Some((contour, start, smooth, corner));
            Ok(())
        })
        .unwrap();
    let (contour_id, start_id, smooth_id, corner_id) = identities.unwrap();
    let layer = project.document_layer("hyper-pen", &layer_id).unwrap();
    let contour = layer.contours().next().unwrap();
    assert_eq!(contour.id(), contour_id);
    assert!(contour.is_hyper());
    assert!(contour.is_closed());
    assert_eq!(
        contour.points().map(|point| point.id()).collect::<Vec<_>>(),
        [start_id, smooth_id, corner_id]
    );

    let projected = project.encode_ufo_layer("hyper-pen", &layer_id).unwrap();
    assert_eq!(
        projected.contours[0]
            .points
            .iter()
            .map(|point| (point.x, point.y, point.typ, point.smooth))
            .collect::<Vec<_>>(),
        [
            (0.0, 0.0, PointType::Curve, true),
            (200.0, 0.0, PointType::Curve, true),
            (200.0, 200.0, PointType::Line, false),
        ]
    );
    assert!(
        projected.contours[0]
            .identifier()
            .is_some_and(|identifier| identifier.as_ref().contains("hyperbezier"))
    );

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    let mut ordinary_id = None;
    assert_eq!(
        project.edit_document_layer("hyper-pen", &layer_id, |draft| {
            let (ordinary, _) = draft.start_contour(kurbo::Point::new(400.0, 0.0))?;
            ordinary_id = Some(ordinary);
            draft.append_hyper_point(ordinary, kurbo::Point::new(500.0, 0.0), false)?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NotHyperContour(
            ordinary_id.unwrap()
        ))
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project.edit_document_layer("hyper-pen", &layer_id, |draft| {
            draft.start_hyper_contour(kurbo::Point::new(f64::INFINITY, 0.0))?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NonFinite)
    );

    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let reloaded_contour = reloaded
        .document_layer("hyper-pen", &reloaded_layer)
        .unwrap()
        .contours()
        .next()
        .unwrap();
    assert!(reloaded_contour.is_hyper());
    assert!(reloaded_contour.is_closed());
}

#[test]
fn canonical_shape_creation_matches_existing_geometry_with_stable_identities() {
    let scratch = tempfile::tempdir().unwrap();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("shapes"));
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Shapes.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let rectangle = kurbo::Rect::new(10.25, 20.75, 110.75, 220.25);
    let ellipse = kurbo::Rect::new(200.25, 30.75, 400.75, 230.25);

    let mut identities = None;
    project
        .edit_document_layer("shapes", &layer_id, |draft| {
            let rectangle_ids = draft.add_shape_contour(rectangle, false)?;
            let ellipse_ids = draft.add_shape_contour(ellipse, true)?;
            identities = Some((rectangle_ids, ellipse_ids));
            Ok(())
        })
        .unwrap();

    let ((rectangle_id, rectangle_points), (ellipse_id, ellipse_points)) = identities.unwrap();
    assert_eq!(rectangle_points.len(), 4);
    assert_eq!(ellipse_points.len(), 12);
    let layer = project.document_layer("shapes", &layer_id).unwrap();
    let contours: Vec<_> = layer.contours().collect();
    assert_eq!(contours.len(), 2);
    assert_eq!(contours[0].id(), rectangle_id);
    assert_eq!(contours[1].id(), ellipse_id);
    assert_eq!(
        contours[0]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        rectangle_points
    );
    assert_eq!(
        contours[1]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        ellipse_points
    );

    let projected = project.encode_ufo_layer("shapes", &layer_id).unwrap();
    assert_eq!(
        projected.contours[0]
            .points
            .iter()
            .map(|point| (point.x, point.y, point.typ))
            .collect::<Vec<_>>(),
        [
            (10.0, 21.0, PointType::Line),
            (111.0, 21.0, PointType::Line),
            (111.0, 220.0, PointType::Line),
            (10.0, 220.0, PointType::Line),
        ]
    );
    assert_eq!(projected.contours[1].points.len(), 12);

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project.edit_document_layer("shapes", &layer_id, |draft| {
            draft.add_shape_contour(kurbo::Rect::new(0.0, 0.0, f64::INFINITY, 1.0), false)?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::NonFinite)
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_layer_transactions_commit_atomically_and_skip_noops() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("A", &layer_id).unwrap();
    let original_width = layer.width();
    let original_height = layer.height();
    let point = layer.contours().next().unwrap().points().next().unwrap();
    let point_id = point.id();
    let original_point = point.position();
    let component_id = layer.components().next().unwrap().id();
    let anchor_id = layer.anchors().next().unwrap().id();
    let revision = project.document_revision();

    let unchanged = project
        .edit_document_layer("A", &layer_id, |draft| {
            assert!(!draft.set_width(original_width)?, "equal width changed");
            assert!(
                !draft.set_point_position(point_id, original_point)?,
                "equal point position changed"
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        unchanged,
        DocumentEditOutcome::Unchanged { revision },
        "no-op draft must not commit"
    );
    assert_eq!(
        project.document_revision(),
        revision,
        "no-op draft advanced the revision"
    );

    let error = project
        .edit_document_layer("A", &layer_id, |draft| {
            draft.set_width(725.123_456_789)?;
            draft.set_point_position(point_id, kurbo::Point::new(f64::NAN, 10.0))?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        error,
        runebender::font::DocumentEditError::NonFinite,
        "invalid draft returned the wrong error"
    );
    assert_eq!(
        project.document_revision(),
        revision,
        "failed draft advanced the revision"
    );
    assert_eq!(
        project.document_layer("A", &layer_id).unwrap().width(),
        original_width,
        "failed draft leaked an earlier mutation"
    );
    assert_eq!(
        project.document_layer("A", &layer_id).unwrap().height(),
        original_height,
        "failed draft changed an unrelated exact metric"
    );

    let transform = kurbo::Affine::new([1.25, 0.375, -0.125, 0.75, 15.5, -22.25]);
    let changed = project
        .edit_document_layer("A", &layer_id, |draft| {
            assert!(draft.set_width(725.123_456_789)?, "width did not change");
            assert!(draft.set_height(1_025.5)?, "height did not change");
            assert!(
                draft.set_point_position(point_id, kurbo::Point::new(12.5, 62.25))?,
                "point did not move"
            );
            assert!(
                draft.set_point_smooth(point_id, true)?,
                "point smooth state did not change"
            );
            assert!(
                draft.set_component_transform(component_id, transform)?,
                "component transform did not change"
            );
            assert!(
                draft.set_anchor_position(anchor_id, kurbo::Point::new(25.25, 725.75))?,
                "anchor did not move"
            );
            Ok(())
        })
        .unwrap();
    let DocumentEditOutcome::Changed {
        revision: changed_revision,
        change,
    } = changed
    else {
        panic!("changed draft reported no change");
    };
    assert_eq!(
        changed_revision,
        revision + 1,
        "changed draft reported the wrong revision"
    );
    assert_eq!(
        change.affected_layers(),
        &[GlyphLayerAddress {
            glyph: "A".into(),
            layer: layer_id.clone(),
        }],
        "transaction reported the wrong direct layer"
    );
    assert_eq!(
        change.dependent_layers().len(),
        4,
        "every B source layer referencing A must be invalidated"
    );
    assert!(
        change
            .dependent_layers()
            .iter()
            .all(|address| address.glyph == "B"),
        "dependency invalidation included an unrelated glyph"
    );
    assert!(
        change.geometry_changed(),
        "geometry change was not reported"
    );
    assert!(change.metrics_changed(), "metric change was not reported");
    assert!(
        !change.metadata_changed(),
        "geometry edit reported a metadata change"
    );
    assert!(
        change.source_metadata().is_empty(),
        "layer edit reported source metadata"
    );
    assert!(
        change.requires_compilation(),
        "compile invalidation was not reported"
    );
    let layer = project.document_layer("A", &layer_id).unwrap();
    assert_eq!(layer.width(), 725.123_456_789, "exact width changed");
    assert_eq!(layer.height(), 1_025.5, "exact height changed");
    let point = layer.contours().next().unwrap().points().next().unwrap();
    assert_eq!(
        point.position(),
        kurbo::Point::new(12.5, 62.25),
        "canonical point edit is missing"
    );
    assert!(point.is_smooth(), "canonical smooth edit is missing");
    assert_eq!(
        layer.components().next().unwrap().transform(),
        transform,
        "exact component edit is missing"
    );
    assert_eq!(
        layer.anchors().next().unwrap().position(),
        kurbo::Point::new(25.25, 725.75),
        "canonical anchor edit is missing"
    );
    let projected = project.encode_ufo_source(SourceId(0)).unwrap();
    let projected = projected.get_glyph("A").unwrap();
    assert_eq!(
        projected.width, 725.123_456_789,
        "compatibility projection missed the committed width"
    );
    assert_eq!(
        projected.components[0].transform,
        norad::AffineTransform {
            x_scale: 1.25,
            xy_scale: 0.375,
            yx_scale: -0.125,
            y_scale: 0.75,
            x_offset: 15.5,
            y_offset: -22.25,
        },
        "compatibility projection missed the exact transform"
    );
}
