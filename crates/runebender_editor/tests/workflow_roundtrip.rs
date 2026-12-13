// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exercise a multi-master editing workflow through the editor and the Project save boundary.

use std::fs;
use std::path::Path;

use kurbo::{Affine, Point, Vec2};
use runebender_core::font::canonical_metadata::{KerningParticipant, KerningSide};
use runebender_core::font::history::HistoryDirection;
use runebender_core::font::project::{DocumentEditOutcome, DocumentHistoryReplayOutcome, Project};
use runebender_core::font::variable::{GlyphLayerAddress, SourceId};
use runebender_core::text::shape::ShapingFont;
use runebender_editor::{EditSession, EditorCommand, PointTarget};

const SALT: &str = "feature salt { sub A by B; } salt;";

fn copy_fixture(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_fixture(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn open_glyph(session: &mut EditSession, glyph: &str) {
    session
        .execute(EditorCommand::OpenGlyph {
            glyph: glyph.to_owned(),
        })
        .unwrap();
}

fn first_point(session: &EditSession) -> Point {
    session.scene().contours[0].points[0].pos
}

fn kerning(project: &Project, source: SourceId) -> Option<f64> {
    project
        .document_font_metadata(source)
        .unwrap()
        .resolved_kerning("A", "V")
}

#[test]
fn preserves_a_multimaster_edit_through_history_save_and_compilation() {
    let copies = tempfile::tempdir().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/core");
    copy_fixture(&fixture, copies.path());
    let path = copies.path().join("Core.designspace");
    let mut project = Project::load(&path).unwrap();

    let regular = project.source_id(0).unwrap();
    let bold = project.source_id(1).unwrap();
    let original = project.document_snapshot();
    let metadata_before = project.begin_document_source_metadata_history();
    let left = KerningParticipant::group(KerningSide::First, "A").unwrap();
    let right = KerningParticipant::group(KerningSide::Second, "V").unwrap();
    let mut metadata = project.document_font_metadata(regular).unwrap().clone();
    assert!(
        metadata
            .set_kerning_pair(left, right, Some(-108.0))
            .unwrap()
    );
    let feature_text = format!(
        "{}\n{SALT}\n",
        project.document_feature_text(regular).unwrap()
    );
    let outcome = project
        .edit_document_source_metadata(regular, |draft| {
            draft.set_font_metadata(metadata);
            draft.set_feature_text(feature_text.clone());
            Ok(())
        })
        .unwrap();
    assert!(matches!(outcome, DocumentEditOutcome::Changed { .. }));
    assert!(project.record_document_source_metadata_history(metadata_before));
    assert!(matches!(
        project
            .replay_document_source_metadata_history(HistoryDirection::Undo)
            .unwrap(),
        DocumentHistoryReplayOutcome::Changed { .. }
    ));
    assert_eq!(
        project.document_snapshot(),
        original,
        "undo restores kerning and feature text"
    );
    assert!(matches!(
        project
            .replay_document_source_metadata_history(HistoryDirection::Redo)
            .unwrap(),
        DocumentHistoryReplayOutcome::Changed { .. }
    ));

    let location = [("Weight".into(), 0.5)].into();
    let medium = project
        .add_interpolated_source("Workflow Medium", "Workflow-Medium.ufo", &location)
        .unwrap();
    assert_eq!(kerning(&project, medium), Some(-86.0));
    assert_eq!(
        project.document_feature_text(medium),
        Some(feature_text.as_str())
    );
    assert!(project.undo_sources(HistoryDirection::Undo).unwrap());
    assert!(project.document_source(medium).is_none());
    assert!(project.undo_sources(HistoryDirection::Redo).unwrap());
    let layer = project.document_source(medium).unwrap().default_layer();

    let mut session = EditSession::new(project);
    open_glyph(&mut session, "A");
    let initial = first_point(&session);
    let offset = Vec2::new(11.0, 7.0);
    assert!(
        session
            .execute(EditorCommand::TranslatePoints {
                points: vec![PointTarget {
                    contour: 0,
                    point: 0
                }],
                dx: offset.x,
                dy: offset.y,
                independent: false,
            })
            .unwrap()
            .changed
    );
    assert!(session.execute(EditorCommand::Undo).unwrap().changed);
    assert_eq!(first_point(&session), initial);
    assert!(session.execute(EditorCommand::Redo).unwrap().changed);
    assert_eq!(first_point(&session), initial + offset);

    let project = session.project_mut();
    let anchor = project
        .document_layer("A", &layer)
        .unwrap()
        .anchors()
        .find(|anchor| anchor.name() == "top")
        .unwrap();
    let (anchor_id, attachment) = (anchor.id(), anchor.position() + offset);
    let a = GlyphLayerAddress {
        glyph: "A".into(),
        layer: layer.clone(),
    };
    let mut edit = project.begin_document_layer_transaction(&a).unwrap();
    assert!(
        edit.draft_mut()
            .set_anchor_position(anchor_id, attachment)
            .unwrap()
    );
    assert!(matches!(
        project.commit_document_layer_transaction(edit).unwrap(),
        DocumentEditOutcome::Changed { .. }
    ));

    let component = project
        .document_layer("Agrave", &layer)
        .unwrap()
        .components()
        .find(|component| component.reference() == "gravecomb")
        .unwrap();
    let (component_id, transform) = (
        component.id(),
        Affine::translate(offset) * component.transform(),
    );
    let agrave = GlyphLayerAddress {
        glyph: "Agrave".into(),
        layer,
    };
    let mut edit = project.begin_document_layer_transaction(&agrave).unwrap();
    assert!(
        edit.draft_mut()
            .set_component_transform(component_id, transform)
            .unwrap()
    );
    assert!(matches!(
        project.commit_document_layer_transaction(edit).unwrap(),
        DocumentEditOutcome::Changed { .. }
    ));
    assert!(
        project.undo_sources(HistoryDirection::Undo).is_err(),
        "structural undo must protect later layer edits"
    );
    project.save().unwrap();

    let reopened = Project::load(&path).unwrap();
    let medium = reopened
        .document_sources()
        .find(|source| source.path().ends_with("Workflow-Medium.ufo"))
        .unwrap();
    let reopened_layer = medium.default_layer();
    let medium_index = reopened.source_index(medium.id()).unwrap();
    assert_eq!(
        kerning(&reopened, reopened.source_id(0).unwrap()),
        Some(-108.0)
    );
    assert_eq!(kerning(&reopened, medium.id()), Some(-86.0));
    assert_eq!(kerning(&reopened, bold), Some(-64.0));
    assert_eq!(
        reopened.document_feature_text(medium.id()),
        Some(feature_text.as_str())
    );

    let a = reopened.document_layer("A", &reopened_layer).unwrap();
    assert_eq!(
        a.anchors()
            .find(|anchor| anchor.name() == "top")
            .unwrap()
            .position(),
        attachment,
    );
    let agrave = reopened.document_layer("Agrave", &reopened_layer).unwrap();
    assert_eq!(
        agrave
            .components()
            .find(|part| part.reference() == "gravecomb")
            .unwrap()
            .transform(),
        transform,
    );
    let compiled = reopened.compile().unwrap();
    let shaper = ShapingFont::from_bytes((*compiled.bytes).clone())
        .unwrap()
        .at_normalized(vec![0.5]);
    let salted = shaper
        .shape_with_features("A", false, &[("salt".into(), true)])
        .unwrap();
    assert_eq!(shaper.glyph_name(salted[0].glyph_id), Some("B"));
    let advance = |enabled| {
        shaper
            .shape_with_features("AV", false, &[("kern".into(), enabled)])
            .unwrap()
            .iter()
            .map(|glyph| glyph.x_advance)
            .sum::<f64>()
    };
    assert_eq!(
        advance(true) - advance(false),
        -86.0,
        "the compiled font must use the saved kerning"
    );

    let mut reopened = EditSession::new(reopened);
    reopened.project_mut().select_source(medium_index);
    open_glyph(&mut reopened, "A");
    assert_eq!(first_point(&reopened), initial + offset);
}
