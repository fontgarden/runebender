// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Neural inspector section: train a font from the open `.nufo`, pick a version, and set
//! the text the proof strip shows.

use crate::application::design::recipes::{Group, Row, body_of, click, rows::ActionItem};
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let train = &app.ai_tools.train;
    let running = train.job.is_some();
    let mut rows = vec![Row::Field {
        caption: "Text",
        placeholder: "",
        value: app.preview.preview_text.clone(),
        on_change: std::sync::Arc::new(|app, value| app.preview.preview_text = value),
        on_enter: std::sync::Arc::new(|_, _| {}),
    }];
    // The versions, newest first; the one the model view draws with is marked.
    let chosen = app.model_font();
    if !train.versions.is_empty() {
        rows.push(Row::ActionList(
            train
                .versions
                .iter()
                .rev()
                .map(|version| {
                    let name = version.name.clone();
                    // A sample run "sample-ba-basic-2/001" shows as "ba-basic-2 · 001".
                    let shown = name
                        .strip_prefix("sample-")
                        .unwrap_or(&name)
                        .replace('/', " \u{b7} ");
                    // The labeled match and the epochs it took, such as "0.99 · 800 ep".
                    let score = match (version.score(), version.epochs()) {
                        (Some(score), Some(epochs)) => {
                            let short: String = score.chars().take(4).collect();
                            format!("{short} \u{b7} {epochs} ep")
                        }
                        (Some(score), None) => score,
                        _ => String::new(),
                    };
                    let active = version.font.is_some() && version.font == chosen;
                    ActionItem {
                        name: shown,
                        detail: if version.font.is_some() {
                            score
                        } else {
                            "no font".into()
                        },
                        selected: active,
                        action: None,
                        on_click: click(move |app| {
                            app.model.version = Some(name.clone());
                            app.preview.preview_view =
                                crate::application::state::pieces::PreviewView::Model;
                        }),
                    }
                })
                .collect(),
        ));
    }
    if app.preview.preview_view == crate::application::state::pieces::PreviewView::Model {
        if let Some(error) = &app.model.error {
            rows.push(Row::meta(error.clone()));
        }
        rows.push(Row::Secondary {
            text: "Reset preview".into(),
            on_click: click(Workspace::reset_model_preview),
        });
    }
    if !train.status.is_empty() {
        rows.push(Row::meta(train.status.clone()));
    }
    rows.push(Row::Primary {
        text: if running { "Cancel" } else { "Train" }.into(),
        on_click: if running {
            click(Workspace::cancel_train)
        } else {
            click(Workspace::command_train)
        },
    });
    if !running && app.session.selected_sample().is_some() {
        rows.push(Row::Secondary {
            text: "Train this sample".into(),
            on_click: click(Workspace::command_train_sample),
        });
    }
    body_of(app, vec![Group::new("", rows)])
}
