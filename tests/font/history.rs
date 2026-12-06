// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Guarded Project-owned history across layer gestures and metadata changes.

use std::path::PathBuf;

use norad::{Contour, ContourPoint, Font, Glyph, PointType};
use runebender::font::history::{HistoryDirection, HistoryReplayError};
use runebender::font::project::{
    DocumentEditOutcome, DocumentHistoryReplayOutcome, Project, SourceInput,
};
use runebender::font::variable::{GlyphLayerAddress, LayerId, SourceId};

fn project_fixture() -> (Project, GlyphLayerAddress) {
    let mut glyph = Glyph::new("A");
    glyph.width = 500.125;
    glyph.height = 1_000.25;
    glyph.note = Some("before note".into());
    glyph.lib.insert(
        "vendor.private".into(),
        plist::Value::String("before extension".into()),
    );
    glyph.contours.push(Contour::new(
        vec![
            ContourPoint::new(10.0, 20.0, PointType::Move, false, None, None),
            ContourPoint::new(30.0, 40.0, PointType::Line, false, None, None),
        ],
        None,
    ));
    let mut font = Font::new();
    let layer_name = font.default_layer().name().to_string();
    font.default_layer_mut().insert_glyph(glyph);
    let mut occupied = Glyph::new("B");
    occupied.width = 700.0;
    font.default_layer_mut().insert_glyph(occupied);
    let auxiliary = font.layers.new_layer("background").unwrap();
    let mut auxiliary_a = Glyph::new("A");
    auxiliary_a.width = 450.25;
    auxiliary.insert_glyph(auxiliary_a);
    let mut auxiliary_b = Glyph::new("B");
    auxiliary_b.width = 725.0;
    auxiliary.insert_glyph(auxiliary_b);
    let project = Project::from_source(SourceInput::from_font(
        font,
        PathBuf::from("canonical-history-fixture.ufo"),
    ))
    .expect("valid source fixture");
    let address = GlyphLayerAddress {
        glyph: "A".into(),
        layer: LayerId {
            source: SourceId(0),
            name: layer_name,
        },
    };
    (project, address)
}

#[test]
fn project_history_restores_exact_geometry_metadata_and_extensions() {
    let (mut project, address) = project_fixture();
    let before_projection = project
        .encode_ufo_layer(&address.glyph, &address.layer)
        .expect("fixture layer exists");
    let before = project.begin_document_layer_history(&address).unwrap();

    assert!(matches!(
        project.edit_document_layer(&address.glyph, &address.layer, |draft| {
            draft.set_width(600.875)?;
            draft.set_height(1_025.5)?;
            draft.set_note(Some("after note".into()));
            draft.set_lib_value(
                "vendor.private".into(),
                plist::Value::String("after extension".into()),
            );
            let point = draft
                .view()
                .contours()
                .next()
                .and_then(|contour| contour.points().nth(1))
                .expect("the fixture point remains present")
                .id();
            draft.set_point_position(point, kurbo::Point::new(123.75, -45.5))?;
            Ok(())
        }),
        Ok(DocumentEditOutcome::Changed { .. })
    ));
    assert!(
        project
            .record_document_layer_history(&address, before.clone())
            .unwrap()
    );
    let after = project.begin_document_layer_history(&address).unwrap();
    let after_projection = project
        .encode_ufo_layer(&address.glyph, &address.layer)
        .expect("edited layer exists");
    assert_ne!(after, before);

    let revision = project.document_revision();
    assert!(matches!(
        project.replay_document_layer_history(&address, HistoryDirection::Undo),
        Ok(DocumentHistoryReplayOutcome::Changed { .. })
    ));
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(project.begin_document_layer_history(&address), Ok(before));
    assert_eq!(
        project.encode_ufo_layer(&address.glyph, &address.layer),
        Some(before_projection)
    );

    let revision = project.document_revision();
    assert!(matches!(
        project.replay_document_layer_history(&address, HistoryDirection::Redo),
        Ok(DocumentHistoryReplayOutcome::Changed { .. })
    ));
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(project.begin_document_layer_history(&address), Ok(after));
    assert_eq!(
        project.encode_ufo_layer(&address.glyph, &address.layer),
        Some(after_projection)
    );
}

#[test]
fn project_history_rejects_stale_replay_without_moving_the_stack() {
    let (mut project, address) = project_fixture();
    let before = project.begin_document_layer_history(&address).unwrap();
    project
        .edit_document_layer(&address.glyph, &address.layer, |draft| {
            draft.set_width(600.25)?;
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .record_document_layer_history(&address, before)
            .unwrap()
    );
    project
        .edit_document_layer(&address.glyph, &address.layer, |draft| {
            draft.set_height(1_100.75)?;
            Ok(())
        })
        .unwrap();
    let later = project.document_snapshot();
    let revision = project.document_revision();

    assert_eq!(
        project.replay_document_layer_history(&address, HistoryDirection::Undo),
        Err(HistoryReplayError::Stale)
    );
    assert_eq!(project.document_snapshot(), later);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        1
    );
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Redo),
        0
    );
}

#[test]
fn coalesced_layer_gesture_returning_to_its_origin_leaves_no_undo() {
    let (mut project, address) = project_fixture();
    let origin = project.begin_document_layer_history(&address).unwrap();
    project
        .edit_document_layer(&address.glyph, &address.layer, |draft| {
            draft.set_width(610.25)?;
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .record_document_layer_history(&address, origin.clone())
            .unwrap()
    );
    let previous = project.begin_document_layer_history(&address).unwrap();
    project
        .edit_document_layer(&address.glyph, &address.layer, |draft| {
            draft.set_width(500.125)?;
            Ok(())
        })
        .unwrap();
    assert!(
        project
            .coalesce_document_layer_history(&address, &previous)
            .unwrap()
    );
    assert_eq!(
        project.begin_document_layer_history(&address).unwrap(),
        origin
    );
    assert_eq!(
        project.document_layer_history_depth(&address, HistoryDirection::Undo),
        0
    );
}

#[test]
fn source_metadata_history_restores_exact_values_and_preserves_noop_redo() {
    let (mut project, address) = project_fixture();
    let source = address.layer.source;
    let before_text = project.document_feature_text(source).unwrap().to_owned();
    let before = project.capture_document_source_metadata();

    project
        .edit_document_source_metadata(source, |draft| {
            draft.set_feature_text("feature kern { pos A B -123.25; } kern;".into());
            Ok(())
        })
        .unwrap();
    assert!(project.record_document_source_metadata_history(before));
    let after = project.capture_document_source_metadata();
    let after_text = project.document_feature_text(source).unwrap().to_owned();

    let revision = project.document_revision();
    assert!(matches!(
        project.replay_document_source_metadata_history(HistoryDirection::Undo),
        Ok(DocumentHistoryReplayOutcome::Changed { .. })
    ));
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(
        project.document_feature_text(source),
        Some(before_text.as_str())
    );
    assert_eq!(
        project.document_source_metadata_history_depth(HistoryDirection::Redo),
        1
    );

    let unchanged = project.capture_document_source_metadata();
    assert!(!project.record_document_source_metadata_history(unchanged));
    assert_eq!(
        project.document_source_metadata_history_depth(HistoryDirection::Redo),
        1
    );

    let revision = project.document_revision();
    assert!(matches!(
        project.replay_document_source_metadata_history(HistoryDirection::Redo),
        Ok(DocumentHistoryReplayOutcome::Changed { .. })
    ));
    assert_eq!(project.document_revision(), revision.wrapping_add(1));
    assert_eq!(project.capture_document_source_metadata(), after);
    assert_eq!(
        project.document_feature_text(source),
        Some(after_text.as_str())
    );
}

#[test]
fn source_metadata_history_rejects_stale_replay_without_moving_the_stack() {
    let (mut project, address) = project_fixture();
    let source = address.layer.source;
    let before = project.capture_document_source_metadata();

    project
        .edit_document_source_metadata(source, |draft| {
            draft.set_feature_text("feature kern { pos A B -123.25; } kern;".into());
            Ok(())
        })
        .unwrap();
    assert!(project.record_document_source_metadata_history(before));
    project
        .edit_document_source_metadata(source, |draft| {
            draft.set_feature_text("feature liga { sub A B by C; } liga;".into());
            Ok(())
        })
        .unwrap();
    let later = project.capture_document_source_metadata();
    let revision = project.document_revision();

    assert_eq!(
        project.replay_document_source_metadata_history(HistoryDirection::Undo),
        Err(HistoryReplayError::Stale)
    );
    assert_eq!(project.capture_document_source_metadata(), later);
    assert_eq!(project.document_revision(), revision);
    assert_eq!(
        project.document_source_metadata_history_depth(HistoryDirection::Undo),
        1
    );
    assert_eq!(
        project.document_source_metadata_history_depth(HistoryDirection::Redo),
        0
    );
}
