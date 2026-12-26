// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Headless JSON batch runner and JSON Schema discovery for AI agents and CLI scripts.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::command::{CommandOutcome, EditorCommand};
use crate::session::EditSession;

/// Serializable summary of a [`crate::CanvasScene`] for headless AI inspection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SceneSummary {
    /// Currently open glyph name, if any.
    pub glyph_name: Option<String>,
    /// Number of contours in the active glyph.
    pub contour_count: usize,
    /// Total number of points across all contours.
    pub point_count: usize,
    /// Number of currently selected points.
    pub selected_point_count: usize,
}

/// Structured report returned by [`run_json_batch`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BatchReport {
    /// Ordered outcomes for each executed [`EditorCommand`].
    pub outcomes: Vec<CommandOutcome>,
    /// Whether any command mutated the document or session.
    pub any_changed: bool,
    /// Resulting headless scene summary.
    pub scene: SceneSummary,
}

/// Return the JSON Schema for [`EditorCommand`] so MCP and CLI agents can discover all commands.
#[must_use]
pub fn editor_command_schema_json() -> String {
    let schema = schemars::schema_for!(EditorCommand);
    serde_json::to_string_pretty(&schema).unwrap_or_default()
}

/// Parse a JSON array of [`EditorCommand`]s and execute them against `session`.
pub fn run_json_batch(session: &mut EditSession, json: &str) -> Result<BatchReport, String> {
    let commands: Vec<EditorCommand> = serde_json::from_str(json)
        .map_err(|error| format!("invalid command batch JSON: {error}"))?;
    let outcomes = session.execute_batch(commands)?;
    let any_changed = outcomes.iter().any(|outcome| outcome.changed);
    let scene_data = session.scene();
    let point_count = scene_data.contours.iter().map(|c| c.points.len()).sum();
    let selected_point_count = scene_data
        .contours
        .iter()
        .flat_map(|c| c.points.iter())
        .filter(|p| p.selected)
        .count();
    Ok(BatchReport {
        outcomes,
        any_changed,
        scene: SceneSummary {
            glyph_name: scene_data.glyph_name,
            contour_count: scene_data.contours.len(),
            point_count,
            selected_point_count,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use runebender_core::font::project::Project;

    use super::*;

    #[test]
    fn json_batch_executes_and_reports_scene_summary() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core-Regular.ufo");
        let project = Project::load(&path).expect("core fixture loads");
        let mut session = EditSession::new(project);
        let batch = r#"[
            {"op": "open_glyph", "glyph": "A"},
            {"op": "select_points", "points": [{"contour": 0, "point": 0}]},
            {"op": "translate_points", "dx": 12.0, "dy": -4.0}
        ]"#;
        let report = run_json_batch(&mut session, batch).expect("batch succeeds");
        assert!(report.any_changed, "batch should report changes");
        assert_eq!(report.outcomes.len(), 3);
        assert_eq!(report.scene.glyph_name.as_deref(), Some("A"));
        assert_eq!(report.scene.selected_point_count, 1);
        assert!(
            report.scene.contour_count > 0 && report.scene.point_count > 0,
            "scene summary should report glyph geometry"
        );
    }

    #[test]
    fn json_batch_supports_named_nodes_and_headless_geometry_operations() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("NamedBatch.lilufo.json");
        let doc = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Named Batch",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "style": {
    "name": "Regular",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "O": {
      "unicodes": ["U+004F"],
      "origin": {
        "at": {},
        "width": 700,
        "contours": [{
          "id": "outer",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "bottom", [350, 0]],
            ["C", "right", [500, 0], [600, 150], [600, 350]],
            ["C", "top", [600, 550], [500, 700], [350, 700]],
            ["C", "left", [200, 700], [100, 550], [100, 350]],
            ["ZC", [100, 150], [200, 0]]
          ]
        }]
      }
    }
  }
}"#;
        std::fs::write(&path, doc).expect("write lilufo fixture");
        let project = Project::load(&path).expect("lilufo fixture loads");
        let mut session = EditSession::new(project);

        let batch = r#"[
            {"op": "open_glyph", "glyph": "O"},
            {"op": "select_nodes", "nodes": ["outer.right"]},
            {"op": "move_node", "node": "outer.right", "dx": 24.0, "dy": 0.0},
            {"op": "apply_edit_operations", "operations": [
                {"op": "scale_handle", "node": "outer.right", "side": "both", "ratio": 0.5},
                {"op": "enforce_tangent", "node": "outer.top", "tangent": "horizontal"}
            ]}
        ]"#;
        let report = run_json_batch(&mut session, batch).expect("named batch succeeds");
        assert!(report.any_changed);
        assert_eq!(report.scene.selected_point_count, 1);

        let scene = session.scene();
        assert_eq!(scene.contours[0].source_id.as_deref(), Some("outer"));
        let right_idx = scene.contours[0]
            .points
            .iter()
            .position(|pt| pt.source_id.as_deref() == Some("outer.right"))
            .expect("outer.right point present with source_id");
        let len = scene.contours[0].points.len();
        let prev_idx = (right_idx + len - 1) % len;
        let next_idx = (right_idx + 1) % len;
        assert_eq!(
            scene.contours[0].points[right_idx].pos,
            kurbo::Point::new(624.0, 350.0)
        );
        assert_eq!(
            scene.contours[0].points[prev_idx].pos,
            kurbo::Point::new(624.0, 250.0)
        );
        assert_eq!(
            scene.contours[0].points[next_idx].pos,
            kurbo::Point::new(624.0, 450.0)
        );

        // Undo reverses ApplyEditOperations cleanly in one step.
        session.execute(EditorCommand::Undo).expect("undo");
        assert_eq!(
            session.scene().contours[0].points[prev_idx].pos,
            kurbo::Point::new(624.0, 150.0)
        );
    }

    #[test]
    fn json_batch_executes_remove_overlap_expand_strokes_and_cleanup_handles() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core-Regular.ufo");
        let project = Project::load(&path).expect("core fixture loads");
        let mut session = EditSession::new(project);

        let batch = r#"[
            {"op": "open_glyph", "glyph": "A"},
            {"op": "apply_edit_operations", "operations": [{
                "op": "set_outline",
                "contours": [
                    {"points": [
                        {"type": "line", "x": 0.0, "y": 0.0},
                        {"type": "line", "x": 100.0, "y": 0.0},
                        {"type": "line", "x": 100.0, "y": 100.0},
                        {"type": "line", "x": 0.0, "y": 100.0}
                    ]},
                    {"points": [
                        {"type": "line", "x": 50.0, "y": 0.0},
                        {"type": "line", "x": 150.0, "y": 0.0},
                        {"type": "line", "x": 150.0, "y": 100.0},
                        {"type": "line", "x": 50.0, "y": 100.0}
                    ]}
                ]
            }]},
            {"op": "remove_overlap"}
        ]"#;
        let report = run_json_batch(&mut session, batch).expect("overlap batch succeeds");
        assert!(report.any_changed);
        assert_eq!(report.scene.contour_count, 1);

        let stroke_batch = r#"[
            {"op": "apply_edit_operations", "operations": [{
                "op": "set_outline",
                "contours": [
                    {"points": [
                        {"type": "move", "x": 0.0, "y": 100.0},
                        {"type": "line", "x": 200.0, "y": 100.0}
                    ]},
                    {"points": [
                        {"type": "move", "x": 100.0, "y": 0.0},
                        {"type": "line", "x": 100.0, "y": 200.0}
                    ]}
                ]
            }]},
            {"op": "expand_strokes", "width": 40.0}
        ]"#;
        let stroke_report =
            run_json_batch(&mut session, stroke_batch).expect("stroke batch succeeds");
        assert!(stroke_report.any_changed);
        assert_eq!(stroke_report.scene.contour_count, 1);

        let cleanup_batch = r#"[
            {"op": "apply_edit_operations", "operations": [{
                "op": "set_outline",
                "contours": [{
                    "points": [
                        {"type": "line", "x": 0.0, "y": 0.0},
                        {"type": "offcurve", "x": 0.0, "y": 0.0},
                        {"type": "offcurve", "x": 100.0, "y": 0.0},
                        {"type": "curve", "x": 100.0, "y": 0.0},
                        {"type": "line", "x": 100.0, "y": 100.0}
                    ]
                }]
            }]},
            {"op": "cleanup_handles"}
        ]"#;
        let cleanup_report =
            run_json_batch(&mut session, cleanup_batch).expect("cleanup batch succeeds");
        assert!(cleanup_report.any_changed);
        assert_eq!(cleanup_report.scene.point_count, 3);
    }
}
