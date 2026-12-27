// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Single agent tool calls and their source-font adapters.
//!
//! A disk tool that is also a command calls the command function in process and returns its
//! JSON document, so the reach of a model is exactly the reach of the command line.

use super::font::{
    PROOF_COLUMNS, ProposalDiscardArgs, ProposalListArgs, proposal_discard, proposal_list,
};
use super::graph::{GraphRunArgs, graph_run};
use super::output::document;
use super::*;
use runebender::automation::agent;

#[derive(clap::Subcommand)]
pub(super) enum AgentAction {
    /// Preview guarded operations on a saved source, optionally exporting a separate edited copy.
    Edit {
        /// Input designspace or UFO.
        #[arg(long)]
        font: PathBuf,
        /// Source index in the designspace.
        #[arg(long)]
        master: usize,
        /// Glyph in the selected source's default layer.
        #[arg(long)]
        glyph: String,
        /// JSON array of operations from this file, or - for stdin.
        #[arg(long, default_value = "-")]
        operations: PathBuf,
        /// Reject if the glyph differs from a previously read canonical revision.
        #[arg(long)]
        expected_revision: Option<String>,
        /// Publish the complete edited project to a separate directory.
        #[arg(long)]
        output_directory: Option<PathBuf>,
    },
    /// Open a font as an unsaved headless editor session for scripts and MCP (Unix only).
    Serve {
        /// Designspace or UFO to load into memory. This host never saves source files.
        #[arg(long)]
        font: PathBuf,
        /// Glyph to select for state checks and ordinary undo/redo.
        #[arg(long)]
        glyph: String,
        /// Maximum lifetime; keep stdin open. All unsaved edits disappear on exit.
        #[arg(long, default_value_t = 3600, value_parser = clap::value_parser!(u64).range(1..=86400))]
        duration_seconds: u64,
        /// Grant this headless test host access to live editing and Graph execution tools.
        #[arg(long)]
        allow_test_automation: bool,
    },
    /// Serve a synthetic unsaved application fixture for headless live-client tests (Unix only).
    Fixture {
        /// Maximum lifetime; keep stdin open and send newline-delimited control JSON.
        #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..=3600))]
        duration_seconds: u64,
        /// Grant this headless test host access to live editing and Graph execution tools.
        #[arg(long)]
        allow_test_automation: bool,
    },
    /// The system prompt and every tool, as JSON.
    Tools {
        /// Include versioned result contracts and effect metadata alongside legacy tool schemas.
        #[arg(long)]
        contracts: bool,
    },
    /// Run one tool call and print its result as JSON.
    Call(AgentCallArgs),
}

/// Arguments of `agent call`.
#[derive(clap::Args)]
pub(super) struct AgentCallArgs {
    /// The tool name.
    name: String,
    /// The designspace or UFO the model is working on.
    #[arg(long, required_unless_present = "session", conflicts_with = "session")]
    font: Option<PathBuf>,
    /// The live editor socket. Never reads or writes source files.
    #[arg(long)]
    session: Option<PathBuf>,
    /// The arguments, as a JSON object.
    #[arg(long, default_value = "{}")]
    args: String,
    /// Read arguments from a JSON file, or - for stdin.
    #[arg(long, conflicts_with = "args")]
    args_file: Option<PathBuf>,
    /// The font-ml binary, for propose.
    #[arg(long)]
    tool: Option<PathBuf>,
}

/// `agent`: one of its four actions, printed as JSON with or without `--json`.
pub(super) fn agent_command(action: &AgentAction) -> i32 {
    // A served session prints nothing of its own when it ends normally.
    let served = |result: Result<(), CliError>| {
        result.map_or_else(|error| emit(true, Err(error)), |()| exit::OK)
    };
    match action {
        AgentAction::Edit {
            font,
            master,
            glyph,
            operations,
            expected_revision,
            output_directory,
        } => emit(
            true,
            apply_saved_glyph_operations(
                font,
                *master,
                glyph,
                operations,
                expected_revision.as_deref(),
                output_directory.as_deref(),
            ),
        ),
        AgentAction::Serve {
            font,
            glyph,
            duration_seconds,
            allow_test_automation,
        } => served(agent_serve(
            font,
            glyph,
            *duration_seconds,
            *allow_test_automation,
        )),
        AgentAction::Fixture {
            duration_seconds,
            allow_test_automation,
        } => served(agent_fixture(*duration_seconds, *allow_test_automation)),
        AgentAction::Tools { contracts } => emit(true, Ok(agent_tools(*contracts))),
        AgentAction::Call(args) => emit(true, agent_call(args)),
    }
}

/// Adapt portable anchor names and component indices to identities from the same fresh capture.
fn apply_saved_glyph_operations(
    font: &Path,
    master: usize,
    name: &str,
    operations: &Path,
    expected_revision: Option<&str>,
    output_directory: Option<&Path>,
) -> CommandResult {
    use runebender::automation::agent_edit::{
        AgentEditRequest, AgentLayerEdits, EditAuthorization,
    };
    use runebender::automation::script_recipe::capture;

    let mut project = Project::load(font).map_err(CliError::failed)?;
    let source = project
        .source_id(master)
        .ok_or_else(|| CliError::usage("unknown master index"))?;
    let glyphs = [name.to_owned()];
    let capture = capture(
        &project,
        source,
        &glyphs,
        "edit".into(),
        std::collections::BTreeMap::new(),
    )
    .map_err(CliError::failed)?;
    let layer = &capture.layers[0];
    let input = if operations.as_os_str() == "-" {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(operations)
    }
    .map_err(CliError::usage)?;
    let mut operations: Vec<serde_json::Value> =
        serde_json::from_str(&input).map_err(CliError::usage)?;
    for operation in &mut operations {
        if operation["op"] == "align_anchor" {
            let object = operation
                .as_object_mut()
                .expect("named JSON operation is an object");
            if let Some(name) = object.remove("anchor_name") {
                let name = name
                    .as_str()
                    .ok_or_else(|| CliError::usage("anchor_name must be a string"))?;
                let mut matches = layer
                    .anchors
                    .iter()
                    .filter(|a| a.name.as_deref() == Some(name));
                let anchor = matches
                    .next()
                    .ok_or_else(|| CliError::usage("anchor_name is absent"))?;
                if matches.next().is_some()
                    || object
                        .insert("anchor_id".into(), json!(anchor.id))
                        .is_some()
                {
                    return Err(CliError::usage("ambiguous anchor selector"));
                }
            }
            if let Some(index) = object.remove("component_index") {
                let component = index
                    .as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| layer.components.get(i))
                    .ok_or_else(|| {
                        CliError::usage("component_index is outside the captured glyph")
                    })?;
                if object
                    .insert("component_id".into(), json!(component.id))
                    .is_some()
                {
                    return Err(CliError::usage("ambiguous component selector"));
                }
            }
        }
    }
    let mut target = layer.guard.clone();
    if let Some(revision) = expected_revision {
        revision.clone_into(&mut target.expected_revision);
    }
    let request = AgentEditRequest {
        expected_document_epoch: "disk".into(),
        actor: "cli".into(),
        operation_key: "edit".into(),
        authorization: EditAuthorization::PreviewOnly,
        source: source.0,
        history_name: "Headless glyph edit".into(),
        reads: Vec::new(),
        edits: vec![AgentLayerEdits {
            target,
            operations: serde_json::from_value(serde_json::Value::Array(operations))
                .map_err(CliError::usage)?,
        }],
    };
    let staged = request
        .stage(&project)
        .map_err(|e| CliError::failed(format!("{e:?}")))?;
    let outcome = project
        .commit_document_edit_transaction(staged)
        .map_err(CliError::failed)?;
    let changed = matches!(
        outcome,
        runebender::font::project::DocumentEditTransactionOutcome::Changed { .. }
    );
    let result = runebender::analysis::glyph::read_project_glyph(&project, source, name, None);
    if let Some(directory) = output_directory {
        let source_path = font.canonicalize().map_err(CliError::usage)?;
        let target_path = directory
            .canonicalize()
            .or_else(|_| std::path::absolute(directory))
            .map_err(CliError::usage)?;
        if target_path == source_path
            || source_path.starts_with(&target_path)
            || target_path.starts_with(&source_path)
        {
            return Err(CliError::usage(
                "output directory must be separate from the input font",
            ));
        }
        project.save_as(directory).map_err(CliError::failed)?;
    }
    Ok(CommandOutput::json(
        json!({"ok":true, "changed":changed, "before_revision":layer.guard.expected_revision, "after":result, "output_directory":output_directory}),
    ))
}

/// `agent serve`: a headless live session until the deadline or the end of standard input.
fn agent_serve(
    font: &Path,
    glyph: &str,
    duration_seconds: u64,
    allow_test_automation: bool,
) -> Result<(), CliError> {
    #[cfg(unix)]
    return crate::application::services::live_host::serve_font(
        font,
        glyph,
        std::time::Duration::from_secs(duration_seconds),
        allow_test_automation,
    )
    .map_err(CliError::failed);
    #[cfg(not(unix))]
    {
        let _ = (font, glyph, duration_seconds, allow_test_automation);
        Err(CliError::usage("headless live sessions require Unix"))
    }
}

/// `agent fixture`: the synthetic live fixture until the deadline or the end of standard input.
fn agent_fixture(duration_seconds: u64, allow_test_automation: bool) -> Result<(), CliError> {
    #[cfg(unix)]
    return crate::application::services::live_fixture::serve(
        std::time::Duration::from_secs(duration_seconds),
        allow_test_automation,
    )
    .map_err(CliError::failed);
    #[cfg(not(unix))]
    {
        let _ = (duration_seconds, allow_test_automation);
        Err(CliError::usage("live fixtures require Unix"))
    }
}

/// `agent tools`: the system prompt and the tool list of the disk or live surface.
fn agent_tools(contracts: bool) -> CommandOutput {
    let live = std::env::var_os("RUNEBENDER_LIVE_SESSION").is_some();
    let tools = if live {
        runebender::automation::live::tools()
    } else {
        agent::tools()
    };
    let prompt = if live {
        runebender::automation::live::system_prompt(&tools)
    } else {
        agent::system_prompt(&tools)
    };
    let mut result = json!({ "ok": true, "prompt": prompt, "tools": tools });
    if contracts {
        use runebender::automation::tool_contracts::{self, ToolSurface};
        let surface = if live {
            ToolSurface::Live
        } else {
            ToolSurface::Disk
        };
        result["contracts"] = json!(
            tools
                .into_iter()
                .map(|tool| tool_contracts::describe(tool, surface))
                .collect::<Vec<_>>()
        );
    }
    CommandOutput::json(result)
}

/// Load any `Project::load`-supported font and resolve the selected master source.
fn load_master_project(
    font: &Path,
    master: Option<usize>,
) -> Result<
    (
        Project,
        runebender::font::variable::SourceId,
        PathBuf,
        usize,
    ),
    String,
> {
    let mut project = Project::load(font).map_err(|error| error.to_string())?;
    let sources = project.document_sources().collect::<Vec<_>>();
    let index = match master {
        Some(index) => index,
        None if sources.len() == 1 => 0,
        None => return Err("master is required for a family; call project_info first".into()),
    };
    let source = sources
        .get(index)
        .ok_or_else(|| format!("no master at index {index}"))?;
    let source_id = source.id();
    let source_path = source.path().to_path_buf();
    project.select_source(index);
    Ok((project, source_id, source_path, index))
}

fn is_standalone_ufo_source(project: &Project, source: &Path) -> bool {
    project.foreign_source().is_none()
        && source.is_dir()
        && source.join("layercontents.plist").is_file()
}

fn font_info_from_project(
    project: &Project,
    source_id: runebender::font::variable::SourceId,
    source: &Path,
) -> serde_json::Value {
    let Some(doc_source) = project.document_source(source_id) else {
        return json!({"ok": false, "error": "unknown source"});
    };
    let default_layer = doc_source.default_layer();
    let glyph_names = project
        .glyph_names()
        .filter(|name| project.document_layer(name, &default_layer).is_some())
        .collect::<Vec<_>>();
    let drawn = glyph_names
        .iter()
        .filter(|name| {
            project
                .document_layer(name, &default_layer)
                .is_some_and(|layer| {
                    layer.contours().next().is_some() || layer.components().next().is_some()
                })
        })
        .count();
    let proposals = proposal::list_project(project, source_id);
    let layers = project
        .document_source_layer_names(source_id)
        .unwrap_or_default();
    let Some(info) = project.document_font_info(source_id) else {
        return json!({"ok": false, "error": "font info unavailable"});
    };
    let metrics = info.metrics.resolved();
    let kerning_pairs = project
        .document_font_metadata(source_id)
        .map_or(0, |metadata| metadata.kerning_pairs().count());
    json!({
        "ok": true,
        "source": source,
        "family": info.names.family_name,
        "style": info.names.style_name,
        "unitsPerEm": metrics.units_per_em,
        "ascender": metrics.ascender,
        "descender": metrics.descender,
        "xHeight": info.metrics.x_height,
        "capHeight": info.metrics.cap_height,
        "glyphs": glyph_names.len(),
        "drawn": drawn,
        "layers": layers,
        "kerningPairs": kerning_pairs,
        "proposals": proposals,
    })
}

fn project_info(font: &Path) -> serde_json::Value {
    match Project::load(font) {
        Ok(project) => {
            json!({"ok": true, "project": font, "masters": project.document_sources().enumerate()
            .map(|(index, source)| json!({"index": index, "name": source.name(), "source": source.path()}))
            .collect::<Vec<_>>()})
        }
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    }
}

/// The glyph report against the whole project, so compatibility with the other
/// masters is included for every `Project::load`-supported format.
fn analyze_project_glyph(
    project: &Project,
    source_id: runebender::font::variable::SourceId,
    name: &str,
    args: &serde_json::Value,
) -> serde_json::Value {
    let layer = args.get("layer").and_then(|v| v.as_str());
    let query = match serde_json::from_value(args.clone()) {
        Ok(query) => query,
        Err(e) => return json!({"ok":false,"error":format!("invalid width query: {e}")}),
    };
    // `U+0035` or `5` finds `five`, as on the live surface.
    let name = project
        .resolve_glyph_name(name)
        .unwrap_or_else(|| name.to_owned());
    match runebender::analysis::report::analyze_project_glyph_with_width(
        project, source_id, &name, layer, query,
    ) {
        Ok(value) => value,
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

fn proof_project_svg(
    project: &Project,
    source_id: runebender::font::variable::SourceId,
    glyphs: Option<Vec<String>>,
    layer: Option<&str>,
) -> serde_json::Value {
    use runebender::font::variable::{GlyphLayerAddress, LayerId};

    let Some(doc_source) = project.document_source(source_id) else {
        return json!({"ok": false, "error": "unknown source"});
    };
    let default_layer = doc_source.default_layer();
    let requested_layer = layer.map(|name| LayerId {
        source: source_id,
        name: name.to_owned(),
    });
    let names: Vec<String> = match (glyphs, &requested_layer) {
        (Some(list), _) => list,
        (None, Some(requested)) => {
            if !project
                .document_source_layer_names(source_id)
                .is_some_and(|names| names.iter().any(|name| *name == requested.name))
            {
                return json!({"ok": false, "error": "no such layer"});
            }
            project
                .glyph_names()
                .filter(|name| project.document_layer(name, requested).is_some())
                .map(str::to_owned)
                .collect()
        }
        (None, None) => project
            .glyph_names()
            .filter(|name| {
                project
                    .document_layer_path(&GlyphLayerAddress {
                        glyph: (*name).to_owned(),
                        layer: default_layer.clone(),
                    })
                    .is_ok_and(|path| !path.is_empty())
            })
            .map(str::to_owned)
            .collect(),
    };
    if names.is_empty() {
        return json!({"ok": false, "error": "no glyph to draw"});
    }
    match runebender::formats::svg::proof_sheet_project(
        project,
        source_id,
        layer,
        &names,
        PROOF_COLUMNS,
    ) {
        Ok(sheet) => json!({
            "ok": true,
            "glyphs": sheet.metrics,
            "svg_content": sheet.svg,
        }),
        Err(error) => json!({"ok": false, "error": error}),
    }
}

/// Searches the documentation folders for passages that match.
///
/// Roots: `$RUNEBENDER_DOCS` (colon-separated) and
/// `~/.runebender/docs`. Every `.md`, `.txt` and `.html` file is split
/// into paragraphs; a paragraph scores one per query word it holds,
/// and the top five come back with their file. Plain and offline: a
/// model that reads the spec beats one that remembers it.
fn docs_search(query: &str) -> serde_json::Value {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return json!({ "ok": false, "error": "give a few words to look for" });
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(extra) = std::env::var_os("RUNEBENDER_DOCS") {
        roots.extend(std::env::split_paths(&extra));
    }
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".runebender").join("docs"));
    }
    let mut hits: Vec<(usize, String, String)> = Vec::new();
    let mut stack: Vec<PathBuf> = roots.iter().filter(|r| r.is_dir()).cloned().collect();
    let mut files = 0;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !matches!(ext, "md" | "txt" | "html" | "mdx") {
                continue;
            }
            let Ok(mut text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if ext == "html" {
                text = strip_html(&text);
            }
            files += 1;
            for para in text.split("\n\n") {
                let lower = para.to_lowercase();
                let score = words.iter().filter(|w| lower.contains(w.as_str())).count();
                if score > 0 {
                    let snippet: String = para.chars().take(600).collect();
                    hits.push((
                        score,
                        path.display().to_string(),
                        snippet.trim().to_string(),
                    ));
                }
            }
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.0));
    hits.truncate(5);
    json!({
        "ok": true,
        "files_searched": files,
        "roots": roots,
        "passages": hits.iter().map(|(score, file, text)| json!({ "score": score, "file": file, "text": text })).collect::<Vec<_>>(),
        "note": if files == 0 { "No documentation found. Put .md or .txt files under ~/.runebender/docs or set RUNEBENDER_DOCS." } else { "" },
    })
}

/// HTML as text: tags dropped, block ends as paragraph breaks, the
/// few entities a spec page uses decoded. Enough for a search hit to
/// read as prose.
fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    let mut skip_depth = 0_usize;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let lower = tag.to_lowercase();
                let name = lower
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("");
                if matches!(name, "script" | "style" | "nav" | "header" | "footer") {
                    if lower.starts_with('/') {
                        skip_depth = skip_depth.saturating_sub(1);
                    } else {
                        skip_depth += 1;
                    }
                } else if matches!(
                    name,
                    "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "pre" | "table" | "br"
                ) && !lower.starts_with('/')
                {
                    out.push_str("\n\n");
                } else if matches!(name, "td" | "th") && !lower.starts_with('/') {
                    out.push(' ');
                }
            }
            _ if in_tag => tag.push(ch),
            _ if skip_depth > 0 => {}
            _ => out.push(ch),
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// `agent call`: one tool, mapped onto the command it already is.
///
/// Arguments that cannot be read are a usage error; a tool result that is not ok is a failure.
fn agent_call(call: &AgentCallArgs) -> CommandResult {
    let input = match &call.args_file {
        Some(path) if path.as_os_str() == "-" => std::io::read_to_string(std::io::stdin()),
        Some(path) => std::fs::read_to_string(path),
        None => Ok(call.args.clone()),
    }
    .map_err(CliError::usage)?;
    let args: serde_json::Value = serde_json::from_str(&input)
        .map_err(|error| CliError::usage(format!("arguments: {error}")))?;
    let name = &call.name;
    let result = dispatch_call(
        name,
        call.font.as_deref(),
        call.session.as_deref(),
        &args,
        call.tool.as_deref(),
    );
    let ok = result.get("ok").and_then(|v| v.as_bool()).unwrap_or(true);
    let value = json!(agent::ToolResult {
        name: name.to_string(),
        ok,
        result
    });
    Ok(CommandOutput::json(value).with_code(if ok { exit::OK } else { exit::FAILED }))
}

/// Selects the explicitly requested transport; a failed live connection never uses disk.
pub(super) fn dispatch_call(
    name: &str,
    font: Option<&Path>,
    session: Option<&Path>,
    args: &serde_json::Value,
    tool: Option<&Path>,
) -> serde_json::Value {
    let inherited = std::env::var_os("RUNEBENDER_LIVE_SESSION").map(PathBuf::from);
    if let Some(session) = session.or(inherited.as_deref()) {
        #[cfg(unix)]
        return runebender::automation::live_socket::call(
            session,
            &agent::ToolCall {
                name: name.into(),
                arguments: args.clone(),
            },
        )
        .unwrap_or_else(|e| json!({"ok": false, "error": e.to_string()}));
        #[cfg(not(unix))]
        return json!({"ok": false, "error": format!("live sockets unsupported: {}", session.display())});
    }
    match font {
        Some(font) => agent_call_value(name, font, args, tool),
        None => json!({"ok": false, "error": "font or session required"}),
    }
}

/// Runs one tool call and returns what it gave back, as JSON with an
/// `ok` field. Every tool is a command of this binary, run through it.
pub(super) fn agent_call_value(
    name: &str,
    font: &Path,
    args: &serde_json::Value,
    tool: Option<&Path>,
) -> serde_json::Value {
    if !args.is_object() {
        return json!({"ok": false, "error": "arguments must be an object"});
    }
    if name == "project_info" {
        return project_info(font);
    }
    if name == "gf_config_inspect" {
        return runebender::workflows::google_fonts::inspect_config(font, args)
            .unwrap_or_else(|error| json!({"ok": false, "error": error}));
    }
    if name == "google_fonts_qa" {
        if args
            .get("glyphset")
            .is_some_and(|glyphset| !glyphset.is_string())
        {
            return json!({"ok": false, "error": "glyphset must be a string"});
        }
        use runebender::analysis::google_fonts::QaProfile;
        let profile = match args.get("profile") {
            None => QaProfile::default(),
            Some(value) => match serde_json::from_value(value.clone()) {
                Ok(profile) => profile,
                Err(_) => {
                    return json!({"ok":false,"error":"profile must be googlefonts, universal, opentype, or preflight"});
                }
            },
        };
        return document(font::qa::qa_font(
            font,
            args.get("glyphset").and_then(|value| value.as_str()),
            false,
            profile,
            font::qa::FailOn::Fail,
            None,
        ));
    }
    if name == "docs" {
        return docs_search(args.get("query").and_then(|v| v.as_str()).unwrap_or(""));
    }
    if name == "design_context" {
        let wanted = match args.get("layer") {
            None => None,
            Some(value) => match value.as_str() {
                Some(layer) => Some(layer),
                None => return json!({"ok": false, "error": "layer must be a string"}),
            },
        };
        let explicit_script = match args.get("script") {
            None => None,
            Some(value) => match value.as_str() {
                Some(script) => Some(script),
                None => return json!({"ok": false, "error": "script must be a string"}),
            },
        };
        let loaded = match load_master_project(font, None) {
            Ok((project, _, _, _)) => runebender::automation::context::load_for_project(
                Some(font),
                &project,
                explicit_script,
            ),
            Err(_) => {
                let scripts = match explicit_script {
                    Some(raw) if !raw.trim().eq_ignore_ascii_case("auto") => {
                        runebender::automation::script_context::resolve_explicit_scripts(raw)
                    }
                    _ => Ok(vec!["latn"]),
                };
                scripts.map(|scripts| {
                    let cache_dir =
                        runebender::automation::script_context::default_script_cache_dir();
                    let personal = runebender::automation::context::personal_dirs();
                    runebender::automation::context::load_with_scripts(
                        Some(font),
                        &scripts,
                        cache_dir.as_deref(),
                        &personal,
                    )
                })
            }
        };
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(error) => return json!({ "ok": false, "error": error }),
        };
        let files: Vec<_> = loaded
            .files
            .into_iter()
            .filter(|file| wanted.is_none_or(|layer| file.layer.name() == layer))
            .collect();
        return json!({ "ok": true,
            "precedence": runebender::automation::context::DESIGN_PRECEDENCE,
            "context_policy": runebender::automation::context::FONT_CONTEXT_TRUST,
            "detected_scripts": loaded.detected_scripts,
            "script_packs": loaded.script_packs,
            "files": runebender::automation::context::to_json(&files) });
    }
    let master = match args.get("master") {
        None => None,
        Some(value) => match value.as_u64().and_then(|v| usize::try_from(v).ok()) {
            Some(index) => Some(index),
            None => return json!({"ok": false, "error": "master must be a nonnegative integer"}),
        },
    };
    if args.get("glyphs").is_some_and(|v| {
        !v.as_array()
            .is_some_and(|a| a.iter().all(|n| n.is_string()))
    }) {
        return json!({"ok": false, "error": "glyphs must be an array of names"});
    }
    if args.get("layer").is_some_and(|v| !v.is_string()) {
        return json!({"ok": false, "error": "layer must be a string"});
    }
    let (mut project, source_id, source, master_index) = match load_master_project(font, master) {
        Ok(loaded) => loaded,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let mut result = agent_call_source(name, &mut project, source_id, &source, args, tool);
    if let Some(object) = result.as_object_mut() {
        object.insert("source".into(), json!(source));
        object.insert("master".into(), json!(master_index));
    }
    result
}

fn agent_call_source(
    name: &str,
    project: &mut Project,
    source_id: runebender::font::variable::SourceId,
    source: &Path,
    args: &serde_json::Value,
    tool: Option<&Path>,
) -> serde_json::Value {
    let glyphs = agent::glyph_list(args);
    let glyphs = (!glyphs.is_empty()).then_some(glyphs);
    let text = |key: &str| args.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let standalone_ufo = is_standalone_ufo_source(project, source);
    match name {
        "font_info" => font_info_from_project(project, source_id, source),
        "read_glyph" => match text("glyph") {
            Some(g) => runebender::analysis::glyph::read_project_glyph(
                project,
                source_id,
                &g,
                args.get("layer").and_then(|v| v.as_str()),
            ),
            None => json!({ "ok": false, "error": "glyph is required" }),
        },
        "analyze_glyph" => match text("glyph") {
            Some(g) => analyze_project_glyph(project, source_id, &g, args),
            None => json!({ "ok": false, "error": "glyph is required" }),
        },
        "proof" => {
            let opts = match runebender::automation::agent_proof::vision_options(args) {
                Ok(opts) => opts,
                Err(error) => return json!({"ok":false,"error":error}),
            };
            if opts.enabled() {
                let run = || -> Result<serde_json::Value, String> {
                    use runebender::analysis::vision::{Subject, scene};
                    let names = glyphs
                        .as_deref()
                        .ok_or("vision proofs require 1 to 24 explicit glyphs")?;
                    let scene = scene(
                        project,
                        source_id,
                        None,
                        args["layer"].as_str(),
                        Subject::Glyphs(names),
                        &opts,
                    )?;
                    Ok(json!({"ok":true,"scene":scene,"vision":opts}))
                };
                return run().unwrap_or_else(|error| json!({"ok":false,"error":error}));
            }
            if !standalone_ufo {
                return proof_project_svg(
                    project,
                    source_id,
                    glyphs,
                    args.get("layer").and_then(|v| v.as_str()),
                );
            }
            let out = std::env::temp_dir().join(format!(
                "runebender-proof-{}-{}.svg",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let mut result = document(proof(&ProofArgs {
                source: source.to_owned(),
                out: Some(out.clone()),
                glyphs,
                columns: PROOF_COLUMNS,
                annotate: vec![],
                compare_overlay: None,
                reference_glyph: None,
                contact_sheet: false,
                layer: text("layer"),
            }));
            if result["ok"] == true
                && let Ok(svg) = std::fs::read_to_string(&out)
            {
                result["svg_content"] = json!(svg);
            }
            // The page travels in the result; the scratch file has no other reader.
            let _ = std::fs::remove_file(&out);
            result
        }
        "propose_edits" => {
            let mut batch = args.clone();
            batch
                .as_object_mut()
                .expect("object validated")
                .remove("master");
            match serde_json::from_value::<runebender::font::edit_batch::EditBatch>(batch) {
                Ok(batch) if standalone_ufo => {
                    match runebender::formats::proposal_ufo::save_proposal(source, &batch) {
                        Ok(summary) => json!({"ok": true, "proposal": summary}),
                        Err(e) => json!({"ok": false, "error": e}),
                    }
                }
                Ok(batch) => {
                    match runebender::font::edit_batch::propose_project(project, source_id, &batch)
                    {
                        Ok(summary) => match project.save() {
                            Ok(()) => json!({"ok": true, "proposal": summary}),
                            Err(e) => json!({"ok": false, "error": e.to_string()}),
                        },
                        Err(e) => json!({"ok": false, "error": e}),
                    }
                }
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        "propose" => match (text("task"), text("model")) {
            (Some(task), Some(model)) => {
                let model_dir = graph_run::installed(None, false)
                    .into_iter()
                    .find(|(n, _)| *n == model)
                    .map(|(_, p)| p)
                    .unwrap_or_else(|| PathBuf::from(&model));
                let mut v = document(propose(&ProposeArgs {
                    task,
                    source: source.to_owned(),
                    model: Some(model_dir),
                    glyphs,
                    tool: tool.map(Path::to_path_buf),
                    rest: Vec::new(),
                }));
                // The per-point deltas are for a tool, not a model
                // reading prose; without them the result is a few
                // hundred characters instead of thousands.
                if let Some(rows) = v
                    .get_mut("report")
                    .and_then(|r| r.get_mut("glyphs"))
                    .and_then(|g| g.as_array_mut())
                {
                    for row in rows {
                        if let Some(o) = row.as_object_mut() {
                            o.remove("deltas");
                        }
                    }
                }
                if let Some(r) = v.get_mut("report").and_then(|r| r.as_object_mut()) {
                    r.remove("deltas");
                }
                v
            }
            _ => json!({ "ok": false, "error": "task and model are required" }),
        },
        "graph_run" => match text("file") {
            // Progress has no reader here; the result holds every node.
            Some(file) => document(graph_run(
                &GraphRunArgs {
                    file: file.into(),
                    font: source.to_owned(),
                    master: None,
                    glyphs,
                    tool: tool.map(Path::to_path_buf),
                    models: None,
                    force: false,
                    no_cache: false,
                    proposal_only: true,
                },
                &mut |_| {},
            )),
            None => json!({ "ok": false, "error": "file is required" }),
        },
        "proposal_list" => {
            if standalone_ufo {
                document(proposal_list(&ProposalListArgs {
                    source: source.to_owned(),
                }))
            } else {
                let list = proposal::list_project(project, source_id);
                json!({ "ok": true, "proposals": list })
            }
        }
        "proposal_discard" => match text("task") {
            Some(task) if standalone_ufo => document(proposal_discard(&ProposalDiscardArgs {
                source: source.to_owned(),
                task,
            })),
            Some(task) => match proposal::discard_project(project, source_id, &task) {
                Ok(count) => match project.save() {
                    Ok(()) => json!({ "ok": true, "task": task, "discarded": count }),
                    Err(error) => json!({ "ok": false, "error": error.to_string() }),
                },
                Err(error) => json!({ "ok": false, "error": error.to_string() }),
            },
            None => json!({ "ok": false, "error": "task is required" }),
        },
        other => json!({ "ok": false, "error": format!("no tool named {other}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_agent_tools_work_on_lilufo_sources() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("HeadlessAgent.lilufo.json");
        let doc = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Headless Agent",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "style": {
    "name": "Regular",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "O": {
      "unicodes": ["U+004F"],
      "origin": {
        "at": {},
        "width": 700,
        "contours": [{
          "id": "outer",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "bottom", [350, 0]],
            ["C", "right", [500, 0], [600, 150], [600, 350]],
            ["C", "top", [600, 550], [500, 700], [350, 700]],
            ["C", "left", [200, 700], [100, 550], [100, 350]],
            ["ZC", [100, 150], [200, 0]]
          ]
        }]
      }
    }
  }
}"#;
        std::fs::write(&path, doc).expect("write lilufo fixture");

        let info = agent_call_value("font_info", &path, &json!({}), None);
        assert_eq!(info["ok"], true, "{info:#}");
        assert_eq!(info["family"], "Headless Agent");
        assert_eq!(info["glyphs"], 1);

        let read = agent_call_value("read_glyph", &path, &json!({"glyph": "O"}), None);
        assert_eq!(read["ok"], true, "{read:#}");
        assert_eq!(read["contour_source_ids"], json!(["outer"]));
        let has_right = read["contours"][0]
            .as_array()
            .unwrap()
            .iter()
            .any(|pt| pt.get("source_id").and_then(|v| v.as_str()) == Some("outer.right"));
        assert!(has_right, "expected outer.right in {read:#}");

        let analysis = agent_call_value("analyze_glyph", &path, &json!({"glyph": "O"}), None);
        assert_eq!(analysis["ok"], true, "{analysis:#}");

        let proof = agent_call_value("proof", &path, &json!({"glyphs": ["O"]}), None);
        assert_eq!(proof["ok"], true, "{proof:#}");
        assert!(
            proof["svg_content"]
                .as_str()
                .is_some_and(|svg| svg.contains("<svg"))
        );

        let revision = read["revision"].as_str().unwrap();
        let proposed = agent_call_value(
            "propose_edits",
            &path,
            &json!({
                "task": "widen-o",
                "reason": "Move right side out by 20 units",
                "edits": [{
                    "glyph": "O",
                    "expected_revision": revision,
                    "operations": [
                        {"op": "move_node", "node": "outer.right", "dx": 20.0, "dy": 0.0}
                    ]
                }]
            }),
            None,
        );
        assert_eq!(proposed["ok"], true, "{proposed:#}");
        assert_eq!(proposed["proposal"]["task"], "widen-o");
        assert_eq!(proposed["proposal"]["glyphs"], json!(["O"]));
    }
}
