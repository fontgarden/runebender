// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Brush controls for session-only ink and explicit guarded trace submission.

use std::sync::Arc;

use crate::application::design::recipes::{
    Group, Row, click,
    rows::{RowButton, SliderOptions, Tone},
    section_of,
};
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let (width, erase, has_ink) = app.sketch.lock().map_or((96, false, false), |sketch| {
        (sketch.brush_units, sketch.erase, sketch.has_ink())
    });
    let retained = app.ai_tools.sketch_trace.as_ref();
    let terminal = retained.is_some_and(|trace| trace.terminal());
    let completed = retained.is_some_and(|trace| trace.phase == "completed");

    let brush = Group::new(
        "Brush",
        vec![
            Row::Slider {
                caption: "Size".into(),
                min: 16.0,
                max: 200.0,
                value: f64::from(width),
                on_change: Arc::new(|app, value| {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "the slider caps the size at 200"
                    )]
                    let units = value.round().clamp(16.0, 200.0) as u16;
                    if let Ok(mut sketch) = app.sketch.lock() {
                        sketch.brush_units = units;
                        sketch.erase = false;
                    }
                }),
                options: SliderOptions {
                    step: Some(8.0),
                    readout: Some(format!("{width} units")),
                    ..Default::default()
                },
            },
            Row::Toggle {
                caption: "Erase".into(),
                checked: erase,
                on_toggle: Arc::new(|app, checked| {
                    if let Ok(mut sketch) = app.sketch.lock() {
                        sketch.erase = checked;
                    }
                }),
            },
            Row::Quiet {
                text: "Clear Ink".into(),
                on_click: click(|app| {
                    if let Ok(mut sketch) = app.sketch.lock()
                        && sketch.clear()
                    {
                        app.note = "Temporary brush ink cleared".into();
                    }
                }),
            },
            Row::meta(format!(
                "Green references: {}",
                match app.sketch_reference_names().as_slice() {
                    [] => "none found".into(),
                    names => names.join(", "),
                }
            )),
        ],
    );
    let mut trace_rows = Vec::new();
    if retained.is_none() {
        trace_rows.push(
            Row::ButtonRow([
                RowButton::new("Trace to Draft", Workspace::trace_sketch_to_draft),
                RowButton::new("Draft with Virtua", Workspace::draft_sketch_with_virtua),
            ])
            .enabled(has_ink),
        );
        if !has_ink {
            trace_rows.push(Row::meta("Draw here before tracing or drafting".into()));
        }
    }
    if !app.note.is_empty() {
        trace_rows.push(Row::body_text(format!("Brush status: {}", app.note)));
    }
    if let Some(trace) = retained {
        trace_rows.push(Row::body_text(format!(
            "{} {} · {}",
            trace.backend.label(),
            trace.handle,
            trace.phase
        )));
        trace_rows.extend(trace.error.clone().map(|text| Row::Meta {
            text,
            tone: Tone::Danger,
        }));
        let end = if terminal {
            RowButton::new("Dismiss Preview", Workspace::release_sketch_trace)
        } else {
            RowButton::new("Cancel", Workspace::cancel_sketch_trace)
        };
        trace_rows.push(Row::ButtonRow([
            RowButton::new("Check Status", Workspace::refresh_sketch_trace),
            end,
        ]));
    }
    if terminal {
        trace_rows.push(Row::Quiet {
            text: "Retry Current Ink".into(),
            on_click: click(Workspace::retry_sketch_trace),
        });
    }
    #[cfg(unix)]
    if completed && app.brush_candidate_outline().is_some() {
        trace_rows.push(Row::Primary {
            text: "Use Draft in Glyph".into(),
            on_click: click(Workspace::use_brush_candidate),
        });
    }
    if completed && crate::application::controller::features::graph::VIEW_ENABLED {
        if app.font.preview_font().is_err() {
            trace_rows.push(Row::meta("Text proof is unavailable because the font preview cannot compile. You can still use the editable draft and Undo it.".into()));
        } else {
            trace_rows.push(Row::Secondary {
                text: "Open Proof Comparison".into(),
                on_click: click(Workspace::open_sketch_comparison),
            });
        }
    }
    section_of(
        app,
        "Brush Sketch",
        "Brush Sketch",
        vec![brush, Group::new("Draft", trace_rows), model_controls(app)],
    )
    .mount()
}

fn model_controls(app: &Workspace) -> Group {
    let models = &app.ai_tools.sketch_models;
    let selected = models
        .iter()
        .position(|model| model.id == app.ai_tools.sketch_selected_model);
    let selected_status = match selected.map(|index| models[index].ready) {
        Some(true) => "Ready · Virtua sketch",
        Some(false) => "Unavailable · click model for details",
        None => "No model · Refresh or open folder",
    };
    let actions: Vec<_> = models
        .iter()
        .map(|model| (model.id.clone(), model.ready, model.status.clone()))
        .collect();
    let identity = app.ai_tools.sketch_identity;
    Group::new(
        "Local Virtua Model",
        vec![
            Row::Picker {
                choices: models.iter().map(|model| model.name.clone()).collect(),
                chosen: selected,
                on_pick: Arc::new(move |app, index| {
                    let (id, ready, status) = &actions[index];
                    if *ready {
                        app.ai_tools.sketch_selected_model.clone_from(id);
                    } else {
                        app.note.clone_from(status);
                    }
                }),
            },
            Row::meta(selected_status.into()),
            Row::ButtonRow([
                RowButton::new("Refresh", |app| {
                    app.ai_tools.sketch_models =
                        crate::application::state::local_models::discover();
                    app.note = "Local Virtua models refreshed".into();
                }),
                RowButton::new("Open Folder", |app| {
                    app.note = crate::application::state::local_models::open_folder()
                        .map(|()| "Opened local models folder".to_owned())
                        .unwrap_or_else(|error| error);
                }),
            ]),
            Row::Slider {
                caption: "Identity".into(),
                min: 0.0,
                max: 1.5,
                value: identity,
                on_change: Arc::new(|app, value| app.ai_tools.sketch_identity = value),
                options: SliderOptions {
                    step: Some(0.1),
                    readout: Some(format!("{identity:.1}")),
                    accessibility_name: Some("Letter Identity".into()),
                    ..Default::default()
                },
            },
        ],
    )
}
