// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_cleanup_preserves_surviving_identities_and_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            PointType::Line,
            false,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut outer = Contour::new(
        vec![
            point(0.4, 0.0, "outer-a"),
            point(0.0, 400.0, "outer-b"),
            point(0.0, 400.0, "duplicate"),
            point(400.0, 400.0, "outer-c"),
            point(400.0, 0.0, "outer-d"),
        ],
        Some(norad::Identifier::new("outer").unwrap()),
    );
    outer.replace_lib(object_lib("outer"));
    let mut hole = Contour::new(
        vec![
            point(100.0, 100.0, "hole-a"),
            point(300.0, 100.0, "hole-b"),
            point(300.0, 300.0, "hole-c"),
            point(100.0, 300.0, "hole-d"),
        ],
        Some(norad::Identifier::new("hole").unwrap()),
    );
    hole.replace_lib(object_lib("hole"));
    let mut glyph = Glyph::new("cleanup-contours");
    glyph.contours = vec![outer, hole];
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("CleanupContours.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("cleanup-contours", &layer_id)
        .unwrap();
    let original_ids: HashSet<_> = layer
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect();
    let duplicate_id = layer
        .contours()
        .next()
        .unwrap()
        .points()
        .nth(2)
        .unwrap()
        .id();
    project
        .edit_document_layer("cleanup-contours", &layer_id, |draft| {
            assert_eq!(draft.tidy_contours(), 1);
            assert_eq!(draft.round_coordinates(), 1);
            assert_eq!(draft.correct_path_directions()?, 2);
            Ok(())
        })
        .unwrap();
    let layer = project
        .document_layer("cleanup-contours", &layer_id)
        .unwrap();
    let surviving_ids: HashSet<_> = layer
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect();
    assert_eq!(surviving_ids.len(), original_ids.len() - 1);
    assert!(!surviving_ids.contains(&duplicate_id));
    assert!(surviving_ids.iter().all(|id| original_ids.contains(id)));
    let projected = project
        .encode_ufo_layer("cleanup-contours", &layer_id)
        .unwrap();
    assert_eq!(projected.contours[0].points[0].x, 0.0);
    assert!(
        codec_contour_path(&projected.contours[0]).area()
            * codec_contour_path(&projected.contours[1]).area()
            < 0.0
    );
    assert!(projected.contours.iter().all(|contour| {
        contour.identifier().is_some()
            && contour.lib().is_some()
            && contour.points.iter().all(|point| {
                point
                    .name
                    .as_ref()
                    .is_some_and(|name| name.as_str() != "duplicate")
                    && point.identifier().is_some()
                    && point.lib().is_some()
            })
    }));
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("cleanup-contours", &layer_id, |draft| {
                assert_eq!(draft.tidy_contours(), 0);
                assert_eq!(draft.round_coordinates(), 0);
                assert_eq!(draft.correct_path_directions()?, 0);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("cleanup-contours", &reloaded_layer)
            .unwrap(),
        projected
    );
}

#[test]
fn canonical_fit_and_extremes_match_existing_geometry_with_stable_objects() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, point_type, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            point_type,
            false,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut contour = Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, "start"),
            point(0.0, -10.0, PointType::OffCurve, "first-control"),
            point(150.0, -50.0, PointType::OffCurve, "second-control"),
            point(200.0, 0.0, PointType::Curve, "end"),
        ],
        Some(norad::Identifier::new("fit-contour").unwrap()),
    );
    contour.replace_lib(object_lib("fit-contour"));
    let mut glyph = Glyph::new("fit-extremes");
    glyph.contours.push(contour);
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("FitExtremes.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("fit-extremes", &layer_id).unwrap();
    let original_ids: Vec<_> = layer
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    project
        .edit_document_layer("fit-extremes", &layer_id, |draft| {
            assert!(draft.fit_curve_handles(&[original_ids[0]], 0.5)?);
            assert!(!draft.fit_curve_handles(&[original_ids[0]], 0.5)?);
            assert!(!draft.fit_curve_handles(&[], 0.0)?);
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("fit-extremes", &layer_id).unwrap();
    assert_eq!(
        layer
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        original_ids
    );
    let fitted = project.encode_ufo_layer("fit-extremes", &layer_id).unwrap();
    assert_ne!(fitted.contours[0].points[1].y, -10.0);
    assert_ne!(fitted.contours[0].points[2].y, -50.0);

    project
        .edit_document_layer("fit-extremes", &layer_id, |draft| {
            assert!(draft.add_extreme_points(&[])?);
            assert!(!draft.add_extreme_points(&[])?);
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("fit-extremes", &layer_id).unwrap();
    let final_ids: HashSet<_> = layer
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    assert!(original_ids.iter().all(|id| final_ids.contains(id)));
    assert!(final_ids.len() > original_ids.len());
    let projected = project.encode_ufo_layer("fit-extremes", &layer_id).unwrap();
    assert!(!codec_contours_path(&projected).is_empty());
    for label in ["start", "first-control", "second-control", "end"] {
        let point = projected.contours[0]
            .points
            .iter()
            .find(|point| {
                point
                    .name
                    .as_ref()
                    .is_some_and(|name| name.as_str() == label)
            })
            .unwrap();
        assert!(point.identifier().is_some());
        assert!(point.lib().is_some());
    }
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("fit-extremes", &reloaded_layer)
            .unwrap(),
        projected
    );
}

#[test]
fn canonical_embolden_preserves_structure_identities_and_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let square = |name: &str| {
        let mut glyph = Glyph::new(name);
        let mut contour = Contour::new(
            [
                (0.0, 0.0, "a"),
                (100.0, 0.0, "b"),
                (100.0, 100.0, "c"),
                (0.0, 100.0, "d"),
            ]
            .into_iter()
            .map(|(x, y, suffix)| {
                let label = format!("{name}-{suffix}");
                let mut point = ContourPoint::new(
                    x,
                    y,
                    PointType::Line,
                    false,
                    Some(Name::new(&label).unwrap()),
                    Some(norad::Identifier::new(&label).unwrap()),
                );
                point.replace_lib(object_lib(&label));
                point
            })
            .collect(),
            Some(norad::Identifier::new(&format!("{name}-contour")).unwrap()),
        );
        contour.replace_lib(object_lib(&format!("{name}-contour")));
        glyph.contours.push(contour);
        glyph
    };
    let light = square("light");
    let mut heavy = square("heavy");
    let heavy_points = heavy.contours[0]
        .points
        .iter()
        .map(|point| kurbo::Point::new(point.x, point.y))
        .collect::<Vec<_>>();
    for (point, (x, y)) in heavy.contours[0].points.iter_mut().zip(
        runebender::outline::embolden::outward_normals_for_points(&heavy_points),
    ) {
        point.x += x * 12.0;
        point.y += y * 6.0;
    }
    let target = square("target");
    let delta_target = square("delta-target");
    let mut font = Font::new();
    for glyph in [light.clone(), heavy, target.clone(), delta_target.clone()] {
        font.default_layer_mut().insert_glyph(glyph);
    }
    let source_path = scratch.path().join("Embolden.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let offset = runebender::outline::embolden::learn_layer_offset(&[(
        project.document_layer("light", &layer_id).unwrap(),
        project.document_layer("heavy", &layer_id).unwrap(),
    )])
    .unwrap();
    assert!((offset.x - 12.0).abs() < 1e-6);
    assert!((offset.y - 6.0).abs() < 1e-6);
    let original_ids: Vec<_> = project
        .document_layer("target", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    project
        .edit_document_layer("target", &layer_id, |draft| {
            assert!(draft.embolden(offset)?);
            assert!(!draft.embolden(runebender::outline::embolden::Offset { x: 0.0, y: 0.0 })?);
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("target", &layer_id).unwrap();
    assert_eq!(
        layer
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        original_ids
    );
    let projected = project.encode_ufo_layer("target", &layer_id).unwrap();
    assert_ne!(
        codec_contours_path(&projected),
        codec_contours_path(&target)
    );
    assert_eq!(projected.contours[0].lib(), target.contours[0].lib());
    for (point, source) in projected.contours[0]
        .points
        .iter()
        .zip(&target.contours[0].points)
    {
        assert_eq!(point.name, source.name);
        assert_eq!(point.identifier(), source.identifier());
        assert_eq!(point.lib(), source.lib());
    }

    let deltas = [(1, 2), (3, 4), (5, 6), (7, 8), (999, 999)];
    let delta_ids: Vec<_> = project
        .document_layer("delta-target", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    project
        .edit_document_layer("delta-target", &layer_id, |draft| {
            assert!(draft.apply_bolden_deltas(&deltas, (10, 20))?);
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("delta-target", &layer_id).unwrap();
    assert_eq!(
        layer
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        delta_ids
    );
    let projected_delta = project.encode_ufo_layer("delta-target", &layer_id).unwrap();
    assert_eq!(
        projected_delta.contours[0]
            .points
            .iter()
            .map(|point| (point.x, point.y))
            .collect::<Vec<_>>(),
        [(11.0, 22.0), (113.0, 24.0), (115.0, 126.0), (17.0, 128.0)]
    );
    assert_eq!(
        projected_delta.contours[0].lib(),
        delta_target.contours[0].lib()
    );
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("target", &reloaded_layer)
            .unwrap(),
        projected
    );
    assert_eq!(
        reloaded
            .encode_ufo_layer("delta-target", &reloaded_layer)
            .unwrap(),
        projected_delta
    );
}
