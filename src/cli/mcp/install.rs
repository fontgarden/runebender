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

/// Detected MCP client configuration state for this Runebender binary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InstalledAiClients {
    /// Friendly names of local AI clients that currently have a `runebender` MCP entry.
    pub(crate) configured_clients: Vec<&'static str>,
    /// True when both the Antigravity plugin and Antigravity Desktop MCP configs point to this binary.
    pub(crate) antigravity_plugin_current: bool,
    /// True when any existing `runebender` MCP entry points to a different binary path.
    pub(crate) has_stale_binary_path: bool,
}

fn command_matches_exe(configured: &str, current_exe: &Path) -> bool {
    let configured_path = Path::new(configured);
    if configured_path == current_exe {
        return true;
    }
    match (
        std::fs::canonicalize(configured_path),
        std::fs::canonicalize(current_exe),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn json_runebender_command(path: &Path) -> Option<String> {
    let (bytes, _) = guarded_file::read_regular(path, 8 << 20).ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    root.get("mcpServers")?
        .get("runebender")?
        .get("command")?
        .as_str()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
}

fn toml_runebender_command(path: &Path) -> Option<String> {
    let (bytes, _) = guarded_file::read_regular(path, 8 << 20).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let document = text.parse::<toml_edit::Document>().ok()?;
    document
        .get("mcp_servers")?
        .as_table_like()?
        .get("runebender")?
        .as_table_like()?
        .get("command")?
        .as_str()
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
}

fn extract_extra_mcp_args(args: &[String]) -> Vec<String> {
    let Some((first, rest)) = args.split_first() else {
        return Vec::new();
    };
    if first != "mcp" {
        return Vec::new();
    }
    rest.iter()
        .filter(|arg| arg.as_str() != "--live")
        .cloned()
        .collect()
}

fn json_runebender_extra_args(path: &Path) -> Vec<String> {
    let Ok((bytes, _)) = guarded_file::read_regular(path, 8 << 20) else {
        return Vec::new();
    };
    let Ok(root) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    let Some(array) = root
        .get("mcpServers")
        .and_then(|servers| servers.get("runebender"))
        .and_then(|server| server.get("args"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let args: Vec<String> = array
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    extract_extra_mcp_args(&args)
}

fn toml_runebender_extra_args(path: &Path) -> Vec<String> {
    let Ok((bytes, _)) = guarded_file::read_regular(path, 8 << 20) else {
        return Vec::new();
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    let Ok(document) = text.parse::<toml_edit::Document>() else {
        return Vec::new();
    };
    let Some(array) = document
        .get("mcp_servers")
        .and_then(toml_edit::Item::as_table_like)
        .and_then(|servers| servers.get("runebender"))
        .and_then(toml_edit::Item::as_table_like)
        .and_then(|server| server.get("args"))
        .and_then(toml_edit::Item::as_array)
    else {
        return Vec::new();
    };
    let args: Vec<String> = array
        .iter()
        .filter_map(toml_edit::Value::as_str)
        .map(str::to_owned)
        .collect();
    extract_extra_mcp_args(&args)
}

fn client_runebender_extra_args(client: McpClient, home: &Path) -> Vec<String> {
    let path = client.config_path(home);
    match client {
        McpClient::Codex => toml_runebender_extra_args(&path),
        _ => json_runebender_extra_args(&path),
    }
}

fn shell_quote_binary_command(binary: &Path, subcommand: &str) -> String {
    let bin = binary.to_string_lossy();
    #[cfg(windows)]
    {
        let escaped = bin.replace('"', "\\\"");
        format!("\"{escaped}\" {subcommand}")
    }
    #[cfg(not(windows))]
    {
        let escaped = bin.replace('\'', "'\\''");
        format!("'{escaped}' {subcommand}")
    }
}

fn client_runebender_command(client: McpClient, home: &Path) -> Option<String> {
    let path = client.config_path(home);
    match client {
        McpClient::Codex => toml_runebender_command(&path),
        _ => json_runebender_command(&path),
    }
}

fn antigravity_plugin_mcp_path(home: &Path) -> PathBuf {
    home.join(".gemini/config/plugins/runebender/mcp_config.json")
}

/// Inspect existing MCP client configs under `home` without writing anything.
pub(crate) fn detect_installed_ai_clients(home: &Path, current_exe: &Path) -> InstalledAiClients {
    let plugin_cmd = json_runebender_command(&antigravity_plugin_mcp_path(home));
    let ag_desktop_cmd = client_runebender_command(McpClient::AntigravityDesktop, home);
    let ag_shared_cmd = client_runebender_command(McpClient::Antigravity, home);
    let gemini_cmd = client_runebender_command(McpClient::GeminiCli, home);
    let claude_code_cmd = client_runebender_command(McpClient::ClaudeCode, home);
    let claude_desktop_cmd = client_runebender_command(McpClient::ClaudeDesktop, home);
    let cursor_cmd = client_runebender_command(McpClient::Cursor, home);
    let codex_cmd = client_runebender_command(McpClient::Codex, home);

    let mut configured_clients = Vec::new();
    if plugin_cmd.is_some() || ag_desktop_cmd.is_some() || ag_shared_cmd.is_some() {
        configured_clients.push("Google Antigravity");
    }
    if gemini_cmd.is_some() {
        configured_clients.push("Gemini CLI");
    }
    if claude_code_cmd.is_some() || claude_desktop_cmd.is_some() {
        configured_clients.push("Claude");
    }
    if cursor_cmd.is_some() {
        configured_clients.push("Cursor");
    }
    if codex_cmd.is_some() {
        configured_clients.push("Codex");
    }

    let antigravity_plugin_current = plugin_cmd
        .as_deref()
        .is_some_and(|cmd| command_matches_exe(cmd, current_exe))
        && ag_desktop_cmd
            .as_deref()
            .is_some_and(|cmd| command_matches_exe(cmd, current_exe));

    let has_stale_binary_path = [
        plugin_cmd.as_deref(),
        ag_desktop_cmd.as_deref(),
        ag_shared_cmd.as_deref(),
        gemini_cmd.as_deref(),
        claude_code_cmd.as_deref(),
        claude_desktop_cmd.as_deref(),
        cursor_cmd.as_deref(),
        codex_cmd.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|cmd| !command_matches_exe(cmd, current_exe));

    InstalledAiClients {
        configured_clients,
        antigravity_plugin_current,
        has_stale_binary_path,
    }
}

/// Install live MCP configs, bundled skills, and the Antigravity plugin for all supported clients.
pub(crate) fn install_all_for_desktop(
    home: &Path,
    binary: &Path,
) -> Result<InstalledAiClients, String> {
    install(&[], false, home, binary, &[])?;
    sync_skills(&[], home, false, true)?;
    sync_antigravity_plugin(&[], home, binary, &[], false, true)?;
    Ok(detect_installed_ai_clients(home, binary))
}

/// Refresh only stale already-configured Runebender MCP entries and skills after an app bundle move.
pub(crate) fn refresh_existing_for_desktop(
    home: &Path,
    binary: &Path,
) -> Result<InstalledAiClients, String> {
    let stale_clients: Vec<McpClient> = McpClient::ALL
        .into_iter()
        .filter(|&client| {
            client_runebender_command(client, home)
                .as_deref()
                .is_some_and(|cmd| !command_matches_exe(cmd, binary))
        })
        .collect();
    let plugin_mcp_path = antigravity_plugin_mcp_path(home);
    let plugin_stale = json_runebender_command(&plugin_mcp_path)
        .as_deref()
        .is_some_and(|cmd| !command_matches_exe(cmd, binary));
    for &client in &stale_clients {
        let extra = client_runebender_extra_args(client, home);
        install(&[client], false, home, binary, &extra)?;
    }
    if !stale_clients.is_empty() {
        sync_skills(&stale_clients, home, false, false)?;
    }
    if plugin_stale
        || stale_clients.iter().any(|client| {
            matches!(
                client,
                McpClient::Antigravity | McpClient::AntigravityDesktop
            )
        })
    {
        let plugin_extra = json_runebender_extra_args(&plugin_mcp_path);
        sync_antigravity_plugin(
            &[McpClient::Antigravity],
            home,
            binary,
            &plugin_extra,
            false,
            false,
        )?;
    }
    Ok(detect_installed_ai_clients(home, binary))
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
            for component in root.split('/') {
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
            parent.push(name.as_str());
            match std::fs::symlink_metadata(&parent) {
                Ok(metadata) if metadata.is_dir() => (),
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    reports.push((parent, "kept symlink"));
                    continue;
                }
                Ok(_) => return Err(format!("expected a directory at {}", parent.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if !dry_run {
                        std::fs::create_dir(&parent)
                            .map_err(|e| format!("{}: {e}", parent.display()))?;
                    }
                }
                Err(error) => return Err(format!("{}: {error}", parent.display())),
            }
            let path = parent.join("SKILL.md");
            let before = match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() => Some(
                    guarded_file::read_regular(&path, 8 << 20)
                        .map_err(|e| format!("{}: {e:?}", path.display()))?
                        .0,
                ),
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    reports.push((path, "kept symlink"));
                    continue;
                }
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

    let hooks_json = serde_json::to_string_pretty(&json!({
        "runebender-session-context": {
            "SessionStart": [
                {
                    "type": "command",
                    "command": shell_quote_binary_command(binary, "hook session-context"),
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
                            "command": shell_quote_binary_command(binary, "hook guard-live-ufo"),
                            "timeout": 5
                        }
                    ]
                }
            ]
        }
    }))
    .map_err(|e| format!("serialize hooks.json: {e}"))?
        + "\n";

    // Tuple: (relative path under plugin_root, bytes, always_update_manifest).
    // Binary-bearing generated manifests update whenever the binary path changes;
    // user-editable docs and skills preserve customizations unless `force` is true.
    let mut files: Vec<(PathBuf, Vec<u8>, bool)> = vec![
        (
            PathBuf::from("plugin.json"),
            include_str!("../../../plugins/antigravity/plugin.json")
                .as_bytes()
                .to_vec(),
            false,
        ),
        (
            PathBuf::from("mcp_config.json"),
            mcp_config.into_bytes(),
            true,
        ),
        (PathBuf::from("hooks.json"), hooks_json.into_bytes(), true),
        (
            PathBuf::from("rules/AGENTS.md"),
            include_str!("../../../plugins/antigravity/rules/AGENTS.md")
                .as_bytes()
                .to_vec(),
            false,
        ),
        (
            PathBuf::from("sidecars/runebender-editor/sidecar.json"),
            sidecar_json.into_bytes(),
            true,
        ),
    ];

    for skill in runebender::automation::prompts::prompts() {
        let name = if skill.name == "runebender" {
            skill.name.to_owned()
        } else {
            format!("runebender-{}", skill.name)
        };
        files.push((
            PathBuf::from("skills").join(name).join("SKILL.md"),
            skill.file.as_bytes().to_vec(),
            false,
        ));
    }

    let mut reports = Vec::new();
    for (relative, bytes, always_update_manifest) in files {
        let path = plugin_root.join(&relative);
        let mut cursor = home.to_owned();
        let mut skipped_symlink = false;
        let ancestor_rel = Path::new(".gemini/config/plugins/runebender")
            .join(relative.parent().unwrap_or_else(|| Path::new("")));
        let ancestors: Vec<_> = ancestor_rel.components().collect();
        for (index, component) in ancestors.iter().enumerate() {
            cursor.push(component);
            let is_leaf_skill_dir = relative.starts_with("skills") && index + 1 == ancestors.len();
            match std::fs::symlink_metadata(&cursor) {
                Ok(metadata) if metadata.is_dir() => (),
                Ok(metadata) if metadata.file_type().is_symlink() && is_leaf_skill_dir => {
                    reports.push((cursor.clone(), "kept symlink"));
                    skipped_symlink = true;
                    break;
                }
                Ok(_) => return Err(format!("expected a directory at {}", cursor.display())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if !dry_run {
                        std::fs::create_dir(&cursor)
                            .map_err(|e| format!("create {}: {e}", cursor.display()))?;
                    }
                }
                Err(error) => return Err(format!("{}: {error}", cursor.display())),
            }
        }
        if skipped_symlink {
            continue;
        }
        let parent = path.parent().ok_or("missing plugin parent directory")?;
        let before = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => Some(
                guarded_file::read_regular(&path, 8 << 20)
                    .map_err(|e| format!("{}: {e:?}", path.display()))?
                    .0,
            ),
            Ok(metadata) if metadata.file_type().is_symlink() => {
                reports.push((path, "kept symlink"));
                continue;
            }
            Ok(_) => return Err(format!("expected a regular file at {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let action = if before.as_deref() == Some(bytes.as_slice()) {
            "current"
        } else if before.is_some() && !force && !always_update_manifest {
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

    #[test]
    fn detect_and_refresh_handle_unconfigured_current_and_moved_app_paths() {
        let home = tempfile::tempdir().unwrap();
        let old_bin = Path::new("/Volumes/Runebender/Runebender.app/Contents/MacOS/runebender");
        let new_bin = Path::new("/Applications/Runebender.app/Contents/MacOS/runebender");

        let empty = detect_installed_ai_clients(home.path(), new_bin);
        assert!(empty.configured_clients.is_empty());
        assert!(!empty.antigravity_plugin_current);
        assert!(!empty.has_stale_binary_path);

        // Install only Antigravity at the old DMG path.
        install(
            &[McpClient::AntigravityDesktop],
            false,
            home.path(),
            old_bin,
            &[],
        )
        .unwrap();
        sync_antigravity_plugin(
            &[McpClient::AntigravityDesktop],
            home.path(),
            old_bin,
            &[],
            false,
            true,
        )
        .unwrap();

        let at_old = detect_installed_ai_clients(home.path(), old_bin);
        assert_eq!(at_old.configured_clients, vec!["Google Antigravity"]);
        assert!(at_old.antigravity_plugin_current);
        assert!(!at_old.has_stale_binary_path);

        let moved = detect_installed_ai_clients(home.path(), new_bin);
        assert_eq!(moved.configured_clients, vec!["Google Antigravity"]);
        assert!(!moved.antigravity_plugin_current);
        assert!(moved.has_stale_binary_path);

        // Refreshing existing entries updates Antigravity without creating Cursor or Claude files.
        let refreshed = refresh_existing_for_desktop(home.path(), new_bin).unwrap();
        assert_eq!(refreshed.configured_clients, vec!["Google Antigravity"]);
        assert!(refreshed.antigravity_plugin_current);
        assert!(!refreshed.has_stale_binary_path);
        assert!(!home.path().join(".cursor/mcp.json").exists());
        assert!(!home.path().join(".claude.json").exists());

        // Full desktop connect configures all clients and makes Antigravity current.
        let full = install_all_for_desktop(home.path(), new_bin).unwrap();
        assert!(full.antigravity_plugin_current);
        assert!(!full.has_stale_binary_path);
        assert!(full.configured_clients.contains(&"Google Antigravity"));
        assert!(full.configured_clients.contains(&"Gemini CLI"));
        assert!(full.configured_clients.contains(&"Claude"));
        assert!(full.configured_clients.contains(&"Cursor"));
    }

    #[test]
    fn refresh_preserves_extra_args_custom_skills_and_skips_current_clients() {
        let home = tempfile::tempdir().unwrap();
        let old_bin = Path::new("/Volumes/Runebender 1.0/Runebender.app/Contents/MacOS/runebender");
        let new_bin =
            Path::new("/Applications/Runebender 2.0/Runebender.app/Contents/MacOS/runebender");
        let extra = ["--proof-output-dir", "/tmp/proofs", "--toolset", "core"].map(str::to_owned);

        // Configure Cursor as already current and Antigravity/Codex as stale with custom extra args.
        install(&[McpClient::Cursor], false, home.path(), new_bin, &extra).unwrap();
        let cursor_before =
            std::fs::read_to_string(McpClient::Cursor.config_path(home.path())).unwrap();
        install(
            &[McpClient::AntigravityDesktop, McpClient::Codex],
            false,
            home.path(),
            old_bin,
            &extra,
        )
        .unwrap();
        sync_skills(&[McpClient::AntigravityDesktop], home.path(), false, true).unwrap();
        sync_antigravity_plugin(
            &[McpClient::Antigravity],
            home.path(),
            old_bin,
            &extra,
            false,
            true,
        )
        .unwrap();

        // Customize one installed skill file and one plugin skill file.
        let user_skill = home
            .path()
            .join(".gemini/config/skills/runebender/SKILL.md");
        let plugin_skill = home
            .path()
            .join(".gemini/config/plugins/runebender/skills/runebender/SKILL.md");
        std::fs::write(&user_skill, "# user customized skill").unwrap();
        std::fs::write(&plugin_skill, "# plugin customized skill").unwrap();

        let refreshed = refresh_existing_for_desktop(home.path(), new_bin).unwrap();
        assert!(!refreshed.has_stale_binary_path);
        assert!(refreshed.antigravity_plugin_current);

        // Current Cursor config is untouched.
        assert_eq!(
            std::fs::read_to_string(McpClient::Cursor.config_path(home.path())).unwrap(),
            cursor_before
        );
        // Stale JSON and TOML configs keep user CLI args after updating binary.
        let ag_json: Value = serde_json::from_str(
            &std::fs::read_to_string(McpClient::AntigravityDesktop.config_path(home.path()))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            ag_json["mcpServers"]["runebender"]["command"],
            new_bin.to_string_lossy().as_ref()
        );
        assert_eq!(
            ag_json["mcpServers"]["runebender"]["args"],
            json!([
                "mcp",
                "--live",
                "--proof-output-dir",
                "/tmp/proofs",
                "--toolset",
                "core"
            ])
        );
        let codex_toml: toml::Table = toml::from_str(
            &std::fs::read_to_string(McpClient::Codex.config_path(home.path())).unwrap(),
        )
        .unwrap();
        assert_eq!(
            codex_toml["mcp_servers"]["runebender"]["command"].as_str(),
            Some(new_bin.to_string_lossy().as_ref())
        );
        let codex_args: Vec<&str> = codex_toml["mcp_servers"]["runebender"]["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            codex_args,
            [
                "mcp",
                "--live",
                "--proof-output-dir",
                "/tmp/proofs",
                "--toolset",
                "core"
            ]
        );

        // Customized skills were NOT overwritten on automatic refresh.
        assert_eq!(
            std::fs::read_to_string(&user_skill).unwrap(),
            "# user customized skill"
        );
        assert_eq!(
            std::fs::read_to_string(&plugin_skill).unwrap(),
            "# plugin customized skill"
        );

        // Hooks shell-quote paths containing spaces.
        let hooks: Value = serde_json::from_str(
            &std::fs::read_to_string(
                home.path()
                    .join(".gemini/config/plugins/runebender/hooks.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let cmd = hooks["runebender-session-context"]["SessionStart"][0]["command"]
            .as_str()
            .unwrap();
        assert!(cmd.contains("Runebender 2.0"), "hooks command: {cmd}");
        #[cfg(not(windows))]
        assert_eq!(
            cmd,
            "'/Applications/Runebender 2.0/Runebender.app/Contents/MacOS/runebender' hook session-context"
        );
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_plugin_keeps_leaf_symlinks_and_quotes_special_chars() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target_file = outside.path().join("custom-skill.md");
        std::fs::write(&target_file, "symlinked content").unwrap();

        let skill_dir = home
            .path()
            .join(".gemini/config/plugins/runebender/skills/runebender");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::os::unix::fs::symlink(&target_file, skill_dir.join("SKILL.md")).unwrap();

        let tricky_bin =
            Path::new("/Volumes/O'Reilly $App/Runebender.app/Contents/MacOS/runebender");
        let reports = sync_antigravity_plugin(
            &[McpClient::Antigravity],
            home.path(),
            tricky_bin,
            &[],
            false,
            true,
        )
        .unwrap();
        assert!(
            reports
                .iter()
                .any(|(path, action)| path == &skill_dir.join("SKILL.md")
                    && *action == "kept symlink"),
            "leaf symlink inside plugin should be preserved"
        );
        assert_eq!(
            std::fs::read_to_string(&target_file).unwrap(),
            "symlinked content"
        );

        let hooks: Value = serde_json::from_str(
            &std::fs::read_to_string(
                home.path()
                    .join(".gemini/config/plugins/runebender/hooks.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            hooks["runebender-session-context"]["SessionStart"][0]["command"],
            json!(
                "'/Volumes/O'\\''Reilly $App/Runebender.app/Contents/MacOS/runebender' hook session-context"
            ),
            "hooks must POSIX single-quote special chars"
        );
    }
}
