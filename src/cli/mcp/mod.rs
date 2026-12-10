// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The stdio MCP host for native and live editor tools.

pub(super) mod install;

use super::agent::dispatch_call;
use super::font::proof_content;
use self::install::{self as mcp_install, McpClient};
use super::*;
use runebender::automation::agent;
use runebender::automation::tool_contracts::{self, ToolSurface};

/// Published and callable operations for one MCP session.
#[derive(Clone, Copy, Debug, Default, clap::ValueEnum)]
pub(crate) enum McpToolset {
    Core,
    #[default]
    Full,
}

impl McpToolset {
    fn allows(self, name: &str) -> bool {
        matches!(self, Self::Full)
            || matches!(
                name,
                "editor_sessions"
                    | "editor_connect"
                    | "editor_context"
                    | "project_info"
                    | "font_info"
                    | "design_context"
                    | "glyph_inventory"
                    | "read_glyph"
                    | "read_kerning"
                    | "analyze_glyph"
                    | "analyze_font"
                    | "google_fonts_qa"
                    | "gf_config_inspect"
                    | "proof"
                    | "review_proof"
                    | "export_proof"
                    | "editor_open_glyph"
                    | "proposal_list"
                    | "proposal_discard"
                    | "propose_edits"
                    | "trace_image_proposal"
            )
    }
}

/// Arguments of `mcp`.
#[derive(clap::Args)]
pub(super) struct McpArgs {
    /// The designspace or UFO the client works on.
    #[arg(long, required_unless_present_any = ["session", "live", "install"], conflicts_with_all = ["session", "live", "install"])]
    font: Option<PathBuf>,
    /// The live editor socket. Never reads or writes source files.
    #[arg(long)]
    session: Option<PathBuf>,
    /// Discover and connect to editor sessions through tools, without changing client config.
    #[arg(long, conflicts_with = "session")]
    live: bool,
    /// Existing directory that may receive new files from the live `export_proof` tool.
    #[arg(long, conflicts_with = "font")]
    proof_output_dir: Option<PathBuf>,
    /// Curated operations for font design and QA, or the complete tool surface.
    #[arg(long, default_value = "full")]
    toolset: McpToolset,
    /// The font-ml binary, for propose.
    #[arg(long)]
    tool: Option<PathBuf>,
    /// Write this binary, by absolute path, as the `runebender` MCP
    /// server into the named clients' settings files, or into all
    /// of them. Other entries in those files are kept.
    #[arg(long, num_args = 0.., value_delimiter = ',', conflicts_with_all = ["session", "live", "tool"])]
    install: Option<Vec<McpClient>>,
    /// With --install, report what would change and write nothing.
    #[arg(long, requires = "install")]
    dry_run: bool,
    /// Install bundled workflows into each selected client's skills directory.
    #[arg(long, requires = "install")]
    install_skills: bool,
    /// Replace customized skill files with the bundled versions.
    #[arg(long, requires = "install_skills")]
    force: bool,
}

/// `mcp`: install the server into client settings, or serve until standard input ends.
pub(super) fn mcp_command(args: &McpArgs, json: bool) -> i32 {
    match &args.install {
        Some(clients) => emit(
            json,
            install_server(
                clients,
                args.dry_run,
                args.proof_output_dir.as_deref(),
                args.toolset,
                args.install_skills,
                args.force,
            ),
        ),
        None => mcp_serve(
            args.font.as_deref(),
            args.session.as_deref(),
            args.live,
            args.tool.as_deref(),
            args.proof_output_dir.as_deref(),
            args.toolset,
        ),
    }
}

/// `mcp --install`: one line per client, or the reports as JSON.
fn install_server(
    clients: &[McpClient],
    dry_run: bool,
    proof_output_dir: Option<&Path>,
    toolset: McpToolset,
    install_skills: bool,
    force: bool,
) -> CommandResult {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| CliError::failed("HOME is not set"))?;
    let binary = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|error| CliError::failed(format!("this binary's path: {error}")))?;
    let mut extra = Vec::new();
    if let Some(directory) = proof_output_dir {
        let directory = directory.canonicalize().map_err(CliError::usage)?;
        if !directory.is_dir() {
            return Err(CliError::usage(
                "proof output must be an existing directory",
            ));
        }
        let directory = directory
            .to_str()
            .ok_or_else(|| CliError::usage("proof output path must be UTF-8"))?;
        extra.extend(["--proof-output-dir".into(), directory.into()]);
    }
    if matches!(toolset, McpToolset::Core) {
        extra.extend(["--toolset".into(), "core".into()]);
    }
    let skills = if install_skills {
        let mut all =
            mcp_install::sync_skills(clients, &home, dry_run, force).map_err(CliError::failed)?;
        all.extend(
            mcp_install::sync_antigravity_plugin(clients, &home, &binary, &extra, dry_run, force)
                .map_err(CliError::failed)?,
        );
        all
    } else {
        Vec::new()
    };
    let reports =
        mcp_install::install(clients, dry_run, &home, &binary, &extra).map_err(CliError::failed)?;
    let mut text = String::new();
    for report in &reports {
        let verb = match (report.written, report.changed) {
            (true, _) => "wrote",
            (false, true) => "would write",
            (false, false) => "already set in",
        };
        push_line!(text, "{}: {verb} {}", report.client, report.path);
    }
    for (path, action) in &skills {
        push_line!(text, "{action} {}", path.display());
    }
    push_line!(text, "server: {} mcp --live", binary.display());
    Ok(CommandOutput::new(
        json!({"ok": true, "command": binary, "clients": reports, "skills": skills}),
        text,
    ))
}

/// Serve JSON-RPC 2.0 over stdio using one message per line.
/// Operation descriptors are shared with CLI discovery.
/// The live host adds connection selection, resources, prompts, and explicit proof export.
/// Guarded live mutations remain owned by the editor.
fn mcp_serve(
    font: Option<&Path>,
    session: Option<&Path>,
    live: bool,
    tool: Option<&Path>,
    proof_output_dir: Option<&Path>,
    toolset: McpToolset,
) -> i32 {
    use std::io::BufRead as _;
    if font.is_some_and(|font| !font.exists()) {
        // The server prints this as text with or without `--json`.
        return emit(false, Err(CliError::usage("font not found")));
    }
    let live_mode = live || session.is_some();
    #[cfg(unix)]
    let proofs = match proof_output_dir.map(ProofDirectory::open).transpose() {
        Ok(proofs) => proofs,
        Err(error) => {
            return emit(
                false,
                Err(CliError::usage(format!("proof output directory: {error}"))),
            );
        }
    };
    #[cfg(not(unix))]
    let _ = proof_output_dir;
    let connected = std::sync::Arc::new(McpSession {
        #[cfg(unix)]
        proofs,
        #[cfg(unix)]
        endpoint: std::sync::Mutex::new(session.map(Path::to_path_buf)),
        protocol: std::sync::Mutex::new(McpProtocol::V20251125),
        toolset,
    });
    let output = std::sync::Arc::new(std::sync::Mutex::new(std::io::stdout()));
    let inflight = std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::<
        String,
        std::sync::Arc<McpInFlight>,
    >::new()));
    let (request_sender, request_worker) = if live_mode {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<McpWork>(MAX_MCP_REQUESTS);
        let worker_font = font.map(Path::to_path_buf);
        let worker_tool = tool.map(Path::to_path_buf);
        let worker_connected = connected.clone();
        let worker_output = output.clone();
        let worker_inflight = inflight.clone();
        let worker = std::thread::spawn(move || {
            while let Ok(work) = receiver.recv() {
                let cancelled = work
                    .state
                    .cancelled
                    .load(std::sync::atomic::Ordering::Acquire);
                let semantic_cancelled = work
                    .state
                    .semantic_cancelled
                    .load(std::sync::atomic::Ordering::Acquire);
                if cancelled && !semantic_cancelled {
                    worker_inflight
                        .lock()
                        .expect("MCP inflight mutex poisoned")
                        .remove(&work.key);
                    continue;
                }
                let response = mcp_response(
                    work.id,
                    &work.method,
                    work.params,
                    worker_font.as_deref(),
                    true,
                    worker_tool.as_deref(),
                    &worker_connected,
                );
                if !work
                    .state
                    .cancelled
                    .load(std::sync::atomic::Ordering::Acquire)
                {
                    write_mcp(&worker_output, response);
                }
                worker_inflight
                    .lock()
                    .expect("MCP inflight mutex poisoned")
                    .remove(&work.key);
            }
        });
        (Some(sender), Some(worker))
    } else {
        (None, None)
    };
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    const MAX_MCP_FRAME: u64 = 8 * 1024 * 1024;
    loop {
        let mut line = String::new();
        match std::io::Read::take(&mut input, MAX_MCP_FRAME + 1).read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.len() as u64 > MAX_MCP_FRAME || !line.ends_with('\n') {
            write_mcp(
                &output,
                json!({"jsonrpc":"2.0","id":null,"error":{
                    "code":-32600,"message":"invalid or oversized MCP frame (limit 8 MiB)"
                }}),
            );
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let message: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                write_mcp(
                    &output,
                    json!({ "jsonrpc": "2.0", "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") } }),
                );
                continue;
            }
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or(json!({}));
        if id.is_none() {
            if live_mode && method == "notifications/cancelled" {
                cancel_mcp_request(&params, &inflight, &connected);
            }
            continue;
        }
        let id = id.expect("checked above");
        if !live_mode {
            write_mcp(
                &output,
                mcp_response(id, method, params, font, false, tool, &connected),
            );
            continue;
        }

        // Semantic cancellation must bypass the ordered request worker so it can interrupt the
        // apply currently waiting on the live endpoint.
        if method == "tools/call" && params["name"] == "agent_cancel" {
            if inflight
                .lock()
                .expect("MCP inflight mutex poisoned")
                .contains_key(&mcp_request_key(&id))
            {
                write_mcp(
                    &output,
                    json!({"jsonrpc":"2.0","id":id,"error":{
                        "code":-32600,"message":"duplicate in-progress request id"
                    }}),
                );
                continue;
            }
            write_mcp(
                &output,
                mcp_response(id, method, params, font, true, tool, &connected),
            );
            continue;
        }
        let key = mcp_request_key(&id);
        if inflight
            .lock()
            .expect("MCP inflight mutex poisoned")
            .contains_key(&key)
        {
            write_mcp(
                &output,
                json!({"jsonrpc":"2.0","id":id,"error":{
                    "code":-32600,"message":"duplicate in-progress request id"
                }}),
            );
            continue;
        }
        let cancellation = mcp_cancellation_arguments(method, &params);
        let apply_arguments = mcp_apply_arguments(method, &params).cloned();
        let reservation = apply_arguments
            .as_ref()
            .map(|arguments| live_client_call("agent_reserve", arguments, &connected))
            .unwrap_or_else(|| json!({"ok":false}));
        let semantic_reserved = reservation["ok"] == true;
        let reservation_owned = reservation["reservation_status"] == "new";
        let state = std::sync::Arc::new(McpInFlight {
            cancelled: std::sync::atomic::AtomicBool::new(false),
            semantic_cancelled: std::sync::atomic::AtomicBool::new(false),
            semantic_reserved,
            cancellation,
        });
        {
            let mut requests = inflight.lock().expect("MCP inflight mutex poisoned");
            requests.insert(key.clone(), state.clone());
        }
        let work = McpWork {
            id: id.clone(),
            method: method.to_owned(),
            params,
            key: key.clone(),
            state,
        };
        if request_sender
            .as_ref()
            .expect("live request worker")
            .try_send(work)
            .is_err()
        {
            inflight
                .lock()
                .expect("MCP inflight mutex poisoned")
                .remove(&key);
            if reservation_owned && let Some(arguments) = apply_arguments.as_ref() {
                let _ = live_client_call("agent_release", arguments, &connected);
            }
            write_mcp(
                &output,
                json!({"jsonrpc":"2.0","id":id,"error":{
                    "code":-32000,"message":"live MCP request capacity exhausted"
                }}),
            );
        }
    }
    drop(request_sender);
    if let Some(worker) = request_worker {
        let _ = worker.join();
    }
    exit::OK
}

const MAX_MCP_REQUESTS: usize = runebender::automation::MAX_MCP_QUEUED_REQUESTS;

/// Negotiated framing features; newer fields are never sent to older clients.
#[derive(Clone, Copy)]
enum McpProtocol {
    V20241105,
    V20250326,
    V20250618,
    V20251125,
}

impl McpProtocol {
    fn negotiate(requested: Option<&str>) -> Self {
        match requested {
            Some("2024-11-05") => Self::V20241105,
            Some("2025-03-26") => Self::V20250326,
            Some("2025-06-18") => Self::V20250618,
            _ => Self::V20251125,
        }
    }

    fn version(self) -> &'static str {
        match self {
            Self::V20241105 => "2024-11-05",
            Self::V20250326 => "2025-03-26",
            Self::V20250618 => "2025-06-18",
            Self::V20251125 => "2025-11-25",
        }
    }

    fn annotations(self) -> bool {
        !matches!(self, Self::V20241105)
    }

    fn structured_results(self) -> bool {
        matches!(self, Self::V20250618 | Self::V20251125)
    }
}

#[cfg(unix)]
struct ProofDirectory {
    path: PathBuf,
    directory: std::fs::File,
}

#[cfg(unix)]
impl ProofDirectory {
    fn open(path: &Path) -> std::io::Result<Self> {
        use rustix::fs::{Mode, OFlags, open};
        let directory = open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        Ok(Self {
            path: path.canonicalize()?,
            directory: directory.into(),
        })
    }

    fn filename<'a>(&self, output: &'a str, format: &str) -> Result<&'a Path, String> {
        let name = Path::new(output);
        if name.file_name() != Some(name.as_os_str()) || name.extension() != Some(format.as_ref()) {
            return Err(format!(
                "output must be a single filename ending in .{format}"
            ));
        }
        Ok(name)
    }

    fn write(&self, filename: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
        use rustix::fs::{AtFlags, Mode, OFlags, openat, unlinkat};
        use std::io::Write as _;
        let fd = openat(
            &self.directory,
            filename,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?;
        let mut file = std::fs::File::from(fd);
        if let Err(error) = file.write_all(bytes) {
            let _ = unlinkat(&self.directory, filename, AtFlags::empty());
            return Err(error);
        }
        Ok(self.path.join(filename))
    }
}

struct McpSession {
    #[cfg(unix)]
    proofs: Option<ProofDirectory>,
    #[cfg(unix)]
    endpoint: std::sync::Mutex<Option<PathBuf>>,
    protocol: std::sync::Mutex<McpProtocol>,
    toolset: McpToolset,
}

impl McpSession {
    fn protocol(&self) -> McpProtocol {
        *self.protocol.lock().expect("MCP protocol mutex poisoned")
    }
}

struct McpInFlight {
    cancelled: std::sync::atomic::AtomicBool,
    semantic_cancelled: std::sync::atomic::AtomicBool,
    semantic_reserved: bool,
    cancellation: Option<serde_json::Value>,
}

struct McpWork {
    id: serde_json::Value,
    method: String,
    params: serde_json::Value,
    key: String,
    state: std::sync::Arc<McpInFlight>,
}

fn mcp_response(
    id: serde_json::Value,
    method: &str,
    params: serde_json::Value,
    font: Option<&Path>,
    live_mode: bool,
    tool: Option<&Path>,
    connected: &std::sync::Arc<McpSession>,
) -> serde_json::Value {
    let _dispatch = tracing::debug_span!("mcp_dispatch", method, live = live_mode).entered();
    let result = match method {
        "initialize" => {
            let protocol = McpProtocol::negotiate(
                params
                    .get("protocolVersion")
                    .and_then(serde_json::Value::as_str),
            );
            *connected
                .protocol
                .lock()
                .expect("MCP protocol mutex poisoned") = protocol;
            let capabilities = if live_mode {
                let mut capabilities = json!({ "tools": {}, "prompts": {} });
                if cfg!(unix) {
                    capabilities["resources"] = json!({});
                }
                capabilities
            } else {
                json!({ "tools": {} })
            };
            Ok(json!({
                "protocolVersion": protocol.version(),
                "capabilities": capabilities,
                "serverInfo": {
                    "name": "runebender",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "instructions": if live_mode {
                    format!("{}\n\n{}\n\nThe `runebender` prompt holds the full connection and safety rules and lists the workflow prompts.", runebender::automation::live::INSTRUCTIONS, runebender::automation::script_recipe::AUTHORING_INSTRUCTIONS)
                } else { mcp_instructions(font.expect("font or session")) },
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => {
            let protocol = connected.protocol();
            let surface = if live_mode {
                ToolSurface::Live
            } else {
                ToolSurface::Disk
            };
            let tools = mcp_tools(live_mode)
                .into_iter()
                .filter(|tool| connected.toolset.allows(&tool.name))
                .map(|tool| {
                    let descriptor = tool_contracts::describe(tool, surface);
                    let mut result = json!({
                        "name": descriptor.tool.name,
                        "description": descriptor.tool.description,
                        "inputSchema": tool_contracts::published_schema(&descriptor.tool.parameters),
                    });
                    if protocol.annotations() {
                        result["annotations"] = descriptor.annotations();
                    }
                    if protocol.structured_results()
                        && let Some(schema) = descriptor.output_schema
                    {
                        result["outputSchema"] = tool_contracts::published_schema(&schema);
                    }
                    result
                })
                .collect::<Vec<_>>();
            Ok(json!({"tools": tools}))
        }
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let value = if !connected.toolset.allows(name) {
                json!({"ok":false,"error":"tool is unavailable in the selected toolset"})
            } else if live_mode {
                live_client_call(name, &args, connected)
            } else {
                dispatch_call(name, font, None, &args, tool)
            };
            let ok = value.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
            let proof = proof_content(value);
            let mut result = json!({
                "content": proof.content,
                "isError": !ok,
            });
            if connected.protocol().structured_results() && proof.metadata.is_object() {
                result["structuredContent"] = proof.metadata;
            }
            Ok(result)
        }
        "resources/list" if live_mode && cfg!(unix) => {
            Ok(runebender::automation::live::LiveResource::list())
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "resources/read" if live_mode && cfg!(unix) => read_live_resource(&params, connected),
        "resources/templates/list" if live_mode && cfg!(unix) => {
            Ok(json!({ "resourceTemplates": [] }))
        }
        // Workflows are written against the live tool list; the saved-file host has none.
        "prompts/list" if live_mode => Ok(runebender::automation::prompts::list()),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        "prompts/get" if live_mode => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            runebender::automation::prompts::get(name, &arguments)
                .map_err(|message| json!({ "code": -32602, "message": message }))
        }
        other => Err(json!({
            "code": -32601,
            "message": format!("method not found: {other}")
        })),
    };
    match result {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
    }
}

fn read_live_resource(
    params: &serde_json::Value,
    connected: &std::sync::Arc<McpSession>,
) -> Result<serde_json::Value, serde_json::Value> {
    use runebender::automation::live::{LiveResource, RESOURCE_READ};

    let uri = params
        .get("uri")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| json!({"code": -32602, "message": "Resource URI is required"}))?;
    let resource = LiveResource::from_uri(uri).ok_or_else(
        || json!({"code": -32002, "message": "Resource not found", "data": {"uri": uri}}),
    )?;
    let value = live_client_call(RESOURCE_READ, &json!({"uri": resource.uri()}), connected);
    if value["ok"] != true {
        return Err(json!({
            "code": -32603,
            "message": value["error"].as_str().unwrap_or("Editor resource unavailable"),
            "data": {"uri": uri}
        }));
    }
    Ok(
        json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": value.to_string()}]}),
    )
}

fn write_mcp(output: &std::sync::Arc<std::sync::Mutex<std::io::Stdout>>, value: serde_json::Value) {
    use std::io::Write as _;
    let mut output = output.lock().expect("MCP output mutex poisoned");
    let _ = writeln!(output, "{value}");
    let _ = output.flush();
}

fn mcp_request_key(id: &serde_json::Value) -> String {
    id.to_string()
}

fn mcp_cancellation_arguments(
    method: &str,
    params: &serde_json::Value,
) -> Option<serde_json::Value> {
    if method != "tools/call" || params["name"] != "agent_apply" {
        return None;
    }
    let arguments = params.get("arguments")?;
    Some(json!({
        "expected_document_epoch":arguments.get("expected_document_epoch")?.as_str()?,
        "actor":arguments.get("actor")?.as_str()?,
        "operation_key":arguments.get("operation_key")?.as_str()?,
    }))
}

fn mcp_apply_arguments<'a>(
    method: &str,
    params: &'a serde_json::Value,
) -> Option<&'a serde_json::Value> {
    (method == "tools/call" && params["name"] == "agent_apply")
        .then(|| params.get("arguments"))
        .flatten()
}

fn cancel_mcp_request(
    params: &serde_json::Value,
    inflight: &std::sync::Arc<
        std::sync::Mutex<std::collections::BTreeMap<String, std::sync::Arc<McpInFlight>>>,
    >,
    connected: &std::sync::Arc<McpSession>,
) {
    let Some(request_id) = params.get("requestId") else {
        return;
    };
    let state = inflight
        .lock()
        .expect("MCP inflight mutex poisoned")
        .get(&mcp_request_key(request_id))
        .cloned();
    let Some(state) = state else {
        return;
    };
    if state.semantic_reserved
        && let Some(arguments) = &state.cancellation
    {
        let result = live_client_call("agent_cancel", arguments, connected);
        if matches!(
            result
                .get("cancellation_status")
                .and_then(serde_json::Value::as_str),
            Some("prevented" | "already_prevented")
        ) {
            state
                .semantic_cancelled
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
    state
        .cancelled
        .store(true, std::sync::atomic::Ordering::Release);
}

/// Live tools include explicit discovery and connection, so clients need one stable config.
fn mcp_tools(live: bool) -> Vec<agent::Tool> {
    if !live {
        return agent::tools();
    }
    let mut tools = runebender::automation::live::tools();
    if let Some(proof) = tools.iter_mut().find(|tool| tool.name == "proof") {
        proof.description = "Return a PNG proof image and metrics from the live unsaved source. Supply 1 to 256 explicit glyph names; use layer to view a proposal. Use small groups for legible images. Images are required for visual judgment; report if your client does not deliver them.".into();
    }
    tools.extend(tool_contracts::live_host_tools());
    tools
}

/// Changes only this MCP client's chosen endpoint; all font work stays on the editor thread.
fn live_client_call(
    name: &str,
    args: &serde_json::Value,
    connected: &std::sync::Arc<McpSession>,
) -> serde_json::Value {
    #[cfg(not(unix))]
    {
        let _ = (name, args, connected);
        json!({"ok": false, "error":"live editors require Unix"})
    }
    #[cfg(unix)]
    {
        use runebender::automation::live_socket;
        if name == "trace_image_proposal" {
            return handle_trace_image_proposal(args, connected);
        }
        if name == "export_proof" {
            let run = (|| -> Result<serde_json::Value, String> {
                let path = args
                    .get("output")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or("output path required")?;
                let pdf = match args.get("format").and_then(|v| v.as_str()) {
                    Some("pdf") => true,
                    Some("png") => false,
                    _ => return Err("format must be png or pdf".into()),
                };
                let proofs = connected
                    .proofs
                    .as_ref()
                    .ok_or("start the MCP host with --proof-output-dir to export a proof")?;
                let filename = proofs.filename(path, if pdf { "pdf" } else { "png" })?;
                if args.get("text").is_some() == args.get("glyphs").is_some() {
                    return Err("supply exactly one of text or glyphs".into());
                }
                if args.get("text").is_some() && args.get("layer").is_some() {
                    return Err("text proofs use branch foreground; install the proposal into the branch first".into());
                }
                let value = live_client_call(
                    if args.get("text").is_some() {
                        "specimen"
                    } else {
                        "proof"
                    },
                    args,
                    connected,
                );
                if value["ok"] != true {
                    return Ok(value);
                }
                let scene = value.get("scene").ok_or("proof has no scene")?;
                let bytes = runebender::formats::designbot::render(scene, pdf)?;
                let path = proofs
                    .write(filename, &bytes)
                    .map_err(|error| error.to_string())?;
                Ok(
                    json!({"ok":true,"output":path,"bytes":bytes.len(),"source_id":value["source_id"],"document_epoch":value["document_epoch"],"document_revision":value["document_revision"],"branch":value["branch"]}),
                )
            })();
            return run.unwrap_or_else(|error| json!({"ok":false,"error":error}));
        }
        if name == "editor_sessions" {
            let selected = connected
                .endpoint
                .lock()
                .expect("MCP connection mutex poisoned")
                .clone();
            return json!({"ok":true, "sessions":live_socket::sessions(), "connected":selected});
        }
        if name == "editor_connect" {
            let Some(path) = args
                .get("session")
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
            else {
                return json!({"ok":false, "error":"session path is required"});
            };
            if !live_socket::sessions().contains(&path) {
                return json!({"ok":false, "error":"choose an endpoint returned by editor_sessions"});
            }
            let value = dispatch_call("project_info", None, Some(&path), &json!({}), None);
            if value["ok"] == true {
                *connected
                    .endpoint
                    .lock()
                    .expect("MCP connection mutex poisoned") = Some(path);
            }
            return value;
        }
        let selected = connected
            .endpoint
            .lock()
            .expect("MCP connection mutex poisoned")
            .clone();
        match selected {
            Some(path) => dispatch_call(name, None, Some(&path), args, None),
            None => json!({"ok":false, "error":"call editor_sessions, then editor_connect first"}),
        }
    }
}

#[cfg(unix)]
fn handle_trace_image_proposal(
    args: &serde_json::Value,
    connected: &std::sync::Arc<McpSession>,
) -> serde_json::Value {
    use runebender::formats::image_trace::{
        ContactSheetTraceOptions, ReferenceVerticalBounds, SheetCellSpec, SingleTraceOptions,
        StripTraceOptions, TraceProfile, read_draft_image_bytes, trace_calibrated_strip_draft,
        trace_contact_sheet_drafts, trace_single_glyph_draft,
    };

    let run = (|| -> Result<serde_json::Value, String> {
        let image_path = args
            .get("image_path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or("image_path is required")?;
        let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("strip");
        let profile_name = args
            .get("profile")
            .and_then(|v| v.as_str())
            .unwrap_or("clean");
        let profile = TraceProfile::from_name(profile_name)?;
        let invert = args.get("invert").and_then(|v| v.as_bool()).unwrap_or(false);
        let filter_colored_guides = args
            .get("filter_colored_guides")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let default_lsb = args.get("lsb").and_then(|v| v.as_f64()).unwrap_or(64.0);
        let default_rsb = args.get("rsb").and_then(|v| v.as_f64()).unwrap_or(64.0);
        let stage = args.get("stage").and_then(|v| v.as_bool()).unwrap_or(true);
        let source = args.get("source").and_then(|v| v.as_u64());

        let with_source = |mut payload: serde_json::Value| {
            if let Some(id) = source {
                payload["source"] = json!(id);
            }
            payload
        };

        let read_ref_bounds = |glyph_name: &str| -> Result<ReferenceVerticalBounds, String> {
            let reply = live_client_call(
                "read_glyph",
                &with_source(json!({"glyph": glyph_name})),
                connected,
            );
            if reply["ok"] != true {
                return Err(format!(
                    "read reference glyph '{glyph_name}': {}",
                    reply["error"].as_str().unwrap_or("unknown error")
                ));
            }
            let bounds = reply["bounds"]
                .as_array()
                .filter(|b| b.len() == 4)
                .ok_or_else(|| format!("reference glyph '{glyph_name}' has no drawn bounds"))?;
            let min_y = bounds[1]
                .as_f64()
                .ok_or_else(|| format!("invalid min_y for '{glyph_name}'"))?;
            let max_y = bounds[3]
                .as_f64()
                .ok_or_else(|| format!("invalid max_y for '{glyph_name}'"))?;
            Ok(ReferenceVerticalBounds { min_y, max_y })
        };

        let font_info = live_client_call("font_info", &with_source(json!({})), connected);
        if font_info["ok"] != true {
            return Err(format!(
                "font_info failed: {}",
                font_info["error"].as_str().unwrap_or("not connected")
            ));
        }
        let cap_height = font_info["cap_height"]
            .as_f64()
            .or_else(|| font_info["ascender"].as_f64())
            .unwrap_or(700.0);

        let image_bytes = read_draft_image_bytes(Path::new(image_path))?;

        let drafts = match mode {
            "single" => {
                let glyph = args
                    .get("glyph")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or("glyph is required for single mode")?;
                let band_bottom = args
                    .get("band_bottom")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let band_top = args
                    .get("band_top")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(cap_height);
                vec![trace_single_glyph_draft(
                    &image_bytes,
                    glyph,
                    &SingleTraceOptions {
                        profile,
                        invert,
                        filter_colored_guides,
                        band_bottom,
                        band_top,
                        lsb: default_lsb,
                        rsb: default_rsb,
                    },
                )?]
            }
            "strip" => {
                let glyph = args
                    .get("glyph")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or("glyph is required for strip mode")?;
                let left_name = args
                    .get("left_reference")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or("left_reference is required for strip mode")?;
                let right_name = args
                    .get("right_reference")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or("right_reference is required for strip mode")?;
                let left_reference = read_ref_bounds(left_name)?;
                let right_reference = read_ref_bounds(right_name)?;
                vec![trace_calibrated_strip_draft(
                    &image_bytes,
                    glyph,
                    &StripTraceOptions {
                        profile,
                        invert,
                        filter_colored_guides,
                        lsb: default_lsb,
                        rsb: default_rsb,
                        left_reference,
                        right_reference,
                    },
                )?]
            }
            "sheet" => {
                let rows = args
                    .get("rows")
                    .and_then(|v| v.as_u64())
                    .ok_or("rows is required for sheet mode")? as u32;
                let cols = args
                    .get("cols")
                    .and_then(|v| v.as_u64())
                    .ok_or("cols is required for sheet mode")? as u32;
                let raw_cells = args
                    .get("cells")
                    .and_then(|v| v.as_array())
                    .filter(|c| !c.is_empty())
                    .ok_or("cells array is required for sheet mode")?;
                let mut cells = Vec::with_capacity(raw_cells.len());
                for cell in raw_cells {
                    let row = cell
                        .get("row")
                        .and_then(|v| v.as_u64())
                        .ok_or("each cell requires integer row")?
                        as u32;
                    let col = cell
                        .get("col")
                        .and_then(|v| v.as_u64())
                        .ok_or("each cell requires integer col")?
                        as u32;
                    let glyph = cell
                        .get("glyph")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .ok_or("each cell requires glyph name")?
                        .to_owned();
                    let lsb = cell
                        .get("lsb")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(default_lsb);
                    let rsb = cell
                        .get("rsb")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(default_rsb);
                    cells.push(SheetCellSpec {
                        row,
                        col,
                        glyph,
                        lsb,
                        rsb,
                    });
                }
                let reference_cell = if let Some(rc) = args.get("reference_cell") {
                    let row = rc
                        .get("row")
                        .and_then(|v| v.as_u64())
                        .ok_or("reference_cell requires row")? as u32;
                    let col = rc
                        .get("col")
                        .and_then(|v| v.as_u64())
                        .ok_or("reference_cell requires col")? as u32;
                    let glyph = rc
                        .get("glyph")
                        .and_then(|v| v.as_str())
                        .ok_or("reference_cell requires glyph")?;
                    Some((row, col, read_ref_bounds(glyph)?))
                } else {
                    None
                };
                let defaults = ContactSheetTraceOptions::default();
                trace_contact_sheet_drafts(
                    &image_bytes,
                    &cells,
                    &ContactSheetTraceOptions {
                        profile,
                        invert,
                        filter_colored_guides,
                        rows,
                        cols,
                        margin_px: args
                            .get("margin_px")
                            .and_then(|v| v.as_u64())
                            .map_or(defaults.margin_px, |v| v as u32),
                        cell_inset_px: args
                            .get("cell_inset_px")
                            .and_then(|v| v.as_u64())
                            .map_or(defaults.cell_inset_px, |v| v as u32),
                        baseline_ratio: args
                            .get("baseline_ratio")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(defaults.baseline_ratio),
                        cap_height_ratio: args
                            .get("cap_height_ratio")
                            .and_then(|v| v.as_f64())
                            .unwrap_or(defaults.cap_height_ratio),
                        cap_height,
                        reference_cell,
                    },
                )?
            }
            other => {
                return Err(format!(
                    "unknown mode '{other}'; expected single, strip, or sheet"
                ));
            }
        };

        let task = args
            .get("task")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if drafts.len() == 1 {
                    format!("trace_{}", drafts[0].glyph)
                } else {
                    "trace_sheet".into()
                }
            });
        let reason = args
            .get("reason")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!("Traced draft via img2bez ({mode}, profile={})", profile.name())
            });

        let mut staged = false;
        let mut missing_in_foreground = Vec::new();
        let mut proposal_response = serde_json::Value::Null;

        if stage {
            let mut edits = Vec::new();
            for draft in &drafts {
                let read = live_client_call(
                    "read_glyph",
                    &with_source(json!({"glyph": draft.glyph})),
                    connected,
                );
                if read["ok"] == true
                    && let Some(revision) = read["revision"].as_str()
                {
                    edits.push(json!({
                        "glyph": draft.glyph,
                        "expected_revision": revision,
                        "operations": [
                            {"op": "set_outline", "contours": draft.contours, "clear_components": false},
                            {"op": "set_width", "width": draft.width},
                        ]
                    }));
                } else {
                    missing_in_foreground.push(draft.glyph.clone());
                }
            }
            if !edits.is_empty() {
                let batch = with_source(json!({
                    "task": task,
                    "reason": reason,
                    "edits": edits,
                }));
                proposal_response = live_client_call("propose_edits", &batch, connected);
                if proposal_response["ok"] != true {
                    return Err(format!(
                        "propose_edits failed: {}",
                        proposal_response["error"]
                            .as_str()
                            .unwrap_or("unknown error")
                    ));
                }
                staged = true;
            }
        }

        let glyph_rows: Vec<_> = drafts
            .iter()
            .map(|draft| {
                json!({
                    "glyph": draft.glyph,
                    "contours": draft.contours.len(),
                    "points": draft.contours.iter().map(|c| c.points.len()).sum::<usize>(),
                    "width": draft.width,
                    "calibration": draft.calibration,
                    "cell_bounds_px": draft.cell_bounds_px,
                    "outline": if staged && !missing_in_foreground.contains(&draft.glyph) {
                        serde_json::Value::Null
                    } else {
                        serde_json::to_value(&draft.contours).unwrap_or(serde_json::Value::Null)
                    },
                })
            })
            .collect();

        Ok(json!({
            "ok": true,
            "mode": mode,
            "profile": profile.name().to_ascii_lowercase(),
            "task": task,
            "staged": staged,
            "missing_in_foreground": missing_in_foreground,
            "glyphs": glyph_rows,
            "proposal": proposal_response,
            "saved": false,
        }))
    })();
    run.unwrap_or_else(|error| json!({"ok": false, "error": error}))
}

/// What a client is told at `initialize`: the rule of the tool list.
fn mcp_instructions(font: &Path) -> String {
    format!(
        "Runebender font editor, working on {}. The tools read the font, render \
         proofs, run local models, and propose changes. No tool edits the font: a \
         proposal is a UFO layer the person installs or discards in the editor, \
         one glyph at a time. Call project_info first and choose an explicit master; read a glyph before you \
         talk about its shape.",
        font.display()
    )
}

#[cfg(test)]
mod schema_tests {
    use super::*;
use runebender::automation::agent;

    #[test]
    fn disk_and_live_schemas_use_gemini_compatible_keywords() {
        fn check(value: &serde_json::Value) {
            if let Some(object) = value.as_object() {
                for key in [
                    "$ref",
                    "$defs",
                    "$schema",
                    "not",
                    "const",
                    "prefixItems",
                    "uniqueItems",
                ] {
                    assert!(!object.contains_key(key), "{key} in {value}");
                }
                assert!(!value["type"].is_array(), "{value}");
                for value in object.values() {
                    check(value);
                }
            } else if let Some(values) = value.as_array() {
                for value in values {
                    check(value);
                }
            }
        }
        for (live, surface) in [(false, ToolSurface::Disk), (true, ToolSurface::Live)] {
            for tool in mcp_tools(live) {
                let descriptor = tool_contracts::describe(tool, surface);
                check(&tool_contracts::published_schema(
                    &descriptor.tool.parameters,
                ));
                if let Some(output) = descriptor.output_schema {
                    check(&tool_contracts::published_schema(&output));
                }
            }
        }
    }

    #[test]
    fn core_exposes_qa_and_proposals_with_graph_tools_reserved_for_full() {
        assert!(McpToolset::Core.allows("google_fonts_qa"));
        assert!(McpToolset::Core.allows("propose_edits"));
        assert!(!McpToolset::Core.allows("graph_run"));
        assert!(McpToolset::Full.allows("graph_run"));
    }
}

#[cfg(all(test, unix))]
mod proof_export_tests {
    use super::ProofDirectory;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::SystemTime;

    #[test]
    fn proof_exports_create_only_new_matching_files_in_the_selected_directory() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("rb-proof-output-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let proofs = ProofDirectory::open(&root).unwrap();
        for (output, format) in [
            ("/tmp/escape.txt", "png"),
            ("../outside.png", "png"),
            ("a/b.png", "png"),
            ("test.png", "pdf"),
        ] {
            assert!(proofs.filename(output, format).is_err(), "{output}");
        }
        for (output, format) in [("test.png", "png"), ("test.pdf", "pdf")] {
            let name = proofs.filename(output, format).unwrap();
            let saved = proofs.write(name, b"proof").unwrap();
            assert_eq!(fs::read(saved).unwrap(), b"proof");
            assert!(proofs.write(name, b"replacement").is_err());
        }
        symlink("test.pdf", root.join("link.pdf")).unwrap();
        assert!(
            proofs
                .write(proofs.filename("link.pdf", "pdf").unwrap(), b"replacement")
                .is_err()
        );
        assert_eq!(fs::read(root.join("test.pdf")).unwrap(), b"proof");
        symlink(&root, root.join("directory-link")).unwrap();
        assert!(ProofDirectory::open(&root.join("directory-link")).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
