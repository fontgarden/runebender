// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Service the font engine's live document mailbox through Xilem application messages.

use std::sync::Arc;

use crate::application::controller::features::local_ai::InstalledProposalEdit;
use crate::application::state::workspace::Workspace;

/// The local host, rather than the socket request, selects the approval policy.
pub(crate) enum RemoteLivePolicy {
    Interactive,
    Headless { allow_test_automation: bool },
}

fn is_mutating_live_tool(name: &str) -> bool {
    matches!(
        name,
        "propose_edits"
            | "proposal_install"
            | "proposal_discard"
            | "specimen_populate"
            | "agent_apply"
            | "agent_history"
            | "experiment_fork"
            | "experiment_apply"
            | "experiment_undo_apply"
            | "experiment_kern"
            | "flag_glyph"
            | "graph_mutate"
            | "graph_run"
            | "graph_apply"
            | "graph_trace"
    )
}

fn clean_client_version(raw: Option<&str>) -> Option<String> {
    let cleaned: String = raw?
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(40).collect())
}

fn graph_mutation_changes_content(call: &runebender::automation::agent::ToolCall) -> bool {
    use runebender::automation::agent_graph::GraphMutateRequest;
    use runebender::workflows::graph_session::{GraphEdit, GraphMutation};

    serde_json::from_value::<GraphMutateRequest>(call.arguments.clone()).is_ok_and(|request| {
        match request.request.mutation {
            GraphMutation::Patch { edits } => edits
                .iter()
                .any(|edit| !matches!(edit, GraphEdit::MoveNode { .. })),
            GraphMutation::Undo | GraphMutation::Redo => true,
        }
    })
}

fn installed_in_active_source(
    project: &runebender::font::project::Project,
    result: &serde_json::Value,
) -> Option<Vec<String>> {
    if result["root_changed"] != true {
        return None;
    }
    let changed_source = result["source_id"]
        .as_u64()
        .or_else(|| result["source"].as_u64())
        .and_then(|value| {
            usize::try_from(value)
                .ok()
                .map(runebender::font::variable::SourceId)
        })?;
    if project.source_id(project.active_source_index()) != Some(changed_source) {
        return None;
    }
    serde_json::from_value(result["installed"]["installed"].clone()).ok()
}

impl Workspace {
    /// Drain mailbox and graph work on the interface thread.
    pub(crate) fn service_live_events(&mut self) {
        use crate::application::state::workspace::notifications::BackgroundJob;

        for _ in 0..runebender::automation::live_socket::MAX_PENDING_REQUESTS {
            let Some(request) = self.live.as_ref().and_then(|server| server.try_recv()) else {
                break;
            };
            request.respond(|call| self.call_remote_live(call, RemoteLivePolicy::Interactive));
        }
        if self.live.as_ref().is_some_and(|server| {
            server
                .pending_signal()
                .load(std::sync::atomic::Ordering::Acquire)
        }) {
            self.notifications.ready(BackgroundJob::Live);
        }
        if let Some(image) = self
            .live
            .as_ref()
            .and_then(|server| server.take_delivered_vision())
        {
            self.review.last_vision = Some(image);
        }
        crate::application::controller::features::graph::controls::live_autorun_tick(self);
        if self.live_graph_need_pump() {
            self.live_graph_pump();
            self.sync_live_graph_presentation();
        }
    }

    /// Check host authorization before dispatching a request from the agent socket.
    pub(crate) fn call_remote_live(
        &mut self,
        call: &runebender::automation::agent::ToolCall,
        policy: RemoteLivePolicy,
    ) -> serde_json::Value {
        use serde_json::json;

        if call.name != runebender::automation::live::CLIENT_HELLO {
            self.record_remote_ai_activity(&call.name);
        }

        let requires_grant = matches!(
            call.name.as_str(),
            "agent_apply"
                | "agent_history"
                | "proposal_install"
                | "proposal_discard"
                | "experiment_apply"
                | "experiment_undo_apply"
                | "graph_apply"
                | "graph_run"
                | "graph_trace"
        ) || (call.name == "graph_mutate"
            && graph_mutation_changes_content(call))
            || (call.name == "specimen_populate" && !self.untitled);
        let refusal = if call.name == "graph_run" && self.live_graph_session().is_none() {
            Some((
                "graph_not_initialized",
                "Discover or open the graph in Runebender before requesting a run",
            ))
        } else if call.name == "graph_run"
            && self.live_graph_session().is_some_and(|session| {
                runebender::workflows::graph_live::contains_specimen_script(
                    &session.snapshot().graph,
                )
            })
        {
            Some((
                "specimen_script_refused",
                "Run specimen scripts from the native Graph view",
            ))
        } else if requires_grant {
            match policy {
                RemoteLivePolicy::Interactive => self.queue_live_approval(call),
                RemoteLivePolicy::Headless {
                    allow_test_automation: false,
                } => Some((
                    "editor_authorization_required",
                    "This operation requires approval in Runebender or an explicitly opted-in headless test host",
                )),
                RemoteLivePolicy::Headless {
                    allow_test_automation: true,
                } => None,
            }
        } else {
            None
        };
        if let Some((code, error)) = refusal {
            return json!({"ok":false,"error_code":code,"error":error,"root_changed":false,
                "saved":false,"document_revision":self.font.project.document_revision()});
        }
        self.call_live(call)
    }

    fn current_live_approval(
        &self,
    ) -> Option<&crate::application::state::workspace::PendingLiveApproval> {
        self.pending_live_approval.as_ref().filter(|approval| {
            approval.expires > std::time::Instant::now()
                && approval.revision == self.font.project.document_revision()
        })
    }

    fn queue_live_approval(
        &mut self,
        call: &runebender::automation::agent::ToolCall,
    ) -> Option<(&'static str, &'static str)> {
        use crate::application::state::workspace::PendingLiveApproval;

        let mut details = serde_json::to_string_pretty(call).expect("the live request is JSON");
        if call.name == "graph_run"
            && let Some(session) = self.live_graph_session()
        {
            use std::fmt::Write as _;

            let snapshot = session.snapshot();
            write!(
                details,
                "\n\nGraph content digest: {}",
                snapshot.semantic_hash
            )
            .expect("writing to a String succeeds");
            for node in &snapshot.graph.nodes {
                if node.type_name == "live.python"
                    && let Some(code) = node.values.get("code").and_then(serde_json::Value::as_str)
                {
                    write!(details, "\n\nPython node:\n{code}")
                        .expect("writing to a String succeeds");
                }
            }
        }
        if details.len() > 8_192 {
            return Some((
                "editor_approval_too_large",
                "Agent request is too large to review. Ask for smaller requests.",
            ));
        }
        if let Some(approval) = self.current_live_approval() {
            if approval.call != *call || approval.details != details {
                return Some((
                    "editor_approval_busy",
                    "Another live request is awaiting editor approval",
                ));
            }
            if approval.approved {
                self.pending_live_approval = None;
                return None;
            }
        } else {
            self.pending_live_approval = Some(PendingLiveApproval {
                call: call.clone(),
                details,
                revision: self.font.project.document_revision(),
                expires: std::time::Instant::now() + std::time::Duration::from_secs(120),
                approved: false,
            });
        }
        Some((
            "editor_approval_pending",
            "Use Review Agent Request in Runebender, then retry the exact request",
        ))
    }

    /// Whether the native footer should offer to review a pending request.
    pub(crate) fn can_review_live_approval(&self) -> bool {
        self.current_live_approval()
            .is_some_and(|approval| !approval.approved)
    }

    /// Review the exact request and grant that request one execution on retry.
    pub(crate) fn review_live_approval(&mut self) {
        let Some(approval) = self.current_live_approval() else {
            self.pending_live_approval = None;
            return;
        };
        let details = &approval.details;
        let heading = if approval.call.name == "graph_run" {
            "Review the Python source below before allowing this graph run."
        } else {
            "Allow this request once when the agent retries?"
        };
        if rfd::MessageDialog::new()
            .set_title("Review Agent Request")
            .set_description(format!("{heading}\n\n{details}"))
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::OkCancel)
            .show()
            == rfd::MessageDialogResult::Ok
        {
            self.approve_live_request();
        } else {
            self.pending_live_approval = None;
            self.note = "Agent request declined".into();
        }
    }

    fn approve_live_request(&mut self) {
        if self.current_live_approval().is_some()
            && let Some(approval) = &mut self.pending_live_approval
        {
            approval.approved = true;
            self.note = "Agent request approved. Retry the exact request.".into();
        }
    }

    /// Dispatch a native operation through the shared application refresh and history path.
    pub(crate) fn call_live(
        &mut self,
        call: &runebender::automation::agent::ToolCall,
    ) -> serde_json::Value {
        let mut result = self.handle_live(call);
        result["document_revision"] = serde_json::json!(self.font.project.document_revision());
        result["saved"] = serde_json::json!(false);
        result
    }

    fn record_remote_ai_activity(&mut self, tool_name: &str) {
        let now = std::time::Instant::now();
        let mutating = is_mutating_live_tool(tool_name);
        if let Some(ai) = &mut self.connected_ai {
            ai.last_activity = now;
            ai.last_tool = Some(tool_name.to_owned());
            if mutating {
                ai.last_mutating_activity = Some(now);
            }
        } else {
            self.connected_ai = Some(crate::application::state::workspace::ConnectedAiSession {
                client_name: "External AI (MCP)".into(),
                client_version: None,
                last_activity: now,
                last_tool: Some(tool_name.to_owned()),
                last_mutating_activity: mutating.then_some(now),
            });
        }
    }

    fn handle_client_hello(&mut self, args: &serde_json::Value) -> serde_json::Value {
        let raw_name = args
            .get("client_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let display_name = runebender::automation::live::normalize_client_display_name(raw_name);
        let client_version = clean_client_version(
            args.get("client_version")
                .and_then(serde_json::Value::as_str),
        );
        let now = std::time::Instant::now();
        let (last_tool, last_mutating_activity) = self
            .connected_ai
            .as_ref()
            .map(|existing| (existing.last_tool.clone(), existing.last_mutating_activity))
            .unwrap_or((None, None));
        self.connected_ai = Some(crate::application::state::workspace::ConnectedAiSession {
            client_name: display_name.clone(),
            client_version,
            last_activity: now,
            last_tool,
            last_mutating_activity,
        });
        self.note = format!("{display_name} connected");
        serde_json::json!({"ok": true})
    }

    fn handle_live(&mut self, call: &runebender::automation::agent::ToolCall) -> serde_json::Value {
        use serde_json::json;
        if call.name == runebender::automation::live::CLIENT_HELLO {
            return self.handle_client_hello(&call.arguments);
        }
        if let Some(result) = self.call_agent_graph(call) {
            return result;
        }
        if let Some(result) = self.call_agent_proof(call) {
            return result;
        }
        if let Some(result) = self.call_agent_edit(call) {
            return result;
        }
        if call.name == "review_proof" {
            return self.capture_review_proof(&call.arguments);
        }
        if call.name == "google_fonts_qa" {
            return self.live_google_fonts_qa(&call.arguments);
        }
        if call.name == runebender::automation::live::RESOURCE_READ {
            return self.live_resource(&call.arguments);
        }
        if call.name == "gf_config_inspect" {
            let path = self.font.family_build.as_ref().map_or_else(
                || self.font.document_source(),
                |family| family.path.as_path(),
            );
            return runebender::workflows::google_fonts::inspect_config(path, &call.arguments)
                .unwrap_or_else(|error| json!({"ok": false, "error": error}));
        }
        if call.name == "editor_commands" {
            return self.live_commands(&call.arguments);
        }
        if call.name == "editor_context" {
            if !call
                .arguments
                .as_object()
                .is_some_and(|args| args.is_empty())
            {
                return json!({"ok":false,"error":"editor_context takes no arguments", "error_code":"invalid_arguments"});
            }
            return self.live_context();
        }
        if call.name == "editor_set_source" {
            let args = &call.arguments;
            let Some(id) = args["source"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
            else {
                return json!({"ok":false,"error_code":"invalid_arguments"});
            };
            if args.as_object().map(|o| o.len()) != Some(2)
                || !args["expected_context_revision"].is_string()
            {
                return json!({"ok":false,"error_code":"invalid_arguments"});
            }
            if self.live_context()["context_revision"] != args["expected_context_revision"] {
                return json!({"ok":false,"error_code":"stale_context"});
            }
            if self.session.gesture_in_progress() || self.inspector.features_edited {
                return json!({"ok":false,"error":"Finish the current edit before switching sources","error_code":"busy"});
            }
            let Some(index) = self
                .font
                .project
                .document_sources()
                .position(|s| s.id().0 == id)
            else {
                return json!({"ok":false,"error_code":"source_not_found"});
            };
            self.set_master(index);
            return self.live_context();
        }
        if call.name == "editor_open_glyph" {
            return self.live_open_glyph(&call.arguments);
        }
        if call.name == "editor_review" {
            return self.live_editor_review(&call.arguments);
        }
        if call.name == "editor_select_points" {
            return self.live_select_points(&call.arguments);
        }
        if call.name == "editor_set_text" {
            return self.live_set_text(&call.arguments);
        }
        if matches!(
            call.name.as_str(),
            "proposal_install" | "experiment_apply" | "experiment_undo_apply" | "specimen_populate"
        ) && self.session.gesture_in_progress()
        {
            return json!({"ok":false,"error":"finish the canvas gesture before installing", "error_code":"busy_gesture"});
        }
        let result =
            runebender::automation::live::call(&mut self.font.project, &call.name, &call.arguments);
        if let Some(installed) = installed_in_active_source(&self.font.project, &result) {
            let needs_rebuild = result["font_info_changed"] == true
                || installed
                    .iter()
                    .any(|name| self.font.index_of(name).is_none());
            if needs_rebuild {
                self.font.rebuild_cache();
            }
            if result["font_info_changed"] == true {
                self.sync_live_font_info_metrics();
            }
            let edits = installed
                .iter()
                .filter_map(|name| self.font.active_layer_address(name))
                .map(|address| InstalledProposalEdit {
                    group: None,
                    layer_history_depth: self.font.project.document_layer_history_depth(
                        &address,
                        runebender::font::history::HistoryDirection::Undo,
                    ),
                    address,
                })
                .collect::<Vec<_>>();
            self.ai_tools.ai.installed_order.extend(edits);
            self.after_font_change(&installed);
            if call.name == "specimen_populate" {
                self.note = if installed.is_empty() {
                    "Updated font metrics for specimen".into()
                } else {
                    format!("Populated {} specimen glyph(s)", installed.len())
                };
            }
        }
        if call.name == "specimen_populate" && result["ok"] == true {
            let populated: Vec<String> =
                serde_json::from_value(result["populated"].clone()).unwrap_or_default();
            self.record_specimen_populate_progress(&result, &populated);
        }
        self.modified |= self.font.project.is_modified();
        self.refresh_proposals();
        result
    }

    fn live_google_fonts_qa(&mut self, args: &serde_json::Value) -> serde_json::Value {
        use crate::application::state::workspace::QaSettings;
        use serde_json::json;

        let qa = &mut self.jobs.qa;
        let result = match qa.live_history.run(&self.font.project, args) {
            Ok(result) => result,
            Err(error) => return json!({"ok": false, "error": error}),
        };
        if let Some(snapshot) = qa.live_history.latest() {
            let glyphset = snapshot.glyphset.as_deref().and_then(|id| {
                runebender::ui::sidebar::gf_glyphsets()
                    .iter()
                    .find(|set| set.id == id)
                    .map(|set| set.id.as_str())
            });
            let settings = QaSettings {
                profile: snapshot.profile,
                glyphset,
            };
            qa.publish(snapshot.revision, settings, Ok(snapshot.report.clone()));
        }
        result
    }

    fn live_resource(&self, args: &serde_json::Value) -> serde_json::Value {
        use crate::application::state::workspace::Mode;
        use runebender::automation::live::{LiveResource, source_rows};
        use serde_json::{Value, json};

        let Some(resource) = args
            .as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.get("uri"))
            .and_then(Value::as_str)
            .and_then(LiveResource::from_uri)
        else {
            return json!({"ok": false, "error": "unknown editor resource"});
        };
        let project = &self.font.project;
        let editing = matches!(self.mode, Mode::Editor(_));
        let mut value = match resource {
            LiveResource::ActiveGlyph => {
                use runebender::{
                    analysis::glyph::layer_metrics, font::edit_batch::canonical_glyph_revision,
                };

                let mut glyph = json!({"glyph": null, "glyph_id": null, "layer": null,
                    "revision": null, "metrics": null});
                if editing {
                    let name = &self.session.glyph_name;
                    glyph["glyph"] = json!(name);
                    glyph["glyph_id"] = json!(
                        project
                            .document_glyph(name)
                            .map(|glyph| glyph.id().to_wire())
                    );
                    if let Some(address) = self.font.active_layer_address(name)
                        && let Some(layer) = project.document_layer(name, &address.layer)
                    {
                        glyph["layer"] =
                            json!({"source_id":address.layer.source.0,"name":address.layer.name});
                        glyph["revision"] = json!(canonical_glyph_revision(layer).ok());
                        if let Ok(path) = project.document_layer_path(&address) {
                            glyph["metrics"] = layer_metrics(layer, &path);
                        }
                    }
                }
                glyph
            }
            LiveResource::Selection => {
                let on_canvas = editing && !self.preview.proof_view;
                let mut points = Vec::new();
                let mut anchors = Vec::new();
                let mut contours = Vec::new();
                if on_canvas {
                    points.extend(self.session.selection.iter().map(|point| point.to_wire()));
                    anchors.extend(
                        self.session
                            .selected_anchors
                            .iter()
                            .map(|anchor| anchor.to_wire()),
                    );
                    if let Some(layer) = self.session.current_layer() {
                        contours.extend(layer.contours().enumerate().filter_map(
                            |(index, contour)| {
                                contour
                                    .points()
                                    .any(|point| self.session.selection.contains(&point.id()))
                                    .then_some(index)
                            },
                        ));
                    }
                }
                points.sort();
                anchors.sort();
                json!({"glyph": on_canvas.then_some(&self.session.glyph_name), "point_ids": points,
                    "anchor_ids": anchors, "contour_indices": contours,
                    "busy_gesture": on_canvas && self.session.gesture_in_progress()})
            }
            LiveResource::QaSummary => self.live_qa_summary(),
            LiveResource::FontInfo => {
                let axes = project
                    .axes()
                    .iter()
                    .map(|axis| {
                        json!({
                            "name": axis.name, "tag": axis.tag, "min": axis.user.min,
                            "default": axis.user.default, "max": axis.user.max, "map": axis.user.map
                        })
                    })
                    .collect::<Vec<_>>();
                json!({
                    "family_name": self.font.font_info().names.family_name,
                    "axes": axes,
                    "sources": source_rows(project),
                    "active_source": project.source_id(project.active_source_index()).map(|source| source.0)
                })
            }
        };
        value["ok"] = json!(true);
        value
    }

    fn live_qa_summary(&self) -> serde_json::Value {
        use runebender::analysis::google_fonts::Severity;
        use serde_json::json;

        let qa = &self.jobs.qa;
        let pending = qa.pending.is_some();
        let Some(completed) = &qa.report else {
            return json!({"status": "unavailable", "pending": pending, "profile": null,
                "glyphset": null, "report_revision": null, "fail_count": null,
                "warn_count": null, "error_count": null});
        };
        let mut summary = json!({
            "pending": pending, "profile": completed.settings.profile, "glyphset": completed.settings.glyphset,
            "report_revision": completed.revision, "current": completed.revision == self.font.project.document_revision()
        });
        match &completed.result {
            Ok(report) => {
                let count = |severity| {
                    report
                        .findings
                        .iter()
                        .filter(|item| item.severity == severity)
                        .count()
                };
                summary["status"] = json!("ready");
                summary["fail_count"] = json!(count(Severity::Fail));
                summary["warn_count"] = json!(count(Severity::Warn));
                summary["error_count"] = json!(count(Severity::Error));
            }
            Err(error) => {
                summary["status"] = json!("error");
                summary["error"] = json!(error);
            }
        }
        summary
    }

    /// Publish the same action table, argument grammar and availability as the picker.
    fn live_commands(&self, args: &serde_json::Value) -> serde_json::Value {
        use crate::application::{command::registry, menus};
        use serde_json::json;
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Query {
            #[serde(default)]
            query: String,
            #[serde(default)]
            include_disabled: bool,
        }
        let Ok(request) = serde_json::from_value::<Query>(args.clone()) else {
            return json!({"ok":false,"error_code":"invalid_arguments","error":"Expected an optional query string and include_disabled boolean"});
        };
        let context = self.command_context()();
        let needle = request.query.trim().to_lowercase();
        let matches = |text: &str| text.to_lowercase().contains(&needle);
        let mut commands = Vec::new();
        for entry in menus::actions() {
            let enabled = entry.enabled_in_workspace(self);
            if (enabled || request.include_disabled)
                && (matches(&entry.label()) || matches(entry.group()))
            {
                commands.push(json!({"group":entry.group(),"title":entry.title,"shortcut":entry.keyboard_shortcut(),"enabled":enabled}));
            }
        }
        for spec in registry::SPECS {
            let reason = spec.unavailable(&context);
            if (reason.is_none() || request.include_disabled)
                && (matches(spec.syntax)
                    || matches(spec.example)
                    || matches(spec.help)
                    || spec.prefixes.iter().any(|prefix| matches(prefix)))
            {
                commands.push(json!({"group":"Parameterized","syntax":spec.syntax,"example":spec.example,"aliases":spec.prefixes,"description":spec.help,"enabled":reason.is_none(),"unavailable_reason":reason}));
            }
        }
        let palette =
            menus::entry_for_action(crate::application::command::AppAction::CommandPalette)
                .expect("command palette menu entry");
        json!({"ok":true,"summary":context.summary,"palette":{"menu":palette.menu,"item":palette.title,"shortcut":palette.keyboard_shortcut(),"help":"?"},"commands":commands})
    }

    fn live_context(&self) -> serde_json::Value {
        use crate::application::state::workspace::Mode;
        use serde_json::json;
        use sha2::{Digest as _, Sha256};

        let project = &self.font.project;
        let editing = matches!(self.mode, Mode::Editor(_));
        let glyph = editing
            .then(|| project.document_glyph(&self.session.glyph_name))
            .flatten();
        let address = editing
            .then(|| self.font.active_layer_address(&self.session.glyph_name))
            .flatten();
        let mut points = if editing {
            self.session
                .selection
                .iter()
                .map(|id| id.to_wire())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        points.sort();
        let disabled: Vec<_> = self
            .text_feature_overrides
            .iter()
            .filter_map(|(tag, on)| (!on).then_some(tag))
            .collect();
        let mut overview = self
            .multi_selected
            .iter()
            .filter_map(|index| self.font.glyphs.get(*index))
            .filter_map(|glyph| project.document_glyph(&glyph.name))
            .map(|glyph| glyph.id().to_wire())
            .collect::<Vec<_>>();
        overview.sort();
        let context = json!({
            "document_epoch": self.live.as_ref().map(|server| server.document_epoch()),
            "document_revision": project.document_revision(),
            "source_id": project.source_id(project.active_source_index()).map(|source| source.0),
            "design_standard": self.standard.summary_json(),
            "mode": match self.mode { Mode::Overview => "overview", Mode::FontInfo => "font-info", Mode::Editor(_) => "editor", Mode::Graph => "graph" },
            "tab_id": self.tabs.get(self.active_tab).map(|tab| tab.text_context_id.to_string()),
            "glyph": glyph.map(|_| &self.session.glyph_name),
            "glyph_id": glyph.map(|glyph| glyph.id().to_wire()),
            "layer": address.map(|address| json!({"source_id":address.layer.source.0,"name":address.layer.name})),
            "selection": {
                "points": points,
                "anchor": editing.then(|| self.session.selected_anchor()).flatten().map(|id| id.to_wire()),
                "component": editing.then_some(self.session.selected_component).flatten().map(|id| id.to_wire()),
                "overview_glyphs": overview,
            },
            "tool": format!("{:?}", self.tool).to_lowercase(),
            "busy_gesture": self.session.gesture_in_progress(),
            "review":{"visible":self.preview.proof_view,"mode":format!("{:?}",self.review.mode).to_lowercase(),"show_before":self.review.show_before,"has_before":self.review_comparison().before.is_some(),
                "agent_vision":self.review.agent_vision,
                "proposal_task":self.ai_tools.ai.preview_task,"custom_text":self.review.reading.custom},
            "text": {
                "editor": self.initial_text,
                "session_active": self.has_text_session,
                "preview": self.preview.preview_text,
                "direction": self.text_dir.map(|direction| match direction {
                    runebender::text::buffer::TextDirection::LeftToRight => "ltr",
                    runebender::text::buffer::TextDirection::RightToLeft => "rtl",
                    runebender::text::buffer::TextDirection::TopToBottom => "ttb",
                }).unwrap_or("auto"),
                "features_disabled": disabled,
                "feature_overrides": self.text_feature_overrides,
                "script": self.text_script,
                "language": self.text_language,
                "caret": null,
                "selection_range": null,
            },
            "location": project.axes().iter().zip(&self.axis_values)
                .map(|(axis, value)| json!({"tag":axis.tag.as_ref(),"user":value})).collect::<Vec<_>>(),
        });
        let revision = format!("{:x}", Sha256::digest(context.to_string().as_bytes()));
        // Volatile UI feedback is intentionally outside context_revision: reading a diagnostic
        // must not invalidate a previously captured font-edit guard.
        let preview = if self.has_text_session {
            match self.font.preview_font() {
                Ok(Some(_)) => json!({"state":"ready"}),
                Ok(None) => json!({"state":"compiling"}),
                Err(error) => json!({"state":"error", "message":error}),
            }
        } else {
            json!({"state":"inactive"})
        };
        let ink_present = self.sketch.lock().ok().map(|sketch| sketch.has_ink());
        let model = self
            .ai_tools
            .sketch_models
            .iter()
            .find(|entry| entry.id == self.ai_tools.sketch_selected_model);
        let text_selection = self.text_proof_selection.as_ref().map(|capture| {
            json!({
                "source_id":capture.source.map(|source| source.0),
                "current_revision":capture.document_revision == project.document_revision(),
                "glyph":capture.selection.as_ref().ok().map(|selection| &selection.glyph_name),
                "error":capture.selection.as_ref().err(),
            })
        });
        let dropped_specimen = self.dropped_specimen.as_ref().map(|specimen| {
            json!({
                "path": specimen.path,
                "width_px": specimen.width_px,
                "height_px": specimen.height_px,
                "sha256": specimen.sha256,
                "trace_mode": self.specimen_trace_mode.as_str(),
            })
        });
        let connected_client = self.connected_ai.as_ref().map(|ai| {
            json!({
                "name": ai.client_name,
                "version": ai.client_version,
                "last_tool": ai.last_tool,
            })
        });
        let diagnostics = json!({
            "message":self.note,
            "recent_actions":self.ui_actions,
            "preview":preview,
            "dropped_specimen":dropped_specimen,
            "specimen_trace_mode":self.specimen_trace_mode.as_str(),
            "connected_client":connected_client,
            "brush":{
                "ink_present":ink_present,
                "references":self.sketch_reference_names(),
                "selected_model":self.ai_tools.sketch_selected_model,
                "model_ready":model.is_some_and(|entry| entry.ready),
                "model_status":model.map(|entry| &entry.status),
                "trace":self.ai_tools.sketch_trace.as_ref().map(|trace| json!({
                    "handle":trace.handle,
                    "backend":trace.backend.label(),
                    "phase":trace.phase,
                    "error":trace.error,
                })),
                "text_selection":text_selection,
            },
        });
        json!({
            "ok":true, "live":true, "saved":false,
            "document_revision":project.document_revision(),
            "context_revision":revision, "context":context,
            "diagnostics":diagnostics,
            "capabilities":{
                "atomic_edits":true,
                "operation_receipts":true,
                "async_compiled_proofs":true,
                "proof_artifact_handles":true,
                "reusable_compiled_font_handles":false,
                "max_retained_proofs":super::live_proofs::MAX_SESSION_PROOFS,
                "edit_cancellation":true,
                "cancellation_identity":"document_epoch+actor+operation_key",
                "max_pending_live_requests":runebender::automation::live_socket::MAX_PENDING_REQUESTS,
                "max_live_connections":runebender::automation::live_socket::MAX_LIVE_CONNECTIONS,
                "cancellation_entries":runebender::automation::live_socket::CANCELLATION_CAPACITY,
                "max_live_frame_bytes":runebender::automation::live_socket::MAX_FRAME_BYTES,
                "max_agent_actors":super::live_edits::MAX_ACTORS,
                "receipts_per_actor":super::live_edits::RECEIPTS_PER_ACTOR,
                "application_context":true,
                "ui_action_diagnostics":true,
                "command_discovery":"editor_commands",
                "glyph_navigation":true,
                "widget_text_ranges":false,
                "auxiliary_layer_canvas_selection":false,
                "context_revision_kind":"sha256-content",
                "identity_scope":"document-epoch",
                "read_state":"committed-project; active gesture draft excluded",
            },
        })
    }

    fn live_open_glyph(&mut self, arguments: &serde_json::Value) -> serde_json::Value {
        use serde_json::json;

        let Some(object) = arguments.as_object() else {
            return json!({"ok":false,"error":"arguments must be an object", "error_code":"invalid_arguments"});
        };
        let Some(glyph) = object
            .get("glyph")
            .and_then(serde_json::Value::as_str)
            .filter(|glyph| !glyph.is_empty())
        else {
            return json!({"ok":false,"error":"glyph must be a non-empty string", "error_code":"invalid_arguments"});
        };
        if object.len() != 1 {
            return json!({"ok":false,"error":"editor_open_glyph accepts only glyph", "error_code":"invalid_arguments"});
        }
        let Some(index) = self.font.index_of(glyph) else {
            return json!({"ok":false,"error":format!("glyph not found: {glyph}"), "error_code":"glyph_not_found"});
        };
        let previous = self.session.glyph_name.clone();
        if previous != glyph
            || !matches!(
                self.mode,
                crate::application::state::workspace::Mode::Editor(_)
            )
        {
            if self.session.gesture_in_progress() {
                return json!({"ok":false,"error":"finish the canvas gesture before opening another glyph", "error_code":"busy_gesture"});
            }
            self.edit_text_sort_glyph(index, self.tool);
        }
        let mut context = self.live_context();
        context["changed"] = json!(previous != glyph);
        context["previous_glyph"] = json!(previous);
        context
    }
    fn live_editor_review(&mut self, arguments: &serde_json::Value) -> serde_json::Value {
        use crate::application::controller::features::review::ReviewMode;
        use crate::application::state::workspace::Mode;
        use serde_json::json;
        let Some(object) = arguments.as_object() else {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        };
        let action = object
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let Some(expected) = object
            .get("expected_context_revision")
            .and_then(serde_json::Value::as_str)
        else {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        };
        let argument_count = if action == "spacing" { 4 } else { 2 };
        if object.len() != argument_count
            || !matches!(
                action,
                "edit" | "compare" | "toggle" | "before" | "after" | "pin_before" | "spacing"
            )
        {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        }
        if self.session.gesture_in_progress() {
            return json!({"ok":false,"error_code":"busy_gesture"});
        }
        if self.live_context()["context_revision"] != expected {
            return json!({"ok":false,"error_code":"stale_context"});
        }
        if !matches!(self.mode, Mode::Editor(_)) || !self.on_active_master() {
            return json!({"ok":false,"error_code":"not_editing_master"});
        }
        if action == "spacing" {
            let Some(task) = object
                .get("task")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                return json!({"ok":false,"error_code":"invalid_arguments","error":"Supply a pending proposal task"});
            };
            let Some(words) = object.get("words").and_then(|v| v.as_array()) else {
                return json!({"ok":false,"error_code":"invalid_arguments","error":"Supply an array of sample words"});
            };
            let words: Option<Vec<_>> = words
                .iter()
                .map(|word| word.as_str().map(str::to_owned))
                .collect();
            let Some(words) = words else {
                return json!({"ok":false,"error_code":"invalid_arguments","error":"Sample words must be strings"});
            };
            if let Err(error) = self.open_spacing_review(task, &words) {
                return json!({"ok":false,"error_code":"spacing_review_unavailable","error":error});
            }
            return self.live_context();
        }
        if action == "edit" {
            if self.preview.proof_view {
                self.toggle_proof_view();
            }
        } else {
            if !self.preview.proof_view {
                self.toggle_proof_view();
            }
            match action {
                "pin_before" => self.pin_review_before(),
                "compare" => self.select_review_mode(ReviewMode::Compare),
                "toggle" => self.select_review_mode(ReviewMode::Toggle),
                "before" | "after" => {
                    self.select_review_mode(ReviewMode::Toggle);
                    self.show_review_revision(action == "before");
                }
                _ => unreachable!(),
            }
        }
        self.live_context()
    }

    fn live_select_points(&mut self, arguments: &serde_json::Value) -> serde_json::Value {
        use crate::application::state::workspace::{Mode, Tool};
        use serde_json::json;

        let Some(object) = arguments.as_object() else {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        };
        let Some(ids) = object
            .get("point_ids")
            .and_then(serde_json::Value::as_array)
        else {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        };
        let Some(expected) = object
            .get("expected_context_revision")
            .and_then(serde_json::Value::as_str)
        else {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        };
        if object.len() != 2 || ids.len() > 4096 || ids.iter().any(|id| !id.is_string()) {
            return json!({"ok":false,"error_code":"invalid_arguments"});
        }
        if self.session.gesture_in_progress() {
            return json!({"ok":false,"error_code":"busy_gesture"});
        }
        if self.live_context()["context_revision"] != expected {
            return json!({"ok":false,"error_code":"stale_context"});
        }
        if !matches!(self.mode, Mode::Editor(_)) {
            return json!({"ok":false,"error_code":"not_editing"});
        }
        let Some(address) = self.font.active_layer_address(&self.session.glyph_name) else {
            return json!({"ok":false,"error_code":"layer_not_found"});
        };
        let Some(layer) = self
            .font
            .project
            .document_layer(&self.session.glyph_name, &address.layer)
        else {
            return json!({"ok":false,"error_code":"layer_not_found"});
        };
        let available: Vec<_> = layer
            .contours()
            .flat_map(|contour| contour.points().map(|point| point.id()))
            .collect();
        let selected: Option<Vec<_>> = ids
            .iter()
            .map(|id| {
                available
                    .iter()
                    .find(|point| Some(point.to_wire().as_str()) == id.as_str())
                    .copied()
            })
            .collect();
        let Some(selected) = selected else {
            return json!({"ok":false,"error":"point does not belong to active layer","error_code":"unknown_point"});
        };
        let session = Arc::make_mut(&mut self.session);
        session.clear_selection();
        session.selected_component = None;
        session.select_canonical_points(layer, &selected);
        self.select_tool(Tool::Select);
        self.live_context()
    }

    fn live_set_text(&mut self, arguments: &serde_json::Value) -> serde_json::Value {
        use crate::application::state::workspace::{Mode, Tool};
        use serde_json::json;

        let Some(object) = arguments.as_object() else {
            return json!({"ok":false,"error":"arguments must be an object", "error_code":"invalid_arguments"});
        };
        let Some(text) = object.get("text").and_then(serde_json::Value::as_str) else {
            return json!({"ok":false,"error":"text must be a string", "error_code":"invalid_arguments"});
        };
        let Some(expected) = object
            .get("expected_context_revision")
            .and_then(serde_json::Value::as_str)
        else {
            return json!({"ok":false,"error":"expected_context_revision is required", "error_code":"invalid_arguments"});
        };
        if object.len() != 2 || text.chars().count() > 4096 {
            return json!({"ok":false,"error":"editor_set_text accepts only text (at most 4096 characters) and expected_context_revision", "error_code":"invalid_arguments"});
        }
        if self.live_context()["context_revision"] != expected {
            return json!({"ok":false,"error":"editor context changed; read editor_context before replacing text", "error_code":"stale_context"});
        }
        if !matches!(self.mode, Mode::Editor(_)) {
            return json!({"ok":false,"error":"open a glyph before editing text", "error_code":"not_editing"});
        }
        if self.session.gesture_in_progress() {
            return json!({"ok":false,"error":"finish the canvas gesture before editing text", "error_code":"busy_gesture"});
        }
        let changed = self.tool != Tool::Text || self.initial_text != text;
        self.select_tool(Tool::Text);
        if self.initial_text != text {
            self.set_editor_text(text.to_owned());
        }
        let mut context = self.live_context();
        context["changed"] = json!(changed);
        context
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use runebender::font::project::{Project, SourceInput};
    use runebender::font::variable::SourceId;

    fn two_source_project() -> Project {
        let font = Project::new_font("synthetic.ufo".into())
            .encode_ufo_source(SourceId(0))
            .unwrap();
        let document = runebender::font::persistence::memory::designspace_from_str(
            r#"<designspace format="5.0"><axes><axis name="Weight" tag="wght" minimum="0" default="0" maximum="1"/></axes><sources><source filename="first.ufo"><location><dimension name="Weight" xvalue="0"/></location></source><source filename="second.ufo"><location><dimension name="Weight" xvalue="1"/></location></source></sources></designspace>"#,
        )
        .unwrap();
        Project::from_designspace(document, |path| {
            Ok(SourceInput::from_font(font.clone(), path.into()))
        })
        .unwrap()
    }

    fn socket_call(
        app: &mut Workspace,
        name: &str,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        use runebender::automation::{agent::ToolCall, live_socket};
        use std::time::{Duration, Instant};
        let path = app
            .live
            .as_ref()
            .expect("fixture endpoint")
            .path()
            .to_path_buf();
        let call = ToolCall {
            name: name.into(),
            arguments,
        };
        let client = std::thread::spawn(move || live_socket::call(&path, &call).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(request) = app.live.as_ref().unwrap().try_recv() {
                request.respond(|call| app.call_live(call));
                break;
            }
            assert!(Instant::now() < deadline, "application mailbox deadline");
            std::thread::sleep(Duration::from_millis(5));
        }
        client.join().unwrap()
    }

    #[test]
    fn remote_proposal_discard_is_reviewed_and_oversize_requests_are_rejected() {
        use runebender::automation::agent::ToolCall;
        use serde_json::json;

        let mut app = Workspace::untitled().unwrap();
        let mut call = ToolCall {
            name: "proposal_discard".into(),
            arguments: json!({"id": "x".repeat(8192)}),
        };
        assert_eq!(
            app.call_remote_live(&call, RemoteLivePolicy::Interactive)["error_code"],
            "editor_approval_too_large"
        );
        assert!(app.pending_live_approval.is_none());
        call.arguments = json!({"id":"test"});
        assert_eq!(
            app.call_remote_live(&call, RemoteLivePolicy::Interactive)["error_code"],
            "editor_approval_pending"
        );
    }

    #[test]
    fn remote_graph_run_requires_an_initialized_graph_before_approval() {
        let mut app = Workspace::untitled().unwrap();
        assert!(app.live_graph_session().is_none());
        let call = runebender::automation::agent::ToolCall {
            name: "graph_run".into(),
            arguments: serde_json::json!({}),
        };
        for policy in [
            RemoteLivePolicy::Interactive,
            RemoteLivePolicy::Headless {
                allow_test_automation: true,
            },
        ] {
            assert_eq!(
                app.call_remote_live(&call, policy)["error_code"],
                "graph_not_initialized"
            );
            assert!(app.pending_live_approval.is_none());
            assert!(app.live_graph_session().is_none());
        }
    }

    #[test]
    fn remote_graph_run_shows_the_python_source() {
        use runebender::automation::agent::ToolCall;
        use runebender::workflows::graph_session::{
            GraphEdit, GraphGuard, GraphInteractiveMutationRequest, GraphMutation,
        };
        use serde_json::json;

        let mut app = Workspace::untitled().unwrap();
        app.ensure_live_graph().unwrap();
        let snapshot = app.live_graph_session().unwrap().snapshot();
        let node = snapshot
            .graph
            .nodes
            .iter()
            .find(|node| node.type_name == "live.python")
            .unwrap()
            .id;
        let code = "print('approval fixture')";
        app.live_graph_session_mut()
            .unwrap()
            .mutate_interactive(GraphInteractiveMutationRequest {
                guard: GraphGuard {
                    identity: snapshot.identity,
                    revision: snapshot.revision,
                },
                mutation: GraphMutation::Patch {
                    edits: vec![GraphEdit::SetValue {
                        node,
                        field: "code".into(),
                        value: json!(code),
                    }],
                },
            })
            .unwrap();
        let snapshot = app.live_graph_session().unwrap().snapshot();
        let call = ToolCall {
            name: "graph_run".into(),
            arguments: json!({}),
        };
        assert_eq!(
            app.call_remote_live(&call, RemoteLivePolicy::Interactive)["error_code"],
            "editor_approval_pending"
        );
        let approval = app.pending_live_approval.unwrap();
        assert!(approval.details.contains(code));
        assert!(approval.details.contains(&snapshot.semantic_hash));
    }

    #[test]
    fn editor_approval_binds_one_retry_to_the_exact_request_and_revision() {
        use runebender::automation::agent::ToolCall;
        use serde_json::json;

        let mut app = Workspace::untitled().unwrap();
        let call = ToolCall {
            name: "agent_history".into(),
            arguments: json!({"expected_document_epoch":app.live.as_ref().unwrap().document_epoch(),
                "actor":"test","operation_key":"approved-edit","authorization":"user-approved","direction":"undo"}),
        };
        let mut different = call.clone();
        different.arguments["direction"] = json!("redo");
        let pending = app.call_remote_live(&call, RemoteLivePolicy::Interactive);
        assert_eq!(pending["error_code"], "editor_approval_pending");
        assert!(app.can_review_live_approval());
        app.approve_live_request();
        assert!(!app.can_review_live_approval());
        assert_eq!(
            app.call_remote_live(&different, RemoteLivePolicy::Interactive)["error_code"],
            "editor_approval_busy"
        );
        let dispatched = app.call_remote_live(&call, RemoteLivePolicy::Interactive);
        assert_ne!(dispatched["error_code"], "editor_approval_pending");
        assert!(app.pending_live_approval.is_none());

        app.call_remote_live(&call, RemoteLivePolicy::Interactive);
        app.approve_live_request();
        app.font
            .project
            .add_document_glyph("approval-test", 400.0, None)
            .unwrap();
        let invalidated = app.call_remote_live(&call, RemoteLivePolicy::Interactive);
        assert_eq!(invalidated["error_code"], "editor_approval_pending");
    }

    #[test]
    fn native_review_controls_preserve_font_and_reject_stale_context() {
        use serde_json::json;
        let mut app = Workspace::untitled().unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        let revision = app.font.project.document_revision();
        let initial = app.live_context();
        let pinned = app.live_editor_review(
            &json!({"action":"pin_before","expected_context_revision":initial["context_revision"]}),
        );
        assert_eq!(pinned["ok"], true);
        assert_eq!(pinned["context"]["review"]["visible"], true);
        assert_eq!(pinned["context"]["review"]["has_before"], true);
        let stale = app.live_editor_review(
            &json!({"action":"edit","expected_context_revision":initial["context_revision"]}),
        );
        assert_eq!(stale["error_code"], "stale_context");
        for action in ["edit", "compare", "before", "after", "toggle"] {
            let context = app.live_context();
            let result = app.live_editor_review(
                &json!({"action":action,"expected_context_revision":context["context_revision"]}),
            );
            assert_eq!(result["ok"], true, "{result}");
            assert_eq!(result["context"]["review"]["visible"], action != "edit");
        }
        assert_eq!(app.font.project.document_revision(), revision);
    }

    #[test]
    fn live_spacing_review_binds_the_visible_task_and_words_to_the_context() {
        use serde_json::json;
        let mut app = Workspace::untitled().unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        let read = socket_call(&mut app, "read_glyph", json!({"glyph":"A"}));
        let proposal = socket_call(
            &mut app,
            "propose_edits",
            json!({
                "task":"spacing", "reason":"review the advance in words",
                "edits":[{"glyph":"A","expected_revision":read["revision"],
                    "operations":[{"op":"adjust_width","delta":8.0}]}]
            }),
        );
        assert_eq!(proposal["ok"], true, "{proposal}");
        let initial = app.live_context();
        let arguments = json!({"action":"spacing","task":"spacing","words":["Atlas","Avenue"],
            "expected_context_revision":initial["context_revision"]});
        let shown = socket_call(&mut app, "editor_review", arguments.clone());
        assert_eq!(shown["ok"], true, "{shown}");
        assert_eq!(shown["context"]["review"]["proposal_task"], "spacing");
        assert_eq!(shown["context"]["review"]["custom_text"], "Atlas Avenue");
        assert_eq!(shown["document_revision"], proposal["document_revision"]);
        let stale = socket_call(&mut app, "editor_review", arguments);
        assert_eq!(stale["error_code"], "stale_context");
    }

    #[test]
    fn native_point_selection_is_guarded_and_does_not_edit_geometry() {
        use crate::application::state::font_model::FontModel;
        use serde_json::json;
        let mut project = Project::new_font("selection-test.ufo".into());
        project.add_document_glyph("A", 400.0, None).unwrap();
        let layer = project
            .document_source(SourceId(0))
            .unwrap()
            .default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(20.0, 0.0, 300.0, 700.0), false)?;
                draft.add_anchor("top".into(), kurbo::Point::new(150.0, 720.0))?;
                Ok(())
            })
            .unwrap();
        let id = project
            .document_layer("A", &layer)
            .unwrap()
            .contours()
            .next()
            .unwrap()
            .points()
            .next()
            .unwrap()
            .id()
            .to_wire();
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        let revision = app.font.project.document_revision();
        let context = app.live_context();
        let selected = app.live_select_points(
            &json!({"point_ids":[id],"expected_context_revision":context["context_revision"]}),
        );
        assert_eq!(selected["ok"], true);
        assert_eq!(selected["context"]["selection"]["points"], json!([id]));
        let anchor = app.session.anchor_points()[0].0;
        Arc::make_mut(&mut app.session)
            .selected_anchors
            .insert(anchor);
        let resource = app.live_resource(&json!({"uri":"runebender://selection"}));
        assert_eq!(resource["anchor_ids"], json!([anchor.to_wire()]));
        assert_eq!(resource["point_ids"], json!([id]));
        assert_eq!(resource["contour_indices"], json!([0]));
        Arc::make_mut(&mut app.session).selected_anchors.clear();
        let stale = app.live_select_points(
            &json!({"point_ids":[],"expected_context_revision":context["context_revision"]}),
        );
        assert_eq!(stale["error_code"], "stale_context");
        let invalid = app.live_select_points(&json!({"point_ids":[id,"missing"],"expected_context_revision":selected["context_revision"]}));
        assert_eq!(invalid["error_code"], "unknown_point");
        assert_eq!(
            app.live_context()["context"]["selection"]["points"],
            json!([id])
        );
        let cleared = app.live_select_points(
            &json!({"point_ids":[],"expected_context_revision":selected["context_revision"]}),
        );
        assert_eq!(cleared["context"]["selection"]["points"], json!([]));
        assert_eq!(app.font.project.document_revision(), revision);
    }

    #[test]
    fn live_socket_context_unsaved_apply_and_editor_undo() {
        use crate::application::state::{font_model::FontModel, workspace::Mode};
        use serde_json::json;
        let path =
            std::env::temp_dir().join(format!("live-app-never-saved-{}.ufo", std::process::id()));
        assert!(!path.exists());
        let mut project = Project::new_font(path.clone());
        project
            .add_document_glyph("A", 400.0, Some(u32::from('A')))
            .unwrap();
        let source = project.source_id(0).unwrap();
        let layer = project.document_source(source).unwrap().default_layer();
        project
            .edit_document_layer("A", &layer, |draft| {
                draft.set_width(412.0)?;
                Ok(())
            })
            .unwrap();
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        app.mode = Mode::Editor(app.font.index_of("A").unwrap());
        let context = socket_call(&mut app, "editor_context", json!({}));
        assert_eq!(context["context"]["glyph"], "A");
        assert_eq!(context["context"]["source_id"], source.0);
        assert_eq!(context["capabilities"]["widget_text_ranges"], false);
        assert!(context["context"]["text"]["caret"].is_null());
        let epoch = context["document_epoch"].clone();
        assert_eq!(context["context"]["document_epoch"], epoch);
        let read = socket_call(
            &mut app,
            "read_glyph",
            json!({"source":source.0,"glyph":"A","expected_document_epoch":epoch}),
        );
        assert_eq!(read["advance"], 412.0);
        assert_eq!(read["glyph_id"], context["context"]["glyph_id"]);
        assert_eq!(read["document_epoch"], epoch);
        let proposal = socket_call(
            &mut app,
            "propose_edits",
            json!({
                "source":source.0,"task":"socket-spacing","reason":"application integration",
                "expected_document_epoch":epoch,
                "edits":[{"glyph":"A","expected_revision":read["revision"],
                    "operations":[{"op":"set_width","width":430.0}]}]
            }),
        );
        assert_eq!(proposal["ok"], true, "{proposal}");
        let before_stale = app.font.project.document_revision();
        let stale = socket_call(
            &mut app,
            "proposal_install",
            json!({
                "source":source.0,"task":"socket-spacing","keep_structure":true,
                "authorization":"user-approved","expected_document_epoch":"another-document"
            }),
        );
        assert_eq!(stale["error_code"], "stale_document");
        assert_eq!(app.font.project.document_revision(), before_stale);
        let installed = socket_call(
            &mut app,
            "proposal_install",
            json!({
                "source":source.0,"task":"socket-spacing","keep_structure":true,
                "authorization":"user-approved","expected_document_epoch":epoch
            }),
        );
        assert_eq!(installed["ok"], true, "{installed}");
        assert_eq!(
            app.font.glyphs[app.font.index_of("A").unwrap()].advance,
            430.0
        );
        assert_eq!(app.session.advance(), 430.0);
        assert_eq!(app.ai_tools.ai.installed_order.len(), 1);
        app.undo_install();
        assert_eq!(app.session.advance(), 412.0);
        assert_eq!(
            app.font.glyphs[app.font.index_of("A").unwrap()].advance,
            412.0
        );
        assert!(app.ai_tools.ai.installed_order.is_empty());
        let repeated = socket_call(&mut app, "editor_context", json!({}));
        let stable = socket_call(&mut app, "editor_context", json!({}));
        assert_eq!(repeated["context_revision"], stable["context_revision"]);
        let previous_message = app.note.clone();
        let revision = app.font.project.document_revision();
        app.note = "draft rejected before queueing".into();
        app.record_ui_action(
            "panel_button",
            "Draft with Virtua".into(),
            &previous_message,
            revision,
        );
        let diagnosed = socket_call(&mut app, "editor_context", json!({}));
        assert_eq!(diagnosed["context_revision"], stable["context_revision"]);
        assert_eq!(
            diagnosed["diagnostics"]["message"],
            "draft rejected before queueing"
        );
        assert_eq!(
            diagnosed["diagnostics"]["recent_actions"][0]["action"],
            "Draft with Virtua"
        );
        assert_eq!(
            diagnosed["diagnostics"]["recent_actions"][0]["message_changed"],
            true
        );
        assert_eq!(diagnosed["capabilities"]["ui_action_diagnostics"], true);
        app.text_language = Some("he".into());
        let changed = socket_call(&mut app, "editor_context", json!({}));
        assert_ne!(changed["context_revision"], stable["context_revision"]);
        let mut other =
            Workspace::from_model(FontModel::from_project(Project::new_font(path.clone())))
                .unwrap();
        let other = socket_call(&mut other, "editor_context", json!({}));
        assert_ne!(other["document_epoch"], epoch);
        assert!(!path.exists(), "no live request saves the document");
    }

    #[test]
    fn live_open_glyph_preserves_the_active_tab_context() {
        use crate::application::state::{font_model::FontModel, workspace::Tool};
        use serde_json::json;

        let path = std::env::temp_dir().join(format!(
            "live-navigation-never-saved-{}.ufo",
            std::process::id()
        ));
        let mut project = Project::new_font(path.clone());
        project
            .add_document_glyph("A", 400.0, Some(u32::from('A')))
            .unwrap();
        project
            .add_document_glyph("B", 420.0, Some(u32::from('B')))
            .unwrap();
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        let a = app.font.index_of("A").unwrap();
        app.open_glyph(a);
        app.tool = Tool::Text;
        app.has_text_session = true;
        app.set_editor_text("AB".into());
        app.preview.preview_text = "proof text".into();
        let tab = app.active_tab;
        let text_context = app.text_context_id();
        let document_revision = app.font.project.document_revision();
        let epoch = socket_call(&mut app, "editor_context", json!({}))["document_epoch"].clone();

        let opened = socket_call(
            &mut app,
            "editor_open_glyph",
            json!({"glyph":"B","expected_document_epoch":epoch}),
        );
        assert_eq!(opened["ok"], true, "{opened}");
        assert_eq!(opened["changed"], true);
        assert_eq!(opened["previous_glyph"], "A");
        assert_eq!(opened["context"]["glyph"], "B");
        assert_eq!(opened["context"]["text"]["editor"], "AB");
        assert_eq!(opened["context"]["text"]["preview"], "proof text");
        assert_eq!(opened["context"]["tool"], "text");
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.text_context_id(), text_context);
        assert_eq!(app.font.project.document_revision(), document_revision);
        assert!(!path.exists(), "navigation never saves the document");

        let missing = socket_call(
            &mut app,
            "editor_open_glyph",
            json!({"glyph":"missing","expected_document_epoch":epoch}),
        );
        assert_eq!(missing["error_code"], "glyph_not_found");
        assert_eq!(app.session.glyph_name, "B");
        assert_eq!(app.font.project.document_revision(), document_revision);
    }

    #[test]
    fn live_set_text_then_open_glyph_preserves_the_line_without_editing_font() {
        use crate::application::state::{font_model::FontModel, workspace::Tool};
        use serde_json::json;

        let path =
            std::env::temp_dir().join(format!("live-text-never-saved-{}.ufo", std::process::id()));
        let mut project = Project::new_font(path.clone());
        for (name, codepoint) in [("A", 'A'), ("e", 'e')] {
            project
                .add_document_glyph(name, 400.0, Some(u32::from(codepoint)))
                .unwrap();
        }
        let mut app = Workspace::from_model(FontModel::from_project(project)).unwrap();
        app.open_glyph(app.font.index_of("A").unwrap());
        let before = socket_call(&mut app, "editor_context", json!({}));
        let revision = app.font.project.document_revision();
        let tab = app.active_tab;
        let text_id = app.text_context_id();
        let stale = socket_call(
            &mut app,
            "editor_set_text",
            json!({"text":"wrong","expected_context_revision":"obsolete",
                "expected_document_epoch":before["document_epoch"]}),
        );
        assert_eq!(stale["error_code"], "stale_context");
        assert_eq!(app.tool, Tool::Select);
        let set = socket_call(
            &mut app,
            "editor_set_text",
            json!({"text":"hello from OMP","expected_context_revision":before["context_revision"],
                "expected_document_epoch":before["document_epoch"]}),
        );
        assert_eq!(set["ok"], true, "{set}");
        assert_eq!(set["changed"], true);
        assert_eq!(set["context"]["tool"], "text");
        assert_eq!(set["context"]["text"]["editor"], "hello from OMP");
        assert_eq!(set["context"]["text"]["session_active"], true);
        assert_eq!(app.tabs[tab].text_context.editor_text, "hello from OMP");
        let repeated = socket_call(
            &mut app,
            "editor_set_text",
            json!({"text":"overwritten","expected_context_revision":before["context_revision"]}),
        );
        assert_eq!(repeated["error_code"], "stale_context");
        assert_eq!(app.initial_text, "hello from OMP");
        let opened = socket_call(
            &mut app,
            "editor_open_glyph",
            json!({"glyph":"e","expected_document_epoch":before["document_epoch"]}),
        );
        assert_eq!(opened["context"]["glyph"], "e");
        assert_eq!(opened["context"]["tool"], "text");
        assert_eq!(opened["context"]["text"]["editor"], "hello from OMP");
        assert_eq!(app.active_tab, tab);
        assert_eq!(app.text_context_id(), text_id);
        assert_eq!(app.font.project.document_revision(), revision);
        assert!(!path.exists());
    }

    #[test]
    fn context_revision_binds_identical_state_to_its_document_epoch() {
        use crate::application::state::font_model::FontModel;
        let path = std::env::temp_dir().join("live-epoch-never-saved.ufo");
        let mut app =
            Workspace::from_model(FontModel::from_project(Project::new_font(path))).unwrap();
        let before = app.live_context();
        // Replace only the endpoint lifetime, leaving every font and UI value identical.
        app.live = Some(runebender::automation::live_socket::Server::start().unwrap());
        let after = app.live_context();
        assert_ne!(
            before["context"]["document_epoch"],
            after["context"]["document_epoch"]
        );
        assert_ne!(before["context_revision"], after["context_revision"]);
        assert_eq!(before["document_revision"], after["document_revision"]);
    }

    #[test]
    fn live_root_changes_follow_stable_source_identity_after_reorder() {
        let mut project = two_source_project();
        let source = project.source_id(0).unwrap();
        assert!(project.move_source(source, 1).unwrap());
        project.select_source(1);
        let result = serde_json::json!({
            "ok": true,
            "source": source.0,
            "root_changed": true,
            "installed": {"installed": ["A"]},
        });
        assert_eq!(
            installed_in_active_source(&project, &result),
            Some(vec!["A".to_owned()]),
            "a reordered active source must still trigger cache refresh and undo bookkeeping"
        );
        project.select_source(0);
        assert_eq!(installed_in_active_source(&project, &result), None);
    }

    #[test]
    fn specimen_populate_streams_live_and_guards_graded_or_non_purple_glyphs() {
        use base64::Engine as _;
        use runebender::automation::agent::ToolCall;
        use serde_json::json;

        let mut app = Workspace::untitled().unwrap();
        let before_drop = app.live_context();
        assert!(before_drop["diagnostics"]["dropped_specimen"].is_null());

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let specimen_path = std::env::temp_dir().join(format!(
            "runebender-live-specimen-{}-{stamp}.png",
            std::process::id()
        ));
        let mut crop_png = Vec::new();
        image::RgbaImage::from_pixel(12, 10, image::Rgba([64, 64, 64, 255]))
            .write_to(
                &mut std::io::Cursor::new(&mut crop_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        std::fs::write(&specimen_path, &crop_png).unwrap();
        app.attach_dropped_specimen(&specimen_path).unwrap();

        let after_drop = app.live_context();
        assert_eq!(
            after_drop["context_revision"], before_drop["context_revision"],
            "diagnostics.dropped_specimen must not alter context_revision"
        );
        assert_eq!(
            after_drop["diagnostics"]["dropped_specimen"]["width_px"],
            json!(12)
        );
        assert_eq!(
            after_drop["diagnostics"]["dropped_specimen"]["height_px"],
            json!(10)
        );

        let square = json!([{
            "points": [
                {"x": 40.0, "y": 0.0, "type": "line", "smooth": false},
                {"x": 40.0, "y": 500.0, "type": "line", "smooth": false},
                {"x": 360.0, "y": 500.0, "type": "line", "smooth": false},
                {"x": 360.0, "y": 0.0, "type": "line", "smooth": false}
            ]
        }]);
        let crop_b64 = base64::engine::general_purpose::STANDARD.encode(&crop_png);
        let populate_call = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "family_name": "Toteninsel",
                "style_name": "Regular",
                "cap_height": 720.0,
                "glyphs": [
                    {
                        "glyph": "u",
                        "width": 520.0,
                        "contours": square,
                        "crop_png_base64": crop_b64,
                        "image_transform": [40.0, 0.0, 0.0, 50.0, 20.0, 0.0],
                        "note": "hero specimen trace"
                    },
                    {
                        "glyph": "u.alt",
                        "codepoint": 0xE001,
                        "width": 510.0,
                        "contours": square
                    }
                ]
            }),
        };

        // Untitled + dropped specimen streams straight in without modal approval.
        let populated = app.call_remote_live(&populate_call, RemoteLivePolicy::Interactive);
        assert_eq!(populated["ok"], true, "{populated}");
        assert_eq!(populated["root_changed"], true);
        assert_eq!(populated["populated"], json!(["u", "u.alt"]));
        assert_eq!(populated["created"], json!(["u.alt"]));
        assert_eq!(app.note, "Populated 2 specimen glyph(s)");
        assert_eq!(
            app.font.font_info().names.family_name.as_deref(),
            Some("Toteninsel")
        );
        assert_eq!(app.font.font_info().metrics.cap_height, Some(720.0));
        assert!(app.font.index_of("u.alt").is_some());
        assert_eq!(
            app.font.glyphs[app.font.index_of("u").unwrap()].advance,
            520.0
        );
        assert_eq!(
            app.font.glyphs[app.font.index_of("u.alt").unwrap()].advance,
            510.0
        );

        let source = app.font.project.source_id(0).unwrap();
        let default_layer = app
            .font
            .project
            .document_source(source)
            .unwrap()
            .default_layer();
        let u_layer = app
            .font
            .project
            .document_layer("u", &default_layer)
            .unwrap();
        assert_eq!(u_layer.mark_label().unwrap(), Some("purple"));
        let u_image = u_layer
            .image()
            .expect("u should retain its LayerImage crop");
        assert!(
            app.font
                .project
                .document_source_image(source, u_image.file_name())
                .is_some()
        );

        // Purple draft can be updated when overwrite_drafts is true, refused when false.
        let no_overwrite = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "overwrite_drafts": false,
                "glyphs": [{"glyph": "u", "width": 530.0, "contours": square}]
            }),
        };
        assert_eq!(
            app.call_remote_live(&no_overwrite, RemoteLivePolicy::Interactive)["ok"],
            false
        );
        let refine_purple = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "overwrite_drafts": true,
                "glyphs": [{"glyph": "u", "width": 540.0, "contours": square}]
            }),
        };
        assert_eq!(
            app.call_remote_live(&refine_purple, RemoteLivePolicy::Interactive)["ok"],
            true
        );
        assert_eq!(
            app.font.glyphs[app.font.index_of("u").unwrap()].advance,
            540.0
        );

        // Green designer-graded glyph is strictly refused.
        let green = runebender::ui::theme::ufo_rgba_for_label("green")
            .and_then(|rgba| runebender::font::model::glyph_metadata::MarkColor::parse(&rgba))
            .unwrap();
        app.font
            .project
            .edit_document_layer("H", &default_layer, |draft| {
                draft.set_mark(Some("green"), Some(green))?;
                Ok(())
            })
            .unwrap();
        let touch_green = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "overwrite_drafts": true,
                "glyphs": [{"glyph": "H", "width": 600.0, "contours": square}]
            }),
        };
        assert_eq!(
            app.call_remote_live(&touch_green, RemoteLivePolicy::Interactive)["ok"],
            false
        );

        // Non-purple drawn glyph is strictly refused even with overwrite_drafts: true.
        app.font
            .project
            .edit_document_layer("A", &default_layer, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(20.0, 0.0, 300.0, 700.0), false)?;
                Ok(())
            })
            .unwrap();
        let touch_drawn = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "overwrite_drafts": true,
                "glyphs": [{"glyph": "A", "width": 600.0, "contours": square}]
            }),
        };
        assert_eq!(
            app.call_remote_live(&touch_drawn, RemoteLivePolicy::Interactive)["ok"],
            false
        );

        // Saved font with a dropped specimen still requires modal approval.
        app.untitled = false;
        assert!(
            app.dropped_specimen.is_some(),
            "specimen should still be attached before testing saved-font gate"
        );
        let gated_with_specimen =
            app.call_remote_live(&refine_purple, RemoteLivePolicy::Interactive);
        assert_eq!(gated_with_specimen["error_code"], "editor_approval_pending");

        // Saved font without a dropped specimen also requires modal approval.
        app.dropped_specimen = None;
        let gated = app.call_remote_live(&refine_purple, RemoteLivePolicy::Interactive);
        assert_eq!(gated["error_code"], "editor_approval_pending");

        let _ = std::fs::remove_file(specimen_path);
    }

    #[test]
    fn specimen_populate_cascades_spotlight_heartbeat_and_completion() {
        use crate::application::state::workspace::SpecimenPhase;
        use runebender::automation::agent::ToolCall;
        use serde_json::json;

        let mut app = Workspace::untitled().unwrap();
        let square = json!([{
            "points": [
                {"x": 40.0, "y": 0.0, "type": "line", "smooth": false},
                {"x": 40.0, "y": 500.0, "type": "line", "smooth": false},
                {"x": 360.0, "y": 500.0, "type": "line", "smooth": false},
                {"x": 360.0, "y": 0.0, "type": "line", "smooth": false}
            ]
        }]);

        // Stage-only call works even without a dropped specimen file.
        let stage_call = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "stage": "Tracing uppercase glyphs",
                "expected_total": 4,
                "glyphs": []
            }),
        };
        let stage_res = app.call_remote_live(&stage_call, RemoteLivePolicy::Interactive);
        assert_eq!(stage_res["ok"], true, "{stage_res}");
        assert_eq!(stage_res["root_changed"], false);
        let intake = app
            .specimen_intake
            .as_ref()
            .expect("specimen intake initialized on stage call");
        assert_eq!(intake.phase, SpecimenPhase::Streaming);
        assert_eq!(intake.stage_text, "Tracing uppercase glyphs");
        assert_eq!(intake.expected_total, 4);
        assert_eq!(intake.displayed_count, 0);

        // Two-glyph batch spotlights the first glyph immediately and queues the second.
        let batch_call = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "stage": "Streaming H and O",
                "glyphs": [
                    {"glyph": "H", "width": 640.0, "contours": square},
                    {"glyph": "O", "width": 680.0, "contours": square}
                ]
            }),
        };
        let batch_res = app.call_remote_live(&batch_call, RemoteLivePolicy::Interactive);
        assert_eq!(batch_res["ok"], true, "{batch_res}");
        assert_eq!(app.selected, app.font.index_of("H"));
        assert_eq!(app.specimen_intake.as_ref().unwrap().displayed_count, 1);
        assert_eq!(
            app.specimen_intake
                .as_ref()
                .unwrap()
                .current_glyph
                .as_deref(),
            Some("H")
        );
        assert_eq!(app.specimen_intake.as_ref().unwrap().live_sample_chars, "H");
        assert_eq!(app.preview.preview_text, "H");

        // Pumping the 65 ms cascade advances spotlight to the second glyph.
        app.specimen_pump();
        assert_eq!(app.selected, app.font.index_of("O"));
        assert_eq!(app.specimen_intake.as_ref().unwrap().displayed_count, 2);
        assert_eq!(
            app.specimen_intake.as_ref().unwrap().live_sample_chars,
            "HO"
        );
        assert_eq!(app.preview.preview_text, "HO");
        assert_eq!(
            app.connected_ai_footer_label().as_deref(),
            Some("External AI (MCP) \u{00b7} 2 / 4 (O)")
        );
        let hello = ToolCall {
            name: runebender::automation::live::CLIENT_HELLO.into(),
            arguments: json!({
                "client_name": "antigravity",
                "client_version": "1.0"
            }),
        };
        assert_eq!(
            app.call_remote_live(&hello, RemoteLivePolicy::Interactive)["ok"],
            true
        );
        assert_eq!(
            app.connected_ai_footer_label().as_deref(),
            Some("Google Antigravity \u{00b7} 2 / 4 (O)")
        );

        // Heartbeat pump gently nudges progress while waiting between batches.
        let before_creep = app.specimen_intake.as_ref().unwrap().progress_fraction();
        app.specimen_pump();
        let after_creep = app.specimen_intake.as_ref().unwrap().progress_fraction();
        assert!(after_creep > before_creep && after_creep <= 0.94);

        // Complete call marks build complete once the queue is drained.
        let finish_call = ToolCall {
            name: "specimen_populate".into(),
            arguments: json!({
                "authorization": "user-approved",
                "stage": "Finished specimen build",
                "complete": true,
                "glyphs": []
            }),
        };
        let finish_res = app.call_remote_live(&finish_call, RemoteLivePolicy::Interactive);
        assert_eq!(finish_res["ok"], true, "{finish_res}");
        assert_eq!(
            app.specimen_intake.as_ref().unwrap().phase,
            SpecimenPhase::Complete
        );
        assert_eq!(
            app.specimen_intake.as_ref().unwrap().progress_fraction(),
            1.0
        );

        app.clear_dropped_specimen();
        assert!(app.dropped_specimen.is_none());
        assert!(app.specimen_intake.is_none());
    }

    #[test]
    fn client_hello_normalizes_name_updates_connected_ai_and_keeps_context_revision() {
        use runebender::automation::{agent::ToolCall, live::CLIENT_HELLO};
        use serde_json::json;

        let mut app = Workspace::untitled().unwrap();
        let before = app.live_context();
        assert!(before["diagnostics"]["connected_client"].is_null());

        let hello = ToolCall {
            name: CLIENT_HELLO.into(),
            arguments: json!({
                "client_name": "antigravity-client",
                "client_version": "1.2.3"
            }),
        };
        let reply = app.call_remote_live(&hello, RemoteLivePolicy::Interactive);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(app.note, "Google Antigravity connected");
        let connected = app
            .connected_ai
            .as_ref()
            .expect("connected_ai should be recorded");
        assert_eq!(connected.client_name, "Google Antigravity");
        assert_eq!(connected.client_version.as_deref(), Some("1.2.3"));
        assert!(!connected.is_recently_working());

        let after = app.live_context();
        assert_eq!(
            after["context_revision"], before["context_revision"],
            "diagnostics.connected_client must not alter context_revision"
        );
        assert_eq!(
            after["diagnostics"]["connected_client"],
            json!({
                "name": "Google Antigravity",
                "version": "1.2.3",
                "last_tool": null
            })
        );

        // Subsequent remote calls record last_tool and preserve the announced client name.
        let read_call = ToolCall {
            name: "project_info".into(),
            arguments: json!({}),
        };
        let _ = app.call_remote_live(&read_call, RemoteLivePolicy::Interactive);
        let after_read = app.live_context();
        assert_eq!(
            after_read["diagnostics"]["connected_client"]["name"],
            json!("Google Antigravity")
        );
        assert_eq!(
            after_read["diagnostics"]["connected_client"]["last_tool"],
            json!("project_info")
        );
        assert!(
            !app.connected_ai
                .as_ref()
                .expect("connected_ai stays active")
                .is_recently_working()
        );

        // A raw socket client without CLIENT_HELLO still surfaces as External AI (MCP).
        let mut raw_app = Workspace::untitled().unwrap();
        let _ = raw_app.call_remote_live(&read_call, RemoteLivePolicy::Interactive);
        assert_eq!(raw_app.connected_ai_name(), Some("External AI (MCP)"));
    }
}
