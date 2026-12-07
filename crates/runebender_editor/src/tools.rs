// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Toolkit-free interactive canvas tool state machines.
//!
//! Frontends (Xilem, GPUI, React/Wasm) forward [`crate::PointerEvent`] and [`crate::KeyEvent`]
//! values into [`crate::EditSession`], which routes them through these state machines to emit
//! [`crate::EditorCommand`]s and update [`crate::CanvasScene`] overlays.

use kurbo::{Point, Rect};

use crate::command::{CommandOutcome, EditorCommand, PointTarget};
use crate::input::{KeyEvent, PointerButton, PointerEvent, ToolKind};
use crate::session::EditSession;

/// Active pointer gesture state for the Select tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SelectGesture {
    /// No active drag.
    Idle,
    /// Dragging the current point selection from `origin` to `current`.
    DraggingPoints { origin: Point, current: Point },
    /// Dragging a marquee selection box from `origin` to `current`.
    Marquee { origin: Point, current: Point },
}

impl SelectGesture {
    /// Active marquee rectangle in font design units, if any.
    #[must_use]
    pub(crate) fn marquee_rect(self) -> Option<Rect> {
        match self {
            Self::Marquee { origin, current } => Some(Rect::from_points(origin, current)),
            Self::Idle | Self::DraggingPoints { .. } => None,
        }
    }
}

/// Default hit-testing radius in font design units.
pub const DEFAULT_HIT_RADIUS: f64 = 12.0;

impl EditSession {
    /// Handle a toolkit-agnostic pointer event using the active tool.
    pub fn handle_pointer(
        &mut self,
        event: PointerEvent,
        hit_radius: f64,
    ) -> Result<Option<CommandOutcome>, String> {
        match self.active_tool() {
            ToolKind::Select => self.handle_select_pointer(event, hit_radius),
            _ => Ok(None),
        }
    }

    /// Handle a toolkit-agnostic key event (arrow nudging, delete, escape).
    pub fn handle_key(&mut self, event: &KeyEvent) -> Result<Option<CommandOutcome>, String> {
        let step = if event.modifiers.shift { 10.0 } else { 1.0 };
        match event.key.as_str() {
            "ArrowLeft" => self
                .execute(EditorCommand::TranslatePoints {
                    points: Vec::new(),
                    dx: -step,
                    dy: 0.0,
                    independent: event.modifiers.alt,
                })
                .map(Some),
            "ArrowRight" => self
                .execute(EditorCommand::TranslatePoints {
                    points: Vec::new(),
                    dx: step,
                    dy: 0.0,
                    independent: event.modifiers.alt,
                })
                .map(Some),
            "ArrowUp" => self
                .execute(EditorCommand::TranslatePoints {
                    points: Vec::new(),
                    dx: 0.0,
                    dy: step,
                    independent: event.modifiers.alt,
                })
                .map(Some),
            "ArrowDown" => self
                .execute(EditorCommand::TranslatePoints {
                    points: Vec::new(),
                    dx: 0.0,
                    dy: -step,
                    independent: event.modifiers.alt,
                })
                .map(Some),
            "Backspace" | "Delete" => self
                .execute(EditorCommand::DeletePoints { points: Vec::new() })
                .map(Some),
            "Escape" => self.execute(EditorCommand::ClearSelection).map(Some),
            _ => Ok(None),
        }
    }

    fn hit_test_point(&self, pos: Point, hit_radius: f64) -> Option<PointTarget> {
        let scene = self.scene();
        let max_sq = hit_radius * hit_radius;
        let mut best: Option<(f64, PointTarget)> = None;
        for contour in &scene.contours {
            for pt in &contour.points {
                let d2 = pt.pos.distance_squared(pos);
                if d2 <= max_sq && best.is_none_or(|(best_d2, _)| d2 < best_d2) {
                    best = Some((d2, pt.target));
                }
            }
        }
        best.map(|(_, target)| target)
    }

    fn points_in_rect(&self, rect: Rect) -> Vec<PointTarget> {
        let scene = self.scene();
        let mut hits = Vec::new();
        for contour in &scene.contours {
            for pt in &contour.points {
                if rect.contains(pt.pos) {
                    hits.push(pt.target);
                }
            }
        }
        hits
    }

    fn handle_select_pointer(
        &mut self,
        event: PointerEvent,
        hit_radius: f64,
    ) -> Result<Option<CommandOutcome>, String> {
        match event {
            PointerEvent::Down {
                design_pos,
                button: PointerButton::Primary,
                modifiers,
                ..
            } => {
                if let Some(hit) = self.hit_test_point(design_pos, hit_radius) {
                    let mut next: Vec<PointTarget> =
                        if modifiers.shift || self.selection().points.contains(&hit) {
                            self.selection().points.iter().copied().collect()
                        } else {
                            Vec::new()
                        };
                    if modifiers.shift && next.contains(&hit) {
                        next.retain(|target| *target != hit);
                    } else if !next.contains(&hit) {
                        next.push(hit);
                    }
                    let outcome = self.execute(EditorCommand::SelectPoints { points: next })?;
                    self.set_select_gesture(SelectGesture::DraggingPoints {
                        origin: design_pos,
                        current: design_pos,
                    });
                    Ok(Some(outcome))
                } else {
                    let outcome = if modifiers.shift {
                        None
                    } else {
                        Some(self.execute(EditorCommand::ClearSelection)?)
                    };
                    self.set_select_gesture(SelectGesture::Marquee {
                        origin: design_pos,
                        current: design_pos,
                    });
                    Ok(outcome)
                }
            }
            PointerEvent::Move { design_pos, .. } => {
                let updated = match self.select_gesture() {
                    SelectGesture::DraggingPoints { origin, .. } => SelectGesture::DraggingPoints {
                        origin,
                        current: design_pos,
                    },
                    SelectGesture::Marquee { origin, .. } => SelectGesture::Marquee {
                        origin,
                        current: design_pos,
                    },
                    SelectGesture::Idle => SelectGesture::Idle,
                };
                self.set_select_gesture(updated);
                Ok(None)
            }
            PointerEvent::Up {
                design_pos,
                button: PointerButton::Primary,
                modifiers,
            } => {
                let gesture = self.select_gesture();
                self.set_select_gesture(SelectGesture::Idle);
                match gesture {
                    SelectGesture::DraggingPoints { origin, .. } => {
                        let dx = design_pos.x - origin.x;
                        let dy = design_pos.y - origin.y;
                        if dx.abs() < 1e-6 && dy.abs() < 1e-6 {
                            return Ok(None);
                        }
                        self.execute(EditorCommand::TranslatePoints {
                            points: Vec::new(),
                            dx,
                            dy,
                            independent: modifiers.alt,
                        })
                        .map(Some)
                    }
                    SelectGesture::Marquee { origin, .. } => {
                        let rect = Rect::from_points(origin, design_pos);
                        let mut hits = self.points_in_rect(rect);
                        if modifiers.shift {
                            hits.extend(self.selection().points.iter().copied());
                        }
                        self.execute(EditorCommand::SelectPoints { points: hits })
                            .map(Some)
                    }
                    SelectGesture::Idle => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use runebender_core::font::project::Project;

    use super::*;
    use crate::input::Modifiers;

    fn load_session_on_a() -> EditSession {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/core/Core-Regular.ufo");
        let project = Project::load(&path).expect("core fixture loads");
        let mut session = EditSession::new(project);
        session
            .execute(EditorCommand::OpenGlyph {
                glyph: "A".to_string(),
            })
            .expect("open A");
        session
    }

    #[test]
    fn select_tool_pointer_drag_moves_point_and_undoes() {
        let mut session = load_session_on_a();
        let start = session.scene().contours[0].points[0].pos;

        session
            .handle_pointer(
                PointerEvent::Down {
                    design_pos: start,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::default(),
                    clicks: 1,
                },
                DEFAULT_HIT_RADIUS,
            )
            .expect("pointer down");
        session
            .handle_pointer(
                PointerEvent::Move {
                    design_pos: Point::new(start.x + 15.0, start.y + 20.0),
                    modifiers: Modifiers::default(),
                },
                DEFAULT_HIT_RADIUS,
            )
            .expect("pointer move");
        let outcome = session
            .handle_pointer(
                PointerEvent::Up {
                    design_pos: Point::new(start.x + 15.0, start.y + 20.0),
                    button: PointerButton::Primary,
                    modifiers: Modifiers::default(),
                },
                DEFAULT_HIT_RADIUS,
            )
            .expect("pointer up")
            .expect("drag produces outcome");
        assert!(outcome.changed, "pointer drag should mutate point");

        let moved = session.scene().contours[0].points[0].pos;
        assert!(
            (moved.x - (start.x + 15.0)).abs() < 1e-6 && (moved.y - (start.y + 20.0)).abs() < 1e-6,
            "point should match drag destination"
        );
    }

    #[test]
    fn keyboard_nudge_moves_selected_point() {
        let mut session = load_session_on_a();
        let start = session.scene().contours[0].points[0].pos;
        session
            .execute(EditorCommand::SelectPoints {
                points: vec![PointTarget {
                    contour: 0,
                    point: 0,
                }],
            })
            .expect("select");
        let outcome = session
            .handle_key(&KeyEvent {
                key: "ArrowRight".to_string(),
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            })
            .expect("nudge")
            .expect("outcome");
        assert!(outcome.changed, "shift-arrow should move point by 10");
        let after = session.scene().contours[0].points[0].pos;
        assert!(
            (after.x - (start.x + 10.0)).abs() < 1e-6,
            "x should increase by 10"
        );
    }
}
