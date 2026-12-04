// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Local chat over the editor-owned live document.
//!
//! The editor can use a supervised `font-ml chat` child or an explicitly
//! configured, externally managed local server. Both use the editor-owned
//! live document and expose only read/propose tools.

#[cfg(unix)]
#[path = "chat_endpoint.rs"]
mod chat_endpoint;
#[cfg(not(unix))]
mod chat_endpoint {
    pub(super) const CONTEXT_BUDGET_CHARS: usize = 20_000;
    pub(super) fn run_chat_endpoint(
        _endpoint: &runebender::workflows::local_chat::LocalChatEndpoint,
        _session: &std::path::Path,
        _epoch: &str,
        _source: Option<u64>,
        _conversation: &str,
        _context: &str,
        _job: &super::ChatJob,
    ) -> Result<(), String> {
        Err("live Chat tools require a native Unix editor".into())
    }
}
#[cfg(all(test, unix))]
#[path = "chat_endpoint_tests.rs"]
mod endpoint_tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use runebender::workflows::llama_server::{self, LlamaServer, LlamaSettings};
use runebender::workflows::local_chat::LocalChatEndpoint;
use runebender::workflows::process::{
    OutputStream, ProcessCancellation, ProcessLimits, ProcessOutcome,
};

use crate::application::editor::tools::scripts::{ScriptArtifact, python_artifacts};
use crate::application::workspace::Workspace;

/// One visible transcript row.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChatEntry {
    /// What the user typed.
    User(String),
    /// Model prose, with tool-call markup removed.
    Assistant(String),
    /// What the answer before it left out, shown when the person asks.
    Detail { text: String, open: bool },
    /// A complete Python block the user can explicitly open as a draft.
    Script(ScriptArtifact),
    /// One tool invocation and its short result.
    Tool {
        name: String,
        ok: bool,
        note: String,
    },
    /// A process or protocol failure.
    Error(String),
}

/// Shared state for one background chat turn.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChatJob {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) wake: Option<(
        crate::application::workspace::notifications::Notifications,
        crate::application::workspace::notifications::BackgroundJob,
    )>,
    /// Document lifetime captured before starting inference.
    pub(crate) document_epoch: Option<String>,
    pub(crate) events: Arc<Mutex<Vec<Value>>>,
    pub(crate) cancellation: ProcessCancellation,
    pub(crate) finished: Arc<Mutex<Option<Result<(), String>>>>,
}

impl ChatJob {
    pub(super) fn signal(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((notifications, kind)) = &self.wake {
            notifications.ready(*kind);
        }
    }

    /// Dispatch queued events before retiring the worker that produced them.
    pub(super) fn drain_events(
        &self,
        mut dispatch: impl FnMut(&Value),
    ) -> Option<Result<(), String>> {
        // The producer publishes completion after enqueuing its last event. Reading completion
        // first guarantees that a terminal drain includes every event. A worker that finishes
        // during dispatch stays active for the next drain.
        let finished = self
            .finished
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        let events = std::mem::take(
            &mut *self
                .events
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        for event in events {
            dispatch(&event);
        }
        finished
    }
}

/// What a chat failure means for the person using the panel, in one
/// sentence with what to do next, or `None` when the original message is
/// already plain. The original stays under it, for a bug report.
///
/// Errors are written where they happen, for whoever debugs that code;
/// this is the one place that turns them into the panel's language.
pub(crate) fn plain_error(raw: &str) -> Option<&'static str> {
    let text = raw.to_lowercase();
    let has = |needle: &str| text.contains(needle);
    Some(if has("cancelled") {
        "Stopped."
    } else if has("context limit")
        || has("context size")
        || has("too large")
        || has("too many messages")
    {
        "The conversation got longer than the model can hold. Clear the chat and ask \
         again, or ask for a smaller step."
    } else if has("tool calls") && has("exceeded") || has("completion limit") {
        "The model kept using tools without reaching an answer. Try a more specific \
         question."
    } else if has("deadline") || has("did not become ready") {
        "The model took too long. Try again; the first question after a model is picked \
         also loads it."
    } else if has("llama-server")
        || has("model file not found")
        || has("transport failed")
        || has("font-ml") && !has("events")
    {
        "The local model could not start or stopped answering. Pick the model again, or \
         restart the editor."
    } else if has("epoch") || has("document changed") {
        "The font changed while the model was working, so its answer was dropped. Ask \
         again."
    } else if has("chat response")
        || has("assistant ")
        || has("tool call")
        || has("unsupported")
        || has(" requires ")
        || has("does not accept")
        || has("has an invalid")
        || has("live reply")
        || has("success status")
        || has("invalid local chat")
        || has("events")
    {
        "The model's reply was not in a form the editor can use. Try again, or say it \
         another way."
    } else {
        return None;
    })
}

/// Everything retained by the Chat panel.
#[derive(Debug, Default)]
pub(crate) struct ChatState {
    pub(crate) prompt: String,
    pub(crate) model: Option<PathBuf>,
    /// An explicitly configured resident local model, or its configuration error.
    pub(crate) endpoint: Option<Result<LocalChatEndpoint, String>>,
    pub(crate) installed: Vec<(String, PathBuf)>,
    /// The model chips are open above the composer.
    pub(crate) picking: bool,
    /// The `llama-server` child serving the selected GGUF, shared with the
    /// turn's worker thread, which starts or replaces it as the model
    /// changes. Dropped with the panel, which kills the server.
    pub(crate) server: Arc<Mutex<Option<LlamaServer>>>,
    pub(crate) entries: Vec<ChatEntry>,
    pub(crate) messages: Vec<Value>,
    pub(crate) busy: Option<String>,
    pub(crate) job: Option<ChatJob>,
    pub(crate) last_speed: Option<String>,
    /// Complete artifacts observed during the current stream.
    ///
    /// These are previews only until the turn ends; they never alter the
    /// Scripts buffer without an explicit Open action.
    pub(crate) streaming_artifacts: Vec<ScriptArtifact>,
    raw_assistant: String,
}

impl Drop for ChatState {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancellation.cancel();
        }
    }
}

/// The endpoint of a running `llama-server` for `gguf`, starting one or
/// replacing a server that holds another model. Blocks while the model
/// loads, so it runs on the turn's worker thread.
fn ensure_llama_server(
    server: &Arc<Mutex<Option<LlamaServer>>>,
    binary: &Path,
    gguf: &Path,
    folder: &Path,
    cancellation: &ProcessCancellation,
) -> Result<LocalChatEndpoint, String> {
    let settings = LlamaSettings::for_folder(folder)?;
    let mut slot = server.lock().unwrap_or_else(|error| error.into_inner());
    let reuse = slot
        .as_mut()
        .is_some_and(|current| current.serves(gguf, &settings) && current.is_running());
    if !reuse {
        *slot = None;
        let alias = folder
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("local");
        *slot = Some(LlamaServer::start_cancellable(
            binary,
            gguf,
            alias,
            settings,
            cancellation,
        )?);
    }
    Ok(slot
        .as_ref()
        .expect("server just checked or started")
        .endpoint()
        .clone())
}

/// The port of the shared `llama-server` router that `local-model` starts
/// for every local agent on this machine.
const SHARED_SERVER_PORT: u16 = 8080;

/// The endpoint of the shared model server when it is running and lists a
/// model named `name`: one `GET /v1/models` on loopback, answered within
/// a fraction of a second or not at all.
fn shared_server_endpoint(name: &str) -> Option<LocalChatEndpoint> {
    use std::io::{Read as _, Write as _};
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], SHARED_SERVER_PORT));
    let timeout = std::time::Duration::from_millis(300);
    let mut stream = std::net::TcpStream::connect_timeout(&address, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    stream
        .write_all(b"GET /v1/models HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok()?;
    let body_at = response.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&response[..body_at]).to_ascii_lowercase();
    let body = if head.contains("transfer-encoding: chunked") {
        runebender::workflows::local_chat::dechunk(&response[body_at..]).ok()?
    } else {
        response[body_at..].to_vec()
    };
    let body: Value = serde_json::from_slice(&body).ok()?;
    let listed = body
        .get("data")?
        .as_array()?
        .iter()
        .any(|model| model.get("id").and_then(Value::as_str) == Some(name));
    if !listed {
        return None;
    }
    LocalChatEndpoint::parse(&format!("http://127.0.0.1:{SHARED_SERVER_PORT}/v1"), name).ok()
}

fn preferred_chat_model(installed: &[(String, PathBuf)]) -> Option<PathBuf> {
    installed
        .iter()
        .find(|(name, _)| name.to_ascii_lowercase().contains("4b"))
        .or_else(|| installed.first())
        .map(|(_, path)| path.clone())
}

/// Use this application's CLI, with an explicit override for custom runners.
fn core_binary() -> Option<PathBuf> {
    std::env::var_os("RUNEBENDER_CORE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

impl Workspace {
    /// Rescan local GGUF chat-model folders without loading any weights.
    pub(crate) fn scan_chat_models(&mut self) {
        self.ai_tools.chat.endpoint = std::env::var_os("RUNEBENDER_CHAT_ENDPOINT").map(|url| {
            let url = url
                .into_string()
                .map_err(|_| "endpoint URL is not UTF-8".to_string())?;
            let model = match std::env::var_os("RUNEBENDER_CHAT_MODEL") {
                Some(model) => model
                    .into_string()
                    .map_err(|_| "model name is not UTF-8".to_string())?,
                None => "font-ml".into(),
            };
            LocalChatEndpoint::parse(&url, &model).map_err(|error| error.to_string())
        });
        self.ai_tools.chat.installed =
            runebender::workflows::graph_run::installed_chat_models(Self::models_dir().as_deref());
        if self.ai_tools.chat.model.as_ref().is_none_or(|selected| {
            !self
                .ai_tools
                .chat
                .installed
                .iter()
                .any(|(_, path)| path == selected)
        }) {
            self.ai_tools.chat.model = preferred_chat_model(&self.ai_tools.chat.installed);
        }
    }

    /// Forget the visible and model transcripts.
    pub(crate) fn chat_clear(&mut self) {
        if self.ai_tools.chat.job.is_some() {
            self.note = "Cancel the current chat turn before clearing it".into();
            return;
        }
        self.ai_tools.chat.entries.clear();
        self.ai_tools.chat.messages.clear();
        self.ai_tools.chat.last_speed = None;
        self.ai_tools.chat.streaming_artifacts.clear();
        self.ai_tools.chat.raw_assistant.clear();
    }

    /// Start one local-model turn against this editor's live endpoint.
    pub(crate) fn chat_send(&mut self, text: String) {
        if cfg!(target_arch = "wasm32") {
            self.note = "Local AI and workflow execution are available in the desktop app.".into();
            return;
        }
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        // `/review-glyph H` and the other workflows send the same text a
        // Claude client gets from the MCP prompt of that name.
        let text = match runebender::automation::prompts::from_slash(&text) {
            None => text,
            Some(Ok(rendered)) => rendered,
            Some(Err(error)) => {
                self.note = error;
                return;
            }
        };
        if self.ai_tools.chat.job.is_some() {
            self.note = "The model is still answering".into();
            return;
        }
        let endpoint = match self.ai_tools.chat.endpoint.clone() {
            Some(Ok(endpoint)) => Some(endpoint),
            Some(Err(error)) => {
                self.note = format!("Local chat endpoint: {error}");
                return;
            }
            None => None,
        };
        #[cfg(unix)]
        let session = self.live.as_ref().map(|server| server.path().to_path_buf());
        #[cfg(not(unix))]
        let session: Option<PathBuf> = None;
        let Some(session) = session else {
            self.note = "Live chat requires the native Unix editor endpoint".into();
            return;
        };
        #[cfg(unix)]
        let epoch = self
            .live
            .as_ref()
            .map(|server| server.document_epoch().to_string());
        #[cfg(not(unix))]
        let epoch: Option<String> = None;
        // Without a configured endpoint, a shared server that already lists
        // the selected model is used, so the model is in memory once for
        // the editor and the coding agents. Otherwise a selected GGUF is
        // served by a supervised llama-server when that binary exists, and
        // failing that the older font-ml runtime runs it.
        let endpoint = endpoint.or_else(|| {
            let folder = self.ai_tools.chat.model.as_deref()?;
            let name = folder.file_name()?.to_str()?;
            let endpoint = shared_server_endpoint(name)?;
            eprintln!("chat uses the shared model server at {}", endpoint.url());
            Some(endpoint)
        });
        let llama = if endpoint.is_none() {
            let Some(model) = self.ai_tools.chat.model.clone() else {
                self.note = "Choose a local chat model first".into();
                return;
            };
            match (llama_server::find_binary(), llama_server::gguf_in(&model)) {
                (Some(binary), Some(gguf)) => Some((binary, gguf, model)),
                _ => None,
            }
        } else {
            None
        };
        let (font_ml, model, core) = if endpoint.is_none() && llama.is_none() {
            let Some(model) = self.ai_tools.chat.model.clone() else {
                self.note = "Choose a local chat model first".into();
                return;
            };
            let Some(font_ml) = self.graph.font_ml.clone() else {
                self.note =
                    "Neither llama-server nor font-ml found; install one or set RUNEBENDER_LLAMA_SERVER"
                        .into();
                return;
            };
            let Some(core) = core_binary() else {
                self.note = "Could not locate the running Runebender executable".into();
                return;
            };
            (Some(font_ml), Some(model), Some(core))
        } else {
            (None, None, None)
        };

        self.ai_tools
            .chat
            .entries
            .push(ChatEntry::User(text.clone()));
        self.ai_tools
            .chat
            .messages
            .push(serde_json::json!({"role":"user", "content":text}));
        self.ai_tools
            .chat
            .entries
            .push(ChatEntry::Assistant(String::new()));
        self.ai_tools.chat.raw_assistant.clear();
        self.ai_tools.chat.last_speed = None;
        self.ai_tools.chat.busy = Some(if endpoint.is_some() {
            "Thinking…".into()
        } else {
            "Loading the model…".into()
        });
        let conversation = match serde_json::to_string(&self.ai_tools.chat.messages) {
            Ok(value) => value,
            Err(error) => {
                self.ai_tools.chat.busy = None;
                self.ai_tools
                    .chat
                    .entries
                    .push(ChatEntry::Error(error.to_string()));
                return;
            }
        };
        let font = self.font.document_source().to_path_buf();
        // The design context the model reasons from: defaults, the
        // designer's files, and this font's own rules, within the budget a
        // small context window leaves for it.
        let context = runebender::automation::context::merged(
            &runebender::automation::context::load(Some(&font)),
            Some(chat_endpoint::CONTEXT_BUDGET_CHARS),
        );
        let active_source = self
            .font
            .project
            .source_id(self.font.project.active_source_index())
            .map(|source| source.0 as u64);
        let job = ChatJob {
            document_epoch: epoch.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            wake: Some((
                self.notifications.clone(),
                crate::application::workspace::notifications::BackgroundJob::Chat,
            )),
            ..ChatJob::default()
        };
        self.ai_tools.chat.job = Some(job.clone());
        let server = self.ai_tools.chat.server.clone();
        std::thread::spawn(move || {
            let endpoint = match (endpoint, llama) {
                (Some(endpoint), _) => Some(Ok(endpoint)),
                (None, Some((binary, gguf, folder))) => Some(ensure_llama_server(
                    &server,
                    &binary,
                    &gguf,
                    &folder,
                    &job.cancellation,
                )),
                (None, None) => None,
            };
            let result = if let Some(endpoint) = endpoint {
                endpoint.and_then(|endpoint| {
                    chat_endpoint::run_chat_endpoint(
                        &endpoint,
                        &session,
                        epoch.as_deref().unwrap_or_default(),
                        active_source,
                        &conversation,
                        &context,
                        &job,
                    )
                })
            } else {
                run_chat(
                    font_ml.as_deref().expect("subprocess runner checked"),
                    model.as_deref().expect("subprocess model checked"),
                    &font,
                    core.as_deref().expect("subprocess core checked"),
                    &session,
                    &conversation,
                    &job,
                )
            };
            *job.finished
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(result);
            job.signal();
        });
    }

    /// Cancel the current request or stop its supervised child process.
    pub(crate) fn chat_cancel(&mut self) {
        let Some(job) = self.ai_tools.chat.job.as_ref() else {
            return;
        };
        job.cancellation.cancel();
        self.ai_tools.chat.busy = Some("Cancelling…".into());
    }

    /// Drain streamed events and finish a completed turn.
    pub(crate) fn chat_pump(&mut self) {
        let Some(job) = self.ai_tools.chat.job.clone() else {
            return;
        };
        #[cfg(unix)]
        let current_epoch = self.live.as_ref().map(|server| server.document_epoch());
        #[cfg(not(unix))]
        let current_epoch: Option<&str> = None;
        if job
            .document_epoch
            .as_deref()
            .is_some_and(|epoch| Some(epoch) != current_epoch)
        {
            job.cancellation.cancel();
            self.ai_tools.chat.job = None;
            self.ai_tools.chat.busy = None;
            self.ai_tools.chat.messages.clear();
            self.ai_tools.chat.streaming_artifacts.clear();
            self.ai_tools.chat.raw_assistant.clear();
            self.ai_tools
                .chat
                .entries
                .retain(|entry| !matches!(entry, ChatEntry::Assistant(text) if text.is_empty()));
            self.ai_tools.chat.entries.push(ChatEntry::Error(
                "The open document changed; discarded the previous chat response and model context.".into(),
            ));
            return;
        }
        let finished = job.drain_events(|event| {
            if !job.cancellation.is_cancelled() {
                self.chat_event(event);
            }
        });
        if let Some(result) = finished {
            self.ai_tools.chat.busy = None;
            self.ai_tools.chat.job = None;
            // Cancellation may arrive after the process exits but before this pump.
            // Do not publish its final messages or artifacts in that interval.
            if job.cancellation.is_cancelled() {
                // A bounded event queue cancels the runner too; retain its
                // specific terminal error instead of silently dropping it.
                self.ai_tools.chat.entries.push(ChatEntry::Error(
                    result.err().unwrap_or_else(|| "cancelled".into()),
                ));
                self.ai_tools.chat.streaming_artifacts.clear();
            } else if let Err(error) = result {
                self.ai_tools.chat.entries.push(ChatEntry::Error(error));
            }
            let streaming_artifacts = std::mem::take(&mut self.ai_tools.chat.streaming_artifacts);
            if !job.cancellation.is_cancelled() {
                self.ai_tools
                    .chat
                    .entries
                    .extend(streaming_artifacts.into_iter().map(ChatEntry::Script));
            }
            self.ai_tools
                .chat
                .entries
                .retain(|entry| !matches!(entry, ChatEntry::Assistant(text) if text.is_empty()));
            self.ai_tools.chat.raw_assistant.clear();
            self.refresh_proposals();
        }
    }

    fn chat_event(&mut self, event: &Value) {
        match event.get("event").and_then(Value::as_str).unwrap_or("") {
            "loaded" => {
                let device = event.get("device").and_then(Value::as_str).unwrap_or("cpu");
                self.ai_tools.chat.busy = Some(format!("Thinking on {device}…"));
            }
            "token" => {
                self.ai_tools
                    .chat
                    .raw_assistant
                    .push_str(event.get("text").and_then(Value::as_str).unwrap_or(""));
                if let Some(ChatEntry::Assistant(text)) = self.ai_tools.chat.entries.last_mut() {
                    *text = visible_text(&self.ai_tools.chat.raw_assistant);
                }
                self.ai_tools.chat.streaming_artifacts =
                    python_artifacts(&self.ai_tools.chat.raw_assistant);
            }
            "tool_call" => {
                let name = event.get("name").and_then(Value::as_str).unwrap_or("?");
                eprintln!(
                    "chat tool call {name} {}",
                    event.get("arguments").unwrap_or(&Value::Null)
                );
                self.ai_tools.chat.busy = Some(format!("Running {name}…"));
                self.ai_tools.chat.entries.push(ChatEntry::Tool {
                    name: name.into(),
                    ok: false,
                    note: "…".into(),
                });
            }
            "tool_result" => {
                let name = event.get("name").and_then(Value::as_str).unwrap_or("?");
                let ok = event.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let note = result_note(name, event.get("result").unwrap_or(&Value::Null));
                eprintln!(
                    "chat tool result {name} ok={ok} {}",
                    short_result(event.get("result"))
                );
                if let Some(ChatEntry::Tool {
                    ok: current_ok,
                    note: current_note,
                    ..
                }) = self
                    .ai_tools
                    .chat
                    .entries
                    .iter_mut()
                    .rev()
                    .find(|entry| matches!(entry, ChatEntry::Tool { .. }))
                {
                    *current_ok = ok;
                    *current_note = note;
                }
                self.ai_tools
                    .chat
                    .entries
                    .push(ChatEntry::Assistant(String::new()));
                self.ai_tools.chat.raw_assistant.clear();
                self.ai_tools.chat.streaming_artifacts.clear();
                self.ai_tools.chat.busy = Some("Thinking…".into());
            }
            "image" => {
                // The pictures the model was shown, kept beside the server
                // logs so the person can see what it saw.
                let glyph = event
                    .get("glyph")
                    .and_then(Value::as_str)
                    .unwrap_or("glyph");
                let label = event
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("image");
                if let Some(png) = event.get("png_base64").and_then(Value::as_str) {
                    use base64::Engine as _;
                    let folder = std::env::temp_dir().join("runebender-proof-images");
                    let path = folder.join(format!("{glyph}-{label}.png"));
                    let written = std::fs::create_dir_all(&folder).and_then(|()| {
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(png)
                            .map_err(std::io::Error::other)?;
                        std::fs::write(&path, bytes)
                    });
                    match written {
                        Ok(()) => {
                            eprintln!("chat proof image {label} for {glyph}: {}", path.display());
                        }
                        Err(error) => {
                            eprintln!("chat proof image {label} for {glyph} not kept: {error}");
                        }
                    }
                }
            }
            "done" => {
                if let (Some(tokens), Some(speed)) = (
                    event.get("tokens").and_then(Value::as_u64),
                    event.get("tokens_per_second").and_then(Value::as_f64),
                ) {
                    self.ai_tools.chat.last_speed =
                        Some(format!("{tokens} tokens, {speed:.1} tok/s"));
                }
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    let artifacts = python_artifacts(text);
                    if let Some(ChatEntry::Assistant(current)) =
                        self.ai_tools.chat.entries.last_mut()
                    {
                        *current = visible_text(text);
                    }
                    if let Some(draft) = event.get("draft").and_then(Value::as_str) {
                        eprintln!("chat reply as the model wrote it: {draft}");
                        eprintln!("chat reply restated: {text}");
                    }
                    if let Some(detail) = event
                        .get("detail")
                        .and_then(Value::as_str)
                        .filter(|detail| !detail.trim().is_empty())
                    {
                        self.ai_tools.chat.entries.push(ChatEntry::Detail {
                            text: detail.trim().to_owned(),
                            open: false,
                        });
                    }
                    self.ai_tools
                        .chat
                        .entries
                        .extend(artifacts.into_iter().map(ChatEntry::Script));
                }
                self.ai_tools.chat.streaming_artifacts.clear();
            }
            "messages" => {
                if let Some(messages) = event.get("messages").and_then(Value::as_array) {
                    self.ai_tools.chat.messages = messages.clone();
                }
            }
            _ => {}
        }
    }
}

fn visible_text(raw: &str) -> String {
    const MARKUP: [(&str, &str); 5] = [
        ("<tool_call>", "</tool_call>"),
        ("<thought>", "</thought>"),
        ("<|thought|>", "<|/thought|>"),
        ("<think>", "</think>"),
        ("<|channel>thought", "<channel|>"),
    ];
    let mut output = String::new();
    let mut rest = raw;
    while let Some((start, open, close)) = MARKUP
        .iter()
        .filter_map(|&(open, close)| rest.find(open).map(|start| (start, open, close)))
        .min_by_key(|&(start, _, _)| start)
    {
        output.push_str(&rest[..start]);
        let marked = &rest[start + open.len()..];
        let Some(end) = marked.find(close) else {
            return output.trim_start().to_string();
        };
        rest = &marked[end + close.len()..];
    }
    output.push_str(rest);
    output.trim_start().to_string()
}

/// A tool result for the terminal log: the whole thing when it is short,
/// otherwise its head, so a glyph's point list does not flood the log.
fn short_result(result: Option<&Value>) -> String {
    const HEAD: usize = 600;
    let text = result.map(Value::to_string).unwrap_or_default();
    if text.chars().count() <= HEAD {
        return text;
    }
    let head: String = text.chars().take(HEAD).collect();
    format!("{head}… ({} chars)", text.chars().count())
}

fn result_note(name: &str, result: &Value) -> String {
    if let Some(error) = result.get("error").and_then(Value::as_str) {
        return error.into();
    }
    match name {
        "read_glyph" => format!(
            "{}: advance {}, {} contours",
            result.get("glyph").and_then(Value::as_str).unwrap_or(""),
            result.get("advance").and_then(Value::as_f64).unwrap_or(0.0),
            result
                .get("contours")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        ),
        "propose_edits" => {
            let task = result
                .pointer("/proposal/task")
                .and_then(Value::as_str)
                .unwrap_or("proposal");
            let changes = result.get("changes").and_then(Value::as_array);
            let mut lines = vec![format!("Proposed {task}.")];
            for change in changes.into_iter().flatten() {
                if let Some(sentence) = change.get("sentence").and_then(Value::as_str) {
                    lines.push(format!("{sentence}."));
                }
                for warning in change
                    .get("warnings")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    lines.push(format!("Check: {warning}."));
                }
            }
            lines.join(" ")
        }
        "proof" | "specimen" => "proof prepared".into(),
        _ => "done".into(),
    }
}

fn run_chat(
    font_ml: &Path,
    model: &Path,
    font: &Path,
    core: &Path,
    session: &Path,
    conversation: &str,
    job: &ChatJob,
) -> Result<(), String> {
    run_chat_with_limits(
        font_ml,
        model,
        font,
        core,
        session,
        conversation,
        job,
        ProcessLimits::default(),
    )
}

/// Execute one chat turn with overridable limits for offline worker fixtures.
fn run_chat_with_limits(
    font_ml: &Path,
    model: &Path,
    font: &Path,
    core: &Path,
    session: &Path,
    conversation: &str,
    job: &ChatJob,
    limits: ProcessLimits,
) -> Result<(), String> {
    // A wire-byte cap alone still permits millions of tiny JSON values and
    // unbounded Vec<Value> allocation before the UI gets its next pump.
    const MAX_EVENTS: usize = 8192;
    let mut command = std::process::Command::new(font_ml);
    command
        .arg("chat")
        .arg("--model")
        .arg(model)
        .arg("--font")
        .arg(font)
        .arg("--core")
        .arg(core)
        .env("RUNEBENDER_LIVE_SESSION", session);
    let mut accepted_events = 0;
    let mut event_limit_exceeded = false;
    let output = runebender::workflows::process::run(
        &mut command,
        conversation.as_bytes(),
        limits,
        &job.cancellation,
        |stream, line| {
            if stream != OutputStream::Stdout || event_limit_exceeded {
                return;
            }
            if let Ok(event) = serde_json::from_str::<Value>(line) {
                if accepted_events == MAX_EVENTS {
                    event_limit_exceeded = true;
                    job.cancellation.cancel();
                } else {
                    accepted_events += 1;
                    job.events
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .push(event);
                    job.signal();
                }
            }
        },
    );
    if event_limit_exceeded {
        return Err(format!(
            "font-ml chat produced more than {MAX_EVENTS} events"
        ));
    }
    if job.cancellation.is_cancelled() {
        return Err("cancelled".into());
    }
    match output.outcome {
        ProcessOutcome::Exited { success: true, .. } => Ok(()),
        ProcessOutcome::Exited { .. } => Err(String::from_utf8_lossy(&output.stderr)
            .lines()
            .last()
            .unwrap_or("font-ml chat failed")
            .into()),
        outcome => Err(outcome.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_chat_model_matches_gemma_size_without_case_sensitivity() {
        for name in ["gemma-4-E4B", "Gemma-3-4B"] {
            let installed = [("first".into(), "first".into()), (name.into(), name.into())];
            assert_eq!(preferred_chat_model(&installed), Some(name.into()));
        }
    }

    #[test]
    fn transcript_hides_thinking_blocks_and_unfinished_reasoning() {
        assert_eq!(
            visible_text(
                "<thought>private</thought><|thought|>private<|/thought|><think>private</think><|channel>thought private<channel|>Answer<think>unfinished"
            ),
            "Answer"
        );
    }

    #[test]
    fn transcript_hides_tool_markup_and_summarizes_results() {
        assert_eq!(
            visible_text("Before <tool_call>{\"name\":\"read_glyph\"}</tool_call> after"),
            "Before  after"
        );
        assert_eq!(
            result_note(
                "read_glyph",
                &serde_json::json!({"glyph":"beh-ar", "advance":507.0, "contours":[{},{}]})
            ),
            "beh-ar: advance 507, 2 contours"
        );
    }

    #[cfg(unix)]
    #[test]
    fn chat_runner_streams_structured_events_and_conversation() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = std::env::temp_dir().join(format!(
            "runebender-chat-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir(&root).expect("create chat fixture directory");
        let runner = root.join("font-ml");
        std::fs::write(
            &runner,
            "#!/bin/sh\n[ \"$1\" = chat ] && [ \"$2\" = --model ] && [ \"$3\" = model ] && [ \"$4\" = --font ] && [ \"$5\" = font.ufo ] && [ \"$6\" = --core ] && [ \"$7\" = runebender ] && [ \"$RUNEBENDER_LIVE_SESSION\" = live.sock ] || exit 17\ninput=$(cat)\nprintf '%s\\n' '{\"event\":\"loaded\",\"device\":\"cpu\"}' '{\"event\":\"token\",\"text\":\"Hello\"}' \"{\\\"event\\\":\\\"messages\\\",\\\"messages\\\":$input}\"\n",
        )
        .expect("write fake chat runner");
        std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o700))
            .expect("make fake runner executable");
        let job = ChatJob::default();
        run_chat(
            &runner,
            Path::new("model"),
            Path::new("font.ufo"),
            Path::new("runebender"),
            Path::new("live.sock"),
            r#"[{"role":"user","content":"Inspect beh-ar"}]"#,
            &job,
        )
        .expect("fake chat turn succeeds");
        let events = job.events.lock().unwrap_or_else(|error| error.into_inner());
        assert_eq!(events.len(), 3);
        assert_eq!(events[0]["event"], "loaded");
        assert_eq!(events[1]["text"], "Hello");
        assert_eq!(events[2]["messages"][0]["content"], "Inspect beh-ar");
        std::fs::remove_dir_all(root).expect("remove chat fixture directory");
    }

    #[cfg(unix)]
    #[test]
    fn chat_runner_bounds_hung_and_noisy_workers() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::time::Duration;

        let root = std::env::temp_dir().join(format!(
            "runebender-chat-bounds-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir(&root).expect("create chat fixture directory");
        let runner = root.join("font-ml");
        let job = ChatJob::default();
        std::fs::write(&runner, "#!/bin/sh\nexec sleep 10\n").expect("write hung chat runner");
        std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o700))
            .expect("make fake runner executable");
        let limits = ProcessLimits {
            deadline: Duration::from_millis(100),
            ..ProcessLimits::default()
        };
        let error = run_chat_with_limits(
            &runner,
            Path::new("model"),
            Path::new("font.ufo"),
            Path::new("runebender"),
            Path::new("live.sock"),
            "[]",
            &job,
            limits,
        )
        .expect_err("hung chat must stop at its deadline");
        assert!(error.contains("deadline"), "{error}");

        std::fs::write(&runner, "#!/bin/sh\nprintf '12345678901234567890\\n'\n")
            .expect("write noisy chat runner");
        let limits = ProcessLimits {
            stdout_bytes: 8,
            ..ProcessLimits::default()
        };
        let error = run_chat_with_limits(
            &runner,
            Path::new("model"),
            Path::new("font.ufo"),
            Path::new("runebender"),
            Path::new("live.sock"),
            "[]",
            &job,
            limits,
        )
        .expect_err("noisy chat must stop at its output limit");
        assert!(error.contains("stdout"), "{error}");

        std::fs::write(
            &runner,
            "#!/bin/sh\nprintf 'chat failure detail\\n' >&2\nexit 7\n",
        )
        .expect("write failing chat runner");
        let error = run_chat(
            &runner,
            Path::new("model"),
            Path::new("font.ufo"),
            Path::new("runebender"),
            Path::new("live.sock"),
            "[]",
            &job,
        )
        .expect_err("failed chat reports stderr");
        assert_eq!(error, "chat failure detail");

        std::fs::write(
            &runner,
            "#!/bin/sh\ni=0\nwhile [ \"$i\" -lt 8200 ]; do printf '%s\\n' '{\"event\":\"token\",\"text\":\"x\"}'; i=$((i+1)); done\n",
        )
        .expect("write many-event chat runner");
        let crowded = ChatJob::default();
        let error = run_chat(
            &runner,
            Path::new("model"),
            Path::new("font.ufo"),
            Path::new("runebender"),
            Path::new("live.sock"),
            "[]",
            &crowded,
        )
        .expect_err("too many tiny events must fail explicitly");
        assert!(error.contains("more than 8192 events"), "{error}");
        assert_eq!(
            crowded
                .events
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .len(),
            8192
        );
        std::fs::remove_dir_all(root).expect("remove chat fixture directory");
    }

    #[cfg(unix)]
    #[test]
    fn chat_errors_read_as_plain_sentences() {
        for (raw, starts) in [
            (
                "chat response was cut off at the model's context limit",
                "The conversation",
            ),
            (
                "chat response has tool calls without tool_calls finish reason",
                "The model's reply",
            ),
            ("chat exceeded 16 tool calls", "The model kept"),
            (
                "chat turn exceeded its 120-second deadline",
                "The model took",
            ),
            (
                "llama-server exited before it was ready (exit 1); see /tmp/x.log",
                "The local model",
            ),
            (
                "live tool response has a different document epoch",
                "The font changed",
            ),
            ("cancelled", "Stopped"),
        ] {
            let plain = plain_error(raw).unwrap_or_else(|| panic!("{raw} has a plain form"));
            assert!(plain.starts_with(starts), "{raw} -> {plain}");
        }
        assert_eq!(
            plain_error(
                "The open document changed; discarded the previous chat response and model context."
            ),
            Some(
                "The font changed while the model was working, so its answer was dropped. Ask again."
            )
        );
        assert_eq!(plain_error("no glyph named zero"), None);
    }

    #[test]
    fn completion_during_dispatch_keeps_the_job_for_its_final_event() {
        // Complete the worker precisely while its earlier event is being displayed.
        for result in [
            Ok(()),
            Err("worker failed".to_owned()),
            Err("cancelled".to_owned()),
        ] {
            let job = ChatJob::default();
            job.events.lock().unwrap().push(Value::from("streaming"));
            let during_dispatch = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    during_dispatch.wait();
                    job.events.lock().unwrap().push(Value::from("final"));
                    *job.finished.lock().unwrap() = Some(result.clone());
                    during_dispatch.wait();
                });
                let first = job.drain_events(|event| {
                    assert_eq!(event, "streaming");
                    during_dispatch.wait();
                    during_dispatch.wait();
                });
                assert_eq!(first, None);
            });
            let mut final_events = Vec::new();
            let terminal = job.drain_events(|event| final_events.push(event.clone()));
            assert_eq!(terminal, Some(result));
            assert_eq!(final_events, [Value::from("final")]);
            assert_eq!(
                job.drain_events(|_| panic!("event already delivered")),
                None
            );
        }
    }

    #[test]
    fn chat_cancellation_before_spawn_is_retained() {
        let job = ChatJob::default();
        job.cancellation.cancel();
        let error = run_chat(
            Path::new("not-a-real-font-ml"),
            Path::new("model"),
            Path::new("font.ufo"),
            Path::new("runebender"),
            Path::new("live.sock"),
            "[]",
            &job,
        )
        .expect_err("cancellation prevents the worker from starting");
        assert_eq!(error, "cancelled");
    }

    #[cfg(unix)]
    #[test]
    fn chat_cancel_after_worker_completion_suppresses_late_messages() {
        let root = std::env::temp_dir().join(format!(
            "runebender-chat-late-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the system clock is after the Unix epoch")
                .as_nanos()
        ));
        let source = root.join("Late.ufo");
        std::fs::create_dir(&root).expect("create chat fixture directory");
        let mut font = norad::Font::new();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        font.save(&source).expect("save chat fixture");
        let mut workspace = Workspace::open(&source).expect("open chat fixture");
        let job = ChatJob::default();
        job.events.lock().unwrap_or_else(|error| error.into_inner()).push(
            serde_json::json!({"event":"messages","messages":[{"role":"assistant","content":"late"}]}),
        );
        *job.finished
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(Ok(()));
        workspace.ai_tools.chat.job = Some(job.clone());
        workspace.chat_cancel();
        workspace.chat_pump();
        assert!(workspace.ai_tools.chat.job.is_none());
        assert!(workspace.ai_tools.chat.messages.is_empty());
        assert_eq!(
            workspace.ai_tools.chat.entries,
            vec![ChatEntry::Error("cancelled".into())]
        );
        std::fs::remove_dir_all(root).expect("remove chat fixture directory");
    }
}
