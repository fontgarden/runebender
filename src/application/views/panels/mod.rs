// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The panels either side of the canvas, one file per region.

use crate::application::actions::entry_for_action;
use crate::application::app_action::AppAction;
use crate::application::design::recipes::{Row, click, rows::IconCommand};
use crate::application::state::workspace::Workspace;

pub(crate) mod ai_shapes;
pub(crate) mod chat;
pub(crate) mod glyph_editor;
pub(crate) mod glyph_editor_info;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod export;
pub(crate) mod graph;
pub(crate) mod info;
pub(crate) mod interpolation;
pub(crate) mod live_proof;
pub(crate) mod local_ai;
pub(crate) mod preview;
pub(crate) mod qa;
pub(crate) mod scripts;
pub(crate) mod sections;
pub(crate) mod sketch;
pub(crate) mod tabs;
pub(crate) mod weight_debt;

pub(crate) mod image;
pub(crate) mod label;
pub(crate) mod metaballs;
pub(crate) mod neural;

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
