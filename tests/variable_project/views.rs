// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn mapped_axes_sources_and_instances_use_the_same_coordinates() {
    let (_scratch, project) = fixture();
    assert_eq!(project.active_source_index(), 0);
    assert_eq!(project.master_locations()[0], location(0.0, 0.0));
    assert_eq!(project.master_locations()[1], location(1.0, 0.0));
    assert_eq!(project.instances()[0].1, location(0.5, 0.0));
    assert_eq!(project.axes()[0].user.normalized_to_user(0.5), 650.0);
}

#[test]
fn single_source_constructors_expose_canonical_source_metadata() {
    let scratch = tempfile::tempdir().unwrap();
    let new_path = scratch.path().join("New.ufo");
    let new_project = Project::new_font(new_path);

    let mut direct_font = Font::new();
    direct_font.font_info.style_name = Some("Direct".into());
    direct_font
        .default_layer_mut()
        .insert_glyph(glyph("A", 0.0));
    let direct_project = Project::from_source(SourceInput::from_font(
        direct_font.clone(),
        scratch.path().join("Direct.ufo"),
    ))
    .expect("valid source fixture");

    let loaded_path = scratch.path().join("Loaded.ufo");
    direct_font.save(&loaded_path).unwrap();
    let loaded_project = Project::load(&loaded_path).unwrap();

    assert_single_source_metadata("new font", new_project);
    assert_single_source_metadata("direct source", direct_project);
    assert_single_source_metadata("loaded UFO", loaded_project);
}

#[test]
fn document_views_read_exact_canonical_layers_and_stable_source_identity() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let sources: Vec<_> = project.document_sources().collect();
    assert_eq!(sources.len(), 4, "all document sources must be visible");
    assert_eq!(sources[0].id(), SourceId(0), "source identity changed");
    assert_eq!(sources[0].name(), "Regular", "source name changed");
    assert!(
        sources[0].path().ends_with("Regular.ufo"),
        "source path changed"
    );
    let layer_id = sources[0].default_layer();
    assert_eq!(
        layer_id.name, "public.default",
        "default layer address changed"
    );

    let glyph = project.document_glyph("A").unwrap();
    assert_eq!(glyph.name(), "A", "glyph view returned the wrong name");
    assert_eq!(
        glyph.layer_ids().count(),
        5,
        "four source layers and the intermediate layer must be visible"
    );
    let layer = glyph.layer(&layer_id).unwrap();
    assert_eq!(
        layer.width(),
        600.123_456_789,
        "layer view must use the exact advance"
    );
    assert_eq!(
        layer.height(),
        1_000.123_456_789,
        "layer view must use the exact vertical advance"
    );
    assert_eq!(layer.note(), Some("exact payload A"), "layer note changed");
    let contours: Vec<_> = layer.contours().collect();
    assert_eq!(contours.len(), 2, "canonical contours are missing");
    assert_ne!(
        contours[0].id(),
        contours[1].id(),
        "contours must have distinct identities"
    );
    let points: Vec<_> = contours[0].points().collect();
    assert_eq!(points.len(), 2, "canonical points are missing");
    assert_eq!(
        points[0].point_type(),
        LayerPointType::Line,
        "point type changed"
    );
    assert_eq!(points[0].name(), Some("point 0 0"), "point name changed");
    assert_eq!(
        points[0].position(),
        kurbo::Point::new(0.0, 50.0),
        "point position changed"
    );
    let components: Vec<_> = layer.components().collect();
    assert_eq!(components.len(), 2, "canonical components are missing");
    let shape_kinds: Vec<_> = layer
        .shapes()
        .map(|shape| match shape {
            runebender::font::LayerShapeView::Contour(_) => "contour",
            runebender::font::LayerShapeView::Component(_) => "component",
        })
        .collect();
    assert_eq!(
        shape_kinds,
        ["contour", "contour", "component", "component"],
        "canonical shape order changed"
    );
    assert_eq!(
        components[0].reference(),
        "base",
        "component reference changed"
    );
    assert_eq!(
        components[0].transform().as_coeffs(),
        [1.0, 0.125, -0.25, 0.875, 0.0, -12.987_654_321],
        "component transform must remain exact"
    );
    let anchors: Vec<_> = layer.anchors().collect();
    assert_eq!(anchors.len(), 2, "canonical anchors are missing");
    assert_eq!(anchors[0].name(), "anchor 0", "anchor name changed");
    assert_eq!(
        anchors[0].position(),
        kurbo::Point::new(0.0, 700.987_654_321),
        "anchor position changed"
    );

    assert!(commit_layer_edit(&mut project, "A", &layer_id, |draft| {
        draft.set_width(draft.view().width() + 0.000_000_001)?;
        Ok(())
    }));
    assert_eq!(
        project.document_layer("A", &layer_id).unwrap().width(),
        600.123_456_79,
        "document reader must immediately reflect an unsaved edit"
    );
}

#[test]
fn canonical_glyph_entries_match_the_ufo_codec_projection() {
    let (_scratch, project) = fixture();
    let entries = project.document_source_glyph_entries(SourceId(0)).unwrap();
    let projected = project.encode_ufo_source(SourceId(0)).unwrap();
    assert_eq!(entries.len(), projected.default_layer().iter().count());
    for entry in &entries {
        let glyph = projected.get_glyph(entry.name()).unwrap();
        let path = codec_glyph_path(&projected, glyph);
        assert_eq!(entry.codepoint(), glyph.codepoints.iter().next());
        assert_eq!(entry.advance(), glyph.width);
        assert_eq!(entry.outline().as_ref(), &path);
        assert_eq!(
            entry.ink(),
            if path.is_empty() {
                kurbo::Rect::ZERO
            } else {
                path.bounding_box()
            }
        );
        let layer = project
            .document_layer(
                entry.name(),
                &project
                    .document_source(SourceId(0))
                    .unwrap()
                    .default_layer(),
            )
            .unwrap();
        assert_eq!(entry.mark_label(), layer.mark_label().unwrap());
        assert_eq!(entry.mark_color(), layer.mark_color().unwrap());
    }
    assert!(
        project
            .document_source_glyph_entries(SourceId(usize::MAX))
            .is_err()
    );
}

#[test]
fn canonical_glyph_entries_keep_intrinsic_paint_when_components_do_not_resolve() {
    let scratch = tempfile::tempdir().unwrap();
    let mut font = Font::new();
    let mut glyph = glyph("broken", 0.0);
    glyph.components.push(Component::new(
        Name::new("missing").unwrap(),
        norad::AffineTransform::default(),
        None,
    ));
    glyph.lib.insert(
        "public.markColor".into(),
        plist::Value::String("0.93,0.45,0.2,1".into()),
    );
    font.default_layer_mut().insert_glyph(glyph);
    let projected = codec_glyph_path(&font, font.get_glyph("broken").unwrap());
    let project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Broken.ufo"),
    ))
    .expect("valid source fixture");

    let entry = project
        .document_source_glyph_entry(SourceId(0), "broken")
        .unwrap()
        .unwrap();
    assert_eq!(entry.outline().as_ref(), &projected);
    assert_eq!(entry.ink(), projected.bounding_box());
    assert_eq!(entry.mark_label(), None);
    assert_eq!(
        entry.mark_color(),
        runebender::font::model::glyph_metadata::MarkColor::parse("0.93,0.45,0.2,1")
    );
}

#[test]
fn canonical_glyph_entries_preserve_custom_marks_without_a_palette() {
    let scratch = tempfile::tempdir().unwrap();
    let mut font = Font::new();
    let mut custom = glyph("custom", 0.0);
    custom.lib.insert(
        "com.runebender.markLabel".into(),
        plist::Value::String("review-later".into()),
    );
    custom.lib.insert(
        "public.markColor".into(),
        plist::Value::String("0.93,0.45,0.2,1".into()),
    );
    font.default_layer_mut().insert_glyph(custom);
    let project = Project::from_source(SourceInput::from_font(
        font,
        scratch.path().join("Marks.ufo"),
    ))
    .expect("valid source fixture");

    let entry = project
        .document_source_glyph_entry(SourceId(0), "custom")
        .unwrap()
        .unwrap();
    assert_eq!(entry.mark_label(), Some("review-later"));
    assert_eq!(
        entry.mark_color(),
        runebender::font::model::glyph_metadata::MarkColor::parse("0.93,0.45,0.2,1")
    );
    let entries = project.document_source_glyph_entries(SourceId(0)).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].mark_label(), entry.mark_label());
    assert_eq!(entries[0].mark_color(), entry.mark_color());
}

#[test]
fn all_source_codepoint_edits_publish_once_and_round_trip_exactly() {
    let (scratch, mut project) = fixture();
    let original = project
        .document_sources()
        .map(|source| {
            (
                source.id(),
                project
                    .encode_ufo_source(source.id())
                    .unwrap()
                    .get_glyph("A")
                    .unwrap()
                    .clone(),
            )
        })
        .collect::<Vec<_>>();
    let values = vec![
        vec!['A', 'A', '\u{391}'],
        vec!['B'],
        vec!['C', '\u{410}'],
        Vec::new(),
    ];
    let expected = vec![
        vec!['A', '\u{391}'],
        vec!['B'],
        vec!['C', '\u{410}'],
        vec![],
    ];
    let before_revision = project.document_revision();

    let DocumentEditOutcome::Changed { revision, change } =
        project.set_document_glyph_codepoints("A", &values).unwrap()
    else {
        panic!("different codepoints did not commit")
    };
    assert_eq!(revision, before_revision + 1);
    assert_eq!(change.affected_layers().len(), 3);
    assert!(!change.geometry_changed());
    assert!(!change.metrics_changed());
    assert!(change.metadata_changed());
    assert!(change.requires_compilation());
    assert_eq!(
        project.document_glyph_codepoints("A"),
        Some(expected.clone())
    );
    for (index, ((source, mut glyph), codepoints)) in
        original.into_iter().zip(&expected).enumerate()
    {
        glyph.codepoints = norad::Codepoints::new(codepoints.iter().copied());
        assert_eq!(project.source_id(index), Some(source));
        assert_eq!(
            project.encode_ufo_source(source).unwrap().get_glyph("A"),
            Some(&glyph)
        );
    }

    assert!(matches!(
        project
            .set_document_glyph_codepoints("A", &expected)
            .unwrap(),
        DocumentEditOutcome::Unchanged { revision } if revision == before_revision + 1
    ));
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project.set_document_glyph_codepoints("A", &expected[..expected.len() - 1]),
        Err(runebender::font::DocumentEditError::SourceCountMismatch)
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);

    project.save().unwrap();
    let reloaded = Project::load(&scratch.path().join("Font.designspace")).unwrap();
    assert_eq!(reloaded.document_glyph_codepoints("A"), Some(expected));
}

#[test]
fn all_source_codepoint_edit_rejects_a_later_missing_layer_without_mutation() {
    let scratch = tempfile::tempdir().unwrap();
    let doc = designspace_from_str(DESIGNSPACE).unwrap();
    let mut project = Project::from_designspace(doc, |filename| {
        let mut font = Font::new();
        if filename == "Regular.ufo" {
            font.default_layer_mut().insert_glyph(glyph("A", 0.0));
            font.layers.new_layer("intermediate").unwrap();
        }
        Ok(SourceInput::from_font(font, scratch.path().join(filename)))
    })
    .unwrap();
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    let values = vec![vec!['A']; project.document_sources().count()];

    assert_eq!(
        project.set_document_glyph_codepoints("A", &values),
        Err(runebender::font::DocumentEditError::MissingLayer)
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
}
