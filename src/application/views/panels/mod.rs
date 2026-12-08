// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The panels either side of the canvas, one file per region.

use crate::application::actions::entry_for_action;
use crate::application::app_action::AppAction;
use crate::application::design::recipes::{Row, click, rows::IconCommand};
use crate::application::state::workspace::Workspace;

pub(crate) mod core;
pub(crate) mod tools;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::core::export;
pub(crate) use self::core::{
    glyph_editor, glyph_editor_info, graph, info, live_proof, preview, sections, tabs,
};
pub(crate) use self::tools::{
    ai_shapes, chat, image, interpolation, label, local_ai, metaballs, neural, scripts, sketch,
};

/// Build a panel row from menu actions and their icons in keyboard and reading order.
fn menu_command_grid(
    app: &Workspace,
    commands: impl IntoIterator<Item = (AppAction, &'static str)>,
) -> Row {
    let controls = commands
        .into_iter()
        .map(|(action, icon)| {
            let entry = entry_for_action(action).expect("a panel command must have a menu entry");
            IconCommand {
                icon,
                label: entry.title,
                shortcut: entry.keyboard_shortcut(),
                enabled: entry.enabled_in_workspace(app),
                on_click: click(move |app| {
                    if entry.enabled_in_workspace(app) {
                        app.dispatch(action);
                    }
                }),
            }
        })
        .collect();
    Row::CommandGrid(controls)
}
