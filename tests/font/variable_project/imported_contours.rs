// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn imported_contour_append_and_replace_are_atomic_and_persistable() {
    let scratch = tempfile::tempdir().unwrap();
    let source_path = scratch.path().join("ImportedContours.ufo");
    let point = |x: f64, y: f64, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            PointType::Line,
            false,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(&format!("point-{label}")).unwrap()),
        );
        point.replace_lib(plist::Dictionary::from_iter([(
            String::from("owner"),
            plist::Value::String(label.into()),
        )]));
        point
    };
    let mut original = Contour::new(
        vec![
            point(0.0, 0.0, "original-a"),
            point(100.0, 0.0, "original-b"),
            point(50.0, 100.0, "original-c"),
        ],
        Some(norad::Identifier::new("contour-original").unwrap()),
    );
    original.replace_lib(plist::Dictionary::from_iter([(
        String::from("owner"),
        plist::Value::String("original".into()),
    )]));
    let mut glyph = Glyph::new("A");
    glyph.width = 500.25;
    glyph.contours.push(original);
    glyph.components.push(Component::new(
        Name::new("B").unwrap(),
        norad::AffineTransform::default(),
        Some(norad::Identifier::new("surviving-component").unwrap()),
    ));
    glyph.anchors.push(Anchor::new(
        50.0,
        700.0,
        Some(Name::new("top").unwrap()),
        None,
        None,
    ));
    glyph.guidelines.push(norad::Guideline::new(
        norad::Line::Vertical(42.0),
        Some(Name::new("import guard").unwrap()),
        None,
        Some(norad::Identifier::new("surviving-guideline").unwrap()),
    ));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("B"));
    font.default_layer_mut().insert_glyph(glyph);
    font.save(&source_path).unwrap();

    let mut project = Project::load(&source_path).unwrap();
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let before = project.document_layer("A", &layer).unwrap();
    let original_contour_id = before.contours().next().unwrap().id();
    let original_point_ids = before
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect::<Vec<_>>();
    let exact = project.encode_ufo_source(SourceId(0)).unwrap();
    let exact_contours = exact.get_glyph("A").unwrap().contours.clone();
    let exact_import = runebender::formats::ufo::decode_contours(&exact_contours).unwrap();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("A", &layer, |draft| {
                assert!(!draft.replace_imported_contours(exact_import)?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    let unchanged = project.document_layer("A", &layer).unwrap();
    assert_eq!(
        unchanged.contours().next().unwrap().id(),
        original_contour_id
    );
    assert_eq!(
        unchanged
            .contours()
            .next()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        original_point_ids
    );

    let mut imported = Contour::new(
        vec![
            point(200.0, 10.0, "imported-a"),
            point(300.0, 10.0, "imported-b"),
            point(250.0, 120.0, "imported-c"),
        ],
        Some(norad::Identifier::new("contour-imported").unwrap()),
    );
    imported.replace_lib(plist::Dictionary::from_iter([(
        String::from("owner"),
        plist::Value::String("imported".into()),
    )]));
    let mut invalid = imported.clone();
    invalid.points[1].x = f64::NAN;
    let snapshot = project.document_snapshot();
    assert!(runebender::formats::ufo::decode_contours(&[imported.clone(), invalid]).is_err());
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);

    let malformed = Contour::new(
        vec![
            ContourPoint::new(0.0, 0.0, PointType::Move, false, None, None),
            ContourPoint::new(10.0, 10.0, PointType::Move, false, None, None),
        ],
        None,
    );
    let mut duplicate_identifier = imported.clone();
    duplicate_identifier.replace_identifier(norad::Identifier::new("surviving-component").unwrap());
    let mut guideline_identifier = imported.clone();
    guideline_identifier.replace_identifier(norad::Identifier::new("surviving-guideline").unwrap());
    let before = project.document_snapshot();
    let before_revision = project.document_revision();
    assert!(runebender::formats::ufo::decode_contours(&[malformed]).is_err());
    assert_eq!(project.document_snapshot(), before);
    assert_eq!(project.document_revision(), before_revision);
    for invalid in [duplicate_identifier, guideline_identifier] {
        let before = project.document_snapshot();
        let before_revision = project.document_revision();
        let decoded = runebender::formats::ufo::decode_contours(std::slice::from_ref(&invalid))
            .expect("the standalone contour is valid");
        assert_eq!(
            project.edit_document_layer("A", &layer, |draft| {
                draft.append_imported_contours(decoded)?;
                Ok(())
            }),
            Err(runebender::font::DocumentEditError::InvalidLayerMetadata)
        );
        assert_eq!(project.document_snapshot(), before);
        assert_eq!(project.document_revision(), before_revision);
        let decoded = runebender::formats::ufo::decode_contours(std::slice::from_ref(&invalid))
            .expect("the standalone contour is valid");
        assert_eq!(
            project.edit_document_layer("A", &layer, |draft| {
                draft.replace_imported_contours(decoded)?;
                Ok(())
            }),
            Err(runebender::font::DocumentEditError::InvalidLayerMetadata)
        );
        assert_eq!(project.document_snapshot(), before);
        assert_eq!(project.document_revision(), before_revision);
    }

    let mut pasted = None;
    let imported_payload = runebender::formats::ufo::decode_contours(&[imported.clone()]).unwrap();
    let DocumentEditOutcome::Changed { change, .. } = project
        .edit_document_layer("A", &layer, |draft| {
            pasted = Some(draft.append_imported_contours(imported_payload)?);
            Ok(())
        })
        .unwrap()
    else {
        panic!("imported contour append did not commit")
    };
    assert!(change.geometry_changed());
    let pasted = pasted.unwrap();
    assert_eq!(pasted.contours.len(), 1);
    assert_eq!(pasted.points.len(), 3);
    let appended = project.document_layer("A", &layer).unwrap();
    let appended_contours = appended.contours().collect::<Vec<_>>();
    assert_eq!(appended_contours[0].id(), original_contour_id);
    assert_eq!(appended_contours[1].id(), pasted.contours[0]);
    assert!(
        pasted
            .points
            .iter()
            .all(|id| !original_point_ids.contains(id))
    );
    assert_eq!(
        project.encode_ufo_layer("A", &layer).unwrap().contours[1],
        imported
    );

    let reusable = runebender::formats::ufo::decode_contours(&[Contour::new(
        vec![
            ContourPoint::new(400.0, 0.0, PointType::Line, false, None, None),
            ContourPoint::new(450.0, 100.0, PointType::Line, false, None, None),
            ContourPoint::new(500.0, 0.0, PointType::Line, false, None, None),
        ],
        None,
    )])
    .unwrap();
    let mut reused = Vec::new();
    project
        .edit_document_layer("A", &layer, |draft| {
            reused.push(draft.append_imported_contours(reusable.clone())?);
            reused.push(draft.append_imported_contours(reusable)?);
            Ok(())
        })
        .unwrap();
    assert_ne!(reused[0].contours, reused[1].contours);
    assert!(
        reused[0]
            .points
            .iter()
            .all(|point| !reused[1].points.contains(point))
    );
    let first = reused[0].points[0];
    let second = reused[1].points[0];
    let second_before = project
        .document_layer("A", &layer)
        .unwrap()
        .contours()
        .flat_map(|contour| contour.points())
        .find(|point| point.id() == second)
        .unwrap()
        .position();
    project
        .edit_document_layer("A", &layer, |draft| {
            draft.set_point_position(first, kurbo::Point::new(425.0, 25.0))?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        project
            .document_layer("A", &layer)
            .unwrap()
            .contours()
            .flat_map(|contour| contour.points())
            .find(|point| point.id() == second)
            .unwrap()
            .position(),
        second_before,
        "reusing one decoded payload must not alias later point edits"
    );

    let mut replacement = imported.clone();
    replacement.points[0].x = 225.0;
    let mut second_replacement = exact_contours[0].clone();
    second_replacement.points[0].x = -25.0;
    let replacement_payload = runebender::formats::ufo::decode_contours(&[
        replacement.clone(),
        second_replacement.clone(),
    ])
    .unwrap();
    assert!(matches!(
        project
            .edit_document_layer("A", &layer, |draft| {
                assert!(draft.replace_imported_contours(replacement_payload)?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Changed { .. }
    ));
    let replaced = project.document_layer("A", &layer).unwrap();
    assert_eq!(replaced.width(), 500.25);
    assert_eq!(replaced.components().count(), 1);
    assert_eq!(replaced.anchors().count(), 1);
    assert_ne!(replaced.contours().next().unwrap().id(), pasted.contours[0]);
    assert_eq!(
        replaced
            .shapes()
            .map(|shape| matches!(shape, runebender::font::LayerShapeView::Contour(_)))
            .collect::<Vec<_>>(),
        [true, false, true],
        "equal-count replacement changed contour/component paint order"
    );
    assert_eq!(
        project.encode_ufo_layer("A", &layer).unwrap().contours,
        [replacement, second_replacement]
    );

    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let reloaded_glyph = reloaded.encode_ufo_layer("A", &reloaded_layer).unwrap();
    assert_eq!(reloaded_glyph.width, 500.25);
    assert_eq!(
        reloaded_glyph.contours,
        project.encode_ufo_layer("A", &layer).unwrap().contours
    );
    assert_eq!(reloaded_glyph.components.len(), 1);
    assert_eq!(reloaded_glyph.anchors.len(), 1);
}
