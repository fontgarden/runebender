// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `runebender mcp --install`: write the live MCP server into the
//! configuration of the agent clients on this machine.
//!
//! Each client reads one file. The entry names this binary by absolute
//! path, so a stale `runebender` on PATH can never answer for the
//! editor the person installed. Other servers and top-level settings
//! are kept. Antigravity also retains its per-server tool settings.

use runebender::workflows::guarded_file;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A client that reads an MCP server list from a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum McpClient {
    /// `~/.claude.json`, the user scope of Claude Code.
    ClaudeCode,
    /// `~/.codex/config.toml`.
    Codex,
    /// Claude Desktop's `claude_desktop_config.json`.
    ClaudeDesktop,
    /// `~/.cursor/mcp.json`.
    Cursor,
    /// The shared user MCP configuration for Google Antigravity and its CLI.
    Antigravity,
    /// The Gemini CLI user settings.
    GeminiCli,
    /// The app-specific Antigravity Desktop settings.
    AntigravityDesktop,
}

impl McpClient {
    const ALL: [Self; 7] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::ClaudeDesktop,
        Self::Cursor,
        Self::Antigravity,
        Self::GeminiCli,
        Self::AntigravityDesktop,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::GeminiCli => "gemini-cli",
            Self::AntigravityDesktop => "antigravity-desktop",
        }
    }

    /// The configuration file, under the given home directory.
    fn config_path(self, home: &Path) -> PathBuf {
        match self {
            Self::ClaudeCode => home.join(".claude.json"),
            Self::Codex => home.join(".codex").join("config.toml"),
            Self::ClaudeDesktop => claude_desktop_config(home),
            Self::Cursor => home.join(".cursor").join("mcp.json"),
            Self::Antigravity => home.join(".gemini/config/mcp_config.json"),
            Self::GeminiCli => home.join(".gemini/settings.json"),
            Self::AntigravityDesktop => home.join(".gemini/antigravity/mcp_config.json"),
        }
    }
}

fn claude_desktop_config(home: &Path) -> PathBuf {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library")
            .join("Application Support")
            .join("Claude")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
            .join("Claude")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("Claude")
    };
    dir.join("claude_desktop_config.json")
}

/// The server entry every client gets: this binary, by absolute path,
/// in live mode.
fn server_entry(binary: &Path, extra: &[String]) -> Value {
    let mut args = vec!["mcp", "--live"];
    args.extend(extra.iter().map(String::as_str));
    json!({"command": binary.to_string_lossy(), "args": args})
}

/// The outcome for one client, also serialized by the CLI.
#[derive(Debug, serde::Serialize)]
pub(crate) struct InstallReport {
    pub(crate) client: &'static str,
    pub(crate) path: String,
    pub(crate) existed: bool,
    pub(crate) changed: bool,
    pub(crate) written: bool,
}

/// Writes the entry into each client's file. Returns one report per
/// client, in order, and the first error.
pub(crate) fn install(
    clients: &[McpClient],
    dry_run: bool,
    home: &Path,
    binary: &Path,
    extra: &[String],
) -> Result<Vec<InstallReport>, String> {
    let clients = if clients.is_empty() {
        &McpClient::ALL[..]
    } else {
        clients
    };
    let entry = server_entry(binary, extra);
    let mut reports = Vec::new();
    for client in clients {
        let path = client.config_path(home);
        let before_bytes = match guarded_file::read_regular(&path, usize::MAX) {
            Ok((bytes, _)) => Some(bytes),
            Err(guarded_file::GuardedFileError::NotFound) => None,
            Err(error) => return Err(format!("read {}: {error:?}", path.display())),
        };
        let existed = before_bytes.is_some();
        let before = std::str::from_utf8(before_bytes.as_deref().unwrap_or_default())
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let after = match client {
            McpClient::Codex => with_toml_entry(before, binary, extra),
            _ => with_json_entry(*client, before, &entry),
        }
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let changed = after != before;
        if changed && !dry_run {
            let parent = path.parent().ok_or("missing config directory")?;
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
            let expected = before_bytes.as_deref().map(guarded_file::revision);
            guarded_file::write_guarded(
                parent,
                &path,
                after.as_bytes(),
                expected.as_deref(),
                usize::MAX,
                ".runebender-mcp",
                guarded_file::FileMode::Secret,
            )
            .map_err(|error| format!("write {}: {error:?}", path.display()))?;
        }
        reports.push(InstallReport {
            client: client.name(),
            path: path.to_string_lossy().into_owned(),
            existed,
            changed,
            written: changed && !dry_run,
        });
    }
    Ok(reports)
}

/// Install the same bundled documents the live host serves as prompts.
pub(crate) fn sync_skills(
    clients: &[McpClient],
    home: &Path,
    dry_run: bool,
    force: bool,
) -> Result<Vec<(PathBuf, &'static str)>, String> {
    let clients = if clients.is_empty() {
        &McpClient::ALL
    } else {
        clients
    };
    let roots: std::collections::BTreeSet<_> = clients
        .iter()
        .filter_map(|client| match client {
            McpClient::GeminiCli => Some(".gemini/skills"),
            McpClient::Antigravity | McpClient::AntigravityDesktop => Some(".gemini/config/skills"),
            McpClient::Codex => Some(".agents/skills"),
            McpClient::ClaudeCode => Some(".claude/skills"),
            McpClient::Cursor => Some(".cursor/skills"),
            McpClient::ClaudeDesktop => None,
        })
        .collect();
    let mut reports = Vec::new();
    for root in roots {
        for skill in runebender::automation::prompts::prompts() {
            let name = if skill.name == "runebender" {
                skill.name.to_owned()
            } else {
                format!("runebender-{}", skill.name)
            };
            let mut parent = home.to_owned();
            for component in root.split('/').chain([name.as_str()]) {
                parent.push(component);
                match std::fs::symlink_metadata(&parent) {
                    Ok(metadata) if metadata.is_dir() => (),
                    Ok(_) => return Err(format!("expected a directory at {}", parent.display())),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        if !dry_run {
                            std::fs::create_dir(&parent)
                                .map_err(|e| format!("{}: {e}", parent.display()))?;
                        }
                    }
                    Err(error) => return Err(format!("{}: {error}", parent.display())),
                }
            }
            let path = parent.join("SKILL.md");
            let before = match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() => Some(
                    guarded_file::read_regular(&path, 8 << 20)
                        .map_err(|e| format!("{}: {e:?}", path.display()))?
                        .0,
                ),
                Ok(_) => return Err(format!("expected a regular file at {}", path.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(format!("{}: {error}", path.display())),
            };
            let bytes = skill.file.as_bytes();
            let action = if before.as_deref() == Some(bytes) {
                "current"
            } else if before.is_some() && !force {
                "kept customized"
            } else if dry_run {
                "would install"
            } else {
                let revision = before.as_deref().map(guarded_file::revision);
                guarded_file::write_guarded(
                    &parent,
                    &path,
                    bytes,
                    revision.as_deref(),
                    8 << 20,
                    ".runebender-skill",
                    guarded_file::FileMode::Normal,
                )
                .map_err(|e| format!("{}: {e:?}", path.display()))?;
                "installed"
            };
            reports.push((path, action));
        }
    }
    Ok(reports)
}

/// Install the complete Runebender Antigravity plugin bundle (`~/.gemini/config/plugins/runebender/`).
///
/// Includes `plugin.json`, `mcp_config.json`, `hooks.json`, hook scripts, `rules/AGENTS.md`,
/// bundled skills, and the `runebender-editor` sidecar manifest pointing to this binary.
pub(crate) fn sync_antigravity_plugin(
    clients: &[McpClient],
    home: &Path,
    binary: &Path,
    extra: &[String],
    dry_run: bool,
    force: bool,
) -> Result<Vec<(PathBuf, &'static str)>, String> {
    let targets_antigravity = clients.is_empty()
        || clients
            .iter()
            .any(|c| matches!(c, McpClient::Antigravity | McpClient::AntigravityDesktop));
    if !targets_antigravity {
        return Ok(Vec::new());
    }

    let plugin_root = home.join(".gemini/config/plugins/runebender");
    let mcp_config = serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "runebender": server_entry(binary, extra),
        }
    }))
    .map_err(|e| format!("serialize plugin mcp_config.json: {e}"))?
        + "\n";
    let sidecar_json = serde_json::to_string_pretty(&json!({
        "command": binary.to_string_lossy(),
        "args": ["sidecar", "--serve"],
        "restart_policy": "on-failure",
        "has_web_ui": true,
        "ui_entrypoint": "SIDECAR_UI_ENTRYPOINT_AUX_PANE",
        "display_name": "Runebender Editor",
    }))
    .map_err(|e| format!("serialize sidecar.json: {e}"))?
        + "\n";

    let bin = binary.to_string_lossy();
    let hooks_json = serde_json::to_string_pretty(&json!({
        "runebender-session-context": {
            "SessionStart": [
                {
                    "type": "command",
                    "command": format!("\"{bin}\" hook session-context"),
                    "timeout": 5
                }
            ]
        },
        "runebender-live-ufo-guard": {
            "PreToolUse": [
                {
                    "matcher": "write_file|edit_file",
                    "hooks": [
                        {
                            "type": "command",
                            "command": format!("\"{bin}\" hook guard-live-ufo"),
                            "timeout": 5
                        }
                    ]
                }
            ]
        }
    }))
    .map_err(|e| format!("serialize hooks.json: {e}"))?
        + "\n";

    let mut files: Vec<(PathBuf, Vec<u8>)> = vec![
        (
            plugin_root.join("plugin.json"),
            include_str!("../../../plugins/antigravity/plugin.json")
                .as_bytes()
                .to_vec(),
        ),
        (
            plugin_root.join("mcp_config.json"),
            mcp_config.into_bytes(),
        ),
        (
            plugin_root.join("hooks.json"),
            hooks_json.into_bytes(),
        ),
        (
            plugin_root.join("rules/AGENTS.md"),
            include_str!("../../../plugins/antigravity/rules/AGENTS.md")
                .as_bytes()
                .to_vec(),
        ),
        (
            plugin_root.join("sidecars/runebender-editor/sidecar.json"),
            sidecar_json.into_bytes(),
        ),
    ];

    for skill in runebender::automation::prompts::prompts() {
        let name = if skill.name == "runebender" {
            skill.name.to_owned()
        } else {
            format!("runebender-{}", skill.name)
        };
        files.push((
            plugin_root.join("skills").join(name).join("SKILL.md"),
            skill.file.as_bytes().to_vec(),
        ));
    }

    let mut reports = Vec::new();
    for (path, bytes) in files {
        let parent = path.parent().ok_or("missing plugin parent directory")?;
        if !dry_run {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let before = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => Some(
                guarded_file::read_regular(&path, 8 << 20)
                    .map_err(|e| format!("{}: {e:?}", path.display()))?
                    .0,
            ),
            Ok(_) => return Err(format!("expected a regular file at {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let action = if before.as_deref() == Some(bytes.as_slice()) {
            "current"
        } else if before.is_some() && !force {
            "kept customized"
        } else if dry_run {
            "would install"
        } else {
            let revision = before.as_deref().map(guarded_file::revision);
            guarded_file::write_guarded(
                parent,
                &path,
                &bytes,
                revision.as_deref(),
                8 << 20,
                ".runebender-plugin",
                guarded_file::FileMode::Normal,
            )
            .map_err(|e| format!("{}: {e:?}", path.display()))?;
            "installed"
        };
        reports.push((path, action));
    }
    Ok(reports)
}

/// The file with `mcpServers.runebender` set, every other key kept.
fn with_json_entry(client: McpClient, before: &str, entry: &Value) -> Result<String, String> {
    let mut root = if before.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str::<Value>(before).map_err(|error| format!("not JSON: {error}"))?
    };
    let Some(object) = root.as_object_mut() else {
        return Err("top level is not an object".into());
    };
    let servers = object.entry("mcpServers").or_insert_with(|| json!({}));
    if !servers.is_object() {
        if matches!(
            client,
            McpClient::Antigravity | McpClient::AntigravityDesktop | McpClient::GeminiCli
        ) {
            return Err("mcpServers must be an object".into());
        }
        *servers = json!({});
    }
    let server = &mut servers["runebender"];
    if matches!(
        client,
        McpClient::Antigravity | McpClient::AntigravityDesktop | McpClient::GeminiCli
    ) && let Some(options) = server.as_object_mut()
    {
        // Retain settings such as disabled and enabledTools when updating the command.
        // Remove remote transport settings when switching an existing entry to stdio.
        for key in [
            "serverUrl",
            "url",
            "httpUrl",
            "headers",
            "authProviderType",
            "oauth",
        ] {
            options.remove(key);
        }
        options.insert("command".into(), entry["command"].clone());
        options.insert("args".into(), entry["args"].clone());
    } else {
        *server = entry.clone();
    }
    let mut text = serde_json::to_string_pretty(&root).map_err(|error| error.to_string())?;
    text.push('\n');
    Ok(text)
}

/// The file with a `[mcp_servers.runebender]` table set. The text is
/// edited, not reserialized, so comments and ordering survive.
fn with_toml_entry(before: &str, binary: &Path, extra: &[String]) -> Result<String, String> {
    use toml_edit::{Array, Document, Item, Table, value};
    let mut document = before
        .parse::<Document>()
        .map_err(|error| error.to_string())?;
    let servers = document
        .entry("mcp_servers")
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
        .ok_or("mcp_servers must be a table")?;
    let server = servers
        .entry("runebender")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or("mcp_servers.runebender must be a table")?;
    for key in [
        "url",
        "http_headers",
        "env_http_headers",
        "bearer_token_env_var",
    ] {
        server.remove(key);
    }
    server.insert("command", value(binary.to_string_lossy().as_ref()));
    let args: Array = ["mcp", "--live"]
        .into_iter()
        .chain(extra.iter().map(String::as_str))
        .collect();
    server.insert("args", value(args));
    Ok(document.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_skills_preview_preserve_and_replace_customizations() {
        let home = tempfile::tempdir().unwrap();
        let sync =
            |dry_run, force| sync_skills(&[McpClient::GeminiCli], home.path(), dry_run, force);
        let preview = sync(true, false).unwrap();
        let file = &preview[0].0;
        assert!(!file.exists());
        let installed = sync(false, false).unwrap();
        assert_eq!(preview.len(), installed.len());
        let original = std::fs::read(file).unwrap();
        std::fs::write(file, "custom").unwrap();
        sync(false, false).unwrap();
        assert_eq!(std::fs::read(file).unwrap(), b"custom");
        sync(false, true).unwrap();
        assert_eq!(std::fs::read(file).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn bundled_skills_reject_redirected_parent() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), home.path().join(".gemini")).unwrap();
        assert!(sync_skills(&[McpClient::GeminiCli], home.path(), false, true).is_err());
        assert_eq!(outside.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn json_entry_keeps_other_keys_and_servers() {
        let before = r#"{"theme":"dark","mcpServers":{"other":{"command":"x"}}}"#;
        let entry = server_entry(Path::new("/opt/rb"), &[]);
        let after = with_json_entry(McpClient::Cursor, before, &entry).unwrap();
        let value: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["mcpServers"]["other"]["command"], "x");
        assert_eq!(value["mcpServers"]["runebender"]["command"], "/opt/rb");
        assert_eq!(value["mcpServers"]["runebender"]["args"][1], "--live");
        assert!(with_json_entry(McpClient::Cursor, "[]", &entry).is_err());
        assert!(with_json_entry(McpClient::Cursor, "not json", &entry).is_err());
        assert_eq!(
            with_json_entry(
                McpClient::Antigravity,
                r#"{"mcpServers":["existing"]}"#,
                &entry
            )
            .unwrap_err(),
            "mcpServers must be an object"
        );
    }

    #[test]
    fn google_clients_preserve_settings_and_accept_export_arguments() {
        let args = ["--proof-output-dir", "/tmp/proofs", "--toolset", "core"].map(str::to_owned);
        let entry = server_entry(Path::new("/opt/rb"), &args);
        let before = r#"{"theme":"dark","mcpServers":{"runebender":{"disabled":true},"other":{"command":"other"}}}"#;
        for (client, path) in [
            (McpClient::GeminiCli, ".gemini/settings.json"),
            (
                McpClient::AntigravityDesktop,
                ".gemini/antigravity/mcp_config.json",
            ),
        ] {
            assert_eq!(
                client.config_path(Path::new("/home/user")),
                Path::new("/home/user").join(path)
            );
            let output: Value =
                serde_json::from_str(&with_json_entry(client, before, &entry).unwrap()).unwrap();
            assert_eq!(output["theme"], "dark");
            assert_eq!(output["mcpServers"]["other"]["command"], "other");
            assert_eq!(output["mcpServers"]["runebender"]["disabled"], true);
            assert_eq!(
                output["mcpServers"]["runebender"]["args"],
                json!([
                    "mcp",
                    "--live",
                    "--proof-output-dir",
                    "/tmp/proofs",
                    "--toolset",
                    "core"
                ])
            );
        }
    }

    #[test]
    fn antigravity_keeps_user_tool_settings_when_replacing_the_transport() {
        let before = json!({"mcpServers": {
            "runebender": {
                "serverUrl": "https://example.com/mcp",
                "headers": {"X-Example": "old"},
                "disabled": true,
                "enabledTools": ["read_glyph"]
            },
            "other": {"command": "tool"}
        }});
        let entry = server_entry(Path::new("/opt/rb"), &[]);
        let after = with_json_entry(McpClient::Antigravity, &before.to_string(), &entry).unwrap();
        let value: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(
            value["mcpServers"]["runebender"],
            json!({
                "command": "/opt/rb", "args": ["mcp", "--live"],
                "disabled": true, "enabledTools": ["read_glyph"]
            })
        );
        assert_eq!(value["mcpServers"]["other"], before["mcpServers"]["other"]);
        assert_eq!(
            with_json_entry(McpClient::Antigravity, &after, &entry).unwrap(),
            after
        );
    }

    #[test]
    fn toml_entry_replaces_its_table_and_keeps_comments() {
        let before = "# mine\nmodel = \"o3\"\n\n[mcp_servers.runebender]\ncommand = \"old\"\nargs = [\"mcp\"]\n\n[mcp_servers.other]\ncommand = \"y\"\n";
        let after = with_toml_entry(before, Path::new("/opt/rb"), &[]).unwrap();
        assert!(after.starts_with("# mine\nmodel = \"o3\"\n"));
        assert!(after.contains(
            "[mcp_servers.runebender]\ncommand = \"/opt/rb\"\nargs = [\"mcp\", \"--live\"]\n"
        ));
        assert!(!after.contains("\"old\""));
        assert!(after.contains("[mcp_servers.other]\ncommand = \"y\"\n"));
        assert_eq!(after.matches("[mcp_servers.runebender]").count(), 1);
        let parsed: toml::Table = toml::from_str(&after).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["runebender"]["args"][1].as_str(),
            Some("--live")
        );
        let fresh = with_toml_entry("", Path::new("/opt/rb"), &[]).unwrap();
        assert!(fresh.starts_with("[mcp_servers.runebender]\n"));
        let nested = with_toml_entry(
            "[mcp_servers.runebender.env]\nSPECIAL = 'keep'\n",
            Path::new("/opt/rb"),
            &[],
        )
        .unwrap();
        let parsed: toml::Table = toml::from_str(&nested).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["runebender"]["env"]["SPECIAL"].as_str(),
            Some("keep")
        );
        assert!(with_toml_entry("incomplete = ", Path::new("/opt/rb"), &[]).is_err());
    }

    #[test]
    fn install_is_idempotent_and_dry_run_writes_nothing() {
        let home = std::env::temp_dir().join(format!("rb-mcp-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let binary = Path::new("/opt/rb");
        let dry = install(&[McpClient::Cursor], true, &home, binary, &[]).unwrap();
        assert!(dry[0].changed);
        assert!(!dry[0].written);
        assert!(!home.join(".cursor").exists());
        let first = install(&[], false, &home, binary, &[]).unwrap();
        assert_eq!(first.len(), 7);
        assert!(first.iter().all(|report| report.written));
        let second = install(&[], false, &home, binary, &[]).unwrap();
        assert!(second.iter().all(|report| !report.changed));
        let codex = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        assert!(codex.contains("command = \"/opt/rb\""));
        let _ = std::fs::remove_dir_all(&home);
    }
}
