// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Stateful headless editing session shared by interactive frontends and AI agents.

use std::collections::BTreeSet;

use kurbo::Vec2;
use runebender_core::font::edit_batch::{
    BooleanOpKind, Operation as EditOperation, apply_canonical_operation, resolve_named_point,
};
use runebender_core::font::history::HistoryDirection;
use runebender_core::font::project::{DocumentEditOutcome, DocumentHistoryReplayOutcome, Project};
use runebender_core::font::variable::GlyphLayerAddress;
use runebender_core::font::{LayerEditDraft, LayerPointType, LayerView, PointId};
use runebender_core::outline::glyph_paths::ordinary_contour_to_bezpath;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::command::{CommandOutcome, EditorCommand, PointTarget};
use crate::input::ToolKind;
use crate::scene::{CanvasScene, SceneContour, ScenePoint, ScenePointKind};
use crate::tools::SelectGesture;

/// Point selection state for the active glyph.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Selection {
    /// Selected point addresses in deterministic order.
    pub points: BTreeSet<PointTarget>,
}

impl Selection {
    /// Returns `true` when no points are selected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Returns the number of selected points.
    #[must_use]
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Clears all selected points.
    pub fn clear(&mut self) -> bool {
        let had = !self.points.is_empty();
        self.points.clear();
        had
    }
}

/// Toolkit-free headless editing session bound to a [`Project`].
#[derive(Debug)]
pub struct EditSession {
    project: Project,
    active_glyph: Option<String>,
    active_tool: ToolKind,
    selection: Selection,
    select_gesture: SelectGesture,
}

impl EditSession {
    /// Create a new headless editing session for `project`.
    #[must_use]
    pub fn new(project: Project) -> Self {
        Self {
            project,
            active_glyph: None,
            active_tool: ToolKind::Select,
            selection: Selection::default(),
            select_gesture: SelectGesture::Idle,
        }
    }

    pub(crate) fn select_gesture(&self) -> SelectGesture {
        self.select_gesture
    }

    pub(crate) fn set_select_gesture(&mut self, gesture: SelectGesture) {
        self.select_gesture = gesture;
    }

    /// Borrow the underlying [`Project`].
    #[must_use]
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Mutably borrow the underlying [`Project`].
    pub fn project_mut(&mut self) -> &mut Project {
        &mut self.project
    }

    /// Consume the session and return the underlying [`Project`].
    #[must_use]
    pub fn into_project(self) -> Project {
        self.project
    }

    /// Name of the currently open glyph, if any.
    #[must_use]
    pub fn active_glyph(&self) -> Option<&str> {
        self.active_glyph.as_deref()
    }

    /// Active interactive tool.
    #[must_use]
    pub fn active_tool(&self) -> ToolKind {
        self.active_tool
    }

    /// Switch the active interactive tool.
    pub fn set_active_tool(&mut self, tool: ToolKind) -> bool {
        if self.active_tool == tool {
            return false;
        }
        self.active_tool = tool;
        true
    }

    /// Current point selection.
    #[must_use]
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    fn active_layer_address(&self) -> Result<GlyphLayerAddress, String> {
        let glyph = self
            .active_glyph
            .as_ref()
            .ok_or_else(|| "no active glyph is open".to_string())?;
        let source = self
            .project
            .document_sources()
            .nth(self.project.active_source_index())
            .ok_or_else(|| "project has no active source".to_string())?;
        Ok(GlyphLayerAddress {
            glyph: glyph.clone(),
            layer: source.default_layer(),
        })
    }

    fn active_layer_view(&self) -> Result<LayerView<'_>, String> {
        let address = self.active_layer_address()?;
        self.project
            .document_layer(&address.glyph, &address.layer)
            .ok_or_else(|| format!("active glyph layer `{}` not found", address.glyph))
    }

    fn resolve_point_ids(&self, explicit: &[PointTarget]) -> Result<Vec<PointId>, String> {
        let layer = self.active_layer_view()?;
        let targets: Vec<PointTarget> = if explicit.is_empty() {
            self.selection.points.iter().copied().collect()
        } else {
            explicit.to_vec()
        };
        let contours: Vec<_> = layer.contours().collect();
        let mut ids = Vec::with_capacity(targets.len());
        for target in targets {
            let contour = contours
                .get(target.contour)
                .ok_or_else(|| format!("contour index {} out of range", target.contour))?;
            let point = contour.points().nth(target.point).ok_or_else(|| {
                format!(
                    "point index {} out of range in contour {}",
                    target.point, target.contour
                )
            })?;
            ids.push(point.id());
        }
        Ok(ids)
    }

    fn resolve_named_targets(
        &self,
        nodes: &[String],
    ) -> Result<(Vec<PointTarget>, Vec<PointId>), String> {
        let layer = self.active_layer_view()?;
        let mut targets = Vec::with_capacity(nodes.len());
        let mut ids = Vec::with_capacity(nodes.len());
        for selector in nodes {
            let ((contour, point), id) = resolve_named_point(layer, selector)?;
            targets.push(PointTarget { contour, point });
            ids.push(id);
        }
        Ok((targets, ids))
    }

    fn commit_layer_edit<F>(&mut self, description: &str, edit: F) -> Result<CommandOutcome, String>
    where
        F: FnOnce(&mut LayerEditDraft) -> Result<bool, String>,
    {
        let address = self.active_layer_address()?;
        let mut tx = self
            .project
            .begin_document_layer_transaction(&address)
            .map_err(|error| error.to_string())?;
        let mutated = edit(tx.draft_mut())?;
        if !mutated {
            return Ok(CommandOutcome::unchanged(format!(
                "{description}: no change"
            )));
        }
        let outcome = self
            .project
            .commit_document_layer_transaction(tx)
            .map_err(|error| error.to_string())?;
        if matches!(outcome, DocumentEditOutcome::Changed { .. }) {
            Ok(CommandOutcome::changed(description))
        } else {
            Ok(CommandOutcome::unchanged(format!(
                "{description}: no change"
            )))
        }
    }

    /// Execute a single [`EditorCommand`] against this session.
    pub fn execute(&mut self, command: EditorCommand) -> Result<CommandOutcome, String> {
        // PointTarget indices are a wire format. Follow the same surviving points
        // across commands that can change the contour order or restore older geometry.
        let remap = !self.selection.is_empty()
            && matches!(
                &command,
                EditorCommand::ReverseContours { .. }
                    | EditorCommand::SetContourStart { .. }
                    | EditorCommand::ToggleContourOpen { .. }
                    | EditorCommand::RemoveOverlap
                    | EditorCommand::BooleanContours { .. }
                    | EditorCommand::ExpandStrokes { .. }
                    | EditorCommand::CleanupHandles { .. }
                    | EditorCommand::ApplyEditOperations { .. }
                    | EditorCommand::Undo
                    | EditorCommand::Redo
            );
        if !remap {
            return self.execute_inner(command);
        }
        let selected: std::collections::HashSet<_> =
            self.resolve_point_ids(&[])?.into_iter().collect();
        let outcome = self.execute_inner(command)?;
        if outcome.changed {
            let mut targets = BTreeSet::new();
            if let Ok(layer) = self.active_layer_view() {
                for (contour, path) in layer.contours().enumerate() {
                    for (point, node) in path.points().enumerate() {
                        if selected.contains(&node.id()) {
                            targets.insert(PointTarget { contour, point });
                        }
                    }
                }
            }
            self.selection.points = targets;
        }
        Ok(outcome)
    }

    fn execute_inner(&mut self, command: EditorCommand) -> Result<CommandOutcome, String> {
        match command {
            EditorCommand::OpenGlyph { glyph } => {
                let source_id = self
                    .project
                    .source_id(self.project.active_source_index())
                    .ok_or_else(|| "project has no active source".to_string())?;
                let exists = self
                    .project
                    .document_source_glyph_entry(source_id, &glyph)?
                    .is_some();
                if !exists {
                    return Err(format!("glyph `{glyph}` not found in active source"));
                }
                let changed = self.active_glyph.as_deref() != Some(glyph.as_str());
                self.active_glyph = Some(glyph.clone());
                if changed {
                    self.selection.clear();
                    Ok(CommandOutcome::changed(format!("Opened glyph `{glyph}`")))
                } else {
                    Ok(CommandOutcome::unchanged(format!(
                        "Glyph `{glyph}` is already open"
                    )))
                }
            }
            EditorCommand::SelectPoints { points } => {
                if !points.is_empty() {
                    self.resolve_point_ids(&points)?;
                }
                let next: BTreeSet<PointTarget> = points.into_iter().collect();
                if self.selection.points == next {
                    return Ok(CommandOutcome::unchanged("Selection unchanged"));
                }
                let count = next.len();
                self.selection.points = next;
                Ok(CommandOutcome::changed(format!(
                    "Selected {count} point(s)"
                )))
            }
            EditorCommand::SelectNodes { nodes } => {
                let (targets, _) = self.resolve_named_targets(&nodes)?;
                let next: BTreeSet<PointTarget> = targets.into_iter().collect();
                if self.selection.points == next {
                    return Ok(CommandOutcome::unchanged("Selection unchanged"));
                }
                let count = next.len();
                self.selection.points = next;
                Ok(CommandOutcome::changed(format!(
                    "Selected {count} named node(s)"
                )))
            }
            EditorCommand::ClearSelection => {
                if self.selection.clear() {
                    Ok(CommandOutcome::changed("Cleared selection"))
                } else {
                    Ok(CommandOutcome::unchanged("Selection already empty"))
                }
            }
            EditorCommand::TranslatePoints {
                points,
                dx,
                dy,
                independent,
            } => {
                let ids = self.resolve_point_ids(&points)?;
                let count = ids.len();
                self.commit_layer_edit(
                    &format!("Translated {count} point(s) by ({dx}, {dy})"),
                    |draft| {
                        draft
                            .translate_points(&ids, &[], Vec2::new(dx, dy), independent)
                            .map_err(|error| error.to_string())
                    },
                )
            }
            EditorCommand::MoveNode {
                node,
                dx,
                dy,
                carry_handles,
            } => {
                let summary = format!("Moved node `{node}` by ({dx}, {dy})");
                let operation = EditOperation::MoveNode {
                    node,
                    dx,
                    dy,
                    carry_handles,
                };
                self.commit_layer_edit(&summary, |draft| {
                    apply_canonical_operation(draft, &operation)?;
                    Ok(true)
                })
            }
            EditorCommand::TranslateNodes {
                nodes,
                dx,
                dy,
                independent,
            } => {
                let ids = if nodes.is_empty() {
                    self.resolve_point_ids(&[])?
                } else {
                    self.resolve_named_targets(&nodes)?.1
                };
                let count = ids.len();
                self.commit_layer_edit(
                    &format!("Translated {count} named node(s) by ({dx}, {dy})"),
                    |draft| {
                        draft
                            .translate_points(&ids, &[], Vec2::new(dx, dy), independent)
                            .map_err(|error| error.to_string())
                    },
                )
            }
            EditorCommand::DeletePoints { points } => {
                let ids = self.resolve_point_ids(&points)?;
                let count = ids.len();
                let outcome = self
                    .commit_layer_edit(&format!("Deleted {count} point(s)"), |draft| {
                        draft.delete_points(&ids).map_err(|error| error.to_string())
                    })?;
                if outcome.changed {
                    self.selection.clear();
                }
                Ok(outcome)
            }
            EditorCommand::ToggleSmoothPoints { points } => {
                let ids = self.resolve_point_ids(&points)?;
                let count = ids.len();
                self.commit_layer_edit(&format!("Toggled smooth on {count} point(s)"), |draft| {
                    draft
                        .toggle_smooth_points(&ids)
                        .map_err(|error| error.to_string())
                })
            }
            EditorCommand::ReverseContours { points } => {
                let ids = self.resolve_point_ids(&points)?;
                self.commit_layer_edit("Reversed contour direction", |draft| {
                    draft
                        .reverse_contours(&ids)
                        .map_err(|error| error.to_string())
                })
            }
            EditorCommand::SetContourStart { point } => {
                let ids = self.resolve_point_ids(&[point])?;
                let id = ids[0];
                self.commit_layer_edit("Set contour start point", |draft| {
                    draft
                        .set_contour_start(id)
                        .map_err(|error| error.to_string())
                })
            }
            EditorCommand::ToggleContourOpen { point } => {
                let ids = self.resolve_point_ids(&[point])?;
                let id = ids[0];
                self.commit_layer_edit("Toggled contour open/closed", |draft| {
                    draft
                        .toggle_contour_open(id)
                        .map_err(|error| error.to_string())
                })
            }
            EditorCommand::SetAdvanceWidth { width } => self
                .commit_layer_edit(&format!("Set advance width to {width}"), |draft| {
                    draft.set_width(width).map_err(|error| error.to_string())
                }),
            EditorCommand::RemoveOverlap => self.commit_layer_edit("Removed overlap", |draft| {
                apply_canonical_operation(
                    draft,
                    &EditOperation::BooleanContours {
                        op: BooleanOpKind::Union,
                    },
                )?;
                Ok(true)
            }),
            EditorCommand::BooleanContours { op } => {
                self.commit_layer_edit(&format!("Applied boolean contour op `{op:?}`"), |draft| {
                    apply_canonical_operation(draft, &EditOperation::BooleanContours { op })?;
                    Ok(true)
                })
            }
            EditorCommand::ExpandStrokes {
                width,
                merge_filled,
            } => self.commit_layer_edit("Expanded strokes", |draft| {
                apply_canonical_operation(
                    draft,
                    &EditOperation::ExpandStrokes {
                        width,
                        merge_filled,
                    },
                )?;
                Ok(true)
            }),
            EditorCommand::CleanupHandles { harmonize } => {
                self.commit_layer_edit("Cleaned up handles", |draft| {
                    apply_canonical_operation(draft, &EditOperation::CleanupHandles { harmonize })?;
                    Ok(true)
                })
            }
            EditorCommand::ApplyEditOperations { operations } => {
                if operations.is_empty() {
                    return Ok(CommandOutcome::unchanged(
                        "ApplyEditOperations: empty operation list",
                    ));
                }
                let count = operations.len();
                self.commit_layer_edit(&format!("Applied {count} edit operation(s)"), |draft| {
                    for operation in &operations {
                        apply_canonical_operation(draft, operation)?;
                    }
                    Ok(true)
                })
            }
            EditorCommand::Undo => {
                let address = self.active_layer_address()?;
                let outcome = self
                    .project
                    .replay_document_layer_history(&address, HistoryDirection::Undo)
                    .map_err(|error| error.to_string())?;
                if !matches!(outcome, DocumentHistoryReplayOutcome::Empty { .. }) {
                    Ok(CommandOutcome::changed("Undid last edit"))
                } else {
                    Ok(CommandOutcome::unchanged("Nothing to undo"))
                }
            }
            EditorCommand::Redo => {
                let address = self.active_layer_address()?;
                let outcome = self
                    .project
                    .replay_document_layer_history(&address, HistoryDirection::Redo)
                    .map_err(|error| error.to_string())?;
                if !matches!(outcome, DocumentHistoryReplayOutcome::Empty { .. }) {
                    Ok(CommandOutcome::changed("Redid edit"))
                } else {
                    Ok(CommandOutcome::unchanged("Nothing to redo"))
                }
            }
        }
    }

    /// Execute a batch of [`EditorCommand`]s in order, stopping at the first error.
    pub fn execute_batch(
        &mut self,
        commands: Vec<EditorCommand>,
    ) -> Result<Vec<CommandOutcome>, String> {
        let mut outcomes = Vec::with_capacity(commands.len());
        for command in commands {
            outcomes.push(self.execute(command)?);
        }
        Ok(outcomes)
    }

    /// Build a toolkit-free [`CanvasScene`] snapshot for the active glyph.
    #[must_use]
    pub fn scene(&self) -> CanvasScene {
        let Ok(layer) = self.active_layer_view() else {
            return CanvasScene {
                glyph_name: self.active_glyph.clone(),
                ..CanvasScene::default()
            };
        };
        let mut contours = Vec::new();
        for (contour_idx, contour) in layer.contours().enumerate() {
            let path = ordinary_contour_to_bezpath(contour);
            let mut points = Vec::new();
            for (point_idx, point) in contour.points().enumerate() {
                let target = PointTarget {
                    contour: contour_idx,
                    point: point_idx,
                };
                let kind = if matches!(point.point_type(), LayerPointType::OffCurve) {
                    ScenePointKind::OffCurve
                } else if point.is_smooth() {
                    ScenePointKind::Smooth
                } else {
                    ScenePointKind::Corner
                };
                points.push(ScenePoint {
                    target,
                    source_id: point.source_identifier().map(str::to_owned),
                    pos: point.position(),
                    kind,
                    selected: self.selection.points.contains(&target),
                });
            }
            contours.push(SceneContour {
                source_id: contour.source_identifier().map(str::to_owned),
                path,
                points,
                closed: contour.is_closed(),
            });
        }
        CanvasScene {
            glyph_name: self.active_glyph.clone(),
            contours,
            marquee: self.select_gesture.marquee_rect(),
            guides: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn load_core_fixture() -> Project {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core-Regular.ufo");
        Project::load(&path).expect("core fixture loads")
    }

    #[test]
    fn contour_start_and_history_follow_the_selected_point() {
        let mut session = EditSession::new(load_core_fixture());
        session
            .execute(EditorCommand::OpenGlyph { glyph: "A".into() })
            .unwrap();
        let first = PointTarget {
            contour: 0,
            point: 0,
        };
        session
            .execute(EditorCommand::SelectPoints {
                points: vec![first],
            })
            .unwrap();
        let position = |session: &EditSession| {
            session.scene().contours[0]
                .points
                .iter()
                .find(|p| p.selected)
                .unwrap()
                .pos
        };
        let before = position(&session);
        for command in [
            EditorCommand::SetContourStart {
                point: PointTarget {
                    contour: 0,
                    point: 1,
                },
            },
            EditorCommand::Undo,
            EditorCommand::Redo,
        ] {
            session.execute(command).unwrap();
            assert_eq!(position(&session), before);
        }
        session
            .execute(EditorCommand::TranslatePoints {
                points: vec![],
                dx: 11.,
                dy: 0.,
                independent: false,
            })
            .unwrap();
        assert_eq!(position(&session), before + Vec2::new(11., 0.));
    }

    #[test]
    fn open_glyph_translate_undo_redo_and_scene_work_headlessly() {
        let mut session = EditSession::new(load_core_fixture());
        let outcome = session
            .execute(EditorCommand::OpenGlyph {
                glyph: "A".to_string(),
            })
            .expect("open glyph succeeds");
        assert!(outcome.changed, "opening a glyph should report changed");

        let before_scene = session.scene();
        assert!(
            !before_scene.contours.is_empty(),
            "glyph A should have contours in CanvasScene"
        );
        let start_pos = before_scene.contours[0].points[0].pos;

        let target = PointTarget {
            contour: 0,
            point: 0,
        };
        session
            .execute(EditorCommand::SelectPoints {
                points: vec![target],
            })
            .expect("select succeeds");
        let moved = session
            .execute(EditorCommand::TranslatePoints {
                points: Vec::new(),
                dx: 25.0,
                dy: -10.0,
                independent: false,
            })
            .expect("translate succeeds");
        assert!(moved.changed, "translating point should report changed");

        let after_scene = session.scene();
        let moved_pos = after_scene.contours[0].points[0].pos;
        assert!(
            (moved_pos.x - (start_pos.x + 25.0)).abs() < 1e-6
                && (moved_pos.y - (start_pos.y - 10.0)).abs() < 1e-6,
            "point should move by (25, -10)"
        );
        assert!(
            after_scene.contours[0].points[0].selected,
            "scene point should reflect selection"
        );

        let undone = session.execute(EditorCommand::Undo).expect("undo succeeds");
        assert!(undone.changed, "undo should report changed");
        let undone_pos = session.scene().contours[0].points[0].pos;
        assert!(
            (undone_pos.x - start_pos.x).abs() < 1e-6 && (undone_pos.y - start_pos.y).abs() < 1e-6,
            "undo should restore original point position"
        );

        let redone = session.execute(EditorCommand::Redo).expect("redo succeeds");
        assert!(redone.changed, "redo should report changed");
        let redone_pos = session.scene().contours[0].points[0].pos;
        assert!(
            (redone_pos.x - moved_pos.x).abs() < 1e-6 && (redone_pos.y - moved_pos.y).abs() < 1e-6,
            "redo should reapply point translation"
        );
    }

    #[test]
    fn set_advance_width_commits_and_undoes() {
        let mut session = EditSession::new(load_core_fixture());
        session
            .execute(EditorCommand::OpenGlyph {
                glyph: "A".to_string(),
            })
            .expect("open glyph");
        let changed = session
            .execute(EditorCommand::SetAdvanceWidth { width: 777.0 })
            .expect("set width");
        assert!(changed.changed, "setting width should report changed");
        let undone = session.execute(EditorCommand::Undo).expect("undo width");
        assert!(undone.changed, "undoing width should report changed");
    }

    #[test]
    fn editor_command_schema_generates_cleanly() {
        let schema = schemars::schema_for!(EditorCommand);
        let json = serde_json::to_string(&schema).expect("schema serializes");
        assert!(
            json.contains("open_glyph")
                && json.contains("translate_points")
                && json.contains("set_advance_width"),
            "schema should expose command variants"
        );
    }
}
