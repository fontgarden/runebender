// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_copy_paste_and_duplicate_assign_fresh_identities() {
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
    let mut first = Contour::new(
        vec![
            point(0.0, 0.0, PointType::Line, "first-a"),
            point(100.0, 0.0, PointType::Line, "first-b"),
            point(50.0, 100.0, PointType::Line, "first-c"),
        ],
        Some(norad::Identifier::new("first-contour").unwrap()),
    );
    first.replace_lib(object_lib("first-contour"));
    let mut second = Contour::new(
        vec![
            point(200.0, 0.0, PointType::Move, "second-a"),
            point(300.0, 0.0, PointType::Line, "second-b"),
        ],
        Some(norad::Identifier::new("second-contour").unwrap()),
    );
    second.replace_lib(object_lib("second-contour"));
    let sources = [first.clone(), second.clone()];
    let mut glyph = Glyph::new("copy-contours");
    glyph.contours = vec![first, second];
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("CopyContours.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project.document_layer("copy-contours", &layer_id).unwrap();
    let original_contours: Vec<_> = layer.contours().collect();
    let original_contour_ids: Vec<_> = original_contours
        .iter()
        .map(|contour| contour.id())
        .collect();
    let original_point_ids: Vec<Vec<_>> = original_contours
        .iter()
        .map(|contour| contour.points().map(|point| point.id()).collect())
        .collect();
    let copied = layer.copy_contours(&[original_point_ids[0][1]]).unwrap();
    assert_eq!(copied.len(), 1);
    assert_eq!(layer.copy_contours(&[]).unwrap().len(), 2);

    let mut pasted = None;
    project
        .edit_document_layer("copy-contours", &layer_id, |draft| {
            pasted = Some(draft.paste_contours(&copied)?);
            Ok(())
        })
        .unwrap();
    let pasted = pasted.unwrap();
    assert_eq!(pasted.contours.len(), 1);
    assert_eq!(pasted.points.len(), 3);

    let mut duplicated = None;
    project
        .edit_document_layer("copy-contours", &layer_id, |draft| {
            duplicated =
                Some(draft.duplicate_contours(
                    &[original_point_ids[1][0]],
                    kurbo::Vec2::new(20.0, 20.0),
                )?);
            Ok(())
        })
        .unwrap();
    let duplicated = duplicated.unwrap();
    assert_eq!(duplicated.contours.len(), 1);
    assert_eq!(duplicated.points.len(), 2);

    let layer = project.document_layer("copy-contours", &layer_id).unwrap();
    let contours: Vec<_> = layer.contours().collect();
    assert_eq!(contours.len(), 4);
    assert_eq!(contours[0].id(), original_contour_ids[0]);
    assert_eq!(contours[1].id(), original_contour_ids[1]);
    assert_eq!(contours[2].id(), pasted.contours[0]);
    assert_eq!(contours[3].id(), duplicated.contours[0]);
    assert_eq!(
        contours[2]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        pasted.points
    );
    assert_eq!(
        contours[3]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        duplicated.points
    );
    let all_ids: Vec<_> = contours
        .iter()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect();
    assert_eq!(all_ids.len(), all_ids.iter().collect::<HashSet<_>>().len());
    assert_eq!(
        contours[3]
            .points()
            .map(|point| point.position())
            .collect::<Vec<_>>(),
        [
            kurbo::Point::new(220.0, 20.0),
            kurbo::Point::new(320.0, 20.0)
        ]
    );

    let projected = project
        .encode_ufo_layer("copy-contours", &layer_id)
        .unwrap();
    for (output_index, source_index) in [(2_usize, 0_usize), (3, 1)] {
        let output = &projected.contours[output_index];
        let source = &sources[source_index];
        assert!(output.identifier().is_some());
        assert_ne!(output.identifier(), source.identifier());
        assert_eq!(output.lib(), source.lib());
        for (point, source_point) in output.points.iter().zip(&source.points) {
            assert_eq!(point.name, source_point.name);
            assert!(point.identifier().is_some());
            assert_ne!(point.identifier(), source_point.identifier());
            assert_eq!(point.lib(), source_point.lib());
        }
    }
    assert_ne!(
        projected.contours[2].identifier(),
        projected.contours[3].identifier()
    );
    for (point, source_point) in projected.contours[3].points.iter().zip(&sources[1].points) {
        assert_eq!(
            (point.x, point.y),
            (source_point.x + 20.0, source_point.y + 20.0)
        );
    }
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("copy-contours", &reloaded_layer)
            .unwrap()
            .contours,
        projected.contours
    );

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("copy-contours", &layer_id, |draft| {
                assert_eq!(
                    draft.paste_contours(&[])?,
                    runebender::font::PastedContours::default()
                );
                assert_eq!(
                    draft.duplicate_contours(&[], kurbo::Vec2::new(20.0, 20.0))?,
                    runebender::font::PastedContours::default()
                );
                assert_eq!(
                    draft.duplicate_contours(
                        &[original_point_ids[0][0]],
                        kurbo::Vec2::new(f64::INFINITY, f64::INFINITY),
                    ),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);
}

#[test]
fn canonical_hyper_copy_duplicate_and_decomposition_retain_editable_kind() {
    let scratch = tempfile::tempdir().unwrap();
    let hyper_contour = Contour::new(
        [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
            .into_iter()
            .map(|(x, y)| ContourPoint::new(x, y, PointType::Curve, true, None, None))
            .collect(),
        Some(norad::Identifier::new("review-hyperbezier").unwrap()),
    );
    let mut copy_glyph = Glyph::new("hyper-copy");
    copy_glyph.contours.push(hyper_contour.clone());
    let mut base = Glyph::new("hyper-base");
    base.contours.push(hyper_contour);
    let mut target = Glyph::new("hyper-components");
    for x_offset in [0.0, 200.0] {
        target.components.push(Component::new(
            Name::new("hyper-base").unwrap(),
            norad::AffineTransform {
                x_offset,
                ..Default::default()
            },
            None,
        ));
    }
    let mut font = Font::new();
    for glyph in [copy_glyph, base, target] {
        font.default_layer_mut().insert_glyph(glyph);
    }
    let source_path = scratch.path().join("HyperCopies.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();

    let layer = project.document_layer("hyper-copy", &layer_id).unwrap();
    let original = layer.contours().next().unwrap();
    let original_point = original.points().next().unwrap().id();
    let copied = layer.copy_contours(&[]).unwrap();
    assert!(original.is_hyper());
    project
        .edit_document_layer("hyper-copy", &layer_id, |draft| {
            assert_eq!(draft.paste_contours(&copied)?.contours.len(), 1);
            assert_eq!(
                draft
                    .duplicate_contours(&[original_point], kurbo::Vec2::new(20.0, 20.0))?
                    .contours
                    .len(),
                1
            );
            Ok(())
        })
        .unwrap();
    let copied_layer = project.document_layer("hyper-copy", &layer_id).unwrap();
    assert_eq!(copied_layer.contours().count(), 3);
    for contour in copied_layer.contours() {
        assert!(contour.is_hyper());
        assert!(
            runebender::outline::path::Path::from_document_contour(contour)
                .to_bezpath()
                .elements()
                .iter()
                .any(|element| matches!(element, kurbo::PathEl::CurveTo(..)))
        );
    }
    let projected_copy = project.encode_ufo_layer("hyper-copy", &layer_id).unwrap();
    let identifiers: Vec<_> = projected_copy
        .contours
        .iter()
        .map(|contour| contour.identifier().unwrap().as_ref().to_owned())
        .collect();
    assert_eq!(
        identifiers.len(),
        identifiers.iter().collect::<HashSet<_>>().len()
    );
    assert!(
        identifiers
            .iter()
            .all(|identifier| identifier.contains("hyper"))
    );

    let target_layer = project
        .document_layer("hyper-components", &layer_id)
        .unwrap();
    let resolved = runebender::outline::component_ops::resolved_document_component_contours(
        target_layer,
        |name| project.document_layer(name, &layer_id),
    )
    .unwrap();
    assert_eq!(resolved.len(), 2);
    project
        .edit_document_layer("hyper-components", &layer_id, |draft| {
            assert!(draft.decompose_components(&resolved)?);
            Ok(())
        })
        .unwrap();
    let target_layer = project
        .document_layer("hyper-components", &layer_id)
        .unwrap();
    assert_eq!(target_layer.contours().count(), 2);
    assert!(target_layer.contours().all(|contour| contour.is_hyper()));
    let projected_target = project
        .encode_ufo_layer("hyper-components", &layer_id)
        .unwrap();
    assert_eq!(projected_target.contours.len(), 2);
    assert_ne!(
        projected_target.contours[0].identifier(),
        projected_target.contours[1].identifier()
    );
    assert!(projected_target.contours.iter().all(|contour| {
        contour
            .identifier()
            .is_some_and(|identifier| identifier.as_ref().contains("hyper"))
    }));

    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert!(
        reloaded
            .document_layer("hyper-copy", &reloaded_layer)
            .unwrap()
            .contours()
            .all(|contour| contour.is_hyper())
    );
    assert!(
        reloaded
            .document_layer("hyper-components", &reloaded_layer)
            .unwrap()
            .contours()
            .all(|contour| contour.is_hyper())
    );
}

#[test]
fn canonical_hyper_conversion_replaces_only_selected_topology() {
    let scratch = tempfile::tempdir().unwrap();
    let hyper = |offset: f64, label: &str| {
        let mut contour = Contour::new(
            [
                (offset, 0.0),
                (offset + 100.0, 0.0),
                (offset + 100.0, 100.0),
                (offset, 100.0),
            ]
            .into_iter()
            .map(|(x, y)| {
                ContourPoint::new(
                    x,
                    y,
                    PointType::Curve,
                    true,
                    Some(Name::new(label).unwrap()),
                    None,
                )
            })
            .collect(),
            Some(norad::Identifier::new(&format!("{label}-hyperbezier")).unwrap()),
        );
        contour.replace_lib(object_lib(label));
        contour
    };
    let mut glyph = Glyph::new("hyper-conversion");
    glyph.contours = vec![hyper(0.0, "selected"), hyper(300.0, "untouched")];
    let untouched_source = glyph.contours[1].clone();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let mut foreign = Glyph::new("foreign");
    foreign.contours.push(hyper(600.0, "foreign"));
    font.default_layer_mut().insert_glyph(foreign);
    let source_path = scratch.path().join("HyperConversion.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let before = project
        .document_layer("hyper-conversion", &layer_id)
        .unwrap();
    let contours: Vec<_> = before.contours().collect();
    let selected = contours[0].points().next().unwrap().id();
    let selected_contour = contours[0].id();
    let untouched_contour = contours[1].id();
    let untouched_points: Vec<_> = contours[1].points().map(|point| point.id()).collect();

    project
        .edit_document_layer("hyper-conversion", &layer_id, |draft| {
            assert!(draft.convert_hyper_to_cubic(&[selected])?);
            Ok(())
        })
        .unwrap();
    let converted = project
        .document_layer("hyper-conversion", &layer_id)
        .unwrap();
    let contours: Vec<_> = converted.contours().collect();
    assert!(!contours[0].is_hyper());
    assert_ne!(contours[0].id(), selected_contour);
    assert_eq!(contours[1].id(), untouched_contour);
    assert_eq!(
        contours[1]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        untouched_points
    );
    let projected = project
        .encode_ufo_layer("hyper-conversion", &layer_id)
        .unwrap();
    assert!(!codec_contour_path(&projected.contours[0]).is_empty());
    assert!(
        projected.contours[0].identifier().is_none()
            && projected.contours[0].lib().is_none()
            && projected.contours[0].points.iter().all(|point| {
                point.name.is_none() && point.identifier().is_none() && point.lib().is_none()
            })
    );
    assert_eq!(projected.contours[1], untouched_source);

    let snapshot = project.document_snapshot();
    let foreign = project
        .document_layer("foreign", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap()
        .id();
    assert_eq!(
        project.edit_document_layer("hyper-conversion", &layer_id, |draft| {
            draft.convert_hyper_to_cubic(&[foreign])?;
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::MissingPoint(foreign))
    );
    assert_eq!(project.document_snapshot(), snapshot);

    project
        .edit_document_layer("hyper-conversion", &layer_id, |draft| {
            assert!(draft.convert_hyper_to_cubic(&[])?);
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .document_layer("hyper-conversion", &layer_id)
            .unwrap()
            .contours()
            .all(|contour| !contour.is_hyper())
    );
    let projected = project
        .encode_ufo_layer("hyper-conversion", &layer_id)
        .unwrap();
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("hyper-conversion", &reloaded_layer)
            .unwrap(),
        projected
    );
}
