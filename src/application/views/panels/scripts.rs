// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Scripts rail: draft editing, runtime availability, and proposal review.

use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use crate::application::design::recipes::rows::{ActionItem, RowButton};
use crate::application::design::recipes::{
    Group, Row, click,
    rows::{TextAreaSize, TextField, Tone},
    section_of,
};
use crate::application::widgets::scroll_viewport::portal;
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

pub(crate) fn scripts_panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut groups = vec![editor(app)];
    #[cfg(not(target_arch = "wasm32"))]
    {
        groups.push(library(app));
        groups.extend(run(app));
    }
    #[cfg(target_arch = "wasm32")]
    groups.push(Group::new(
        "Runtime",
        vec![Row::meta(
            "Saving and Python execution are available in the desktop app.".into(),
        )],
    ));
    groups.extend(proposal(app));
    if let Some(notice) = &app.scripts.notice {
        groups.push(Group::new("", vec![Row::SelectableText(notice.clone())]));
    }
    portal(section_of(app, "Scripts", "Scripts", groups).mount()).constrain_horizontal(true)
}

fn editor(app: &Workspace) -> Group {
    let Some(draft) = &app.scripts.draft else {
        return Group::new(
            "",
            vec![Row::meta(
                "Open a completed Python artifact from Chat to begin editing.".into(),
            )],
        );
    };
    let (dirty, tone) = if draft.dirty {
        ("Unsaved changes", Tone::Warning)
    } else if draft.saved_name.is_some() {
        ("Saved", Tone::Neutral)
    } else {
        ("Not saved", Tone::Neutral)
    };
    Group::new(
        "Draft",
        vec![
            Row::Meta {
                text: dirty.into(),
                tone,
            },
            Row::InlineField(TextField::new(
                "Name",
                "Script name.py",
                draft.name.clone(),
                Workspace::script_name_changed,
            )),
            Row::TextArea {
                caption: "",
                value: draft.content.clone(),
                size: TextAreaSize::Editor,
                on_change: Arc::new(Workspace::script_content_changed),
            },
            Row::TextArea {
                caption: "Parameters · JSON Object",
                value: app.scripts.parameters.clone(),
                size: TextAreaSize::Compact,
                on_change: Arc::new(Workspace::script_parameters_changed),
            },
            Row::SelectableText(app.script_scope_label()),
        ],
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn library(app: &Workspace) -> Group {
    let folder = if app.scripts.library.is_some() {
        Row::ButtonRow([
            RowButton::new("Choose Folder", Workspace::choose_script_library),
            RowButton::new("Refresh", Workspace::refresh_script_library),
        ])
    } else {
        Row::Secondary {
            text: "Choose Folder".into(),
            on_click: click(Workspace::choose_script_library),
        }
    };
    let mut rows = vec![folder];
    if app.scripts.draft.is_some() {
        rows.push(Row::Secondary {
            text: "Save".into(),
            on_click: click(Workspace::save_script_draft),
        });
    }
    if app.scripts.library.is_none() {
        return Group::new("Library", rows);
    }
    rows.push(Row::field(TextField::new(
        "",
        "Search scripts",
        app.scripts.library_filter.clone(),
        |app, value| app.scripts.library_filter = value,
    )));
    let filter = app.scripts.library_filter.trim().to_lowercase();
    let items: Vec<_> = app
        .scripts
        .library_items
        .iter()
        .filter(|item| {
            filter.is_empty()
                || item.name.to_lowercase().contains(&filter)
                || item
                    .description
                    .as_deref()
                    .is_some_and(|description| description.to_lowercase().contains(&filter))
        })
        .map(|item| {
            let name = item.name.clone();
            let age = item
                .modified
                .and_then(|modified| modified.elapsed().ok())
                .map_or_else(
                    || "date unavailable".into(),
                    |elapsed| {
                        let seconds = elapsed.as_secs();
                        if seconds < 60 {
                            "updated just now".into()
                        } else if seconds < 3_600 {
                            format!("updated {} min ago", seconds / 60)
                        } else if seconds < 86_400 {
                            format!("updated {} hr ago", seconds / 3_600)
                        } else {
                            format!("updated {} days ago", seconds / 86_400)
                        }
                    },
                );
            let description = item.description.as_deref().unwrap_or("Python");
            ActionItem {
                name: item.name.clone(),
                detail: format!("{description} · {} B · {age}", item.size),
                on_click: click(move |app| app.open_saved_script(&name)),
                selected: false,
                action: None,
            }
        })
        .collect();
    if !items.is_empty() {
        rows.push(Row::ActionList(items));
    }
    Group::new("Library", rows)
}

#[cfg(not(target_arch = "wasm32"))]
fn run(app: &Workspace) -> Option<Group> {
    let rows = if let Some(run) = &app.scripts.running {
        vec![Row::Quiet {
            text: format!("Cancel Job {}", run.handle.get()),
            on_click: click(Workspace::cancel_script_run),
        }]
    } else if app.scripts.draft.is_some() {
        vec![Row::Primary {
            text: "Run".into(),
            on_click: click(Workspace::run_script_draft),
        }]
    } else {
        return None;
    };
    Some(Group::new("Runtime", rows))
}

fn proposal(app: &Workspace) -> Option<Group> {
    let proposal = app.scripts.proposal.as_ref()?;
    let operations = proposal
        .result
        .edits
        .iter()
        .map(|edit| edit.operations.len())
        .sum::<usize>();
    let stale = app.script_proposal_stale_reason();
    let mut rows = vec![
        Row::SelectableText(format!(
            "Inspected {} layers · proposes {} changes in {} layers",
            proposal.input.layers.len(),
            operations,
            proposal.result.edits.len()
        )),
        Row::SelectableText(proposal.result.report.clone()),
    ];
    if !proposal.stderr.trim().is_empty() {
        rows.push(Row::SelectableText(format!(
            "Diagnostics\n{}",
            proposal.stderr.trim()
        )));
    }
    if let Some(reason) = stale {
        rows.push(Row::Prose {
            text: format!("Preview stale · {reason}"),
            tone: Tone::Danger,
        });
    } else {
        #[cfg(unix)]
        if !proposal.result.edits.is_empty() {
            rows.push(Row::Secondary {
                text: format!("Apply {operations} Changes"),
                on_click: click(Workspace::apply_script_proposal),
            });
        }
    }
    if proposal.applied {
        rows.push(Row::Quiet {
            text: "Undo Applied Script".into(),
            on_click: click(Workspace::undo_script_apply),
        });
    }
    Some(Group::new("Report", rows))
}
