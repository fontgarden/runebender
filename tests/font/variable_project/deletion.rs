// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn deleting_an_on_curve_point_keeps_the_neighboring_handles() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: &str| {
        ContourPoint::new(
            x,
            y,
            typ,
            false,
            None,
            Some(norad::Identifier::new(label).unwrap()),
        )
    };
    let mut glyph = Glyph::new("join");
    // A curve, then a line: deleting the joint keeps the curve's handles.
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line, "a start"),
            point(0.0, 100.0, PointType::OffCurve, "a control 1"),
            point(100.0, 150.0, PointType::OffCurve, "a control 2"),
            point(200.0, 150.0, PointType::Curve, "a joint"),
            point(300.0, 0.0, PointType::Line, "a end"),
        ],
        None,
    ));
    // One cubic split at its middle: deleting the joint restores it.
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line, "b start"),
            point(0.0, 100.0, PointType::OffCurve, "b control 1"),
            point(75.0, 150.0, PointType::OffCurve, "b control 2"),
            point(150.0, 150.0, PointType::Curve, "b joint"),
            point(225.0, 150.0, PointType::OffCurve, "b control 3"),
            point(300.0, 100.0, PointType::OffCurve, "b control 4"),
            point(300.0, 0.0, PointType::Curve, "b end"),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Join.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("join", &layer_id).unwrap();
    let ids: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    project
        .edit_document_layer("join", &layer_id, |draft| {
            assert!(draft.delete_points(&[ids[0][3], ids[1][3]])?);
            Ok(())
        })
        .unwrap();
    let projected = project.encode_ufo_layer("join", &layer_id).unwrap();
    let points = |contour: usize| {
        projected.contours[contour]
            .points
            .iter()
            .map(|point| (point.x, point.y, point.typ))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        points(0),
        [
            (0.0, 0.0, PointType::Line),
            (0.0, 100.0, PointType::OffCurve),
            (100.0, 150.0, PointType::OffCurve),
            (300.0, 0.0, PointType::Curve),
        ]
    );
    let joined = points(1);
    assert_eq!(joined.len(), 4);
    let (c1, c2) = ((joined[1].0, joined[1].1), (joined[2].0, joined[2].1));
    assert!(
        (c1.0 - 0.0).abs() <= 1.0 && (c1.1 - 200.0).abs() <= 1.0,
        "{c1:?}"
    );
    assert!(
        (c2.0 - 300.0).abs() <= 1.0 && (c2.1 - 200.0).abs() <= 1.0,
        "{c2:?}"
    );
    assert_eq!(joined[3], (300.0, 0.0, PointType::Curve));
}

#[test]
fn canonical_point_deletion_preserves_surviving_identities_and_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            false,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut glyph = Glyph::new("delete-points");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line, "corner a"),
            point(100.0, 0.0, PointType::Line, "corner b"),
            point(100.0, 100.0, PointType::Line, "corner c"),
            point(80.0, 130.0, PointType::OffCurve, "first control"),
            point(20.0, 130.0, PointType::OffCurve, "second control"),
            point(0.0, 100.0, PointType::Curve, "curve end"),
        ],
        Some(norad::Identifier::new("main contour").unwrap()),
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::OffCurve, "all off a"),
            point(250.0, 100.0, PointType::OffCurve, "all off b"),
            point(300.0, 0.0, PointType::OffCurve, "all off c"),
        ],
        Some(norad::Identifier::new("all off contour").unwrap()),
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(400.0, 0.0, PointType::Move, "open start"),
            point(430.0, 80.0, PointType::OffCurve, "open first control"),
            point(470.0, 80.0, PointType::OffCurve, "open second control"),
            point(500.0, 0.0, PointType::Curve, "open curve end"),
            point(550.0, 0.0, PointType::Line, "open line end"),
        ],
        Some(norad::Identifier::new("open contour").unwrap()),
    ));
    let source = glyph.clone();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    font.default_layer_mut().insert_glyph(Glyph::new("other"));
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("DeletePoints.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("delete-points", &layer_id).unwrap();
    let contour_id = layer.contours().next().unwrap().id();
    let ids: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    project
        .edit_document_layer("delete-points", &layer_id, |draft| {
            assert!(draft.delete_points(&[ids[0][3]])?);
            Ok(())
        })
        .unwrap();
    project
        .edit_document_layer("delete-points", &layer_id, |draft| {
            assert!(draft.delete_points(&[ids[0][1]])?);
            Ok(())
        })
        .unwrap();
    let projected = project
        .encode_ufo_layer("delete-points", &layer_id)
        .unwrap();
    let contour = project
        .document_layer("delete-points", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap();
    assert_eq!(contour.id(), contour_id);
    let surviving: Vec<_> = contour.points().collect();
    assert_eq!(
        surviving.iter().map(|point| point.id()).collect::<Vec<_>>(),
        [ids[0][0], ids[0][2], ids[0][5]]
    );
    assert_eq!(
        surviving
            .iter()
            .map(|point| point.name().unwrap())
            .collect::<Vec<_>>(),
        ["corner a", "corner c", "curve end"]
    );
    for (point, source_index) in projected.contours[0].points.iter().zip([0_usize, 2, 5]) {
        let source_point = &source.contours[0].points[source_index];
        assert_eq!(point.name, source_point.name);
        assert_eq!(point.identifier(), source_point.identifier());
        assert_eq!(point.lib(), source_point.lib());
    }

    project
        .edit_document_layer("delete-points", &layer_id, |draft| {
            assert!(draft.delete_points(&ids[1])?);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        project
            .document_layer("delete-points", &layer_id)
            .unwrap()
            .contours()
            .count(),
        2
    );
    project
        .edit_document_layer("delete-points", &layer_id, |draft| {
            assert!(draft.delete_points(&[ids[2][0]])?);
            Ok(())
        })
        .unwrap();
    let open = project
        .document_layer("delete-points", &layer_id)
        .unwrap()
        .contours()
        .nth(1)
        .unwrap();
    assert!(!open.is_closed());
    assert_eq!(
        open.points().map(|point| point.id()).collect::<Vec<_>>(),
        [ids[2][3], ids[2][4]]
    );
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("delete-points", &layer_id, |draft| {
                assert_eq!(
                    draft.delete_points(&[ids[1][0]]),
                    Err(runebender::font::DocumentEditError::MissingPoint(ids[1][0]))
                );
                assert!(!draft.delete_points(&[])?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_quadratic_control_deletion_preserves_neighbor_segments() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            false,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut glyph = Glyph::new("quadratic-delete");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, "open start"),
            point(0.0, 80.0, PointType::OffCurve, "open a"),
            point(80.0, 80.0, PointType::OffCurve, "open b"),
            point(160.0, 80.0, PointType::OffCurve, "open c"),
            point(160.0, 0.0, PointType::QCurve, "open end"),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(200.0, 0.0, PointType::OffCurve, "closed a"),
            point(280.0, 80.0, PointType::OffCurve, "closed b"),
            point(360.0, 0.0, PointType::OffCurve, "closed c"),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("QuadraticDelete.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let ids: Vec<Vec<_>> = project
        .document_layer("quadratic-delete", &layer_id)
        .unwrap()
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();

    project
        .edit_document_layer("quadratic-delete", &layer_id, |draft| {
            assert!(draft.delete_points(&[ids[0][2], ids[1][0]])?);
            Ok(())
        })
        .unwrap();

    let segments = runebender::outline::segment_ops::ordinary_layer_segments(
        project
            .document_layer("quadratic-delete", &layer_id)
            .unwrap(),
    );
    let expected = [
        kurbo::PathSeg::Quad(kurbo::QuadBez::new((0.0, 0.0), (0.0, 80.0), (40.0, 80.0))),
        kurbo::PathSeg::Line(kurbo::Line::new((40.0, 80.0), (120.0, 80.0))),
        kurbo::PathSeg::Quad(kurbo::QuadBez::new(
            (120.0, 80.0),
            (160.0, 80.0),
            (160.0, 0.0),
        )),
        kurbo::PathSeg::Line(kurbo::Line::new((280.0, 0.0), (240.0, 40.0))),
        kurbo::PathSeg::Quad(kurbo::QuadBez::new(
            (240.0, 40.0),
            (280.0, 80.0),
            (320.0, 40.0),
        )),
        kurbo::PathSeg::Quad(kurbo::QuadBez::new(
            (320.0, 40.0),
            (360.0, 0.0),
            (280.0, 0.0),
        )),
    ];
    assert_eq!(
        segments
            .iter()
            .map(|segment| segment.seg)
            .collect::<Vec<_>>(),
        expected,
        "quadratic control deletion changed neighboring segments"
    );

    let layer = project
        .document_layer("quadratic-delete", &layer_id)
        .unwrap();
    let points: Vec<Vec<_>> = layer
        .contours()
        .map(|contour| contour.points().collect())
        .collect();
    assert_eq!(points[0][1].id(), ids[0][1]);
    assert_eq!(points[0][4].id(), ids[0][3]);
    assert_eq!(points[0][1].name(), Some("open a"));
    assert_eq!(points[0][4].name(), Some("open c"));
    assert_eq!(points[1][2].id(), ids[1][1]);
    assert_eq!(points[1][3].id(), ids[1][2]);
    assert_eq!(points[1][2].name(), Some("closed b"));
    assert_eq!(points[1][3].name(), Some("closed c"));
    assert!(
        points
            .iter()
            .flatten()
            .filter(|point| !ids.iter().flatten().any(|id| *id == point.id()))
            .all(|point| point.name().is_none())
    );
    let live_ids: Vec<_> = points.iter().flatten().map(|point| point.id()).collect();
    assert_eq!(
        live_ids.len(),
        live_ids.iter().collect::<HashSet<_>>().len()
    );
}

#[test]
fn canonical_point_deletion_is_atomic_across_contours() {
    let point = |x, y, typ| ContourPoint::new(x, y, typ, false, None, None);
    let mut glyph = Glyph::new("atomic-delete");
    glyph.contours.push(Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move),
            point(100.0, 0.0, PointType::Line),
        ],
        None,
    ));
    glyph.contours.push(Contour::new(
        vec![
            point(f64::MAX, 100.0, PointType::OffCurve),
            point(f64::MAX, 200.0, PointType::OffCurve),
            point(0.0, 100.0, PointType::OffCurve),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        PathBuf::from("AtomicDelete.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let ids: Vec<Vec<_>> = project
        .document_layer("atomic-delete", &layer_id)
        .unwrap()
        .contours()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();

    assert_eq!(
        project
            .edit_document_layer("atomic-delete", &layer_id, |draft| {
                assert_eq!(
                    draft.delete_points(&[ids[0][1], ids[1][0]]),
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
