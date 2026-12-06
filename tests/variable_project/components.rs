// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_component_decomposition_resolves_nested_metadata_safely() {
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
    let mut base_contour = Contour::new(
        vec![
            point(0.0, 0.0, "base-a"),
            point(100.0, 0.0, "base-b"),
            point(100.0, 100.0, "base-c"),
            point(0.0, 100.0, "base-d"),
        ],
        Some(norad::Identifier::new("base-contour").unwrap()),
    );
    base_contour.replace_lib(object_lib("base-contour"));
    let mut base = Glyph::new("base");
    base.contours.push(base_contour.clone());
    let mut middle = Glyph::new("middle");
    middle.components.push(Component::new(
        Name::new("base").unwrap(),
        norad::AffineTransform {
            x_offset: 10.25,
            y_offset: 20.75,
            ..Default::default()
        },
        None,
    ));
    let existing = Contour::new(
        vec![
            point(300.0, 0.0, "existing-a"),
            point(400.0, 0.0, "existing-b"),
            point(400.0, 100.0, "existing-c"),
            point(300.0, 100.0, "existing-d"),
        ],
        Some(norad::Identifier::new("existing-contour").unwrap()),
    );
    let mut target = Glyph::new("decompose-target");
    target.contours.push(existing.clone());
    let mut component = Component::new(
        Name::new("middle").unwrap(),
        norad::AffineTransform {
            x_scale: 1.5,
            y_scale: 0.75,
            x_offset: 5.5,
            y_offset: -7.25,
            ..Default::default()
        },
        Some(norad::Identifier::new("target-component").unwrap()),
    );
    component.replace_lib(object_lib("target-component"));
    target.components.push(component);
    let mut anchor = Anchor::new(
        50.25,
        150.75,
        Some(Name::new("top").unwrap()),
        None,
        Some(norad::Identifier::new("decompose-anchor").unwrap()),
    );
    anchor.replace_lib(object_lib("decompose-anchor"));
    target.anchors.push(anchor.clone());
    let empty_base = Glyph::new("empty-base");
    let mut empty_target = Glyph::new("empty-decompose-target");
    empty_target.components.push(Component::new(
        Name::new("empty-base").unwrap(),
        norad::AffineTransform::default(),
        None,
    ));
    let mut font = Font::new();
    for glyph in [base.clone(), middle, target, empty_base, empty_target] {
        font.default_layer_mut().insert_glyph(glyph);
    }
    let source_path = scratch.path().join("DecomposeComponents.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("decompose-target", &layer_id)
        .unwrap();
    let existing_id = layer.contours().next().unwrap().id();
    let existing_points: Vec<_> = layer
        .contours()
        .next()
        .unwrap()
        .points()
        .map(|point| point.id())
        .collect();
    let anchor_id = layer.anchors().next().unwrap().id();
    let resolved =
        runebender::outline::component_ops::resolved_document_component_contours(layer, |name| {
            project.document_layer(name, &layer_id)
        })
        .unwrap();
    assert_eq!(resolved.len(), 1);
    project
        .edit_document_layer("decompose-target", &layer_id, |draft| {
            assert!(draft.decompose_components(&resolved)?);
            assert!(!draft.decompose_components(&resolved)?);
            Ok(())
        })
        .unwrap();
    let layer = project
        .document_layer("decompose-target", &layer_id)
        .unwrap();
    let contours: Vec<_> = layer.contours().collect();
    assert_eq!(contours.len(), 2);
    assert_eq!(contours[0].id(), existing_id);
    assert_eq!(
        contours[0]
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        existing_points
    );
    assert_ne!(contours[1].id(), existing_id);
    assert!(layer.components().next().is_none());
    assert_eq!(layer.anchors().next().unwrap().id(), anchor_id);
    let projected = project
        .encode_ufo_layer("decompose-target", &layer_id)
        .unwrap();
    assert_eq!(
        projected.contours[1]
            .points
            .iter()
            .map(|point| (point.x, point.y))
            .collect::<Vec<_>>(),
        [(21.0, 8.0), (171.0, 8.0), (171.0, 83.0), (21.0, 83.0)]
    );
    assert_eq!(projected.contours[0], existing);
    assert_eq!(projected.anchors, [anchor.clone()]);
    assert_eq!(projected.contours[1].lib(), base_contour.lib());
    assert_ne!(
        projected.contours[1].identifier(),
        base_contour.identifier()
    );
    for (point, source) in projected.contours[1]
        .points
        .iter()
        .zip(&base_contour.points)
    {
        assert_eq!(point.name, source.name);
        assert_eq!(point.lib(), source.lib());
        assert_ne!(point.identifier(), source.identifier());
    }
    let empty_layer = project
        .document_layer("empty-decompose-target", &layer_id)
        .unwrap();
    let empty_resolved = runebender::outline::component_ops::resolved_document_component_contours(
        empty_layer,
        |name| project.document_layer(name, &layer_id),
    )
    .unwrap();
    assert!(empty_resolved.is_empty());
    project
        .edit_document_layer("empty-decompose-target", &layer_id, |draft| {
            assert!(draft.decompose_components(&empty_resolved)?);
            assert!(!draft.decompose_components(&empty_resolved)?);
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .document_layer("empty-decompose-target", &layer_id)
            .unwrap()
            .components()
            .next()
            .is_none()
    );
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("decompose-target", &reloaded_layer)
            .unwrap(),
        projected
    );
    assert!(
        reloaded
            .encode_ufo_layer("empty-decompose-target", &reloaded_layer)
            .unwrap()
            .components
            .is_empty()
    );
}
