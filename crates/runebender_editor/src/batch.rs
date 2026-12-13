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
}
