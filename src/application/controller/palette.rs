// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Snapshot the command target when search opens, then use ordinary editor history.

use super::features::{review::ReviewMode, review_reading::Sample};
use crate::application::command::palette::{Context, Editor, Operation, Target};
use crate::application::state::workspace::{AppState, Mode, Workspace};
use std::sync::Arc;

impl AppState {
    // Defer outline measurements until the palette actually opens.
    pub(crate) fn palette_context(&self) -> Option<Box<dyn Fn() -> Context>> {
        self.workspace.as_ref().map(Workspace::command_context)
    }
}

impl Workspace {
    pub(crate) fn command_context(&self) -> Box<dyn Fn() -> Context> {
        let app = self;
        let names = app.font.name_index();
        let session = Arc::downgrade(&app.session);
        let quadrant = app.inspector.coord_quadrant;
        let master = app.font.active();
        let revision = app.font.project.document_revision();
        let editable = app.palette_editable();
        let mode = if app.preview.proof_view {
            "Proof"
        } else {
            match app.mode {
                Mode::Editor(_) => "Editor",
                Mode::Overview => "Overview",
                Mode::FontInfo => "Font Info",
                Mode::Graph => "Graph",
            }
        };
        Box::new(move || {
            let Some(session) = session.upgrade() else {
                return Context::default();
            };
            let editor = editable.then(|| Editor {
                reference: session.selection_bounds().map(|bounds| {
                    let p = quadrant.point_in_dspace_rect(bounds);
                    (p.x, p.y)
                }),
                width: session.advance(),
                ink: session.side_bearings().map(|s| (s.min_x, s.max_x)),
                selected: session.has_selection() || session.selected_component.is_some(),
            });
            let summary = if editable {
                format!(
                    "{} · Master {} · Width {} · {} points selected",
                    session.glyph_name,
                    master + 1,
                    session.advance(),
                    session.selection.len()
                )
            } else {
                format!("{mode} · {} glyphs · Master {}", names.len(), master + 1)
            };
            Context {
                names: Some(names.clone()),
                summary,
                editor,
                target: Some(Target {
                    revision,
                    master,
                    glyph: session.glyph_name.clone(),
                    names: Arc::downgrade(&names),
                }),
            }
        })
    }

    fn palette_editable(&self) -> bool {
        matches!(self.mode, Mode::Editor(_))
            && !self.preview.proof_view
            && self.on_active_master()
            && !self.interpolation_is_active()
    }

    pub(crate) fn run_palette(&mut self, op: Operation, target: Target) {
        use Operation as Op;
        if !target
            .names
            .ptr_eq(&Arc::downgrade(&self.font.name_index()))
            || target.revision != self.font.project.document_revision()
            || target.master != self.font.active()
            || target.glyph != self.session.glyph_name
            || (!matches!(op, Op::Open(_) | Op::Proof(_)) && !self.palette_editable())
        {
            self.note = "Editor changed. Reopen the command palette.".into();
            return;
        }
        let previous = self.note.clone();
        let label = match op {
            Op::Open(name) => {
                if self.preview.proof_view {
                    self.toggle_proof_view();
                }
                self.open_glyph_tab(&name);
                "Open glyph"
            }
            Op::Proof(text) => {
                if !self.preview.proof_view {
                    self.toggle_proof_view();
                }
                self.select_review_mode(ReviewMode::Text);
                self.review.reading.custom = text;
                self.select_review_sample(Sample::Custom);
                "Show proof"
            }
            Op::Width(w) => {
                self.set_advance_from_buf(w.to_string());
                "Set advance width"
            }
            Op::Left(l) => {
                self.set_lsb_from_buf(l.to_string());
                "Set left sidebearing"
            }
            Op::Right(r) => {
                self.set_rsb_from_buf(r.to_string());
                "Set right sidebearing"
            }
            Op::X(v) => {
                self.set_coord(0, v.to_string());
                "Set selection X"
            }
            Op::Y(v) => {
                self.set_coord(1, v.to_string());
                "Set selection Y"
            }
            Op::Move(x, y) => {
                self.apply_op(|session| session.nudge(x, y));
                "Move selection"
            }
        };
        self.record_ui_action("palette", label.into(), &previous, target.revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::command::AppAction;
    use std::path::Path;

    fn fixture() -> AppState {
        let mut app = AppState::open(None);
        app.workspace =
            Some(Workspace::open(Path::new("tests/fixtures/core/Core.designspace")).unwrap());
        app
    }

    fn run(app: &mut AppState, query: &str) {
        let ctx = app.palette_context().unwrap()();
        let (op, _) = ctx.parse(query).unwrap().unwrap();
        app.workspace
            .as_mut()
            .unwrap()
            .run_palette(op, ctx.target.unwrap());
    }

    #[test]
    fn palette_edits_round_trip_through_document_undo() {
        let mut app = fixture();
        run(&mut app, "Open glyph zero");
        let original = app.workspace.as_ref().unwrap().session.clone();
        assert_eq!(original.glyph_name, "zero");
        let ink = original.side_bearings().unwrap();
        for (query, expected) in [
            ("Set advance width 777", 777.),
            ("Set left sidebearing 11", original.advance()),
            ("RSB 25", ink.max_x + 25.),
        ] {
            run(&mut app, query);
            let ws = app.workspace.as_mut().unwrap();
            assert_eq!(ws.session.advance(), expected);
            if query.contains("left") {
                assert_eq!(ws.session.side_bearings().unwrap().min_x, 11.);
            }
            ws.dispatch(AppAction::Undo);
            assert_eq!(ws.session.advance(), original.advance());
            assert_eq!(ws.session.side_bearings().unwrap().min_x, ink.min_x);
        }
        app.workspace
            .as_mut()
            .unwrap()
            .dispatch(AppAction::SelectAll);
        let before = app
            .workspace
            .as_ref()
            .unwrap()
            .session
            .selection_bounds()
            .unwrap();
        run(&mut app, "Set X 120");
        let ws = app.workspace.as_mut().unwrap();
        assert_eq!(ws.coord_point().unwrap().x, 120.);
        ws.dispatch(AppAction::Undo);
        ws.dispatch(AppAction::SelectAll);
        run(&mut app, "Move 12 -4");
        let ws = app.workspace.as_mut().unwrap();
        assert_eq!(
            ws.session.selection_bounds().unwrap(),
            before + kurbo::Vec2::new(12., -4.)
        );
        ws.dispatch(AppAction::Undo);
        assert_eq!(ws.session.side_bearings().unwrap().min_x, ink.min_x);
    }

    #[test]
    fn palette_rejects_invalid_edits_and_preserves_proof_case() {
        let mut app = fixture();
        run(&mut app, "Open glyph zero");
        let ctx = app.palette_context().unwrap()();
        for query in [
            "width NaN",
            "width -1",
            "rsb -999999",
            "lsb inf",
            "move right 12",
            "width 50 60",
            "Open glyph ZERO",
        ] {
            assert!(ctx.parse(query).unwrap().is_err(), "{query}");
        }
        run(&mut app, "width 810");
        app.workspace
            .as_mut()
            .unwrap()
            .run_palette(Operation::Width(500.), ctx.target.unwrap());
        assert_eq!(app.workspace.as_ref().unwrap().session.advance(), 810.);
        run(&mut app, "Show proof Ho  א");
        let ws = app.workspace.as_ref().unwrap();
        assert!(ws.preview.proof_view);
        assert_eq!(ws.review_sample_text(), "Ho  א");
        assert!(
            app.palette_context().unwrap()()
                .parse("width 123")
                .unwrap()
                .is_err()
        );
    }
}
