// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Local AI rail: the bolden model, the tasks font-ml runs, the
//! proposals waiting, and the nodes files beside the font. Built from
//! the panel language in `recipes::rows`; a task font-ml gains appears
//! here with no change to this file.

use std::sync::Arc;

use crate::application::controller::features::graph::{self, file_label};
use crate::application::design::recipes::{self, Group, Row, click, rows::SliderOptions};
use crate::application::state::workspace::{Mode, SpecimenPhase, Workspace};
use xilem::WidgetView;

fn specimen_section(app: &Workspace) -> Option<Group> {
    if app.dropped_specimen.is_none() && app.specimen_intake.is_none() {
        return None;
    }
    let intake = app.specimen_intake.as_ref();
    let phase = intake.map_or(SpecimenPhase::Ready, |state| state.phase);
    let progress_fraction = intake.map_or(0.0, |state| state.progress_fraction());
    let status_headline = intake
        .map(|state| state.stage_text.as_str())
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| match phase {
            SpecimenPhase::Scanning => "Reading specimen raster\u{2026}".into(),
            SpecimenPhase::Ready => "Ready \u{2014} run /specimen-to-font in AI chat".into(),
            SpecimenPhase::Streaming => "Building glyphs live\u{2026}".into(),
            SpecimenPhase::Complete => "Specimen build complete".into(),
        });

    let (source_key, source_value) = if let Some(specimen) = &app.dropped_specimen {
        (
            "Size",
            format!("{}\u{00d7}{} px", specimen.width_px, specimen.height_px),
        )
    } else {
        ("Source", "Live session".into())
    };

    let displayed = intake.map_or(0, |state| state.displayed_count);
    let expected = intake.map_or(26, |state| state.expected_total.max(state.displayed_count));
    let progress_value = match intake.and_then(|state| state.current_glyph.as_deref()) {
        Some(glyph) if displayed > 0 => format!("{displayed} / {expected} glyphs \u{00b7} {glyph}"),
        _ => format!("{displayed} / {expected} glyphs"),
    };

    let mut kv_rows = vec![
        (source_key.into(), source_value),
        ("Progress".into(), progress_value),
    ];
    if let Some(summary) = intake.and_then(|state| state.scan_summary.as_ref())
        && summary.detected_lines > 0
        && matches!(phase, SpecimenPhase::Streaming | SpecimenPhase::Complete)
    {
        kv_rows.push((
            "Detected".into(),
            format!(
                "{} lines \u{00b7} ~{} shapes",
                summary.detected_lines, summary.estimated_glyphs
            ),
        ));
    }
    kv_rows.push(("Standard".into(), app.standard.name().into()));
    kv_rows.push(("Trace Mode".into(), app.specimen_trace_mode.label().into()));

    let mut rows = vec![
        Row::Status {
            text: status_headline,
            fraction: Some(progress_fraction),
        },
        Row::KeyValue(kv_rows),
        Row::Choice {
            options: vec!["Auto".into(), "Regular".into(), "Smooth".into()],
            chosen: app.specimen_trace_mode.index(),
            on_pick: Arc::new(Workspace::set_specimen_trace_mode),
        },
    ];
    if let Some(sample) = intake
        .map(|state| state.live_sample_chars.as_str())
        .filter(|text| !text.is_empty())
    {
        rows.push(Row::meta(sample.to_owned()));
    } else if let Some(specimen) = &app.dropped_specimen {
        let name = specimen
            .path
            .file_name()
            .map(|file| file.to_string_lossy().into_owned())
            .unwrap_or_else(|| specimen.path.display().to_string());
        rows.push(Row::meta(name));
    }
    rows.push(
        if matches!(phase, SpecimenPhase::Scanning | SpecimenPhase::Ready) {
            Row::Primary {
                text: "Copy Live Build Prompt".into(),
                on_click: click(Workspace::copy_specimen_ai_prompt),
            }
        } else {
            Row::Secondary {
                text: "Copy Live Build Prompt".into(),
                on_click: click(Workspace::copy_specimen_ai_prompt),
            }
        },
    );
    rows.push(Row::Quiet {
        text: "Clear Specimen".into(),
        on_click: click(Workspace::clear_dropped_specimen),
    });
    Some(Group::new("", rows))
}

pub(crate) fn local_ai_panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let in_editor = matches!(app.mode, Mode::Editor(_));
    let specimen = specimen_section(app);

    #[cfg(not(target_arch = "wasm32"))]
    let connection = {
        let mut rows = Vec::new();
        if let Some(client_name) = app.connected_ai_name() {
            rows.push(Row::Status {
                text: format!("{client_name} connected"),
                fraction: None,
            });
        } else if app.ai_tools.ai_clients.antigravity_plugin_current {
            rows.push(Row::body_text("Google Antigravity ready".into()));
            rows.push(Row::meta(
                "Open Google Antigravity alongside Runebender to edit this font live".into(),
            ));
        } else {
            rows.push(Row::meta(
                "Connect Google Antigravity, Gemini CLI, Claude, or Cursor with one click".into(),
            ));
        }
        rows.push(if app.ai_tools.ai_clients.antigravity_plugin_current {
            Row::Secondary {
                text: "Reconnect AI Clients".into(),
                on_click: click(Workspace::connect_ai_clients),
            }
        } else {
            Row::Primary {
                text: "Connect Antigravity & AI Clients".into(),
                on_click: click(Workspace::connect_ai_clients),
            }
        });
        Group::new("", rows)
    };

    // Each section here is one group, so the section title is its caption.
    // Model: which one, what it says about itself, how hard it pushes.
    let names: Vec<String> = app
        .ai_tools
        .ai
        .installed
        .iter()
        .map(|(n, _)| n.clone())
        .collect();
    let paths: Vec<_> = app
        .ai_tools
        .ai
        .installed
        .iter()
        .map(|(_, p)| p.clone())
        .collect();
    let chosen = app
        .ai_tools
        .ai
        .dir
        .as_ref()
        .and_then(|d| paths.iter().position(|p| p == d));
    let mut model_rows = vec![Row::Picker {
        choices: names,
        chosen,
        on_pick: Arc::new(move |app: &mut Workspace, i| {
            if let Some(path) = paths.get(i) {
                app.load_model(path);
            }
        }),
    }];
    if app.ai_tools.ai.installed.is_empty() {
        let where_models = Workspace::models_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "~/Runebender/models".into());
        model_rows.push(Row::meta(format!(
            "Model folders in {where_models} appear here"
        )));
    }
    if let Some(summary) = app.ai_tools.ai.summary.clone() {
        model_rows.push(Row::meta(summary));
    }
    if app.ai_tools.ai.dir.is_some() {
        model_rows.push(Row::Slider {
            options: SliderOptions {
                readout: Some(format!("{:.2}×", app.ai_tools.ai.strength)),
                ..Default::default()
            },
            caption: "Strength".into(),
            min: 0.0,
            max: 3.0,
            value: app.ai_tools.ai.strength,
            on_change: Arc::new(|app: &mut Workspace, v| {
                app.ai_tools.ai.strength = (v * 20.0).round() / 20.0;
            }),
        });
    }
    let model = Group::new("", model_rows);

    // Tasks: one row per task font-ml says it runs. The first task on
    // the open glyph is the section's primary action.
    let mut task_rows = Vec::new();
    let mut primary_taken = false;
    for task in app
        .ai_tools
        .ai
        .tasks
        .iter()
        .filter(|t| t.implemented && !t.takes_text())
    {
        if task.takes_glyph() {
            let name = task.name.clone();
            let text = format!("{} This Glyph", task.title);
            let on_click = click(move |app| {
                if let Mode::Editor(index) = app.mode {
                    app.run_task(&name, Some(index));
                }
            });
            task_rows.push(if in_editor && !primary_taken {
                primary_taken = true;
                Row::Primary { text, on_click }
            } else {
                Row::Secondary { text, on_click }
            });
        }
        if task.takes_glyphs() {
            let name = task.name.clone();
            task_rows.push(Row::Secondary {
                text: format!("{} Every Glyph", task.title),
                on_click: click(move |app| app.run_task(&name, None)),
            });
        }
    }
    if let Some(error) = app.graph.tasks_error.clone() {
        task_rows.push(Row::meta(error));
    }
    if let Some(note) = app.ai_tools.ai.busy.clone() {
        task_rows.push(Row::Status {
            text: note,
            fraction: None,
        });
        task_rows.push(Row::Quiet {
            text: "Cancel".into(),
            on_click: click(|app| app.cancel_task()),
        });
    }
    let tasks = Group::new("", task_rows);

    let debt = super::weight_debt::rows(app).map(|rows| Group::new("", rows));

    // Proposals: what each holds and the two answers.
    let mut proposal_rows = Vec::new();
    for p in &app.ai_tools.ai.proposals {
        let compare_task = p.task.clone();
        let install_task = p.task.clone();
        let discard_task = p.task.clone();
        let comparing = app.ai_tools.ai.preview_task.as_deref() == Some(p.task.as_str());
        proposal_rows.push(Row::body_text(format!(
            "{}: {} glyph{}",
            p.task,
            p.glyphs.len(),
            if p.glyphs.len() == 1 { "" } else { "s" }
        )));
        proposal_rows.push(Row::meta(format!(
            "{} structurally compatible",
            p.compatible.len()
        )));
        proposal_rows.push(Row::Choice {
            options: vec!["Compare".into(), "Hide".into()],
            chosen: usize::from(!comparing),
            on_pick: Arc::new(move |app: &mut Workspace, i| {
                let showing =
                    app.ai_tools.ai.preview_task.as_deref() == Some(compare_task.as_str());
                if (i == 0) != showing {
                    app.toggle_proposal_preview(&compare_task);
                }
            }),
        });
        proposal_rows.push(Row::Secondary {
            text: "Install".into(),
            on_click: click(move |app| app.install_proposal(&install_task, None)),
        });
        proposal_rows.push(Row::Quiet {
            text: "Discard".into(),
            on_click: click(move |app| app.discard_proposal(&discard_task)),
        });
    }
    if !app.ai_tools.ai.installed_order.is_empty() {
        proposal_rows.push(Row::Quiet {
            text: format!("Undo Install ({})", app.ai_tools.ai.installed_order.len()),
            on_click: click(|app| app.undo_install()),
        });
    }
    let proposals = (!proposal_rows.is_empty()).then(|| Group::new("", proposal_rows));

    // Graph files beside the font: the same files the Graph tab draws.
    let files: Vec<String> = app.graph.files.iter().map(|f| file_label(f)).collect();
    let file_paths: Vec<_> = app.graph.files.clone();
    let current = app
        .graph
        .open
        .as_ref()
        .and_then(|g| file_paths.iter().position(|f| *f == g.path));
    let nodes = (graph::VIEW_ENABLED && !files.is_empty()).then(|| {
        Group::new(
            "",
            vec![Row::Picker {
                choices: files,
                chosen: current,
                on_pick: Arc::new(move |app: &mut Workspace, i| {
                    if let Some(file) = file_paths.get(i) {
                        app.open_graph_file(file);
                        app.enter_graph_mode();
                    }
                }),
            }],
        )
    });

    let mut sections = Vec::new();
    if let Some(specimen) = specimen {
        sections.push(recipes::section_of(
            app,
            "Specimen to Font",
            "Specimen to Font",
            vec![specimen],
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    sections.push(recipes::section_of(
        app,
        "Local AI connection",
        "Connected AI",
        vec![connection],
    ));
    sections.push(recipes::section_of(
        app,
        "Local AI model",
        "Model",
        vec![model],
    ));
    sections.push(recipes::section_of(
        app,
        "Local AI tasks",
        "Tasks",
        vec![tasks],
    ));
    if let Some(debt) = debt {
        sections.push(recipes::section_of(
            app,
            "Local AI weight debt",
            "Weight Debt",
            vec![debt],
        ));
    }
    if let Some(proposals) = proposals {
        sections.push(recipes::section_of(
            app,
            "Local AI proposals",
            "Proposals",
            vec![proposals],
        ));
    }
    if let Some(nodes) = nodes {
        sections.push(recipes::section_of(
            app,
            "Local AI nodes",
            "Graph",
            vec![nodes],
        ));
    }
    crate::application::widgets::scroll_viewport::portal(recipes::panel_stack(
        sections
            .into_iter()
            .map(recipes::PanelSection::mount)
            .collect::<Vec<_>>(),
    ))
    .constrain_horizontal(true)
}
