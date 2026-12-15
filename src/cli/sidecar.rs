// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Local loopback sidecar server for embedding the Runebender WASM editor inside Antigravity.
//!
//! Serves the built `web/` assets over `127.0.0.1` with a per-session bearer/query token,
//! exposes the workspace font bundle so the embedded editor opens without a file picker,
//! and tracks live editor state snapshots for Antigravity chat awareness.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::output::{CliError, CommandOutput, CommandResult};

const MAX_REQUEST_HEAD_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_WORKSPACE_FILES: usize = 4_096;
const MAX_WORKSPACE_BYTES: usize = 32 * 1024 * 1024;

/// Arguments of `sidecar`.
#[derive(clap::Args)]
pub(in crate::cli) struct SidecarArgs {
    /// Run the persistent loopback HTTP server for Antigravity's sidecar pane.
    #[arg(long)]
    serve: bool,
    /// Loopback port to bind (`0` selects an ephemeral port; also reads `PORT`).
    #[arg(long)]
    port: Option<u16>,
    /// Directory containing the built Runebender browser editor (`index.html`, `app.js`, `pkg/`).
    #[arg(long)]
    web_dir: Option<PathBuf>,
    /// Workspace root directory to scan for a `.designspace` or `.ufo` font.
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// Explicit `.designspace` or `.ufo` path to expose to the embedded editor.
    #[arg(long)]
    font: Option<PathBuf>,
}

struct SidecarState {
    token: String,
    web_dir: Option<PathBuf>,
    workspace: PathBuf,
    font_path: Option<PathBuf>,
    editor_state: Mutex<Value>,
}

pub(in crate::cli) fn sidecar_command(args: &SidecarArgs) -> CommandResult {
    let workspace = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let web_dir = locate_web_dir(args.web_dir.as_deref(), &workspace);
    let font_path = args
        .font
        .clone()
        .or_else(|| discover_workspace_font(&workspace));

    if !args.serve {
        let built = web_dir
            .as_ref()
            .is_some_and(|dir| dir.join("pkg/runebender_browser.js").is_file());
        let data = json!({
            "ok": true,
            "workspace": workspace,
            "web_dir": web_dir,
            "web_built": built,
            "font": font_path,
        });
        let text = format!(
            "Runebender sidecar status:\n  workspace: {}\n  web_dir: {}\n  web_built: {}\n  font: {}\nRun `runebender sidecar --serve` to start the loopback sidecar server.\n",
            workspace.display(),
            web_dir
                .as_ref()
                .map_or_else(|| "(not found)".into(), |p| p.display().to_string()),
            built,
            font_path
                .as_ref()
                .map_or_else(|| "(none discovered)".into(), |p| p.display().to_string()),
        );
        return Ok(CommandOutput::new(data, text));
    }

    let port = args
        .port
        .or_else(|| {
            std::env::var("PORT")
                .ok()
                .and_then(|v| v.parse::<u16>().ok())
        })
        .unwrap_or(0);
    let token = session_token();
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| CliError::failed(format!("bind 127.0.0.1:{port}: {e}")))?;
    let bound_port = listener
        .local_addr()
        .map_err(|e| CliError::failed(format!("local_addr: {e}")))?
        .port();

    let url = format!("http://127.0.0.1:{bound_port}/?sidecar=1&token={token}");
    let ready = json!({
        "ok": true,
        "url": url,
        "port": bound_port,
        "web_dir": web_dir,
        "web_built": web_dir
            .as_ref()
            .is_some_and(|dir| dir.join("pkg/runebender_browser.js").is_file()),
        "font": font_path,
    });
    println!("{ready}");
    let _ = std::io::stdout().flush();

    let state = Arc::new(SidecarState {
        token,
        web_dir,
        workspace,
        font_path,
        editor_state: Mutex::new(json!({"connected": false})),
    });

    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let state = Arc::clone(&state);
        std::thread::spawn(move || {
            let _ = handle_connection(stream, &state);
        });
    }
    Ok(CommandOutput::new(ready, String::new()))
}

fn session_token() -> String {
    if let Ok(tok) =
        std::env::var("ANTIGRAVITY_SIDECAR_TOKEN").or_else(|_| std::env::var("SIDECAR_TOKEN"))
        && !tok.trim().is_empty()
    {
        return tok.trim().to_owned();
    }
    let mut hasher = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    let mut random_bytes = [0_u8; 32];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = file.read_exact(&mut random_bytes);
    }
    hasher.update(random_bytes);
    format!("{:x}", hasher.finalize())
}

fn locate_web_dir(explicit: Option<&Path>, workspace: &Path) -> Option<PathBuf> {
    if let Some(dir) = explicit
        && dir.join("index.html").is_file()
    {
        return Some(dir.to_path_buf());
    }
    if let Ok(env_dir) = std::env::var("RUNEBENDER_WEB_DIR") {
        let path = PathBuf::from(env_dir);
        if path.join("index.html").is_file() {
            return Some(path);
        }
    }
    let mut candidates = vec![workspace.join("web")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("web"));
        candidates.push(dir.join("../share/runebender/web"));
        candidates.push(dir.join("../../web"));
    }
    candidates
        .into_iter()
        .find(|dir| dir.join("index.html").is_file())
}

fn discover_workspace_font(workspace: &Path) -> Option<PathBuf> {
    let search_roots = [workspace.to_path_buf(), workspace.join("sources")];
    for root in &search_roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        if let Some(ds) = paths
            .iter()
            .find(|p| p.extension().is_some_and(|e| e == "designspace"))
        {
            return Some(ds.clone());
        }
        if let Some(ufo) = paths
            .iter()
            .find(|p| p.extension().is_some_and(|e| e == "ufo") && p.is_dir())
        {
            return Some(ufo.clone());
        }
    }
    None
}

fn handle_connection(mut stream: TcpStream, state: &SidecarState) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");

    let mut content_length = 0_usize;
    let mut auth_header: Option<String> = None;
    let mut total_head = request_line.len();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        total_head += n;
        if total_head > MAX_REQUEST_HEAD_BYTES {
            return write_json(
                &mut stream,
                431,
                &json!({"ok": false, "error": "headers too large"}),
            );
        }
        if let Some((name, val)) = line.split_once(':') {
            let lower = name.trim().to_ascii_lowercase();
            let val = val.trim();
            if lower == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if lower == "authorization" {
                auth_header = Some(val.to_owned());
            }
        }
    }

    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));
    let query_token = query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == "token").then_some(v)
    });
    let bearer_token = auth_header.as_deref().and_then(|h| {
        h.strip_prefix("Bearer ")
            .or_else(|| h.strip_prefix("bearer "))
    });
    let authorized = query_token.is_some_and(|t| constant_time_eq(t, &state.token))
        || bearer_token.is_some_and(|t| constant_time_eq(t, &state.token));

    if path.starts_with("/api/") {
        if !authorized {
            return write_json(
                &mut stream,
                401,
                &json!({"ok": false, "error": "unauthorized"}),
            );
        }
        return match (method, path) {
            ("GET", "/api/health") => {
                #[cfg(unix)]
                let sessions = runebender::automation::live_socket::sessions();
                #[cfg(not(unix))]
                let sessions: Vec<String> = Vec::new();
                write_json(
                    &mut stream,
                    200,
                    &json!({
                        "ok": true,
                        "web_built": state
                            .web_dir
                            .as_ref()
                            .is_some_and(|d| d.join("pkg/runebender_browser.js").is_file()),
                        "workspace": state.workspace,
                        "font": state.font_path,
                        "sessions": sessions,
                    }),
                )
            }
            ("GET", "/api/sessions") => {
                #[cfg(unix)]
                let sessions = runebender::automation::live_socket::sessions();
                #[cfg(not(unix))]
                let sessions: Vec<String> = Vec::new();
                write_json(&mut stream, 200, &json!({"ok": true, "sessions": sessions}))
            }
            ("GET", "/api/workspace") => {
                let Some(font) = &state.font_path else {
                    return write_json(
                        &mut stream,
                        200,
                        &json!({"ok": true, "font": null, "files": []}),
                    );
                };
                match collect_workspace_bundle(font) {
                    Ok((name, files)) => write_json(
                        &mut stream,
                        200,
                        &json!({"ok": true, "name": name, "font": font, "files": files}),
                    ),
                    Err(error) => {
                        write_json(&mut stream, 500, &json!({"ok": false, "error": error}))
                    }
                }
            }
            ("GET", "/api/editor-state") => {
                let snapshot = state
                    .editor_state
                    .lock()
                    .map_or_else(|_| json!({"connected": false}), |guard| guard.clone());
                write_json(&mut stream, 200, &json!({"ok": true, "state": snapshot}))
            }
            ("POST", "/api/editor-state") => {
                if content_length > MAX_BODY_BYTES {
                    return write_json(
                        &mut stream,
                        413,
                        &json!({"ok": false, "error": "body too large"}),
                    );
                }
                let mut body = vec![0_u8; content_length];
                reader.read_exact(&mut body)?;
                let parsed: Value =
                    serde_json::from_slice(&body).unwrap_or_else(|_| json!({"connected": false}));
                if let Ok(mut guard) = state.editor_state.lock() {
                    *guard = parsed;
                }
                write_json(&mut stream, 200, &json!({"ok": true}))
            }
            _ => write_json(
                &mut stream,
                404,
                &json!({"ok": false, "error": "not found"}),
            ),
        };
    }

    if method != "GET" && method != "HEAD" {
        return write_json(
            &mut stream,
            405,
            &json!({"ok": false, "error": "method not allowed"}),
        );
    }

    let Some(web_dir) = &state.web_dir else {
        return write_fallback_html(
            &mut stream,
            "Runebender web directory not found. Build with `./web/build.sh`.",
        );
    };
    if !web_dir.join("pkg/runebender_browser.js").is_file()
        && (path == "/" || path == "/index.html")
    {
        return write_fallback_html(
            &mut stream,
            "Runebender WASM bundle is not built yet. Run `./web/build.sh` in the Runebender repository and reload this sidecar.",
        );
    }
    let rel = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let Some(target) = safe_join(web_dir, rel) else {
        return write_json(
            &mut stream,
            403,
            &json!({"ok": false, "error": "invalid path"}),
        );
    };
    match std::fs::read(&target) {
        Ok(bytes) => {
            let mime = mime_for_path(&target);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            stream.write_all(head.as_bytes())?;
            if method == "GET" {
                stream.write_all(&bytes)?;
            }
            Ok(())
        }
        Err(_) => write_json(
            &mut stream,
            404,
            &json!({"ok": false, "error": "file not found"}),
        ),
    }
}

fn collect_workspace_bundle(font: &Path) -> Result<(String, Vec<[String; 2]>), String> {
    let root = if font.is_dir() {
        font.to_path_buf()
    } else {
        font.parent()
            .ok_or("font has no parent directory")?
            .to_path_buf()
    };
    let name = font
        .file_name()
        .map_or_else(|| "font".into(), |n| n.to_string_lossy().into_owned());
    let mut files = Vec::new();
    let mut total_bytes = 0_usize;
    let engine = base64::engine::general_purpose::STANDARD;

    fn walk(
        base: &Path,
        dir: &Path,
        out: &mut Vec<[String; 2]>,
        total_bytes: &mut usize,
        engine: &base64::engine::GeneralPurpose,
    ) -> Result<(), String> {
        let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let file_name = entry.file_name();
            let fname = file_name.to_string_lossy();
            if fname == ".git"
                || fname == ".DS_Store"
                || fname == "target"
                || fname == "node_modules"
            {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk(base, &path, out, total_bytes, engine)?;
            } else if meta.is_file() {
                if out.len() >= MAX_WORKSPACE_FILES {
                    return Err("workspace font exceeds file limit".into());
                }
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                *total_bytes = total_bytes.saturating_add(bytes.len());
                if *total_bytes > MAX_WORKSPACE_BYTES {
                    return Err("workspace font exceeds 32 MiB sidecar bundle limit".into());
                }
                let rel = path
                    .strip_prefix(base)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push([rel, engine.encode(bytes)]);
            }
        }
        Ok(())
    }

    walk(&root, &root, &mut files, &mut total_bytes, &engine)?;
    Ok((name, files))
}

fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.contains('\0') {
        return None;
    }
    let mut out = root.to_path_buf();
    for component in Path::new(rel).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    let canon_root = root.canonicalize().ok()?;
    let canon_target = out.canonicalize().ok()?;
    canon_target
        .starts_with(&canon_root)
        .then_some(canon_target)
}

fn mime_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "json" | "webmanifest" => "application/json; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (&x, &y) in a.as_bytes().iter().zip(b.as_bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn write_json(stream: &mut TcpStream, status: u16, value: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{\"ok\":false}".to_vec());
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&body)
}

fn write_fallback_html(stream: &mut TcpStream, message: &str) -> std::io::Result<()> {
    use runebender::ui::color::output::shell::{SIDECAR, SIDECAR_CODE, SIDECAR_TEXT};
    let html = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Runebender Sidecar</title><style>body{{font-family:system-ui,sans-serif;padding:24px;background:{SIDECAR};color:{SIDECAR_TEXT}}}code{{background:{SIDECAR_CODE};padding:2px 6px;border-radius:4px}}</style><h2>Runebender Sidecar</h2><p>{message}</p>"
    );
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        html.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(html.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_blocks_traversal() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("index.html"), b"ok").unwrap();
        assert!(safe_join(dir.path(), "index.html").is_some());
        assert!(safe_join(dir.path(), "../Cargo.toml").is_none());
        assert!(safe_join(dir.path(), "/etc/passwd").is_none());
    }

    #[test]
    fn mime_types_cover_wasm_and_js() {
        assert_eq!(mime_for_path(Path::new("a.wasm")), "application/wasm");
        assert_eq!(
            mime_for_path(Path::new("app.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            mime_for_path(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
    }

    #[test]
    fn constant_time_token_comparison_matches_exact() {
        assert!(constant_time_eq("abc123", "abc123"));
        assert!(!constant_time_eq("abc123", "abc124"));
        assert!(!constant_time_eq("abc123", "abc12"));
    }
}
