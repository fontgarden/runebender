// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn interpolation_is_glyph_local_and_independent_of_selected_source() {
    let (_scratch, mut project) = fixture();
    let a = project
        .try_encode_interpolated_ufo_at("A", &location(0.5, 0.0))
        .unwrap();
    assert_eq!(a.contours[0].points[0].x, 80.0);
    let b = project
        .try_encode_interpolated_ufo_at("B", &location(0.5, 0.0))
        .unwrap();
    assert_eq!(b.contours[0].points[0].x, 50.0);
    let middle = project
        .try_encode_interpolated_ufo_at("B", &location(0.5, 0.5))
        .unwrap();
    assert_eq!(middle.contours[0].points[0].x, 87.5);
    project.select_source(3);
    assert_eq!(
        project
            .try_encode_interpolated_ufo_at("B", &location(0.5, 0.5))
            .unwrap(),
        middle
    );
    assert_eq!(middle.note.as_deref(), Some("source 0"));
    assert!(project.glyph_names().any(|name| name == "onlySketch"));
    assert!(
        project
            .try_encode_interpolated_ufo_at("onlySketch", &location(0.5, 0.0))
            .is_err()
    );
}

#[test]
fn interpolation_preserves_precision_and_varies_anchors_and_components() {
    let (_scratch, project) = fixture();
    let glyph = project
        .try_encode_interpolated_ufo_at("C", &location(0.5, 0.0))
        .unwrap();
    assert_eq!(glyph.width, 650.123_456_789);
    assert_eq!(glyph.height, 1050.0);
    assert_eq!(glyph.anchors[0].x, 150.0);
    assert_eq!(glyph.components[0].transform.x_offset, 50.0);
    assert_eq!(glyph.components[0].transform.y_offset, 100.0);
    assert_eq!(
        project
            .interpolated_kerning_at("A", "B", &location(0.5, 0.0))
            .unwrap(),
        -130.5
    );
    let outline = project
        .interpolated_outline_at("C", &location(0.5, 0.0))
        .unwrap();
    assert_eq!(
        outline.elements()[0],
        kurbo::PathEl::MoveTo((100.0, 100.0).into())
    );
}

#[test]
fn sparse_glyphs_and_component_cycles_have_explicit_behavior() {
    let (_scratch, mut project) = fixture();
    assert!(
        project
            .remove_document_source_glyph("B", SourceId(1))
            .unwrap()
    );
    assert_eq!(
        project
            .try_encode_interpolated_ufo_at("B", &location(1.0, 0.0))
            .unwrap()
            .width,
        600.123_456_789
    );
    let layers = project
        .document_sources()
        .map(|source| source.default_layer())
        .collect::<Vec<_>>();
    for layer in layers {
        assert!(commit_layer_edit(&mut project, "C", &layer, |draft| {
            let component = draft
                .view()
                .components()
                .next()
                .expect("C has a component")
                .id();
            draft.set_component_reference(component, "C")?;
            Ok(())
        }));
    }
    assert!(
        project
            .interpolated_outline_at("C", &location(0.5, 0.0))
            .unwrap_err()
            .to_string()
            .contains("cyclic")
    );
    assert!(
        project
            .try_encode_interpolated_ufo_at("A", &location(f64::NAN, 0.0))
            .unwrap_err()
            .contains("finite")
    );
}

#[test]
fn designspace_extensions_and_lossy_coordinates_are_rejected() {
    for xml in [
        DESIGNSPACE.replace("<location>", "<info copy=\"1\"/><location>"),
        DESIGNSPACE.replace("xvalue=\"70\"", "xvalue=\"70.123456789\""),
        DESIGNSPACE.replace("tag=\"wght\"", "tag=\"wght\" unknown=\"yes\""),
    ] {
        assert!(designspace_from_str(&xml).is_err());
    }
}

#[test]
fn layer_edits_and_history_round_trip_all_source_data() {
    let (scratch, mut project) = fixture();
    let layer = LayerId {
        source: SourceId(0),
        name: "intermediate".into(),
    };
    let original = project.encode_ufo_layer("A", &layer).unwrap();
    assert!(commit_layer_edit(&mut project, "A", &layer, |draft| {
        draft.set_width(731.123_456_789)?;
        draft.set_note(Some("edited".into()));
        Ok(())
    }));
    assert!(replay_layer_edit(&mut project, "A", &layer, false));
    assert_eq!(project.encode_ufo_layer("A", &layer), Some(original));
    assert!(replay_layer_edit(&mut project, "A", &layer, true));
    let before: Vec<_> = (0..4)
        .map(|i| project.encode_ufo_source(SourceId(i)).unwrap())
        .collect();
    project.save().unwrap();
    let reloaded = Project::load(&scratch.path().join("Font.designspace")).unwrap();
    assert_eq!(
        reloaded.document_designspace(),
        project.document_designspace()
    );
    for (i, original) in before.iter().enumerate() {
        let current = reloaded.encode_ufo_source(SourceId(i)).unwrap();
        assert_eq!(current.font_info, original.font_info);
        assert_eq!(current.lib, original.lib);
        assert_eq!(current.features, original.features);
        assert_eq!(current.groups, original.groups);
        assert_eq!(current.kerning, original.kerning);
        assert_eq!(current.data, original.data);
        assert_eq!(current.images, original.images);
        for layer in original.layers.iter() {
            let read = current.layers.get(layer.name()).unwrap();
            assert_eq!(read.lib, layer.lib);
            for glyph in layer.iter() {
                assert_eq!(read.get_glyph(glyph.name()), Some(glyph));
            }
        }
    }
}

#[test]
fn exact_values_and_object_metadata_survive_import_edit_undo_and_save() {
    let (scratch, mut project, fonts) = adversarial_fixture();
    let original = fonts.get("Regular.ufo").unwrap();
    assert_adversarial_source(&project.encode_ufo_source(SourceId(0)).unwrap(), original);

    assert!(project.set_initial_designspace_path(scratch.path().join("Font.designspace")));
    project.save().unwrap();
    let mut reloaded = Project::load(&scratch.path().join("Font.designspace")).unwrap();
    assert_adversarial_source(&reloaded.encode_ufo_source(SourceId(0)).unwrap(), original);

    let layer = LayerId {
        source: SourceId(0),
        name: "public.default".into(),
    };
    let original_a = original.get_glyph("A").unwrap().clone();
    let mut edited_a = original_a.clone();
    edited_a.width = original.get_glyph("B").unwrap().width;
    edited_a.contours[0].points[0].x += 0.123_456_789;
    edited_a.components[0].transform.xy_scale += 0.000_000_001;
    edited_a.anchors[0].y += 0.987_654_321;
    assert!(
        commit_layer_edit(&mut reloaded, "A", &layer, |draft| {
            let view = draft.view();
            let point = view
                .contours()
                .next()
                .and_then(|contour| contour.points().next())
                .expect("the fixture point exists");
            let point_id = point.id();
            let point_position = point.position();
            let component = view
                .components()
                .next()
                .expect("the fixture component exists");
            let component_id = component.id();
            let mut coefficients = component.transform().as_coeffs();
            coefficients[1] += 0.000_000_001;
            let anchor = view.anchors().next().expect("the fixture anchor exists");
            let anchor_id = anchor.id();
            let anchor_position = anchor.position();
            draft.set_width(edited_a.width)?;
            draft.set_point_position(
                point_id,
                kurbo::Point::new(point_position.x + 0.123_456_789, point_position.y),
            )?;
            draft.set_component_transform(component_id, kurbo::Affine::new(coefficients))?;
            draft.set_anchor_position(
                anchor_id,
                kurbo::Point::new(anchor_position.x, anchor_position.y + 0.987_654_321),
            )?;
            Ok(())
        }),
        "adversarial edit must change the layer"
    );
    assert_eq!(
        reloaded.encode_ufo_layer("A", &layer),
        Some(edited_a.clone()),
        "edit must retain every exact field"
    );
    assert!(
        replay_layer_edit(&mut reloaded, "A", &layer, false),
        "edit must be undoable"
    );
    assert_eq!(
        reloaded.encode_ufo_layer("A", &layer),
        Some(original_a),
        "undo must restore every exact field"
    );
    assert!(
        replay_layer_edit(&mut reloaded, "A", &layer, true),
        "edit must be redoable"
    );
    assert_eq!(
        reloaded.encode_ufo_layer("A", &layer),
        Some(edited_a.clone()),
        "redo must restore every exact edited field"
    );

    reloaded.save().unwrap();
    let saved = Project::load(&scratch.path().join("Font.designspace")).unwrap();
    let mut expected = original.clone();
    expected.default_layer_mut().insert_glyph(edited_a);
    assert_adversarial_source(&saved.encode_ufo_source(SourceId(0)).unwrap(), &expected);
}

#[test]
fn canonical_edits_commit_to_layers_and_history() {
    let (_scratch, mut project) = fixture();
    let layer = LayerId {
        source: SourceId(0),
        name: "public.default".into(),
    };
    assert!(commit_layer_edit(&mut project, "B", &layer, |draft| {
        draft.set_width(712.25)?;
        Ok(())
    }));
    assert_eq!(project.encode_ufo_layer("B", &layer).unwrap().width, 712.25);
    assert!(replay_layer_edit(&mut project, "B", &layer, false));
    assert_eq!(
        project
            .encode_ufo_source(SourceId(0))
            .unwrap()
            .get_glyph("B")
            .unwrap()
            .width,
        600.123_456_789
    );
}

#[test]
fn equal_point_counts_do_not_hide_incompatible_types_or_components() {
    let (_scratch, mut project) = fixture();
    let layer = LayerId {
        source: SourceId(1),
        name: "public.default".into(),
    };
    assert!(commit_layer_edit(&mut project, "B", &layer, |draft| {
        let point = draft
            .view()
            .contours()
            .next()
            .and_then(|contour| contour.points().nth(1))
            .expect("the fixture point exists")
            .id();
        draft.set_point_type(point, LayerPointType::Curve)?;
        Ok(())
    }));
    assert!(
        project
            .try_encode_interpolated_ufo_at("B", &location(0.5, 0.0))
            .unwrap_err()
            .contains("incompatible")
    );
    assert!(commit_layer_edit(&mut project, "C", &layer, |draft| {
        let component = draft
            .view()
            .components()
            .next()
            .expect("the fixture component exists")
            .id();
        draft.set_component_reference(component, "A")?;
        Ok(())
    }));
    assert!(
        project
            .try_encode_interpolated_ufo_at("C", &location(0.5, 0.0))
            .is_err()
    );
}

#[test]
fn invalid_maps_missing_layers_and_missing_sources_fail_explicitly() {
    let (_scratch, project) = fixture();
    for xml in [
        DESIGNSPACE.replace("output=\"100\"", "output=\"20\""),
        DESIGNSPACE.replace("layer=\"intermediate\"", "layer=\"missing\""),
        DESIGNSPACE.replace("xvalue=\"70\"", "yvalue=\"70\""),
    ] {
        let mut sources = project
            .document_sources()
            .map(|source| {
                SourceInput::from_font(
                    project.encode_ufo_source(source.id()).unwrap(),
                    source.path().to_owned(),
                )
            })
            .collect::<Vec<_>>()
            .into_iter();
        let result = Project::from_designspace(designspace_from_str(&xml).unwrap(), |_| {
            Ok(sources.next().unwrap())
        });
        assert!(result.is_err());
    }
    let error = Project::from_designspace(designspace_from_str(DESIGNSPACE).unwrap(), |_| {
        Err("source unavailable".into())
    })
    .unwrap_err();
    assert!(matches!(
        error,
        runebender::font::project::DesignspaceOpenError::LoadSource { filename, reason }
            if !filename.is_empty() && reason == "source unavailable"
    ));
}
