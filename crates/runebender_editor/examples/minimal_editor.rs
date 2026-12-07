// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Standalone example proving that both interactive human tools and headless AI agent batches
//! share the exact same `runebender_editor::EditSession` without any GUI toolkit.
//!
//! Run with:
//! `cargo run -p runebender_editor --example minimal_editor -- tests/fixtures/core/Core-Regular.ufo`

use std::path::PathBuf;

use kurbo::Point;
use runebender_core::font::project::Project;
use runebender_editor::tools::DEFAULT_HIT_RADIUS;
use runebender_editor::{
    EditSession, EditorCommand, KeyEvent, Modifiers, PointerButton, PointerEvent, run_json_batch,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("tests/fixtures/core/Core-Regular.ufo"));

    let project = Project::load(&path)?;
    let mut session = EditSession::new(project);

    // 1. Headless AI agent batch (JSON EditorCommands)
    let ai_batch = r#"[
        {"op": "open_glyph", "glyph": "A"},
        {"op": "select_points", "points": [{"contour": 0, "point": 0}]},
        {"op": "translate_points", "dx": 10.0, "dy": 0.0}
    ]"#;
    let report = run_json_batch(&mut session, ai_batch)?;
    println!(
        "AI batch: {} commands, glyph={:?}, contours={}, points={}, selected={}",
        report.outcomes.len(),
        report.scene.glyph_name,
        report.scene.contour_count,
        report.scene.point_count,
        report.scene.selected_point_count
    );

    // 2. Simulated human pointer drag + keyboard nudge on the exact same session
    let pt0 = session.scene().contours[0].points[0].pos;
    session.handle_pointer(
        PointerEvent::Down {
            design_pos: pt0,
            button: PointerButton::Primary,
            modifiers: Modifiers::default(),
            clicks: 1,
        },
        DEFAULT_HIT_RADIUS,
    )?;
    session.handle_pointer(
        PointerEvent::Up {
            design_pos: Point::new(pt0.x + 5.0, pt0.y + 5.0),
            button: PointerButton::Primary,
            modifiers: Modifiers::default(),
        },
        DEFAULT_HIT_RADIUS,
    )?;
    session.handle_key(&KeyEvent {
        key: "ArrowUp".to_string(),
        modifiers: Modifiers::default(),
    })?;
    let after = session.scene().contours[0].points[0].pos;
    println!("After human drag + nudge: ({:.1}, {:.1})", after.x, after.y);

    // 3. Undo both edits cleanly
    session.execute(EditorCommand::Undo)?;
    session.execute(EditorCommand::Undo)?;
    println!("Undid human edits cleanly.");
    Ok(())
}
