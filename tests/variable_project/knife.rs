// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_knife_replaces_only_cut_contours_and_preserves_quadratics() {
    let scratch = tempfile::tempdir().unwrap();
    let rectangle = |x0: f64, label: &str| {
        let mut contour = Contour::new(
            vec![
                ContourPoint::new(
                    x0,
                    0.0,
                    PointType::Line,
                    false,
                    Some(Name::new(&format!("{label}-a")).unwrap()),
                    Some(norad::Identifier::new(&format!("{label}-a")).unwrap()),
                ),
                ContourPoint::new(x0 + 100.0, 0.0, PointType::Line, false, None, None),
                ContourPoint::new(x0 + 100.0, 100.0, PointType::Line, false, None, None),
                ContourPoint::new(x0, 100.0, PointType::Line, false, None, None),
            ],
            Some(norad::Identifier::new(label).unwrap()),
        );
        contour.replace_lib(object_lib(label));
        contour
    };
    let cut = rectangle(0.0, "cut-source");
    let untouched = rectangle(300.0, "untouched-hyper");
    let mut glyph = Glyph::new("knife-contours");
    glyph.contours = vec![cut, untouched.clone()];
    let mut component = Component::new(
        Name::new("base").unwrap(),
        norad::AffineTransform {
            x_offset: 12.25,
            y_offset: 34.75,
            ..Default::default()
        },
        Some(norad::Identifier::new("knife-component").unwrap()),
    );
    component.replace_lib(object_lib("knife-component"));
    glyph.components.push(component.clone());
    let mut anchor = Anchor::new(
        50.5,
        150.25,
        Some(Name::new("top").unwrap()),
        None,
        Some(norad::Identifier::new("knife-anchor").unwrap()),
    );
    anchor.replace_lib(object_lib("knife-anchor"));
    glyph.anchors.push(anchor.clone());
    let mut base = Glyph::new("base");
    base.contours.push(rectangle(0.0, "base-contour"));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(base);
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("KnifeContours.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("knife-contours", &layer_id).unwrap();
    let original: Vec<_> = layer.contours().collect();
    let cut_id = original[0].id();
    let cut_points: Vec<_> = original[0].points().map(|point| point.id()).collect();
    let untouched_id = original[1].id();
    let untouched_points: Vec<_> = original[1].points().map(|point| point.id()).collect();
    let component_id = layer.components().next().unwrap().id();
    let anchor_id = layer.anchors().next().unwrap().id();
    assert_eq!(
        runebender::outline::knife::knife_hit_points_in_layer(
            layer,
            kurbo::Point::new(-10.0, 50.0),
            kurbo::Point::new(110.0, 50.0)
        ),
        [kurbo::Point::new(0.0, 50.0), kurbo::Point::new(100.0, 50.0)]
    );

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("knife-contours", &layer_id, |draft| {
                assert!(!draft.knife_cut(
                    kurbo::Point::new(150.0, -50.0),
                    kurbo::Point::new(150.0, 150.0)
                )?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);

    project
        .edit_document_layer("knife-contours", &layer_id, |draft| {
            assert!(draft.knife_cut(
                kurbo::Point::new(-10.0, 50.0),
                kurbo::Point::new(110.0, 50.0)
            )?);
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("knife-contours", &layer_id).unwrap();
    let contours: Vec<_> = layer.contours().collect();
    assert_eq!(contours.len(), 3);
    assert!(contours[..2].iter().all(|contour| contour.id() != cut_id));
    assert!(contours[..2].iter().all(|contour| {
        contour
            .points()
            .all(|point| !cut_points.contains(&point.id()))
    }));
    assert_eq!(contours[2].id(), untouched_id);
    assert_eq!(
        contours[2]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        untouched_points
    );
    assert!(contours[2].is_hyper());
    assert_eq!(layer.components().next().unwrap().id(), component_id);
    assert_eq!(layer.anchors().next().unwrap().id(), anchor_id);
    let projected = project
        .encode_ufo_layer("knife-contours", &layer_id)
        .unwrap();
    assert_eq!(projected.contours[2], untouched);
    assert_eq!(projected.components, [component.clone()]);
    assert_eq!(projected.anchors, [anchor.clone()]);
    assert!(projected.contours[..2].iter().all(|contour| {
        contour.identifier().is_none()
            && contour.lib().is_none()
            && contour.points.iter().all(|point| {
                point.name.is_none() && point.identifier().is_none() && point.lib().is_none()
            })
    }));
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("knife-contours", &reloaded_layer)
            .unwrap(),
        projected
    );

    let mut quadratic = Glyph::new("quadratic-knife");
    quadratic.contours.push(Contour::new(
        vec![
            ContourPoint::new(0.0, 0.0, PointType::QCurve, false, None, None),
            ContourPoint::new(50.0, -50.0, PointType::OffCurve, false, None, None),
            ContourPoint::new(100.0, 0.0, PointType::QCurve, false, None, None),
            ContourPoint::new(150.0, 50.0, PointType::OffCurve, false, None, None),
            ContourPoint::new(100.0, 100.0, PointType::QCurve, false, None, None),
            ContourPoint::new(50.0, 150.0, PointType::OffCurve, false, None, None),
            ContourPoint::new(0.0, 100.0, PointType::QCurve, false, None, None),
            ContourPoint::new(-50.0, 50.0, PointType::OffCurve, false, None, None),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(quadratic);
    let quadratic_path = scratch.path().join("QuadraticKnife.ufo");
    font.save(&quadratic_path).unwrap();
    let mut project = Project::load(&quadratic_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    project
        .edit_document_layer("quadratic-knife", &layer_id, |draft| {
            assert!(draft.knife_cut(
                kurbo::Point::new(50.0, -100.0),
                kurbo::Point::new(50.0, 200.0)
            )?);
            Ok(())
        })
        .unwrap();
    let projected = project
        .encode_ufo_layer("quadratic-knife", &layer_id)
        .unwrap();
    assert_eq!(projected.contours.len(), 2);
    assert!(projected.contours.iter().all(|contour| {
        contour
            .points
            .iter()
            .all(|point| point.typ != PointType::Curve)
            && contour
                .points
                .iter()
                .any(|point| point.typ == PointType::QCurve)
    }));
}

#[test]
fn canonical_knife_preserves_all_off_curve_and_mixed_degree_geometry() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, point_type| ContourPoint::new(x, y, point_type, false, None, None);
    let mut all_off_curve = Glyph::new("all-off-curve-knife");
    all_off_curve.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::OffCurve),
            point(128.0, 256.0, PointType::OffCurve),
            point(256.0, 0.0, PointType::OffCurve),
        ],
        None,
    ));
    let mut mixed = Glyph::new("mixed-knife");
    mixed.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(0.0, 128.0, PointType::OffCurve),
            point(128.0, 128.0, PointType::OffCurve),
            point(128.0, 0.0, PointType::Curve),
            point(192.0, -128.0, PointType::OffCurve),
            point(256.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    let mut quadratic_chain = Glyph::new("quadratic-chain-knife");
    quadratic_chain.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(0.0, 128.0, PointType::OffCurve),
            point(128.0, 128.0, PointType::OffCurve),
            point(128.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    let mut three_control_chain = Glyph::new("three-control-chain-knife");
    three_control_chain.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(0.0, 128.0, PointType::OffCurve),
            point(64.0, 192.0, PointType::OffCurve),
            point(128.0, 128.0, PointType::OffCurve),
            point(128.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    let mut mixed_chain = Glyph::new("mixed-chain-knife");
    mixed_chain.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(0.0, 128.0, PointType::OffCurve),
            point(128.0, 128.0, PointType::OffCurve),
            point(128.0, 0.0, PointType::Curve),
            point(160.0, -128.0, PointType::OffCurve),
            point(224.0, -128.0, PointType::OffCurve),
            point(256.0, 0.0, PointType::QCurve),
        ],
        None,
    ));
    let closed_chain_points = vec![
        point(0.0, 0.0, PointType::QCurve),
        point(0.0, 128.0, PointType::OffCurve),
        point(128.0, 128.0, PointType::OffCurve),
        point(128.0, 0.0, PointType::QCurve),
        point(128.0, -128.0, PointType::OffCurve),
        point(0.0, -128.0, PointType::OffCurve),
    ];
    let mut closed_chain = Glyph::new("closed-chain-knife");
    closed_chain
        .contours
        .push(Contour::new(closed_chain_points.clone(), None));
    let mut rotated_closed_chain = Glyph::new("rotated-closed-chain-knife");
    let mut rotated_points = closed_chain_points;
    rotated_points.rotate_left(4);
    rotated_closed_chain
        .contours
        .push(Contour::new(rotated_points, None));
    let mut font = Font::new();
    for glyph in [
        all_off_curve,
        mixed,
        quadratic_chain,
        three_control_chain,
        mixed_chain,
        closed_chain,
        rotated_closed_chain,
    ] {
        font.default_layer_mut().insert_glyph(glyph);
    }
    let source_path = scratch.path().join("KnifePathKinds.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    for name in [
        "all-off-curve-knife",
        "mixed-knife",
        "quadratic-chain-knife",
        "three-control-chain-knife",
        "mixed-chain-knife",
        "closed-chain-knife",
        "rotated-closed-chain-knife",
    ] {
        let contour = project
            .document_layer(name, &layer_id)
            .unwrap()
            .contours()
            .next()
            .unwrap();
        assert_eq!(
            runebender::outline::path::Path::from_document_contour(contour)
                .to_bezpath()
                .segments()
                .collect::<Vec<_>>(),
            runebender::outline::glyph_paths::ordinary_contour_to_bezpath(contour)
                .segments()
                .collect::<Vec<_>>()
        );
    }
    let closed_segments = runebender::outline::path::Path::from_document_contour(
        project
            .document_layer("closed-chain-knife", &layer_id)
            .unwrap()
            .contours()
            .next()
            .unwrap(),
    )
    .to_bezpath()
    .segments()
    .collect::<Vec<_>>();
    let rotated_segments = runebender::outline::path::Path::from_document_contour(
        project
            .document_layer("rotated-closed-chain-knife", &layer_id)
            .unwrap()
            .contours()
            .next()
            .unwrap(),
    )
    .to_bezpath()
    .segments()
    .collect::<Vec<_>>();
    assert_eq!(closed_segments, rotated_segments);
    let hits = runebender::outline::knife::knife_hit_points_in_layer(
        project.document_layer("mixed-knife", &layer_id).unwrap(),
        kurbo::Point::new(-10.0, 80.0),
        kurbo::Point::new(300.0, 80.0),
    );
    assert_eq!(hits.len(), 2);
    let root = (1.0_f64 / 6.0).sqrt();
    for (hit, parameter) in hits.iter().zip([(1.0 - root) / 2.0, (1.0 + root) / 2.0]) {
        let expected_x = 128.0 * (3.0 * parameter * parameter - 2.0 * parameter.powi(3));
        assert!((hit.x - expected_x).abs() < 1e-6);
        assert!((hit.y - 80.0).abs() < 1e-6);
    }
    project
        .edit_document_layer("all-off-curve-knife", &layer_id, |draft| {
            assert!(draft.knife_cut(
                kurbo::Point::new(-10.0, 100.0),
                kurbo::Point::new(266.0, 100.0)
            )?);
            Ok(())
        })
        .unwrap();
    project
        .edit_document_layer("mixed-knife", &layer_id, |draft| {
            assert!(draft.knife_cut(
                kurbo::Point::new(-10.0, 80.0),
                kurbo::Point::new(300.0, 80.0)
            )?);
            Ok(())
        })
        .unwrap();
    for name in ["all-off-curve-knife", "mixed-knife"] {
        let projected = project.encode_ufo_layer(name, &layer_id).unwrap();
        assert_eq!(projected.contours.len(), 2);
        assert!(
            projected.contours.iter().any(|contour| {
                contour
                    .points
                    .iter()
                    .any(|point| point.typ == PointType::QCurve)
            }),
            "{name} lost quadratic output: {:?}",
            projected.contours
        );
    }
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    for name in ["all-off-curve-knife", "mixed-knife"] {
        assert_eq!(
            reloaded.encode_ufo_layer(name, &reloaded_layer).unwrap(),
            project.encode_ufo_layer(name, &layer_id).unwrap()
        );
    }
}
