// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pure-Rust lifecycle hook handlers for Antigravity (`hooks.json`).
//!
//! Each subcommand reads an optional JSON hook payload on stdin and writes one
//! JSON response object on stdout, with no shell or Python runtime dependencies.

use std::io::Read as _;

use serde_json::{Value, json};

use super::output::{CommandOutput, CommandResult};

/// Subcommands of `hook`.
#[derive(clap::Subcommand)]
pub(in crate::cli) enum HookAction {
    /// Emit `SessionStart` context when one or more live Runebender sessions are open.
    SessionContext,
    /// Emit a `PreToolUse` decision guarding `.ufo`/`.glif`/`.designspace` disk writes when a live session is open.
    GuardLiveUfo,
}

pub(in crate::cli) fn hook_command(action: &HookAction) -> CommandResult {
    #[cfg(unix)]
    let sessions: Vec<String> = runebender::automation::live_socket::sessions()
        .into_iter()
        .map(|p| p.display().to_string())
        .collect();
    #[cfg(not(unix))]
    let sessions: Vec<String> = Vec::new();

    match action {
        HookAction::SessionContext => Ok(CommandOutput::json(session_context_response(&sessions))),
        HookAction::GuardLiveUfo => {
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            let payload: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
            Ok(CommandOutput::json(guard_live_ufo_response(
                &payload,
                !sessions.is_empty(),
            )))
        }
    }
}

fn session_context_response(sessions: &[String]) -> Value {
    if sessions.is_empty() {
        return json!({});
    }
    let listing = sessions
        .iter()
        .take(6)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let msg = format!(
        "Runebender live editor sessions detected ({}): {listing}. \
         Use `editor_connect` on the matching session, then `project_info` and `editor_context` \
         to inspect the open font. Never edit live .ufo/.designspace files directly on disk; \
         stage changes via `propose_edits` or `trace_image_proposal`.",
        sessions.len()
    );
    json!({
        "injectSteps": [
            { "systemMessage": { "systemMessage": msg } }
        ]
    })
}

fn is_font_source_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains(".ufo/")
        || lower.contains(".ufo\\")
        || lower.ends_with(".ufo")
        || lower.ends_with(".glif")
        || lower.ends_with(".designspace")
}

fn guard_live_ufo_response(payload: &Value, has_live_session: bool) -> Value {
    let path = payload
        .pointer("/toolCall/args/Path")
        .or_else(|| payload.pointer("/toolCall/args/path"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if has_live_session && is_font_source_path(path) {
        json!({
            "decision": "ask",
            "reason": format!(
                "A live Runebender editor session is open. Writing directly to `{path}` on disk \
                 can conflict with unsaved editor edits; prefer live MCP proposals (`propose_edits` \
                 or `trace_image_proposal`) unless you intentionally want a disk edit."
            )
        })
    } else {
        json!({"decision": "allow"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_context_is_empty_without_sessions() {
        assert_eq!(session_context_response(&[]), json!({}));
    }

    #[test]
    fn session_context_injects_system_message_when_live() {
        let out = session_context_response(&["/tmp/rb-1/editor.sock".into()]);
        let msg = out["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap();
        assert!(msg.contains("/tmp/rb-1/editor.sock"));
    }

    #[test]
    fn guard_asks_only_for_font_sources_when_live() {
        let ufo_payload = json!({"toolCall": {"args": {"Path": "/fonts/My.ufo/glyphs/A_.glif"}}});
        assert_eq!(
            guard_live_ufo_response(&ufo_payload, true)["decision"],
            "ask"
        );
        assert_eq!(
            guard_live_ufo_response(&ufo_payload, false)["decision"],
            "allow"
        );
        let rs_payload = json!({"toolCall": {"args": {"Path": "/repo/src/main.rs"}}});
        assert_eq!(
            guard_live_ufo_response(&rs_payload, true)["decision"],
            "allow"
        );
    }
}
