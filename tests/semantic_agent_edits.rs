// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The public agent wire operations share the same geometry, conflict checks and replay as the editor.

use kurbo::{Point, Shape as _};
use runebender::automation::agent_edit::{AgentEditRequest, AgentLayerEdits, EditAuthorization};
use runebender::automation::script_recipe::capture;
use runebender::font::history::HistoryDirection;
use runebender::font::project::{DocumentEditTransactionOutcome, Project};
use runebender::font::variable::{GlyphLayerAddress, SourceId};
use serde_json::{Value, json};
use std::path::Path;

fn request(project: &Project, master: usize, glyph: &str, ops: Value) -> AgentEditRequest {
    let source = project.source_id(master).unwrap();
    let target = capture(
        project,
        source,
        &[glyph.to_owned()],
        "check".into(),
        std::collections::BTreeMap::new(),
    )
    .unwrap()
    .layers
    .remove(0)
    .guard;
    AgentEditRequest {
        expected_document_epoch: "test".into(),
        actor: "agent".into(),
        operation_key: "check".into(),
        authorization: EditAuthorization::UserApproved,
        source: source.0,
        history_name: "semantic edit".into(),
        reads: vec![],
        edits: vec![AgentLayerEdits {
            target,
            operations: serde_json::from_value(ops).unwrap(),
        }],
    }
}

fn address(project: &Project, source: SourceId, glyph: &str) -> GlyphLayerAddress {
    GlyphLayerAddress {
        glyph: glyph.into(),
        layer: project.document_source(source).unwrap().default_layer(),
    }
}

fn exercise(project: &mut Project, master: usize, glyph: &str, op: Value) {
    let source = project.source_id(master).unwrap();
    let addr = address(project, source, glyph);
    let before = project.capture_document_layer(&addr).unwrap();
    let original = request(project, master, glyph, json!([op]));
    let staged = original.stage(project).unwrap();
    let DocumentEditTransactionOutcome::Changed {
        history_group,
        changed_objects,
        ..
    } = project.commit_document_edit_transaction(staged).unwrap()
    else {
        panic!("expected an edit for {op}")
    };
    assert!(!changed_objects.is_empty());
    let after = project.capture_document_layer(&addr).unwrap();
    assert!(
        original.stage(project).is_err(),
        "stale layer accepted for {op}"
    );
    let repeated = request(project, master, glyph, json!([op]))
        .stage(project)
        .unwrap();
    assert!(
        matches!(
            project.commit_document_edit_transaction(repeated).unwrap(),
            DocumentEditTransactionOutcome::Unchanged { .. }
        ),
        "{op}"
    );
    project
        .replay_document_edit_history_group(history_group, HistoryDirection::Undo)
        .unwrap();
    assert_eq!(before, project.capture_document_layer(&addr).unwrap());
    project
        .replay_document_edit_history_group(history_group, HistoryDirection::Redo)
        .unwrap();
    assert_eq!(after, project.capture_document_layer(&addr).unwrap());
}

#[test]
fn all_semantic_operations_replay_preserve_guards_and_are_idempotent() {
    let mut project = Project::load(Path::new("tests/fixtures/core/Core.designspace")).unwrap();
    let source = project.source_id(1).unwrap();
    let a = address(&project, source, "A");
    exercise(
        &mut project,
        1,
        "A",
        json!({"op":"correct_contour_direction"}),
    );
    assert!(project.document_layer_path(&a).unwrap().area() > 0.0);
    exercise(&mut project, 1, "A", json!({"op":"fix_compatibility"}));
    assert!(project.document_layer_path(&a).unwrap().area() < 0.0);
    let anchor = project
        .document_layer("A", &a.layer)
        .unwrap()
        .anchors()
        .next()
        .unwrap()
        .id()
        .to_wire();
    exercise(
        &mut project,
        1,
        "A",
        json!({"op":"align_anchor","anchor_id":anchor,"horizontal":"center","vertical":"max","offset_y":45}),
    );
    assert_eq!(
        project
            .document_layer("A", &a.layer)
            .unwrap()
            .anchors()
            .next()
            .unwrap()
            .position(),
        Point::new(320.0, 745.0)
    );

    let rect = |x: f64| json!({"points":[{"type":"line","x":x,"y":0},{"type":"line","x":x+100.0,"y":0},{"type":"line","x":x+100.0,"y":100},{"type":"line","x":x,"y":100}]});
    let prepare = request(
        &project,
        1,
        "A",
        json!([{"op":"replace_contours","contours":[rect(0.0), rect(50.0)]}]),
    )
    .stage(&project)
    .unwrap();
    project.commit_document_edit_transaction(prepare).unwrap();
    exercise(&mut project, 1, "A", json!({"op":"remove_overlaps"}));
    assert_eq!(
        project
            .document_layer("A", &a.layer)
            .unwrap()
            .contours()
            .count(),
        1
    );
    assert!((project.document_layer_path(&a).unwrap().area().abs() - 15000.0).abs() < 0.01);

    for (kind, controls) in [
        ("qcurve", vec![(50, 100), (80, 50)]),
        ("curve", vec![(0, 80), (100, 120)]),
    ] {
        let mut points = vec![json!({"type":"move","x":0,"y":0})];
        points.extend(
            controls
                .iter()
                .map(|(x, y)| json!({"type":"offcurve","x":x,"y":y})),
        );
        points.push(json!({"type":kind,"x":100,"y":0}));
        let prepare = request(
            &project,
            1,
            "A",
            json!([{"op":"replace_contours","contours":[{"points":points}]}]),
        )
        .stage(&project)
        .unwrap();
        project.commit_document_edit_transaction(prepare).unwrap();
        let before = project.document_layer_path(&a).unwrap().bounding_box();
        exercise(&mut project, 1, "A", json!({"op":"add_extrema"}));
        let after = project.document_layer_path(&a).unwrap().bounding_box();
        assert!((before.y1 - after.y1).abs() < 1e-7);
    }
}

#[test]
fn component_bounds_follow_the_transform_and_stale_dependencies_reject() {
    let mut project = Project::load(Path::new("tests/fixtures/core/Core.designspace")).unwrap();
    let source = project.source_id(0).unwrap();
    let addr = address(&project, source, "Agrave");
    project
        .edit_document_layer("Agrave", &addr.layer, |draft| {
            draft.add_anchor("top".into(), Point::ORIGIN)?;
            Ok(())
        })
        .unwrap();
    let layer = project.document_layer("Agrave", &addr.layer).unwrap();
    let anchor = layer.anchors().next().unwrap().id().to_wire();
    let accent = layer.components().nth(1).unwrap();
    let op = json!({"op":"align_anchor","anchor_id":anchor,"component_id":accent.id().to_wire(),"horizontal":"max","vertical":"max"});
    let staged = request(&project, 0, "Agrave", json!([op]))
        .stage(&project)
        .unwrap();
    project
        .edit_document_layer("gravecomb", &addr.layer, |draft| {
            draft.set_width(42.0)?;
            Ok(())
        })
        .unwrap();
    assert!(project.commit_document_edit_transaction(staged).is_err());
    exercise(&mut project, 0, "Agrave", op);
    let base = project
        .document_layer_path(&address(&project, source, "gravecomb"))
        .unwrap()
        .bounding_box();
    let position = project
        .document_layer("Agrave", &addr.layer)
        .unwrap()
        .anchors()
        .next()
        .unwrap()
        .position();
    assert_eq!(position, Point::new(base.x1 + 320.0, base.y1 + 720.0));
}

#[test]
fn incompatible_point_count_reports_the_contour_and_both_counts() {
    let project = Project::load(Path::new("tests/fixtures/arabic/Arabic.designspace")).unwrap();
    let error = request(&project, 1, "noon-ar", json!([{"op":"fix_compatibility"}]))
        .stage(&project)
        .unwrap_err();
    assert!(format!("{error:?}").contains("contour 0 has 5 points against 4"));
}

#[cfg(feature = "application")]
#[test]
fn saved_source_cli_exports_a_separate_edited_copy() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let directory = tempfile::tempdir().unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_runebender"))
        .args([
            "agent",
            "edit",
            "--font",
            "tests/fixtures/core/Core-Regular.ufo",
            "--master",
            "0",
            "--glyph",
            "A",
            "--output-directory",
        ])
        .arg(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(process.stdin.take().unwrap(), "{}",json!([{"op":"align_anchor","anchor_name":"top","horizontal":"center","vertical":"max","offset_y":55}])).unwrap();
    let result = process.wait_with_output().unwrap();
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(result.status.success(), "{report}");
    assert_eq!(report["changed"], true);
    assert_eq!(report["after"]["anchors"][0]["y"], 755.0);
    let read_anchor = |path: &Path| {
        let project = Project::load(path).unwrap();
        let layer = project
            .document_source(project.source_id(0).unwrap())
            .unwrap()
            .default_layer();
        project
            .document_layer("A", &layer)
            .unwrap()
            .anchors()
            .next()
            .unwrap()
            .position()
            .y
    };
    assert_eq!(
        read_anchor(&directory.path().join("Core-Regular.ufo")),
        755.0
    );
    assert_eq!(
        read_anchor(Path::new("tests/fixtures/core/Core-Regular.ufo")),
        720.0
    );
}
