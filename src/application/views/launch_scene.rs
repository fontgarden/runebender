// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Apply parsed launch settings to an open editor.

use crate::application::controller::features::chat::ChatEntry;
use crate::application::controller::features::graph;
use crate::application::controller::features::review::ReviewMode;
use crate::application::controller::features::review_reading::Sample;
use crate::application::controller::features::{scripts, voice};
use crate::application::env::{ChatSample, LaunchOptions, ProofView};
use crate::application::state::pieces::PreviewView;
use crate::application::state::workspace::{Tool, Workspace};
use std::sync::Arc;

impl LaunchOptions {
    /// Set up a new workspace after its fields are filled: panes, samples, the master and layers.
    ///
    /// `Workspace::new` calls this for every document it creates, so a reload applies it again.
    pub(crate) fn apply_to_document(&self, app: &mut Workspace) {
        if let Some(draft) = &self.script_draft {
            app.open_script_artifact(scripts::ScriptArtifact {
                name: draft.name.clone(),
                content: draft.content.clone(),
            });
            if let Some(parameters) = &draft.parameters {
                app.script_parameters_changed(parameters.clone());
            }
        }
        if let Some(name) = &self.master
            && let Some(index) = app
                .font
                .master_names()
                .iter()
                .position(|master| master == name)
        {
            app.set_master(index);
        }
        if let Some(rail) = self.rail {
            app.rail = rail;
        }
        if let Some(sample) = self.chat_sample {
            chat_sample(app, sample);
        }
        if app.tool == Tool::AiShape {
            // The tool was set directly, not picked, so scan for its models here.
            app.shapes_rescan();
        }
        if let Some(index) = self.component {
            Arc::make_mut(&mut app.session).select_component(index);
        }
        if app.show_mark_cloud {
            app.collapsed.remove("Background");
        }
        if let Some(dir) = &self.model {
            app.load_model(dir);
        }
        if let Some(task) = &self.proposal_preview
            && app
                .ai_tools
                .ai
                .proposals
                .iter()
                .any(|proposal| proposal.task == *task)
        {
            app.ai_tools.ai.preview_task = Some(task.clone());
        }
        if graph::VIEW_ENABLED
            && let Some(file) = &self.nodes
        {
            app.open_graph_file(file);
        }
        if self.show_layers {
            for row in app.glyph_layer_rows() {
                if !row.visible {
                    app.toggle_glyph_layer_visible(&row.layer);
                }
            }
        }
        if let Some(name) = &self.layer
            && let Some(row) = app
                .glyph_layer_rows()
                .into_iter()
                .find(|row| row.name == *name)
        {
            app.edit_glyph_layer(&row.layer);
        }
        if self.graph_mode {
            app.enter_graph_mode();
        }
        if self.tool == Tool::Metaball {
            Arc::make_mut(&mut app.session).select_all_metaballs();
        }
    }

    /// Set up the first workspace of a launch: the open glyph, its selection and the proof view.
    ///
    /// The launch path calls this once, in a window and in a capture.
    pub(crate) fn apply(&self, workspace: &mut Workspace) {
        if let Some(name) = &self.glyph
            && let Some(index) = workspace.font.index_of(name)
        {
            workspace.open_glyph(index);
            if workspace.preview.proof_view {
                // Pinning Before normally switches back to the working drawing. Restore the
                // explicit launch selection after the requested glyph has its baseline.
                let proposal = workspace.ai_tools.ai.preview_task.clone();
                workspace.pin_review_before();
                if proposal.is_some() {
                    workspace.select_review_proposal(proposal);
                }
            }
            #[cfg(unix)]
            if self.proof_sample {
                proof_sample(workspace);
            }
            if let Some(id) = self.component.and_then(|n| {
                let layer = workspace.session.current_layer()?;
                layer.components().nth(n).map(|component| component.id())
            }) {
                workspace.enter_component(id);
            }
            if let Some(sample) = self.label_sample {
                Arc::make_mut(&mut workspace.session).select_sample(Some(sample));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.export {
            workspace.command_export();
        }
        if self.select_all {
            let mut session = (*workspace.session).clone();
            session.select_all();
            workspace.session = Arc::new(session);
            workspace.refresh_coord_bufs();
        }
        // The review mode can be captured without changing the user's running editor.
        if let Some(view @ (ProofView::Toggle | ProofView::Before)) = self.proof_view {
            workspace.review.mode = ReviewMode::Toggle;
            workspace.review.show_before = view == ProofView::Before;
        }
        workspace.review.dark = self.proof_dark;
        match self.proof_view {
            Some(ProofView::Waterfall) => workspace.review.mode = ReviewMode::Waterfall,
            Some(ProofView::Text) => workspace.review.mode = ReviewMode::Text,
            _ => {}
        }
        if let Some(text) = &self.proof_text {
            workspace.review.reading.custom = text.chars().take(4096).collect();
            workspace.review.reading.sample = Sample::Custom;
        }
        workspace.review.reading.sample_menu_open = self.proof_menu;
        workspace.refresh_proof_files();
    }

    /// Set up the parts of a capture that a window leaves alone, after [`Self::apply`].
    pub(crate) fn apply_capture(&self, workspace: &mut Workspace) {
        if let Some(name) = &self.selected
            && let Some(index) = workspace.font.index_of(name)
        {
            workspace.grid_select(index, false, false);
        }
        if let Some(specimen_path) = &self.specimen
            && let Err(error) = workspace.attach_dropped_specimen(specimen_path)
        {
            workspace.note = format!("Load specimen: {error}");
        }
        if let Some(state) = self.specimen_state {
            workspace.configure_specimen_capture_state(state);
        }
        if let Some(text) = &self.preview_text {
            workspace.preview.preview_text = text.clone();
        }
        // The model view of the proof strip waits for the worker's first drawing.
        if let Some(view) = self.preview {
            workspace.preview.preview_view = view;
            if workspace.preview.preview_view == PreviewView::Model {
                workspace.refresh_model();
                for _ in 0..400 {
                    workspace.model_pump();
                    if workspace.model.render.is_some() || workspace.model.error.is_some() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        if let Some(status) = &self.neural_status {
            workspace.ai_tools.train.status = status.clone();
        }
        for key in &self.expand {
            workspace.collapsed.remove(key.as_str());
        }
        // In the Graph view, wait for the specimen's first render.
        #[cfg(unix)]
        if matches!(
            workspace.mode,
            crate::application::state::workspace::Mode::Graph
        ) && workspace.live_graph.is_some()
        {
            if let Some(example) = self.graph_script {
                graph::controls::add_live_specimen_script(workspace, None, example);
            }
            // A capture shows the graph rendered, as if the designer pressed Run.
            workspace.graph.auto_run = true;
            graph::controls::live_autorun_tick(workspace);
            for _ in 0..1200 {
                workspace.live_graph_pump();
                workspace.sync_live_graph_presentation();
                if !workspace.live_graph_need_pump() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            // Let the finished run settle so the nodes show it as current.
            for _ in 0..20 {
                workspace.live_graph_pump();
                workspace.sync_live_graph_presentation();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if self.graph_expanded {
                workspace.graph.expanded = workspace.live_graph.as_ref().and_then(|state| {
                    let graph = state.session.snapshot().graph;
                    graph
                        .nodes
                        .iter()
                        .find(|node| node.type_name == "live.proof")
                        .map(|node| node.id)
                });
            }
        }
    }
}

/// Fill the Chat pane with one exchange, so a capture shows the transcript and not only the
/// empty state.
fn chat_sample(app: &mut Workspace, sample: ChatSample) {
    if sample == ChatSample::Listening {
        app.ai_tools.voice.capture = Some(voice::Capture::sample());
    }
    app.ai_tools.chat.entries = vec![
        ChatEntry::User("what is the upm?".into()),
        ChatEntry::Tool {
            name: "font_info".into(),
            ok: true,
            note: "done".into(),
        },
        ChatEntry::Assistant("The units per em of the font is 1024.".into()),
        ChatEntry::User("How does the stem of H compare with the other capitals?".into()),
        ChatEntry::Tool {
            name: "analyze_glyph".into(),
            ok: true,
            note: "done".into(),
        },
        ChatEntry::Tool {
            name: "analyze_font".into(),
            ok: true,
            note: "done".into(),
        },
        ChatEntry::Assistant(
            "The H stem is 92 units. The median uppercase stem is 90, so H sits \
             within 2 units of the others. The farthest is M at 84."
                .into(),
        ),
        ChatEntry::Detail {
            text: "Measured with analyze_font on the Regular source. Stems: H 92, \
                   I 92, N 90, M 84. The outlier M is 6 units lighter."
                .into(),
            open: sample == ChatSample::Detail,
        },
    ];
    app.ai_tools.chat.entries.push(ChatEntry::User(
        "How many off-curve points does U+0035 have?".into(),
    ));
    app.ai_tools.chat.entries.push(ChatEntry::Error(
        "chat response was cut off at the model's context limit".into(),
    ));
    app.ai_tools.chat.prompt = "And which of the figures have the most points, and is \
                       that a problem for interpolation?"
        .into();
    match sample {
        ChatSample::Busy => {
            app.ai_tools.chat.entries.pop();
            app.ai_tools.chat.prompt.clear();
            app.ai_tools.chat.busy = Some("Running analyze_glyph…".into());
        }
        ChatSample::Models => app.ai_tools.chat.picking = true,
        ChatSample::Exchange | ChatSample::Listening | ChatSample::Detail => {}
    }
}

/// Propose the open glyph 64 units wider through the live tools, as a
/// model would, so the proof view has something to compare.
#[cfg(unix)]
fn proof_sample(app: &mut Workspace) {
    use runebender::automation::agent::ToolCall;
    let Some(source) = app.font.project.source_id(app.font.active()) else {
        return;
    };
    let glyph = app.session.glyph_name.clone();
    let read = app.call_live(&ToolCall {
        name: "read_glyph".into(),
        arguments: serde_json::json!({"glyph": glyph, "source": source.0}),
    });
    let x_min = read["advance"].as_f64().unwrap_or(0.0) / 2.0;
    let proposed = app.call_live(&ToolCall {
        name: "propose_edits".into(),
        arguments: serde_json::json!({
            "source": source.0, "task": "wider-sample",
            "reason": "A sample proposal for the proof view",
            "edits": [{"glyph": glyph, "expected_revision": read["revision"],
                "operations": [
                    {"op": "transform_points", "x_min": x_min, "dx": 64},
                    {"op": "adjust_width", "delta": 64}
                ]}]
        }),
    });
    tracing::debug!(%proposed, "Proof sample proposal");
    app.refresh_proposals();
    app.select_review_proposal(Some("wider-sample".into()));
}
