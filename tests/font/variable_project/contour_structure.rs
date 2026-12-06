// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_contour_reversal_preserves_identities_metadata_and_storage() {
    use kurbo::Shape as _;

    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            typ == PointType::Curve || typ == PointType::QCurve,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut first = Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, "open-start"),
            point(20.0, 60.0, PointType::OffCurve, "open-cubic-a"),
            point(60.0, 60.0, PointType::OffCurve, "open-cubic-b"),
            point(80.0, 0.0, PointType::Curve, "open-cubic-end"),
            point(100.0, -40.0, PointType::OffCurve, "open-quad"),
            point(120.0, 0.0, PointType::QCurve, "open-quad-end"),
            point(160.0, 0.0, PointType::Line, "open-line-end"),
        ],
        Some(norad::Identifier::new("open-contour").unwrap()),
    );
    first.replace_lib(object_lib("open-contour"));
    let mut second = Contour::new(
        vec![
            point(200.0, 0.0, PointType::Line, "closed-start"),
            point(240.0, 80.0, PointType::OffCurve, "closed-cubic-a"),
            point(300.0, 80.0, PointType::OffCurve, "closed-cubic-b"),
            point(340.0, 0.0, PointType::Curve, "closed-cubic-end"),
            point(300.0, -60.0, PointType::OffCurve, "closed-quad"),
            point(240.0, -60.0, PointType::QCurve, "closed-quad-end"),
        ],
        Some(norad::Identifier::new("closed-contour").unwrap()),
    );
    second.replace_lib(object_lib("closed-contour"));
    let mut third = Contour::new(
        vec![
            point(400.0, 0.0, PointType::OffCurve, "implied-a"),
            point(450.0, 100.0, PointType::OffCurve, "implied-b"),
            point(500.0, 0.0, PointType::OffCurve, "implied-c"),
        ],
        Some(norad::Identifier::new("implied-contour").unwrap()),
    );
    third.replace_lib(object_lib("implied-contour"));
    let mut glyph = Glyph::new("reverse-contours");
    glyph.contours = vec![first, second, third];
    let source = glyph.clone();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("ReverseContours.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let original = project.document_snapshot();
    let layer = project
        .document_layer("reverse-contours", &layer_id)
        .unwrap();
    let contours: Vec<_> = layer.contours().collect();
    let contour_ids: Vec<_> = contours.iter().map(|contour| contour.id()).collect();
    let point_ids: Vec<Vec<_>> = contours
        .iter()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let before_paths: Vec<_> = contours
        .iter()
        .map(|contour| runebender::outline::glyph_paths::ordinary_contour_to_bezpath(*contour))
        .collect();

    project
        .edit_document_layer("reverse-contours", &layer_id, |draft| {
            assert!(draft.reverse_contours(&[point_ids[0][2], point_ids[1][1]])?);
            Ok(())
        })
        .unwrap();

    let layer = project
        .document_layer("reverse-contours", &layer_id)
        .unwrap();
    let reversed: Vec<_> = layer.contours().collect();
    assert_eq!(
        reversed
            .iter()
            .map(|contour| contour.id())
            .collect::<Vec<_>>(),
        contour_ids
    );
    assert_eq!(
        reversed[0]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        point_ids[0].iter().copied().rev().collect::<Vec<_>>()
    );
    assert_eq!(
        reversed[1]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        std::iter::once(point_ids[1][0])
            .chain(point_ids[1][1..].iter().copied().rev())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        reversed[2]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        point_ids[2]
    );
    for index in 0..2 {
        assert_eq!(
            runebender::outline::glyph_paths::ordinary_contour_to_bezpath(reversed[index]),
            before_paths[index].reverse_subpaths()
        );
    }
    assert_eq!(
        runebender::outline::glyph_paths::ordinary_contour_to_bezpath(reversed[2]),
        before_paths[2]
    );
    let projected = project
        .encode_ufo_layer("reverse-contours", &layer_id)
        .unwrap();
    for contour in &projected.contours {
        let source_contour = source
            .contours
            .iter()
            .find(|candidate| candidate.identifier() == contour.identifier())
            .unwrap();
        assert_eq!(contour.lib(), source_contour.lib());
        for point in &contour.points {
            let source_point = source_contour
                .points
                .iter()
                .find(|candidate| candidate.name == point.name)
                .unwrap();
            assert_eq!(point.identifier(), source_point.identifier());
            assert_eq!(point.lib(), source_point.lib());
        }
    }

    project
        .edit_document_layer("reverse-contours", &layer_id, |draft| {
            assert!(draft.reverse_contours(&[point_ids[0][2], point_ids[1][1]])?);
            Ok(())
        })
        .unwrap();
    assert_eq!(project.document_snapshot(), original);

    project
        .edit_document_layer("reverse-contours", &layer_id, |draft| {
            assert!(draft.reverse_contours(&[])?);
            Ok(())
        })
        .unwrap();
    let reversed_all: Vec<_> = project
        .document_layer("reverse-contours", &layer_id)
        .unwrap()
        .contours()
        .collect();
    for index in 0..2 {
        assert_eq!(
            runebender::outline::glyph_paths::ordinary_contour_to_bezpath(reversed_all[index]),
            before_paths[index].reverse_subpaths()
        );
    }
    let implied = runebender::outline::glyph_paths::ordinary_contour_to_bezpath(reversed_all[2]);
    assert!((implied.area() + before_paths[2].area()).abs() < 1e-9);

    project
        .edit_document_layer("reverse-contours", &layer_id, |draft| {
            assert!(draft.delete_points(&point_ids[2])?);
            Ok(())
        })
        .unwrap();
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("reverse-contours", &layer_id, |draft| {
                assert_eq!(
                    draft.reverse_contours(&[point_ids[2][0]]),
                    Err(runebender::font::DocumentEditError::MissingPoint(
                        point_ids[2][0],
                    ))
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
}

#[test]
fn canonical_contour_reversal_reports_symmetric_noop() {
    let mut glyph = Glyph::new("symmetric-reversal");
    glyph.contours.push(Contour::new(
        vec![
            ContourPoint::new(0.0, 0.0, PointType::OffCurve, false, None, None),
            ContourPoint::new(100.0, 100.0, PointType::OffCurve, false, None, None),
        ],
        None,
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        PathBuf::from("SymmetricReversal.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let point_ids: Vec<_> = project
        .document_layer("symmetric-reversal", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();

    assert_eq!(
        project
            .edit_document_layer("symmetric-reversal", &layer_id, |draft| {
                assert!(!draft.reverse_contours(&[point_ids[0]])?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_contour_start_reorders_without_replacing_points() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            typ == PointType::Curve,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut closed = Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line, "closed-a"),
            point(30.0, 80.0, PointType::OffCurve, "closed-control-a"),
            point(90.0, 80.0, PointType::OffCurve, "closed-control-b"),
            point(120.0, 0.0, PointType::Curve, "closed-b"),
            point(60.0, -60.0, PointType::Line, "closed-c"),
        ],
        Some(norad::Identifier::new("closed-source").unwrap()),
    );
    closed.replace_lib(object_lib("closed-source"));
    let open = Contour::new(
        vec![
            point(200.0, 0.0, PointType::Move, "open-a"),
            point(300.0, 0.0, PointType::Line, "open-b"),
        ],
        None,
    );
    let source = closed.clone();
    let mut glyph = Glyph::new("set-contour-start");
    glyph.contours = vec![closed, open];
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("SetContourStart.ufo"),
    ))
    .expect("valid source fixture");
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("set-contour-start", &layer_id)
        .unwrap();
    let contours: Vec<_> = layer.contours().collect();
    let contour_id = contours[0].id();
    let ids: Vec<Vec<_>> = contours
        .iter()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let before_segments: Vec<_> =
        runebender::outline::glyph_paths::ordinary_contour_to_bezpath(contours[0])
            .segments()
            .collect();

    project
        .edit_document_layer("set-contour-start", &layer_id, |draft| {
            assert!(draft.set_contour_start(ids[0][3])?);
            Ok(())
        })
        .unwrap();

    let layer = project
        .document_layer("set-contour-start", &layer_id)
        .unwrap();
    let reordered = layer.contours().next().unwrap();
    assert_eq!(reordered.id(), contour_id);
    assert_eq!(
        reordered
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        [ids[0][3], ids[0][4], ids[0][0], ids[0][1], ids[0][2]]
    );
    let mut after_segments: Vec<_> =
        runebender::outline::glyph_paths::ordinary_contour_to_bezpath(reordered)
            .segments()
            .collect();
    assert_eq!(after_segments.len(), before_segments.len());
    for segment in before_segments {
        let index = after_segments
            .iter()
            .position(|candidate| *candidate == segment)
            .expect("reordering retained every segment");
        after_segments.remove(index);
    }
    let projected = project
        .encode_ufo_layer("set-contour-start", &layer_id)
        .unwrap();
    for (point, source_index) in projected.contours[0]
        .points
        .iter()
        .zip([3_usize, 4, 0, 1, 2])
    {
        let source_point = &source.points[source_index];
        assert_eq!(point.name, source_point.name);
        assert_eq!(point.identifier(), source_point.identifier());
        assert_eq!(point.lib(), source_point.lib());
    }
    assert_eq!(projected.contours[0].identifier(), source.identifier());
    assert_eq!(projected.contours[0].lib(), source.lib());

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("set-contour-start", &layer_id, |draft| {
                assert!(!draft.set_contour_start(ids[0][3])?);
                assert!(!draft.set_contour_start(ids[0][1])?);
                assert!(!draft.set_contour_start(ids[1][1])?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
}

#[test]
fn canonical_contour_open_close_produces_persistable_topology() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, typ, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            typ,
            typ == PointType::Curve || typ == PointType::QCurve,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let mut cubic = Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line, "cubic-a"),
            point(30.0, 80.0, PointType::OffCurve, "cubic-control-a"),
            point(90.0, 80.0, PointType::OffCurve, "cubic-control-b"),
            point(120.0, 0.0, PointType::Curve, "cubic-b"),
            point(60.0, -60.0, PointType::Line, "cubic-c"),
        ],
        Some(norad::Identifier::new("cubic-toggle").unwrap()),
    );
    cubic.replace_lib(object_lib("cubic-toggle"));
    let mut open = Contour::new(
        vec![
            point(200.0, 0.0, PointType::Move, "open-a"),
            point(300.0, 0.0, PointType::Line, "open-b"),
        ],
        Some(norad::Identifier::new("open-toggle").unwrap()),
    );
    open.replace_lib(object_lib("open-toggle"));
    let mut quadratic = Contour::new(
        vec![
            point(400.0, 0.0, PointType::Line, "quadratic-a"),
            point(430.0, 80.0, PointType::OffCurve, "quadratic-control-a"),
            point(490.0, 80.0, PointType::OffCurve, "quadratic-control-b"),
            point(520.0, 0.0, PointType::QCurve, "quadratic-b"),
            point(460.0, -60.0, PointType::Line, "quadratic-c"),
        ],
        Some(norad::Identifier::new("quadratic-toggle").unwrap()),
    );
    quadratic.replace_lib(object_lib("quadratic-toggle"));
    let singleton = Contour::new(vec![point(600.0, 0.0, PointType::Line, "singleton")], None);
    let mut glyph = Glyph::new("toggle-contours");
    glyph.contours = vec![cubic, open, quadratic, singleton];
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("ToggleContours.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("toggle-contours", &layer_id)
        .unwrap();
    let contours: Vec<_> = layer.contours().collect();
    let contour_ids: Vec<_> = contours.iter().map(|contour| contour.id()).collect();
    let ids: Vec<Vec<_>> = contours
        .iter()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("toggle-contours", &layer_id, |draft| {
                assert!(!draft.toggle_contour_open(ids[0][1])?);
                assert!(!draft.toggle_contour_open(ids[3][0])?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);

    project
        .edit_document_layer("toggle-contours", &layer_id, |draft| {
            assert!(draft.toggle_contour_open(ids[0][3])?);
            assert!(draft.toggle_contour_open(ids[1][1])?);
            assert!(draft.toggle_contour_open(ids[2][3])?);
            Ok(())
        })
        .unwrap();
    let layer = project
        .document_layer("toggle-contours", &layer_id)
        .unwrap();
    let toggled: Vec<_> = layer.contours().collect();
    assert_eq!(
        toggled
            .iter()
            .map(|contour| contour.id())
            .collect::<Vec<_>>(),
        contour_ids
    );
    assert!(!toggled[0].is_closed());
    assert!(toggled[1].is_closed());
    assert!(!toggled[2].is_closed());
    for contour in [0_usize, 2] {
        assert_eq!(
            toggled[contour]
                .points()
                .map(|point| point.id())
                .collect::<Vec<_>>(),
            [ids[contour][3], ids[contour][4], ids[contour][0]]
        );
        assert_eq!(
            toggled[contour]
                .points()
                .map(|point| point.name().unwrap())
                .collect::<Vec<_>>(),
            if contour == 0 {
                vec!["cubic-b", "cubic-c", "cubic-a"]
            } else {
                vec!["quadratic-b", "quadratic-c", "quadratic-a"]
            }
        );
    }
    let projected = project
        .encode_ufo_layer("toggle-contours", &layer_id)
        .unwrap();
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("toggle-contours", &reloaded_layer)
            .unwrap()
            .contours,
        projected.contours
    );

    project
        .edit_document_layer("toggle-contours", &layer_id, |draft| {
            assert!(draft.toggle_contour_open(ids[0][0])?);
            assert!(draft.toggle_contour_open(ids[1][1])?);
            assert!(draft.toggle_contour_open(ids[2][0])?);
            Ok(())
        })
        .unwrap();
    let toggled: Vec<_> = project
        .document_layer("toggle-contours", &layer_id)
        .unwrap()
        .contours()
        .collect();
    assert!(toggled[0].is_closed());
    assert!(!toggled[1].is_closed());
    assert!(toggled[2].is_closed());
    let projected = project
        .encode_ufo_layer("toggle-contours", &layer_id)
        .unwrap();
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("toggle-contours", &reloaded_layer)
            .unwrap()
            .contours,
        projected.contours
    );
}
