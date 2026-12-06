// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn source_authoring_keeps_identity_and_round_trips_the_designspace() {
    let (scratch, mut project) = fixture();
    let original = project.encode_ufo_source(SourceId(1)).unwrap();
    let original_metadata = project.document_font_metadata(SourceId(1)).unwrap().clone();
    let default = project.encode_ufo_source(SourceId(0)).unwrap();
    let default_layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let logical_a = project.document_glyph("A").unwrap().id();
    let default_a = project.document_layer("A", &default_layer).unwrap();
    let contour_ids = default_a
        .contours()
        .map(|contour| contour.id())
        .collect::<Vec<_>>();
    let point_ids = default_a
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect::<Vec<_>>();
    let anchor_ids = default_a
        .anchors()
        .map(|anchor| anchor.id())
        .collect::<Vec<_>>();
    let component_ids = project
        .document_layer("C", &default_layer)
        .unwrap()
        .components()
        .map(|component| component.id())
        .collect::<Vec<_>>();
    let target = location(0.25, 0.0);
    let expected = project
        .try_encode_interpolated_ufo_at("A", &target)
        .unwrap();
    let expected_component = project
        .try_encode_interpolated_ufo_at("C", &target)
        .unwrap();
    let expected_kerning = project.interpolated_kerning_at("A", "B", &target).unwrap();
    let revision = project.document_revision();
    let before = project.document_snapshot();
    let added = project
        .add_interpolated_source("Medium", "Medium.ufo", &target)
        .unwrap();
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(project.document_glyph("A").unwrap().id(), logical_a);
    let added_layer = project.document_source(added).unwrap().default_layer();
    let added_a = project.document_layer("A", &added_layer).unwrap();
    assert!(
        added_a
            .contours()
            .all(|contour| !contour_ids.contains(&contour.id()))
    );
    assert!(
        added_a
            .contours()
            .flat_map(|contour| contour.points())
            .all(|point| !point_ids.contains(&point.id()))
    );
    assert!(
        added_a
            .anchors()
            .all(|anchor| !anchor_ids.contains(&anchor.id()))
    );
    assert!(
        project
            .document_layer("C", &added_layer)
            .unwrap()
            .components()
            .all(|component| !component_ids.contains(&component.id()))
    );
    let added_font = project.encode_ufo_source(added).unwrap();
    assert_glyph_content_eq(added_font.get_glyph("A").unwrap(), &expected);
    assert_glyph_content_eq(added_font.get_glyph("C").unwrap(), &expected_component);
    assert_eq!(added_font.lib, default.lib);
    assert_eq!(added_font.data, default.data);
    assert_eq!(added_font.images, default.images);
    assert_eq!(
        project.document_feature_text(added),
        project.document_feature_text(SourceId(0))
    );
    assert_eq!(
        project.document_source_glyph_metadata(added, "A"),
        project.document_source_glyph_metadata(SourceId(0), "A")
    );
    assert_eq!(
        project.document_font_metadata(added).unwrap().groups(),
        project
            .document_font_metadata(SourceId(0))
            .unwrap()
            .groups()
    );
    assert_eq!(
        project
            .document_font_metadata(added)
            .unwrap()
            .resolved_kerning("A", "B"),
        Some(expected_kerning)
    );
    assert_eq!(
        project.document_font_info(added).unwrap().note,
        project.document_font_info(SourceId(0)).unwrap().note
    );
    let after = project.document_snapshot();
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert_eq!(project.document_snapshot(), before);
    assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
    assert_eq!(project.document_snapshot(), after);
    assert!(project.move_source(SourceId(1), 0).unwrap());
    assert_eq!(project.source_index(SourceId(1)), Some(0));
    assert_eq!(
        project.document_font_metadata(SourceId(1)),
        Some(&original_metadata)
    );
    assert_eq!(project.encode_ufo_source(SourceId(1)).unwrap(), original);
    assert_eq!(project.source_index(added), Some(4));
    project.save().unwrap();
    let reloaded = Project::load(&scratch.path().join("Font.designspace")).unwrap();
    assert_eq!(reloaded.master_names()[0].as_ref(), "Heavy");
    assert_glyph_content_eq(
        reloaded
            .encode_ufo_source(added)
            .unwrap()
            .get_glyph("A")
            .unwrap(),
        &expected,
    );
    project.remove_source(added).unwrap();
    assert!(
        scratch.path().join("Medium.ufo").exists(),
        "removing a source must retain its files"
    );
    assert!(project.encode_ufo_source(added).is_none());
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert_glyph_content_eq(
        project
            .encode_ufo_source(added)
            .unwrap()
            .get_glyph("A")
            .unwrap(),
        &expected,
    );
    assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
    assert!(project.encode_ufo_source(added).is_none());
    assert!(
        project.remove_source(SourceId(0)).is_err(),
        "the default source must remain"
    );
}

#[test]
fn full_source_can_replace_intermediate_participation_without_losing_the_layer() {
    let (scratch, mut project) = fixture();
    let original = project.encode_ufo_source(SourceId(0)).unwrap();
    let target = location(0.5, 0.0);
    let expected = project
        .try_encode_interpolated_ufo_at("A", &target)
        .unwrap();
    let added = project
        .add_interpolated_source("Medium", "Medium.ufo", &target)
        .unwrap();
    assert!(project.brace_sources().is_empty());
    assert_eq!(
        project
            .try_encode_interpolated_ufo_at("A", &target)
            .unwrap(),
        expected
    );
    assert_eq!(project.encode_ufo_source(SourceId(0)).unwrap(), original);
    assert_glyph_content_eq(
        project
            .encode_ufo_source(added)
            .unwrap()
            .get_glyph("A")
            .unwrap(),
        &expected,
    );
    project.save().unwrap();
    let reloaded = Project::load(&scratch.path().join("Font.designspace")).unwrap();
    assert!(reloaded.brace_sources().is_empty());
    assert_eq!(
        reloaded
            .try_encode_interpolated_ufo_at("A", &target)
            .unwrap(),
        expected
    );
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert_eq!(project.brace_sources().len(), 1);
}

#[test]
fn canonical_layer_history_survives_source_removal_and_restore() {
    let (_scratch, mut project) = fixture();
    let source = SourceId(1);
    let layer = project
        .document_source(source)
        .expect("the removable source exists")
        .default_layer();
    let address = GlyphLayerAddress {
        glyph: "A".into(),
        layer,
    };
    let original_width = project
        .document_layer("A", &address.layer)
        .expect("the source contains A")
        .width();

    let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
    assert!(
        transaction
            .draft_mut()
            .set_width(original_width + 19.25)
            .unwrap()
    );
    assert!(matches!(
        project
            .commit_document_layer_transaction(transaction)
            .unwrap(),
        DocumentEditOutcome::Changed { .. }
    ));
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        1
    );

    project.remove_source(source).unwrap();
    assert!(project.document_layer("A", &address.layer).is_none());
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert_eq!(
        project
            .document_layer("A", &address.layer)
            .expect("source undo restores the layer")
            .width(),
        original_width + 19.25
    );
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        1
    );

    assert!(matches!(
        project
            .replay_document_layer_history(&address, HistoryDirection::Undo)
            .unwrap(),
        DocumentHistoryReplayOutcome::Changed { .. }
    ));
    assert_eq!(
        project
            .document_layer("A", &address.layer)
            .expect("history replay keeps the restored layer")
            .width(),
        original_width
    );
}

#[test]
fn failed_interpolated_source_is_atomic() {
    let (_scratch, mut project) = fixture();
    let incompatible = project
        .document_source(SourceId(1))
        .unwrap()
        .default_layer();
    assert!(commit_layer_edit(
        &mut project,
        "A",
        &incompatible,
        |draft| {
            draft.clear_contours();
            Ok(())
        }
    ));
    let before = project.document_snapshot();
    let revision = project.document_revision();
    let source_count = project.document_sources().count();

    assert!(
        project
            .add_interpolated_source("Broken", "Broken.ufo", &location(0.25, 0.0))
            .is_err()
    );
    assert_eq!(project.document_snapshot(), before);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(project.document_sources().count(), source_count);
    assert!(!project.has_source_history(false));
    assert!(!project.has_source_history(true));
}

#[test]
fn source_undo_refuses_to_overwrite_later_edits_and_layer_operations_preserve_other_glyphs() {
    let (_scratch, mut project) = fixture();
    let original = project.encode_ufo_source(SourceId(0)).unwrap();
    let from = LayerId {
        source: SourceId(0),
        name: original.default_layer().name().to_string(),
    };
    let layer = project.add_glyph_layer("A", &from, "backup").unwrap();
    assert!(project.encode_ufo_layer("A", &layer).is_some());
    assert!(commit_layer_edit(&mut project, "A", &from, |draft| {
        draft.set_width(draft.view().width() + 10.0)?;
        Ok(())
    }));
    assert!(project.undo_sources(HistoryDirection::Undo).is_err());
    assert!(replay_layer_edit(&mut project, "A", &from, false));
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert_eq!(project.encode_ufo_source(SourceId(0)).unwrap(), original);
    assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
    project.remove_glyph_layer("A", &layer).unwrap();
    assert!(project.encode_ufo_layer("A", &layer).is_none());
    assert!(project.encode_ufo_layer("A", &from).is_some());
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert!(project.encode_ufo_layer("A", &layer).is_some());
}

#[test]
fn auxiliary_layer_structure_mutates_the_canonical_document_atomically() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let from = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let source = project.document_layer("A", &from).unwrap();
    let source_contours: Vec<_> = source.contours().map(|contour| contour.id()).collect();
    let source_points: Vec<_> = source
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect();
    let source_components: Vec<_> = source
        .components()
        .map(|component| component.id())
        .collect();
    let source_anchors: Vec<_> = source.anchors().map(|anchor| anchor.id()).collect();
    let expected = project.encode_ufo_layer("A", &from).unwrap();
    let revision = project.document_revision();

    let copied = project.add_glyph_layer("A", &from, "backup").unwrap();
    assert!(
        project.document_revision() > revision,
        "structural commit did not invalidate the document revision"
    );
    assert_eq!(
        project.encode_ufo_layer("A", &copied).unwrap(),
        expected,
        "copied source data changed"
    );
    let copy = project.document_layer("A", &copied).unwrap();
    let copied_contours: Vec<_> = copy.contours().map(|contour| contour.id()).collect();
    let copied_points: Vec<_> = copy
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.id()))
        .collect();
    let copied_components: Vec<_> = copy.components().map(|component| component.id()).collect();
    let copied_anchors: Vec<_> = copy.anchors().map(|anchor| anchor.id()).collect();
    assert_ne!(
        copied_contours, source_contours,
        "copied contours reused document identities"
    );
    assert_ne!(
        copied_points, source_points,
        "copied points reused document identities"
    );
    assert_ne!(
        copied_components, source_components,
        "copied components reused document identities"
    );
    assert_ne!(
        copied_anchors, source_anchors,
        "copied anchors reused document identities"
    );

    let copied_snapshot = project.document_snapshot();
    let copied_revision = project.document_revision();
    assert!(
        project.add_glyph_layer("A", &from, "backup").is_err(),
        "duplicate copy unexpectedly succeeded"
    );
    assert_eq!(project.document_snapshot(), copied_snapshot);
    assert_eq!(project.document_revision(), copied_revision);
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert!(project.document_layer("A", &copied).is_none());
    assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
    assert_eq!(
        project
            .document_layer("A", &copied)
            .unwrap()
            .contours()
            .map(|contour| contour.id())
            .collect::<Vec<_>>(),
        copied_contours,
        "redo did not restore copied object identities"
    );

    project.remove_glyph_layer("A", &copied).unwrap();
    assert!(project.document_layer("A", &copied).is_none());
    let removed_snapshot = project.document_snapshot();
    let removed_revision = project.document_revision();
    assert!(
        project.remove_glyph_layer("A", &copied).is_err(),
        "missing-layer removal unexpectedly succeeded"
    );
    assert_eq!(project.document_snapshot(), removed_snapshot);
    assert_eq!(project.document_revision(), removed_revision);
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert_eq!(
        project
            .document_layer("A", &copied)
            .unwrap()
            .anchors()
            .map(|anchor| anchor.id())
            .collect::<Vec<_>>(),
        copied_anchors,
        "undo did not restore removed object identities"
    );
}

#[test]
fn structural_undo_and_redo_advance_the_live_document_revision() {
    let (_scratch, mut project) = fixture();
    let from = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let copied = project.add_glyph_layer("B", &from, "backup").unwrap();
    let after_first_copy = project.document_revision();
    assert_eq!(
        project.add_glyph_layer("A", &from, "backup").unwrap(),
        copied
    );
    let after_second_copy = project.document_revision();
    assert!(after_second_copy > after_first_copy);

    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    let after_undo = project.document_revision();
    assert!(
        after_undo > after_second_copy,
        "structural undo reused an earlier document revision"
    );
    assert!(project.document_layer("A", &copied).is_none());
    assert!(project.document_layer("B", &copied).is_some());

    assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
    let after_redo = project.document_revision();
    assert!(
        after_redo > after_undo,
        "structural redo reused an earlier document revision"
    );
    assert!(project.document_layer("A", &copied).is_some());
    assert!(project.document_layer("B", &copied).is_some());

    let width = project.document_layer("A", &copied).unwrap().width();
    let changed = project
        .edit_document_layer("A", &copied, |draft| {
            draft.set_width(width + 1.0)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        changed,
        DocumentEditOutcome::Changed { revision, .. } if revision == after_redo + 1
    ));
}
