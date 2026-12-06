// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_filter_effects_replace_only_targeted_topology() {
    let scratch = tempfile::tempdir().unwrap();
    let point = |x, y, kind, label: &str| {
        let mut point = ContourPoint::new(
            x,
            y,
            kind,
            false,
            Some(Name::new(label).unwrap()),
            Some(norad::Identifier::new(label).unwrap()),
        );
        point.replace_lib(object_lib(label));
        point
    };
    let square = |x: f64, label: &str| {
        let mut contour = Contour::new(
            vec![
                point(x, 0.0, PointType::Line, &format!("{label}-a")),
                point(x + 100.0, 0.0, PointType::Line, &format!("{label}-b")),
                point(x + 100.0, 100.0, PointType::Line, &format!("{label}-c")),
                point(x, 100.0, PointType::Line, &format!("{label}-d")),
            ],
            Some(norad::Identifier::new(label).unwrap()),
        );
        contour.replace_lib(object_lib(label));
        contour
    };
    let mut stroke = Glyph::new("effect-stroke");
    let mut skeleton = Contour::new(
        vec![
            point(0.0, 0.0, PointType::Move, "stroke-a"),
            point(100.0, 0.0, PointType::Line, "stroke-b"),
        ],
        Some(norad::Identifier::new("stroke-source").unwrap()),
    );
    skeleton.replace_lib(object_lib("stroke-source"));
    stroke.contours = vec![skeleton, square(300.0, "stroke-untouched")];
    let mut component = Component::new(
        Name::new("effect-base").unwrap(),
        norad::AffineTransform::default(),
        Some(norad::Identifier::new("effect-component").unwrap()),
    );
    component.replace_lib(object_lib("effect-component"));
    stroke.components.push(component.clone());
    let mut anchor = Anchor::new(
        50.0,
        150.0,
        Some(Name::new("top").unwrap()),
        None,
        Some(norad::Identifier::new("effect-anchor").unwrap()),
    );
    anchor.replace_lib(object_lib("effect-anchor"));
    stroke.anchors.push(anchor.clone());
    let mut offset = Glyph::new("effect-offset");
    offset.contours.push(square(0.0, "offset-source"));
    let mut extrude = Glyph::new("effect-extrude");
    extrude.contours.push(square(0.0, "extrude-source"));
    let mut roughen = Glyph::new("effect-roughen");
    roughen.contours = vec![
        square(0.0, "roughen-source"),
        square(300.0, "roughen-untouched"),
    ];
    let mut hyper = Glyph::new("effect-hyper");
    hyper.contours.push(Contour::new(
        [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
            .into_iter()
            .map(|(x, y)| ContourPoint::new(x, y, PointType::Curve, true, None, None))
            .collect(),
        Some(norad::Identifier::new("effect-hyperbezier").unwrap()),
    ));
    let base = Glyph::new("effect-base");
    let stroke_untouched = stroke.contours[1].clone();

    let mut font = Font::new();
    for glyph in [stroke, offset, extrude, roughen, hyper, base] {
        font.default_layer_mut().insert_glyph(glyph);
    }
    let source_path = scratch.path().join("CanonicalEffects.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();

    let stroke_layer = project.document_layer("effect-stroke", &layer_id).unwrap();
    let stroke_contours: Vec<_> = stroke_layer.contours().collect();
    let stroke_target = stroke_contours[0].points().next().unwrap().id();
    let stroke_old_id = stroke_contours[0].id();
    let stroke_untouched_id = stroke_contours[1].id();
    let stroke_untouched_points: Vec<_> = stroke_contours[1]
        .points()
        .map(|point| point.id())
        .collect();
    let component_id = stroke_layer.components().next().unwrap().id();
    let anchor_id = stroke_layer.anchors().next().unwrap().id();
    project
        .edit_document_layer("effect-stroke", &layer_id, |draft| {
            assert!(draft.expand_stroke(&[stroke_target], 40.0)?);
            Ok(())
        })
        .unwrap();

    let rough_layer = project.document_layer("effect-roughen", &layer_id).unwrap();
    let rough_contours: Vec<_> = rough_layer.contours().collect();
    let rough_target = rough_contours[0].points().next().unwrap().id();
    let rough_old_id = rough_contours[0].id();
    let rough_untouched_id = rough_contours[1].id();
    project
        .edit_document_layer("effect-roughen", &layer_id, |draft| {
            assert!(draft.roughen_contours(&[rough_target], 10.0, 4.0, 4.0, 7)?);
            Ok(())
        })
        .unwrap();
    project
        .edit_document_layer("effect-offset", &layer_id, |draft| {
            assert!(draft.offset_contours(10.0)?);
            Ok(())
        })
        .unwrap();
    project
        .edit_document_layer("effect-extrude", &layer_id, |draft| {
            assert!(draft.extrude_contours(40.0, 30.0, false)?);
            Ok(())
        })
        .unwrap();
    project
        .edit_document_layer("effect-hyper", &layer_id, |draft| {
            assert!(draft.offset_contours(10.0)?);
            Ok(())
        })
        .unwrap();

    for name in [
        "effect-stroke",
        "effect-offset",
        "effect-extrude",
        "effect-roughen",
        "effect-hyper",
    ] {
        assert!(
            !codec_contours_path(&project.encode_ufo_layer(name, &layer_id).unwrap()).is_empty()
        );
    }
    let stroke_layer = project.document_layer("effect-stroke", &layer_id).unwrap();
    let stroke_contours: Vec<_> = stroke_layer.contours().collect();
    assert!(
        stroke_contours[..stroke_contours.len() - 1]
            .iter()
            .all(|contour| contour.id() != stroke_old_id)
    );
    assert_eq!(stroke_contours.last().unwrap().id(), stroke_untouched_id);
    assert_eq!(
        stroke_contours
            .last()
            .unwrap()
            .points()
            .map(|point| point.id())
            .collect::<Vec<_>>(),
        stroke_untouched_points
    );
    assert_eq!(stroke_layer.components().next().unwrap().id(), component_id);
    assert_eq!(stroke_layer.anchors().next().unwrap().id(), anchor_id);
    let projected_stroke = project
        .encode_ufo_layer("effect-stroke", &layer_id)
        .unwrap();
    assert_eq!(projected_stroke.components, [component]);
    assert_eq!(projected_stroke.anchors, [anchor]);
    assert_eq!(projected_stroke.contours.last().unwrap(), &stroke_untouched);
    assert!(
        projected_stroke.contours[..projected_stroke.contours.len() - 1]
            .iter()
            .all(|contour| {
                contour.identifier().is_none()
                    && contour.lib().is_none()
                    && contour.points.iter().all(|point| {
                        point.name.is_none()
                            && point.identifier().is_none()
                            && point.lib().is_none()
                    })
            })
    );

    let rough_layer = project.document_layer("effect-roughen", &layer_id).unwrap();
    let rough_contours: Vec<_> = rough_layer.contours().collect();
    assert_ne!(rough_contours[0].id(), rough_old_id);
    assert_eq!(rough_contours[1].id(), rough_untouched_id);
    assert!(
        project
            .document_layer("effect-hyper", &layer_id)
            .unwrap()
            .contours()
            .all(|contour| !contour.is_hyper())
    );
    for name in ["effect-offset", "effect-extrude"] {
        assert!(
            project
                .encode_ufo_layer(name, &layer_id)
                .unwrap()
                .contours
                .iter()
                .all(|contour| contour.identifier().is_none() && contour.lib().is_none())
        );
    }

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("effect-offset", &layer_id, |draft| {
                assert!(!draft.offset_contours(0.0)?);
                assert!(!draft.extrude_contours(0.0, 30.0, false)?);
                assert!(!draft.roughen_contours(&[], 0.5, 4.0, 4.0, 7)?);
                assert_eq!(
                    draft.expand_stroke(&[], f64::INFINITY),
                    Err(runebender::font::DocumentEditError::NonFinite)
                );
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);

    let projected: Vec<_> = [
        "effect-stroke",
        "effect-offset",
        "effect-extrude",
        "effect-roughen",
        "effect-hyper",
    ]
    .into_iter()
    .map(|name| (name, project.encode_ufo_layer(name, &layer_id).unwrap()))
    .collect();
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    for (name, glyph) in projected {
        assert_eq!(
            reloaded.encode_ufo_layer(name, &reloaded_layer).unwrap(),
            glyph
        );
    }
}

#[test]
fn canonical_boolean_and_overlap_replacement_clear_old_topology_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let cyclic_paths_equal = |first: &kurbo::BezPath, second: &kurbo::BezPath| {
        let first: Vec<_> = first.segments().collect();
        let second: Vec<_> = second.segments().collect();
        first.len() == second.len()
            && (0..first.len()).any(|offset| {
                first
                    .iter()
                    .enumerate()
                    .all(|(index, segment)| *segment == second[(index + offset) % second.len()])
            })
    };
    let rectangle = |x0, x1, label: &str| {
        let mut contour = Contour::new(
            vec![
                ContourPoint::new(
                    x0,
                    0.0,
                    PointType::Line,
                    true,
                    Some(Name::new(&format!("{label}-a")).unwrap()),
                    Some(norad::Identifier::new(&format!("{label}-a")).unwrap()),
                ),
                ContourPoint::new(x1, 0.0, PointType::Line, false, None, None),
                ContourPoint::new(x1, 100.0, PointType::Line, false, None, None),
                ContourPoint::new(x0, 100.0, PointType::Line, false, None, None),
            ],
            Some(norad::Identifier::new(label).unwrap()),
        );
        contour.replace_lib(object_lib(label));
        contour
    };
    let mut glyph = Glyph::new("boolean-contours");
    glyph.contours = vec![
        rectangle(0.0, 100.0, "left"),
        rectangle(50.0, 150.0, "right"),
    ];
    let mut component = Component::new(
        Name::new("base").unwrap(),
        norad::AffineTransform {
            x_offset: 12.5,
            y_offset: 25.5,
            ..Default::default()
        },
        Some(norad::Identifier::new("component-source").unwrap()),
    );
    component.replace_lib(object_lib("component-source"));
    glyph.components.push(component.clone());
    let mut anchor = Anchor::new(
        75.25,
        125.75,
        Some(Name::new("top").unwrap()),
        None,
        Some(norad::Identifier::new("anchor-source").unwrap()),
    );
    anchor.replace_lib(object_lib("anchor-source"));
    glyph.anchors.push(anchor.clone());
    let mut base = Glyph::new("base");
    base.contours.push(rectangle(0.0, 20.0, "base-contour"));
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(base);
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("BooleanContours.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let layer = project
        .document_layer("boolean-contours", &layer_id)
        .unwrap();
    let old_contours: Vec<_> = layer.contours().map(|contour| contour.id()).collect();
    let old_points: Vec<_> = layer
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect();
    let component_id = layer.components().next().unwrap().id();
    let anchor_id = layer.anchors().next().unwrap().id();

    project
        .edit_document_layer("boolean-contours", &layer_id, |draft| {
            assert!(draft.boolean_contours(linesweeper::BinaryOp::Union)?);
            Ok(())
        })
        .unwrap();
    let layer = project
        .document_layer("boolean-contours", &layer_id)
        .unwrap();
    let new_contours: Vec<_> = layer.contours().collect();
    assert_eq!(new_contours.len(), 1);
    assert!(!old_contours.contains(&new_contours[0].id()));
    assert!(
        new_contours[0]
            .points()
            .all(|point| !old_points.contains(&point.id()))
    );
    assert_eq!(layer.components().next().unwrap().id(), component_id);
    assert_eq!(layer.anchors().next().unwrap().id(), anchor_id);
    assert!(
        new_contours[0]
            .points()
            .any(|point| point.position() == kurbo::Point::new(0.0, 0.0) && point.is_smooth())
    );
    let projected = project
        .encode_ufo_layer("boolean-contours", &layer_id)
        .unwrap();
    let union = codec_contours_path(&projected);
    assert_eq!(
        union.bounding_box(),
        kurbo::Rect::new(0.0, 0.0, 150.0, 100.0)
    );
    assert!((union.area().abs() - 15_000.0).abs() < 1e-6);
    assert_eq!(projected.components, [component.clone()]);
    assert_eq!(projected.anchors, [anchor.clone()]);
    assert!(projected.contours.iter().all(|contour| {
        contour.identifier().is_none()
            && contour.lib().is_none()
            && contour.points.iter().all(|point| {
                point.name.is_none() && point.identifier().is_none() && point.lib().is_none()
            })
    }));

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("boolean-contours", &layer_id, |draft| {
                assert!(!draft.boolean_contours(linesweeper::BinaryOp::Difference)?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    assert_eq!(project.document_snapshot(), snapshot);

    let before_overlap = runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(
        project
            .document_layer("boolean-contours", &layer_id)
            .unwrap(),
    );
    project
        .edit_document_layer("boolean-contours", &layer_id, |draft| {
            assert!(draft.remove_overlap()?);
            Ok(())
        })
        .unwrap();
    let layer = project
        .document_layer("boolean-contours", &layer_id)
        .unwrap();
    assert!(cyclic_paths_equal(
        &runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(layer),
        &before_overlap
    ));
    assert_eq!(layer.components().next().unwrap().id(), component_id);
    assert_eq!(layer.anchors().next().unwrap().id(), anchor_id);
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("boolean-contours", &reloaded_layer)
            .unwrap(),
        project
            .encode_ufo_layer("boolean-contours", &layer_id)
            .unwrap()
    );
}

#[test]
fn canonical_mask_baking_replaces_topology_and_clears_the_boundary_key() {
    let scratch = tempfile::tempdir().unwrap();
    let square = |x0: f64, y0: f64, x1: f64, y1: f64, label: &str| {
        let mut contour = Contour::new(
            [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                .into_iter()
                .map(|(x, y)| {
                    ContourPoint::new(
                        x,
                        y,
                        PointType::Line,
                        false,
                        Some(Name::new(label).unwrap()),
                        None,
                    )
                })
                .collect(),
            Some(norad::Identifier::new(label).unwrap()),
        );
        contour.replace_lib(object_lib(label));
        contour
    };
    let mut glyph = Glyph::new("mask-bake");
    glyph.contours = vec![
        square(0.0, 0.0, 200.0, 200.0, "keep"),
        square(100.0, 50.0, 250.0, 150.0, "mask"),
    ];
    runebender::formats::metadata::lib_keys::write_masks(&mut glyph, &[1].into());
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("MaskBake.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let old_contours: Vec<_> = project
        .document_layer("mask-bake", &layer_id)
        .unwrap()
        .contours()
        .map(|contour| contour.id())
        .collect();

    project
        .edit_document_layer("mask-bake", &layer_id, |draft| {
            assert!(draft.bake_masks()?);
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("mask-bake", &layer_id).unwrap();
    assert!(
        layer
            .contours()
            .all(|contour| !old_contours.contains(&contour.id()))
    );
    let projected = project.encode_ufo_layer("mask-bake", &layer_id).unwrap();
    assert!(runebender::formats::metadata::lib_keys::read_masks(&projected).is_empty());
    let actual = codec_contours_path(&projected);
    assert!(!actual.is_empty());
    assert!((actual.area().abs() - 30_000.0).abs() < 1e-6);
    assert!(projected.contours.iter().all(|contour| {
        contour.identifier().is_none()
            && contour.lib().is_none()
            && contour.points.iter().all(|point| {
                point.name.is_none() && point.identifier().is_none() && point.lib().is_none()
            })
    }));

    let revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_layer("mask-bake", &layer_id, |draft| {
                assert!(!draft.bake_masks()?);
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision }
    );
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("mask-bake", &reloaded_layer)
            .unwrap(),
        projected
    );
}

#[test]
fn canonical_metaball_collapse_is_selected_atomic_and_persistable() {
    use runebender::formats::metadata::metaballs::{Metaball, MetaballGroup, Metaballs};
    use runebender::outline::metaballs::OutlineOptions;

    let scratch = tempfile::tempdir().unwrap();
    let mut existing = Contour::new(
        vec![
            ContourPoint::new(500.0, 0.0, PointType::Line, false, None, None),
            ContourPoint::new(600.0, 0.0, PointType::Line, false, None, None),
            ContourPoint::new(600.0, 100.0, PointType::Line, false, None, None),
            ContourPoint::new(500.0, 100.0, PointType::Line, false, None, None),
        ],
        Some(norad::Identifier::new("existing").unwrap()),
    );
    existing.replace_lib(object_lib("existing"));
    let data = Metaballs {
        version: 2,
        groups: vec![
            MetaballGroup {
                id: 1,
                threshold: 0.5,
                balls: vec![Metaball {
                    id: 1,
                    x: 0.0,
                    y: 0.0,
                    radius: 100.0,
                    reach: 2.0_f64.sqrt(),
                    weight: 0.5,
                }],
            },
            MetaballGroup {
                id: 2,
                threshold: 0.5,
                balls: vec![Metaball {
                    id: 1,
                    x: 250.0,
                    y: 0.0,
                    radius: 100.0,
                    reach: 2.0_f64.sqrt(),
                    weight: 0.5,
                }],
            },
        ],
    };
    let mut glyph = Glyph::new("metaball-collapse");
    glyph.contours.push(existing.clone());
    runebender::formats::metadata::metaballs::write_metaballs(&mut glyph, &data).unwrap();
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(glyph);
    let source_path = scratch.path().join("MetaballCollapse.ufo");
    font.save(&source_path).unwrap();
    let mut project = Project::load(&source_path).unwrap();
    let layer_id = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let existing_id = project
        .document_layer("metaball-collapse", &layer_id)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .id();

    project
        .edit_document_layer("metaball-collapse", &layer_id, |draft| {
            assert_eq!(
                draft
                    .collapse_metaballs(Some(&[1]), OutlineOptions::default())
                    .map_err(|_| runebender::font::DocumentEditError::Rejected)?,
                1
            );
            Ok(())
        })
        .unwrap();
    let layer = project
        .document_layer("metaball-collapse", &layer_id)
        .unwrap();
    assert_eq!(layer.contours().next().unwrap().id(), existing_id);
    assert_eq!(
        layer.metaballs().unwrap().groups,
        data.groups[1..],
        "selected collapse removed the wrong live group"
    );
    let projected = project
        .encode_ufo_layer("metaball-collapse", &layer_id)
        .unwrap();
    assert_eq!(projected.contours[0], existing);
    assert!(projected.contours.len() > 1);
    assert!(projected.contours[1..].iter().all(|contour| {
        contour.identifier().is_none()
            && contour.lib().is_none()
            && contour.points.iter().all(|point| {
                point.name.is_none() && point.identifier().is_none() && point.lib().is_none()
            })
    }));

    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    let mut transaction = project
        .begin_document_layer_transaction(&GlyphLayerAddress {
            glyph: "metaball-collapse".into(),
            layer: layer_id.clone(),
        })
        .unwrap();
    let draft_contours = transaction.draft().view().contours().count();
    let draft_metaballs = transaction.draft().view().metaballs().unwrap();
    assert!(
        transaction
            .draft_mut()
            .collapse_metaballs(Some(&[99]), OutlineOptions::default())
            .is_err()
    );
    assert_eq!(
        transaction.draft().view().contours().count(),
        draft_contours
    );
    assert_eq!(
        transaction.draft().view().metaballs().unwrap(),
        draft_metaballs
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);

    project
        .edit_document_layer("metaball-collapse", &layer_id, |draft| {
            assert_eq!(
                draft
                    .collapse_metaballs(None, OutlineOptions::default())
                    .map_err(|_| runebender::font::DocumentEditError::Rejected)?,
                1
            );
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .document_layer("metaball-collapse", &layer_id)
            .unwrap()
            .metaballs()
            .unwrap()
            .groups
            .is_empty()
    );
    let projected = project
        .encode_ufo_layer("metaball-collapse", &layer_id)
        .unwrap();
    project.save().unwrap();
    let reloaded = Project::load(&source_path).unwrap();
    let reloaded_layer = reloaded
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    assert_eq!(
        reloaded
            .encode_ufo_layer("metaball-collapse", &reloaded_layer)
            .unwrap(),
        projected
    );
}

#[test]
fn canonical_boolean_successfully_clears_empty_results() {
    let scratch = tempfile::tempdir().unwrap();
    for (case, operation, right_x) in [
        ("intersection", linesweeper::BinaryOp::Intersection, 200.0),
        ("difference", linesweeper::BinaryOp::Difference, 0.0),
        ("xor", linesweeper::BinaryOp::Xor, 0.0),
    ] {
        let rectangle = |x: f64| {
            Contour::new(
                vec![
                    ContourPoint::new(x, 0.0, PointType::Line, false, None, None),
                    ContourPoint::new(x + 100.0, 0.0, PointType::Line, false, None, None),
                    ContourPoint::new(x + 100.0, 100.0, PointType::Line, false, None, None),
                    ContourPoint::new(x, 100.0, PointType::Line, false, None, None),
                ],
                None,
            )
        };
        let mut glyph = Glyph::new("empty-boolean");
        glyph.contours = vec![rectangle(0.0), rectangle(right_x)];
        let mut component = Component::new(
            Name::new("base").unwrap(),
            norad::AffineTransform {
                x_offset: 12.25,
                y_offset: 34.75,
                ..Default::default()
            },
            Some(norad::Identifier::new("empty-component").unwrap()),
        );
        component.replace_lib(object_lib("empty-component"));
        glyph.components.push(component.clone());
        let mut anchor = Anchor::new(
            50.5,
            150.25,
            Some(Name::new("top").unwrap()),
            None,
            Some(norad::Identifier::new("empty-anchor").unwrap()),
        );
        anchor.replace_lib(object_lib("empty-anchor"));
        glyph.anchors.push(anchor.clone());
        let mut base = Glyph::new("base");
        base.contours.push(rectangle(0.0));
        let mut font = Font::new();
        font.default_layer_mut().insert_glyph(base);
        font.default_layer_mut().insert_glyph(glyph);
        let source_path = scratch.path().join(format!("EmptyBoolean-{case}.ufo"));
        font.save(&source_path).unwrap();
        let mut project = Project::load(&source_path).unwrap();
        let layer_id = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        let layer = project.document_layer("empty-boolean", &layer_id).unwrap();
        let component_id = layer.components().next().unwrap().id();
        let anchor_id = layer.anchors().next().unwrap().id();
        let revision = project.document_revision();

        let outcome = project
            .edit_document_layer("empty-boolean", &layer_id, |draft| {
                assert!(draft.boolean_contours(operation)?);
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(
                outcome,
                DocumentEditOutcome::Changed {
                    revision: next,
                    ..
                } if next == revision + 1
            ),
            "{case} did not commit its empty result"
        );
        let layer = project.document_layer("empty-boolean", &layer_id).unwrap();
        assert_eq!(layer.contours().count(), 0, "{case} retained contours");
        assert_eq!(layer.components().next().unwrap().id(), component_id);
        assert_eq!(layer.anchors().next().unwrap().id(), anchor_id);
        let projected = project
            .encode_ufo_layer("empty-boolean", &layer_id)
            .unwrap();
        assert!(projected.contours.is_empty());
        assert_eq!(projected.components, [component.clone()]);
        assert_eq!(projected.anchors, [anchor.clone()]);

        project.save().unwrap();
        let reloaded = Project::load(&source_path).unwrap();
        let reloaded_layer = reloaded
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        assert_eq!(
            reloaded
                .encode_ufo_layer("empty-boolean", &reloaded_layer)
                .unwrap(),
            projected
        );
    }
}

#[test]
fn canonical_boolean_replacement_retains_single_cubic_loops() {
    use kurbo::Shape as _;

    let scratch = tempfile::tempdir().unwrap();
    let loop_contour = || {
        Contour::new(
            vec![
                ContourPoint::new(0.0, 0.0, PointType::Curve, false, None, None),
                ContourPoint::new(200.0, 400.0, PointType::OffCurve, false, None, None),
                ContourPoint::new(-200.0, 400.0, PointType::OffCurve, false, None, None),
            ],
            None,
        )
    };
    let rectangle = Contour::new(
        vec![
            ContourPoint::new(400.0, 0.0, PointType::Line, false, None, None),
            ContourPoint::new(500.0, 0.0, PointType::Line, false, None, None),
            ContourPoint::new(500.0, 100.0, PointType::Line, false, None, None),
            ContourPoint::new(400.0, 100.0, PointType::Line, false, None, None),
        ],
        None,
    );
    for (name, boolean) in [("loop-overlap", false), ("loop-boolean", true)] {
        let mut glyph = Glyph::new(name);
        glyph.contours.push(loop_contour());
        if boolean {
            glyph.contours.push(rectangle.clone());
        }
        let mut font = Font::new();
        font.default_layer_mut().insert_glyph(glyph);
        let source_path = scratch.path().join(format!("{name}.ufo"));
        font.save(&source_path).unwrap();
        let mut project = Project::load(&source_path).unwrap();
        let layer_id = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        let before = runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(
            project.document_layer(name, &layer_id).unwrap(),
        );
        assert!(before.area().abs() > 100.0);
        project
            .edit_document_layer(name, &layer_id, |draft| {
                if boolean {
                    assert!(draft.boolean_contours(linesweeper::BinaryOp::Union)?);
                } else {
                    assert!(draft.remove_overlap()?);
                }
                Ok(())
            })
            .unwrap();
        let layer = project.document_layer(name, &layer_id).unwrap();
        assert_eq!(layer.contours().count(), if boolean { 2 } else { 1 });
        let after = runebender::outline::glyph_paths::ordinary_layer_contours_to_bezpath(layer);
        assert!((after.area().abs() - before.area().abs()).abs() < 1e-6);
        project.save().unwrap();
        let reloaded = Project::load(&source_path).unwrap();
        let reloaded_layer = reloaded
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        assert_eq!(
            reloaded.encode_ufo_layer(name, &reloaded_layer).unwrap(),
            project.encode_ufo_layer(name, &layer_id).unwrap()
        );
    }
}
