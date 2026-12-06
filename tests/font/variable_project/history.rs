// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use super::*;

#[test]
fn canonical_layer_snapshot_restore_is_atomic_and_stale_safe() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let address = GlyphLayerAddress {
        glyph: "A".into(),
        layer: layer.clone(),
    };
    let before = project.capture_document_layer(&address).unwrap();
    assert_eq!(before.address(), &address);
    let before_projection = project.encode_ufo_layer("A", &layer).unwrap();
    let point = project
        .document_layer("A", &layer)
        .unwrap()
        .contours()
        .next()
        .unwrap()
        .points()
        .next()
        .unwrap();
    let point_id = point.id();
    let point_position = point.position();
    project
        .edit_document_layer("A", &layer, |draft| {
            draft.set_width(before_projection.width + 25.0)?;
            draft.set_point_position(point_id, point_position + kurbo::Vec2::new(7.0, -9.0))?;
            Ok(())
        })
        .unwrap();
    let after = project.capture_document_layer(&address).unwrap();
    let after_projection = project.encode_ufo_layer("A", &layer).unwrap();
    assert_ne!(after, before);

    let revision = project.document_revision();
    let outcome = project
        .restore_document_layer_if_current(&address, &after, before.clone())
        .unwrap();
    let DocumentEditOutcome::Changed {
        revision: restored_revision,
        change,
    } = outcome
    else {
        panic!("restoring changed canonical state must commit")
    };
    assert_eq!(restored_revision, revision.wrapping_add(1));
    assert_eq!(change.affected_layers(), std::slice::from_ref(&address));
    assert!(change.geometry_changed());
    assert!(change.metrics_changed());
    assert!(change.requires_compilation());
    assert_eq!(
        project.encode_ufo_layer("A", &layer).unwrap(),
        before_projection
    );
    assert_eq!(
        project.capture_document_layer(&address),
        Some(before.clone())
    );

    let unchanged_revision = project.document_revision();
    assert_eq!(
        project
            .restore_document_layer_if_current(&address, &before, before.clone())
            .unwrap(),
        DocumentEditOutcome::Unchanged {
            revision: unchanged_revision
        }
    );
    assert_eq!(project.document_revision(), unchanged_revision);

    let unchanged_document = project.document_snapshot();
    let unchanged_projection = project.encode_ufo_source(SourceId(0)).unwrap();
    assert_eq!(
        project.restore_document_layer_if_current(&address, &after, before.clone()),
        Err(DocumentHistoryError::StaleLayer(address.clone()))
    );
    assert_eq!(project.document_snapshot(), unchanged_document);
    assert_eq!(project.document_revision(), unchanged_revision);
    assert_eq!(
        project.encode_ufo_source(SourceId(0)).unwrap(),
        unchanged_projection
    );

    let missing = GlyphLayerAddress {
        glyph: "missing".into(),
        layer: layer.clone(),
    };
    assert_eq!(
        project.restore_document_layer_if_current(&missing, &before, before.clone()),
        Err(DocumentHistoryError::MissingLayer(missing))
    );
    let other = GlyphLayerAddress {
        glyph: "B".into(),
        layer: layer.clone(),
    };
    let other_snapshot = project.capture_document_layer(&other).unwrap();
    assert_eq!(
        project.restore_document_layer_if_current(&address, &before, other_snapshot),
        Err(DocumentHistoryError::AddressMismatch(address.clone()))
    );
    assert_eq!(project.document_snapshot(), unchanged_document);
    assert_eq!(project.document_revision(), unchanged_revision);

    let outcome = project
        .restore_document_layer_if_current(&address, &before, after.clone())
        .unwrap();
    assert!(matches!(outcome, DocumentEditOutcome::Changed { .. }));
    assert_eq!(
        project.encode_ufo_layer("A", &layer).unwrap(),
        after_projection
    );
    assert_eq!(project.capture_document_layer(&address), Some(after));
}

#[test]
fn owned_layer_transactions_commit_guardedly_and_replay_project_history() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let address = GlyphLayerAddress {
        glyph: "A".into(),
        layer,
    };
    let original_width = project.document_layer("A", &address.layer).unwrap().width();

    let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
    let draft = transaction.draft_mut();
    draft.set_width(original_width + 31.25).unwrap();
    let component = draft
        .add_component("B".into(), kurbo::Affine::translate((12.5, -3.25)))
        .unwrap();
    let anchor = draft
        .add_anchor("transaction-anchor".into(), kurbo::Point::new(25.5, 700.25))
        .unwrap();
    assert!(draft.set_image(None));
    let DocumentEditOutcome::Changed { change, .. } = project
        .commit_document_layer_transaction(transaction)
        .unwrap()
    else {
        panic!("changed transaction did not commit")
    };
    let committed = project.document_layer("A", &address.layer).unwrap();
    assert!(committed.components().any(|item| item.id() == component));
    assert!(committed.anchors().any(|item| item.id() == anchor));
    assert!(committed.image().is_none());
    assert!(change.metrics_changed());
    assert!(change.geometry_changed());
    assert!(change.metadata_changed());

    let mut removal = project.begin_document_layer_transaction(&address).unwrap();
    assert!(removal.draft_mut().remove_component(component).unwrap());
    assert!(removal.draft_mut().remove_anchor(anchor).unwrap());
    assert!(matches!(
        project.commit_document_layer_transaction(removal).unwrap(),
        DocumentEditOutcome::Changed { .. }
    ));
    let removed = project.document_layer("A", &address.layer).unwrap();
    assert!(removed.components().all(|item| item.id() != component));
    assert!(removed.anchors().all(|item| item.id() != anchor));
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        2
    );

    let DocumentHistoryReplayOutcome::Changed { change, .. } = project
        .replay_document_layer_history(&address, HistoryDirection::Undo)
        .unwrap()
    else {
        panic!("undo did not replay")
    };
    assert!(change.geometry_changed());
    assert!(change.metadata_changed());
    let restored_objects = project.document_layer("A", &address.layer).unwrap();
    assert!(
        restored_objects
            .components()
            .any(|item| item.id() == component)
    );
    assert!(restored_objects.anchors().any(|item| item.id() == anchor));

    let DocumentHistoryReplayOutcome::Changed { change, .. } = project
        .replay_document_layer_history(&address, HistoryDirection::Undo)
        .unwrap()
    else {
        panic!("second undo did not replay")
    };
    assert!(change.metrics_changed());
    assert_eq!(
        project.document_layer("A", &address.layer).unwrap().width(),
        original_width
    );
    assert!(project.can_replay_document_layer_history(&address, HistoryDirection::Redo));

    let stale = project.begin_document_layer_transaction(&address).unwrap();
    project
        .edit_document_layer("A", &address.layer, |draft| {
            draft.set_height(1_234.5)?;
            Ok(())
        })
        .unwrap();
    let snapshot = project.document_snapshot();
    let revision = project.document_revision();
    assert_eq!(
        project.commit_document_layer_transaction(stale),
        Err(DocumentHistoryError::StaleLayer(address.clone()))
    );
    assert_eq!(project.document_snapshot(), snapshot);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project.replay_document_layer_history(&address, HistoryDirection::Redo),
        Err(HistoryReplayError::Stale)
    );
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Redo),
        2
    );
}

#[test]
fn guarded_snapshot_replacement_records_one_project_history_step() {
    let (_scratch, mut project, _fonts) = adversarial_fixture();
    let layer = project
        .document_source(SourceId(0))
        .unwrap()
        .default_layer();
    let address = GlyphLayerAddress {
        glyph: "A".into(),
        layer,
    };
    let before = project.capture_document_layer(&address).unwrap();
    let original_width = project.document_layer("A", &address.layer).unwrap().width();
    let mut transaction = project.begin_document_layer_transaction(&address).unwrap();
    transaction
        .draft_mut()
        .set_width(original_width + 17.25)
        .unwrap();
    project
        .commit_document_layer_transaction(transaction)
        .unwrap();
    let replacement = project.capture_document_layer(&address).unwrap();
    project
        .replay_document_layer_history(&address, HistoryDirection::Undo)
        .unwrap();
    assert_eq!(
        project.capture_document_layer(&address),
        Some(before.clone())
    );
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        0
    );

    assert!(matches!(
        project
            .commit_document_layer_replacement(&address, &before, replacement)
            .unwrap(),
        DocumentEditOutcome::Changed { .. }
    ));
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        1
    );
    project
        .replay_document_layer_history(&address, HistoryDirection::Undo)
        .unwrap();
    assert_eq!(project.capture_document_layer(&address), Some(before));
}
