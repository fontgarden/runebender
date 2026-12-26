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
    /// Emit a `PreToolUse` decision guarding `.ufo`/`.glif`/`.designspace`/`.lilufo` disk writes when a live session is open.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FontSourceGuard {
    None,
    UfoOrDesignspace,
    Lilufo,
}

fn is_allowed_lilufo_subpath(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() || parts.contains(&"..") {
        return false;
    }
    matches!(
        parts.as_slice(),
        [".cache", ..] | ["proposals", ..] | ["styles", _, "proposals", ..]
    )
}

fn classify_font_source_path(path: &str) -> FontSourceGuard {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    if normalized.ends_with(".lilufo.json")
        || normalized.ends_with(".lilufo.jsonl")
        || normalized.ends_with(".lilufo")
    {
        return FontSourceGuard::Lilufo;
    }
    if let Some(idx) = normalized.rfind(".lilufo/") {
        let rel = &normalized[idx + ".lilufo/".len()..];
        return if is_allowed_lilufo_subpath(rel) {
            FontSourceGuard::None
        } else {
            FontSourceGuard::Lilufo
        };
    }
    if normalized.contains(".ufo/")
        || normalized.ends_with(".ufo")
        || normalized.ends_with(".glif")
        || normalized.ends_with(".designspace")
    {
        FontSourceGuard::UfoOrDesignspace
    } else {
        FontSourceGuard::None
    }
}

fn guard_live_ufo_response(payload: &Value, has_live_session: bool) -> Value {
    let path = payload
        .pointer("/toolCall/args/Path")
        .or_else(|| payload.pointer("/toolCall/args/path"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if !has_live_session {
        return json!({"decision": "allow"});
    }
    match classify_font_source_path(path) {
        FontSourceGuard::None => json!({"decision": "allow"}),
        FontSourceGuard::UfoOrDesignspace => json!({
            "decision": "ask",
            "reason": format!(
                "A live Runebender editor session is open. Writing directly to `{path}` on disk \
                 can conflict with unsaved editor edits; prefer live MCP proposals (`propose_edits` \
                 or `trace_image_proposal`) unless you intentionally want a disk edit."
            )
        }),
        FontSourceGuard::Lilufo => json!({
            "decision": "ask",
            "reason": format!(
                "A live Runebender editor session is open. Writing directly to `{path}` on disk \
                 can overwrite unsaved live editor changes; stage proposals into `proposals/` or \
                 use live MCP tools (`propose_edits` or `trace_image_proposal`) unless you \
                 intentionally want a direct disk edit."
            )
        }),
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

    #[test]
    fn guard_allows_lilufo_proposals_and_cache_and_asks_for_other_lilufo_sources() {
        let proposal_payload = json!({"toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo/proposals/A--draft.json"}}});
        assert_eq!(
            guard_live_ufo_response(&proposal_payload, true)["decision"],
            "allow",
            "staging proposals inside .lilufo/proposals/ should be allowed when live"
        );

        let multi_style_proposal = json!({
            "toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo/styles/upright/proposals/A--draft.json"}}
        });
        assert_eq!(
            guard_live_ufo_response(&multi_style_proposal, true)["decision"],
            "allow",
            "staging proposals inside multi-style .lilufo/styles/<style>/proposals/ should be allowed"
        );

        let cache_payload =
            json!({"toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo/.cache/preview.ttf"}}});
        assert_eq!(
            guard_live_ufo_response(&cache_payload, true)["decision"],
            "allow",
            "writes inside .lilufo/.cache/ should be allowed"
        );

        let glyph_payload = json!({"toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo/glyphs/latn-ascii.json"}}});
        let glyph_reply = guard_live_ufo_response(&glyph_payload, true);
        assert_eq!(
            glyph_reply["decision"], "ask",
            "direct writes to .lilufo glyph shards should ask when live"
        );
        assert!(
            glyph_reply["reason"]
                .as_str()
                .unwrap_or("")
                .contains("proposals/"),
            "reason should mention staging into proposals/"
        );
        assert_eq!(
            guard_live_ufo_response(&glyph_payload, false)["decision"],
            "allow",
            "direct writes to .lilufo glyph shards should be allowed without a live session"
        );

        let single_json = json!({"toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo.json"}}});
        assert_eq!(
            guard_live_ufo_response(&single_json, true)["decision"],
            "ask",
            "direct writes to .lilufo.json should ask when live"
        );

        let single_jsonl =
            json!({"toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo.jsonl"}}});
        assert_eq!(
            guard_live_ufo_response(&single_jsonl, true)["decision"],
            "ask",
            "direct writes to .lilufo.jsonl should ask when live"
        );

        let traversal = json!({
            "toolCall": {"args": {"Path": "/fonts/Toteninsel.lilufo/proposals/../glyphs/latn-ascii.json"}}
        });
        assert_eq!(
            guard_live_ufo_response(&traversal, true)["decision"],
            "ask",
            "path traversal out of proposals/ must still ask"
        );
    }
}
