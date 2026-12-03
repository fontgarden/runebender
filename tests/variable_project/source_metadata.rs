// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_snapshot_isolated_from_later_edits_and_format_projections() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let source = SourceId(0);
    let layer = project.document_source(source).unwrap().default_layer();
    let snapshot = project.document_snapshot();
    assert_eq!(
        snapshot.source_ids(),
        &[SourceId(0), SourceId(1), SourceId(2), SourceId(3)],
        "snapshot source order changed"
    );
    assert_eq!(
        snapshot.glyph_names().collect::<Vec<_>>(),
        vec!["A", "B", "base"],
        "snapshot glyph order changed"
    );
    let old_width = snapshot.layer("A", &layer).unwrap().width();
    let old_features = snapshot.feature_text(source).unwrap().to_owned();
    assert_eq!(
        snapshot.clone(),
        snapshot,
        "cloning changed canonical snapshot contents"
    );

    project
        .edit_document_layer("A", &layer, |draft| {
            draft.set_width(old_width + 25.0)?;
            Ok(())
        })
        .unwrap();
    project
        .edit_document_source_metadata(source, |draft| {
            draft.set_feature_text("feature liga { sub A B by base; } liga;".into());
            Ok(())
        })
        .unwrap();
    assert_eq!(
        snapshot.layer("A", &layer).unwrap().width(),
        old_width,
        "later geometry edit changed the snapshot"
    );
    assert_eq!(
        snapshot.feature_text(source),
        Some(old_features.as_str()),
        "later source metadata edit changed the snapshot"
    );
    assert_eq!(
        project.document_layer("A", &layer).unwrap().width(),
        old_width + 25.0,
        "live document did not retain its later geometry edit"
    );
    assert_ne!(
        project.document_feature_text(source),
        Some(old_features.as_str()),
        "live document did not retain its later metadata edit"
    );
}

#[test]
fn canonical_source_metadata_edits_are_atomic_and_round_trip_exactly() {
    let scratch = Scratch::new();
    let path = scratch.0.join("Metadata.ufo");
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("A"));
    font.default_layer_mut().insert_glyph(Glyph::new("V"));
    font.groups.insert(
        Name::new("com.example.arbitrary").unwrap(),
        vec![Name::new("A").unwrap(), Name::new("A").unwrap()],
    );
    font.groups.insert(
        Name::new("public.kern1.A").unwrap(),
        vec![Name::new("A").unwrap()],
    );
    font.kerning
        .entry(Name::new("A").unwrap())
        .or_default()
        .insert(Name::new("V").unwrap(), -81.375);
    font.save(&path).unwrap();

    let mut project = Project::load(&path).unwrap();
    let source = SourceId(0);
    let imported = project.document_font_metadata(source).unwrap();
    assert_eq!(
        imported.groups().get("com.example.arbitrary"),
        Some(&vec!["A".to_string(), "A".to_string()])
    );
    assert_eq!(imported.resolved_kerning("A", "V"), Some(-81.375));
    assert_eq!(
        project.document_snapshot().font_metadata(source),
        Some(imported)
    );

    let mut edited = imported.clone();
    assert!(
        edited
            .set_kerning_pair(
                KerningParticipant::group(KerningSide::First, "A").unwrap(),
                KerningParticipant::glyph("V").unwrap(),
                Some(-63.625),
            )
            .unwrap()
    );
    assert!(
        edited
            .set_group("com.example.extra", vec!["V".into()])
            .unwrap()
    );
    let revision = project.document_revision();
    let outcome = project
        .edit_document_source_metadata(source, |draft| {
            assert!(draft.set_font_metadata(edited.clone()));
            Ok(())
        })
        .unwrap();
    assert!(matches!(outcome, DocumentEditOutcome::Changed { .. }));
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(project.document_font_metadata(source), Some(&edited));
    assert_eq!(project.document_source_is_modified(source), Some(true));
    let projected = project.encode_ufo_source(source).unwrap();
    assert_eq!(projected.kerning["public.kern1.A"]["V"], -63.625);
    assert_eq!(
        projected.groups["com.example.arbitrary"],
        [Name::new("A").unwrap(), Name::new("A").unwrap()]
    );

    let unchanged_revision = project.document_revision();
    assert_eq!(
        project
            .edit_document_source_metadata(source, |draft| {
                assert!(!draft.set_font_metadata(edited.clone()));
                Ok(())
            })
            .unwrap(),
        DocumentEditOutcome::Unchanged {
            revision: unchanged_revision
        }
    );
    let mut rejected = edited.clone();
    rejected
        .set_kerning_pair(
            KerningParticipant::glyph("A").unwrap(),
            KerningParticipant::glyph("V").unwrap(),
            Some(-100.25),
        )
        .unwrap();
    assert_eq!(
        project.edit_document_source_metadata(source, |draft| {
            draft.set_font_metadata(rejected);
            Err(runebender::font::DocumentEditError::Rejected)
        }),
        Err(runebender::font::DocumentEditError::Rejected)
    );
    assert_eq!(project.document_revision(), unchanged_revision);
    assert_eq!(project.document_font_metadata(source), Some(&edited));

    project.save().unwrap();
    let reloaded = Project::load(&path).unwrap();
    assert_eq!(reloaded.document_font_metadata(source), Some(&edited));
    assert_eq!(
        reloaded.encode_ufo_source(source).unwrap().groups,
        projected.groups
    );
    assert_eq!(
        reloaded.encode_ufo_source(source).unwrap().kerning,
        projected.kerning
    );
}

#[test]
fn source_image_install_is_validated_and_saved_without_mutable_font_access() {
    let scratch = Scratch::new();
    let path = scratch.0.join("PlacedImage.ufo");
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("A"));
    font.save(&path).unwrap();
    let mut project = Project::load(&path).unwrap();
    let source = SourceId(0);
    let layer = project.document_source(source).unwrap().default_layer();
    let image_path = PathBuf::from("placed.png");
    let bytes = include_bytes!("../fixtures/variable/reference.png").to_vec();
    let revision = project.document_revision();

    assert!(
        project
            .install_document_source_image(source, image_path.clone(), bytes.clone())
            .unwrap()
    );
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert!(
        !project
            .install_document_source_image(source, image_path.clone(), bytes.clone())
            .unwrap()
    );
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    let snapshot = project.document_snapshot();
    let dirty = project.document_source_is_modified(source);
    assert!(
        project
            .install_document_source_image(source, "nested/image.png".into(), bytes.clone())
            .is_err()
    );
    assert!(
        project
            .install_document_source_image(source, "invalid.png".into(), vec![1, 2, 3])
            .is_err()
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(project.document_source_is_modified(source), dirty);

    let placed = runebender::font::LayerImage::new(
        image_path.clone(),
        None,
        kurbo::Affine::new([0.5, 0.0, 0.0, 0.5, 0.0, -200.0]),
    )
    .unwrap();
    project
        .edit_document_layer("A", &layer, |draft| {
            assert!(draft.set_image(Some(placed.clone())));
            Ok(())
        })
        .unwrap();
    project.save().unwrap();
    let reloaded = Project::load(&path).unwrap();
    let reloaded_source = reloaded.document_source(source).unwrap();
    assert_eq!(
        reloaded
            .document_layer("A", &reloaded_source.default_layer())
            .unwrap()
            .image(),
        Some(&placed)
    );
    assert_eq!(
        reloaded
            .encode_ufo_source(source)
            .unwrap()
            .images
            .get(&image_path)
            .unwrap()
            .unwrap()
            .as_ref(),
        bytes
    );
}

#[test]
fn source_glyph_export_and_category_have_canonical_project_queries() {
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("A"));
    font.lib.insert(
        "public.skipExportGlyphs".into(),
        plist::Value::Array(vec![plist::Value::String("A".into())]),
    );
    font.lib.insert(
        "public.openTypeCategories".into(),
        plist::Value::Dictionary(plist::Dictionary::from_iter([(
            String::from("A"),
            plist::Value::String("mark".into()),
        )])),
    );
    let project = Project::from_source(SourceInput::from_font(
        font.clone(),
        PathBuf::from("SourceGlyphMetadata.ufo"),
    ))
    .expect("valid source fixture");

    let metadata = project
        .document_source_glyph_metadata(SourceId(0), "A")
        .unwrap();
    assert!(!metadata.exported());
    assert_eq!(metadata.category(), Some(&OpenTypeGlyphCategory::Mark));
    assert_eq!(
        project.encode_ufo_source(SourceId(0)).unwrap().lib,
        font.lib
    );
}

#[test]
fn invalid_font_info_edits_are_rejected_before_document_mutation() {
    let mut font = Font::new();
    font.default_layer_mut().insert_glyph(Glyph::new("A"));
    let mut project = Project::from_source(SourceInput::from_font(
        font,
        PathBuf::from("InvalidFontInfo.ufo"),
    ))
    .expect("valid source fixture");
    let source = SourceId(0);
    let before = project.document_snapshot();
    let revision = project.document_revision();
    let mut invalid = project.document_font_info(source).unwrap().clone();
    invalid.metrics.units_per_em = Some(-1.0);

    assert_eq!(
        project.edit_document_source_metadata(source, |draft| {
            draft.set_font_info(invalid);
            Ok(())
        }),
        Err(runebender::font::DocumentEditError::InvalidFontInfo)
    );
    assert_eq!(project.document_snapshot(), before);
    assert_eq!(project.document_revision(), revision);
}

#[test]
fn canonical_source_metadata_snapshot_restore_is_atomic_and_order_independent() {
    let (_scratch, mut project) = fixture();
    let source = SourceId(1);
    let before = project.capture_document_source_metadata();
    assert_eq!(
        before.source_ids().collect::<Vec<_>>(),
        [SourceId(0), SourceId(1), SourceId(2), SourceId(3)]
    );
    let old_feature_text = project.document_feature_text(source).unwrap().to_owned();
    project
        .edit_document_source_metadata(source, |draft| {
            draft.set_feature_text("feature kern { pos A V -123; } kern;".into());
            Ok(())
        })
        .unwrap();
    let after = project.capture_document_source_metadata();
    assert_ne!(after, before);
    assert!(project.move_source(source, 0).unwrap());

    let revision = project.document_revision();
    let outcome = project
        .restore_document_source_metadata_if_current(&after, before.clone())
        .unwrap();
    let DocumentEditOutcome::Changed {
        revision: restored_revision,
        change,
    } = outcome
    else {
        panic!("changed source metadata must restore")
    };
    assert_eq!(restored_revision, revision.wrapping_add(1));
    assert_eq!(change.source_metadata(), &[source]);
    assert!(change.metadata_changed());
    assert!(change.requires_compilation());
    assert_eq!(project.source_index(source), Some(0));
    assert_eq!(
        project.document_feature_text(source),
        Some(old_feature_text.as_str())
    );
    assert_eq!(
        project.encode_ufo_source(source).unwrap().features,
        old_feature_text
    );

    let unchanged_revision = project.document_revision();
    assert_eq!(
        project
            .restore_document_source_metadata_if_current(&before, before.clone())
            .unwrap(),
        DocumentEditOutcome::Unchanged {
            revision: unchanged_revision
        }
    );

    project
        .edit_document_source_metadata(SourceId(0), |draft| {
            draft.set_feature_text("feature liga { sub A B by C; } liga;".into());
            Ok(())
        })
        .unwrap();
    let stale_document = project.document_snapshot();
    let stale_revision = project.document_revision();
    assert_eq!(
        project.restore_document_source_metadata_if_current(&before, after.clone()),
        Err(DocumentSourceMetadataHistoryError::Stale)
    );
    assert_eq!(project.document_snapshot(), stale_document);
    assert_eq!(project.document_revision(), stale_revision);

    let four_sources = project.capture_document_source_metadata();
    project
        .add_interpolated_source("Medium", "Medium.ufo", &location(0.25, 0.0))
        .unwrap();
    let five_sources = project.capture_document_source_metadata();
    let mismatched_document = project.document_snapshot();
    let mismatched_revision = project.document_revision();
    assert_eq!(
        project.restore_document_source_metadata_if_current(&four_sources, four_sources.clone()),
        Err(DocumentSourceMetadataHistoryError::SourceSetMismatch)
    );
    assert_eq!(
        project.restore_document_source_metadata_if_current(&five_sources, four_sources),
        Err(DocumentSourceMetadataHistoryError::SourceSetMismatch)
    );
    assert_eq!(project.document_snapshot(), mismatched_document);
    assert_eq!(project.document_revision(), mismatched_revision);
}
