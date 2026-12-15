// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Running a [`NodeGraph`]: each node in order, skipping what has not
//! changed when its execution policy permits reuse.
//!
//! Core nodes run here. Tool nodes run the tool as a subprocess, the
//! way `runebender propose` does, so the model runtime never enters
//! this crate. A node's inputs are hashed before it runs: the values
//! typed into it, the hashes of the nodes it reads from, and for a
//! font or a layer the source files themselves. The hash and the
//! outputs are kept in a cache file beside the graph. A cacheable node
//! whose input hash and output content have not moved is skipped.
//! That is `ComfyUI`'s rule, with the cache on disk instead of in a server.
//!
//! Progress goes to a callback as [`Event`]s, so a shell shows them
//! per node and the command line prints them as lines.

use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::font::LayerView;
use crate::font::project::Project;
use crate::font::proposal;
use crate::font::variable::{GlyphLayerAddress, LayerId, SourceId};
use crate::helper_process;
use crate::workflows::graph::{Kind, NodeGraph, NodeType, Port, Registry, RowsInputEncoding};
use crate::workflows::process::{
    self, OutputStream, ProcessCancellation, ProcessLimits, ProcessOutcome,
};

/// A value on a wire, after a node ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RunValue {
    /// A UFO on disk.
    Source {
        /// Its path.
        path: PathBuf,
    },
    /// A model directory, with any adapters applied over it, each at
    /// a strength, in order.
    Model {
        /// Its path.
        path: PathBuf,
        /// Adapters over it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        adapters: Vec<(PathBuf, f64)>,
    },
    /// An adapter directory.
    Adapter {
        /// Its path.
        path: PathBuf,
    },
    /// Glyph names; empty means every drawn glyph.
    Glyphs {
        /// The names.
        names: Vec<String>,
    },
    /// A number.
    Number {
        /// The value.
        value: f64,
    },
    /// Yes or no.
    Flag {
        /// The value.
        value: bool,
    },
    /// Text.
    Text {
        /// The value.
        value: String,
    },
    /// A layer in a UFO.
    Layer {
        /// The UFO.
        source: PathBuf,
        /// The layer name.
        name: String,
    },
    /// Rows of a report.
    Rows {
        /// The rows.
        rows: Vec<Value>,
    },
    /// A file written.
    Path {
        /// Its path.
        path: PathBuf,
    },
}

impl RunValue {
    /// The text of a text value.
    fn text(&self) -> Option<&str> {
        match self {
            Self::Text { value } => Some(value),
            _ => None,
        }
    }

    /// Something to hash that stands for the value. A font or layer
    /// hashes its whole UFO so metadata, layer mappings, and component
    /// dependencies are covered as well as selected glyphs.
    fn fingerprint(&self, hasher: &mut impl Hasher) -> bool {
        match self {
            Self::Source { path } => {
                path.hash(hasher);
                hash_tree(path, hasher)
            }
            Self::Layer { source, name } => {
                source.hash(hasher);
                name.hash(hasher);
                hash_tree(source, hasher)
            }
            Self::Model { path, adapters } => {
                path.hash(hasher);
                let mut complete = hash_tree(path, hasher);
                for (dir, strength) in adapters {
                    dir.hash(hasher);
                    strength.to_bits().hash(hasher);
                    complete &= hash_tree(dir, hasher);
                }
                complete
            }
            Self::Adapter { path } => {
                path.hash(hasher);
                hash_tree(path, hasher)
            }
            Self::Glyphs { names } => {
                names.hash(hasher);
                true
            }
            Self::Number { value } => {
                value.to_bits().hash(hasher);
                true
            }
            Self::Flag { value } => {
                value.hash(hasher);
                true
            }
            Self::Text { value } => {
                value.hash(hasher);
                true
            }
            Self::Rows { rows } => {
                serde_json::to_vec(rows)
                    .expect("JSON rows can always be serialized")
                    .hash(hasher);
                true
            }
            Self::Path { path } => {
                path.hash(hasher);
                hash_file(path, hasher)
            }
        }
    }
}

/// The directory a UFO layer's glif files live in, from layercontents.
fn layer_dir(source: &Path, layer: &str) -> Option<PathBuf> {
    let text = std::fs::read_to_string(source.join("layercontents.plist")).ok()?;
    let value: plist::Value = plist::from_bytes(text.as_bytes()).ok()?;
    let pairs = value.as_array()?;
    for pair in pairs {
        let pair = pair.as_array()?;
        if pair.first()?.as_string()? == layer {
            return Some(source.join(pair.get(1)?.as_string()?));
        }
    }
    None
}

/// Hash every file under a source with its relative name and entry type.
/// A symlink or unreadable entry prevents reuse: following a directory
/// symlink could escape the UFO or form a cycle.
fn hash_tree(path: &Path, hasher: &mut impl Hasher) -> bool {
    let kind = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata.file_type(),
        Err(error) => {
            error.kind().hash(hasher);
            return false;
        }
    };
    if kind.is_symlink() {
        2_u8.hash(hasher);
        match std::fs::read_link(path) {
            Ok(target) => target.hash(hasher),
            Err(error) => error.kind().hash(hasher),
        }
        return false;
    }
    if kind.is_file() {
        0_u8.hash(hasher);
        return hash_file(path, hasher);
    }
    if !kind.is_dir() {
        3_u8.hash(hasher);
        return false;
    }
    1_u8.hash(hasher);
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    let mut entries: Vec<_> = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect();
    entries.sort_by(|a, b| a.as_ref().ok().cmp(&b.as_ref().ok()));
    entries.len().hash(hasher);
    let mut complete = true;
    for entry in entries {
        match entry {
            Ok(path) => {
                path.file_name().hash(hasher);
                complete &= hash_tree(&path, hasher);
            }
            Err(error) => {
                error.kind().hash(hasher);
                complete = false;
            }
        }
    }
    4_u8.hash(hasher);
    complete
}

/// Stream large model and executable files without holding them in memory.
fn hash_file(path: &Path, hasher: &mut impl Hasher) -> bool {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            "not a regular file".hash(hasher);
            return false;
        }
        Err(error) => {
            error.kind().hash(hasher);
            return false;
        }
    }
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            error.kind().hash(hasher);
            return false;
        }
    };
    let mut buf = [0_u8; 16 * 1024];
    let mut len = 0_u64;
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.write(&buf[..n]);
                len += n as u64;
            }
            Err(error) => {
                error.kind().hash(hasher);
                return false;
            }
        }
    }
    len.hash(hasher);
    true
}

/// How a node ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Ran, and gave its outputs.
    Ran,
    /// Nothing it reads changed since the cached run; outputs reused.
    Skipped,
    /// Ran and failed; nothing downstream ran.
    Failed,
    /// Not run because a node it reads from failed.
    Blocked,
}

/// What one node did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NodeResult {
    /// The node.
    pub id: u32,
    /// Its type.
    #[serde(rename = "type")]
    pub type_name: String,
    /// How it ended.
    pub status: Status,
    /// The input hash it ran with, as hex.
    pub hash: String,
    /// Its outputs by port.
    #[serde(default)]
    pub outputs: BTreeMap<String, RunValue>,
    /// What it said: a tool's JSON, a compare's rows, an error.
    #[serde(default)]
    pub report: Value,
    /// How long it took.
    pub seconds: f64,
}

/// The whole run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RunReport {
    /// Whether every node ran or was skipped.
    pub ok: bool,
    /// In run order.
    pub nodes: Vec<NodeResult>,
}

/// What the cache file beside the graph holds: the last result per
/// node, by id.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cache {
    #[serde(default)]
    version: u32,
    nodes: BTreeMap<u32, NodeResult>,
    #[serde(default)]
    output_fingerprints: BTreeMap<u32, BTreeMap<String, String>>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            version: 2,
            nodes: BTreeMap::new(),
            output_fingerprints: BTreeMap::new(),
        }
    }
}

/// The cache file for a graph file.
pub fn cache_path(graph: &Path) -> PathBuf {
    let name = graph
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("graph");
    graph.with_file_name(format!(".{name}.cache"))
}

/// A step the runner reports.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A node is about to run.
    Start {
        /// Which.
        id: u32,
        /// Its type.
        type_name: String,
        /// Its place, from 1, of how many.
        index: usize,
        /// How many nodes the run has.
        total: usize,
    },
    /// A tool reported progress inside a node.
    Progress {
        /// The node.
        id: u32,
        /// Done so far.
        done: usize,
        /// Of.
        total: usize,
        /// What it is on.
        label: String,
    },
    /// A node ended.
    End {
        /// Which.
        id: u32,
        /// How.
        status: Status,
        /// How long.
        seconds: f64,
        /// An error, when it failed.
        error: Option<String>,
    },
}

/// What a run is given.
pub struct RunContext<'a> {
    /// The designspace or UFO the Font node stands for.
    pub font: &'a Path,
    /// The master the Font node gives, by style name. The first when
    /// None.
    pub master: Option<&'a str>,
    /// The glyphs the Font node gives. Empty means all.
    pub glyphs: Vec<String>,
    /// Where `<tool>` binaries are: name to path. `font-ml` is looked
    /// up here first, then on PATH.
    pub tools: BTreeMap<String, PathBuf>,
    /// Where models live, for a Model node given a bare name.
    pub models_dir: Option<PathBuf>,
    /// Device passed to model tools that support it, such as
    /// `font-ml` (`auto`, `cpu`, `metal`, or `cuda[:n]`).
    pub device: Option<String>,
    /// Run every node, cache or not.
    pub force: bool,
    /// Where the cache lives. None keeps nothing.
    pub cache: Option<PathBuf>,
    /// Stops external children and prevents subsequent nodes from starting.
    /// Running core operations are not preempted and their effects are not undone.
    pub cancellation: ProcessCancellation,
    /// Per-external-node deadline and retained standard stream limits.
    pub process_limits: ProcessLimits,
    /// Hears every step.
    pub on_event: &'a mut dyn FnMut(Event),
}

impl fmt::Debug for RunContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunContext")
            .field("font", &self.font)
            .field("master", &self.master)
            .field("glyphs", &self.glyphs.len())
            .field("tools", &self.tools)
            .field("models_dir", &self.models_dir)
            .field("device", &self.device)
            .field("force", &self.force)
            .field("cache", &self.cache)
            .field("cancellation", &self.cancellation)
            .field("process_limits", &self.process_limits)
            .finish_non_exhaustive()
    }
}

/// A node's inputs, resolved: what came over a link or was typed.
struct Inputs {
    values: BTreeMap<String, RunValue>,
}

impl Inputs {
    fn get(&self, name: &str) -> Option<&RunValue> {
        self.values.get(name)
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(RunValue::text)
    }

    fn flag(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            RunValue::Flag { value } => Some(*value),
            _ => None,
        }
    }

    fn glyphs(&self, name: &str) -> Vec<String> {
        match self.get(name) {
            Some(RunValue::Glyphs { names }) => names.clone(),
            _ => Vec::new(),
        }
    }

    fn source(&self, name: &str) -> Option<&Path> {
        match self.get(name)? {
            RunValue::Source { path } => Some(path),
            _ => None,
        }
    }

    fn layer(&self, name: &str) -> Option<(&Path, &str)> {
        match self.get(name)? {
            RunValue::Layer { source, name } => Some((source, name)),
            _ => None,
        }
    }
}

/// A typed-in JSON value as a wire value, by the port's kind.
fn value_of(kind: Kind, value: &Value, models_dir: Option<&Path>) -> Option<RunValue> {
    Some(match kind {
        Kind::Number => RunValue::Number {
            value: value.as_f64()?,
        },
        Kind::Flag => RunValue::Flag {
            value: value.as_bool()?,
        },
        Kind::Text | Kind::Glyph => RunValue::Text {
            value: value.as_str()?.to_string(),
        },
        Kind::Glyphs => RunValue::Glyphs {
            names: match value {
                Value::String(s) => s
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect(),
                Value::Array(a) => a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect(),
                _ => return None,
            },
        },
        Kind::Source => RunValue::Source {
            path: PathBuf::from(value.as_str()?),
        },
        Kind::Model => RunValue::Model {
            path: resolve_model(value.as_str()?, models_dir),
            adapters: Vec::new(),
        },
        Kind::Adapter => RunValue::Adapter {
            path: resolve_model(value.as_str()?, models_dir),
        },
        Kind::Layer | Kind::FontVersion | Kind::Parameters => return None,
        Kind::Rows => RunValue::Rows {
            rows: value.as_array()?.clone(),
        },
        Kind::Path => RunValue::Path {
            path: PathBuf::from(value.as_str()?),
        },
    })
}

/// A model or adapter name as a path: a path that exists as it is,
/// else the first root that has a directory of that name, else under
/// the first root.
fn resolve_model(name: &str, models_dir: Option<&Path>) -> PathBuf {
    let direct = PathBuf::from(name);
    if direct.is_dir() {
        return direct;
    }
    let roots = model_roots(models_dir);
    for root in &roots {
        let candidate = root.join(name);
        if candidate.is_dir() {
            return candidate;
        }
    }
    match roots.first() {
        Some(dir) => dir.join(name),
        None => direct,
    }
}

/// The models directory: `$RUNEBENDER_MODELS`, else
/// `~/Runebender/models`. A visible folder, after `ComfyUI`, that a
/// person can open in Finder and drop a model into. Under it, models
/// sit by kind: `shapes/`, `bolden/`, `chat/`. Not under Documents,
/// which a cloud backup would sync.
pub fn default_models_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RUNEBENDER_MODELS").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Runebender").join("models"))
}

/// Where models lived before 0.1: `~/.runebender/models`. Still read,
/// never written to.
pub fn legacy_models_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let dir = PathBuf::from(home).join(".runebender").join("models");
    dir.is_dir().then_some(dir)
}

/// The folder a kind of model is written to: `<models>/<kind>`.
pub fn models_dir_for(kind: &str) -> Option<PathBuf> {
    default_models_dir().map(|d| d.join(kind))
}

/// A `draw` model the shapes tool can use, and the words it knows.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapesModel {
    /// The directory's name, which is the model's.
    pub name: String,
    /// The directory.
    pub path: PathBuf,
    /// The words it draws, from its manifest.
    pub words: Vec<String>,
    /// Spare word slots left for words learned later.
    pub spare: usize,
}

/// Reads one directory as a shapes model, if that is what it holds: a
/// `config.json` with the draw task in the box format, and a
/// `manifest.json` naming its words.
pub fn shapes_model_at(path: &Path) -> Option<ShapesModel> {
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(path.join("config.json")).ok()?).ok()?;
    if config.get("task").and_then(|v| v.as_str()) != Some("draw")
        || config.get("format").and_then(|v| v.as_str()) != Some("box")
    {
        return None;
    }
    if !path.join("weights.safetensors").is_file() {
        return None;
    }
    let manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(path.join("manifest.json")).ok()?).ok()?;
    let words = manifest
        .get("words")
        .and_then(|w| w.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|w| w.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let spare = manifest
        .get("spare")
        .and_then(|v| v.as_u64())
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    let name = path.file_name()?.to_str()?.to_string();
    Some(ShapesModel {
        name,
        path: path.to_path_buf(),
        words,
        spare,
    })
}

/// The words a UFO would teach a shapes model: one per glyph name,
/// before any `.suffix`, hyphens as spaces, in name order.
pub fn shape_words_in(ufo: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(ufo.join("glyphs")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.strip_suffix(".glif")?.to_string();
            let base = name
                .split('.')
                .next()
                .unwrap_or(&name)
                .replace(['-', '_'], " ");
            (!base.is_empty()).then_some(base)
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Every shapes model: those beside the font first (`<Font>.models/shapes/*`),
/// then the ones under the roots, one or two levels deep.
pub fn installed_shapes(first: Option<&Path>, beside: Option<&Path>) -> Vec<ShapesModel> {
    let mut found: Vec<ShapesModel> = Vec::new();
    let mut push = |m: ShapesModel| {
        if !found.iter().any(|f| f.path == m.path) {
            found.push(m);
        }
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(b) = beside {
        dirs.push(b.join("shapes"));
        dirs.push(b.to_path_buf());
    }
    for root in model_roots(first) {
        dirs.push(root.join("shapes"));
        dirs.push(root);
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if let Some(m) = shapes_model_at(&path) {
                push(m);
            }
        }
    }
    found
}

/// Every directory models and adapters are looked for in: `first`
/// (or the default directory), then each line of
/// `~/.runebender/model_paths`, then each entry of
/// `$RUNEBENDER_MODEL_PATHS`. The file is one path per line, `#`
/// comments allowed, `~` expanded: the same job as `ComfyUI`'s
/// `extra_model_paths.yaml`, in a form that needs no parser.
pub fn model_roots(first: Option<&Path>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = first.map(Path::to_path_buf).or_else(default_models_dir) {
        roots.push(dir);
    }
    if let Some(dir) = legacy_models_dir() {
        roots.push(dir);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expand = |line: &str| -> PathBuf {
        match (line.strip_prefix("~/"), &home) {
            (Some(rest), Some(h)) => h.join(rest),
            _ => PathBuf::from(line),
        }
    };
    if let Some(h) = &home
        && let Ok(text) = std::fs::read_to_string(h.join(".runebender").join("model_paths"))
    {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            roots.push(expand(line));
        }
    }
    if let Some(extra) = std::env::var_os("RUNEBENDER_MODEL_PATHS") {
        roots.extend(std::env::split_paths(&extra));
    }
    roots.dedup();
    roots
}

/// Every chat model directory with a runnable GGUF, sorted by name.
pub fn installed_chat_models(first: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for root in model_roots(first) {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // A GGUF carries its own tokenizer; `tokenizer.json` is only
            // needed by the older font-ml runtime and is no longer required.
            if super::llama_server::gguf_in(&path).is_none() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if found.iter().any(|(n, _)| n == name) {
                continue;
            }
            found.push((name.to_string(), path));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Every model directory (holding `config.json`) or adapter directory
/// (holding `adapter.json`) under the roots, by name, sorted. A name
/// found in two roots keeps the first.
pub fn installed(first: Option<&Path>, adapters: bool) -> Vec<(String, PathBuf)> {
    let marker = if adapters {
        "adapter.json"
    } else {
        "config.json"
    };
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for root in model_roots(first) {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        // A model sits directly under a root, or under a kind folder
        // such as `shapes/` or `bolden/`: one level deeper.
        let mut candidates: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.join(marker).is_file() {
                candidates.push(path);
            } else if path.is_dir()
                && let Ok(inner) = std::fs::read_dir(&path)
            {
                candidates.extend(
                    inner
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.join(marker).is_file()),
                );
            }
        }
        candidates.sort();
        for path in candidates {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if found.iter().any(|(n, _)| n == name) {
                continue;
            }
            found.push((name.to_string(), path));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Runs the graph. Validate first; this assumes the graph is sound
/// and reports a problem it meets as a failed node.
pub fn run(graph: &NodeGraph, registry: &Registry, ctx: &mut RunContext<'_>) -> RunReport {
    let order = match graph.order() {
        Ok(order) => order,
        Err(cycle) => {
            let error = crate::workflows::graph::Problem::Cycle {
                nodes: cycle.clone(),
            }
            .to_string();
            let nodes = cycle
                .into_iter()
                .filter_map(|id| graph.node(id))
                .map(|node| {
                    (ctx.on_event)(Event::End {
                        id: node.id,
                        status: Status::Failed,
                        seconds: 0.0,
                        error: Some(error.clone()),
                    });
                    failed(node.id, &node.type_name, &error, 0.0)
                })
                .collect();
            return RunReport { ok: false, nodes };
        }
    };
    let mut cache: Cache = ctx
        .cache
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if cache.version != 2 {
        cache = Cache::default();
    }
    let total = order.len();
    // Cache files survive rebuilds. Hash the running implementation once
    // so a rebuilt command cannot reuse results from old core behavior.
    let mut runtime_hasher = std::hash::DefaultHasher::new();
    let runtime_cacheable = match std::env::current_exe() {
        Ok(path) => hash_file(&path, &mut runtime_hasher),
        Err(error) => {
            error.kind().hash(&mut runtime_hasher);
            false
        }
    };
    let runtime_hash = runtime_hasher.finish();
    let mut results: BTreeMap<u32, NodeResult> = BTreeMap::new();
    let mut ok = true;
    for (index, id) in order.iter().copied().enumerate() {
        let Some(node) = graph.node(id) else {
            continue;
        };
        if ctx.cancellation.is_cancelled() {
            let result = failed(id, &node.type_name, "cancelled before node start", 0.0);
            (ctx.on_event)(Event::End {
                id,
                status: Status::Failed,
                seconds: 0.0,
                error: Some("cancelled before node start".into()),
            });
            cache.nodes.remove(&id);
            cache.output_fingerprints.remove(&id);
            results.insert(id, result);
            ok = false;
            continue;
        }
        let started = Instant::now();
        let Some(node_type) = registry.get(&node.type_name) else {
            let result = failed(node.id, &node.type_name, "unknown type", 0.0);
            (ctx.on_event)(Event::End {
                id,
                status: Status::Failed,
                seconds: 0.0,
                error: Some("unknown type".into()),
            });
            results.insert(id, result);
            ok = false;
            continue;
        };
        (ctx.on_event)(Event::Start {
            id,
            type_name: node.type_name.clone(),
            index: index + 1,
            total,
        });
        if node_type.execution.schema_version != 1 {
            let error = format!(
                "unsupported execution schema version {} for {}",
                node_type.execution.schema_version, node.type_name
            );
            let result = failed(id, &node.type_name, &error, 0.0);
            (ctx.on_event)(Event::End {
                id,
                status: Status::Failed,
                seconds: 0.0,
                error: Some(error),
            });
            cache.nodes.remove(&id);
            cache.output_fingerprints.remove(&id);
            results.insert(id, result);
            ok = false;
            continue;
        }

        // Gather inputs: links first, then typed values, then defaults.
        let mut values = BTreeMap::new();
        let mut blocked = false;
        let mut hasher = std::hash::DefaultHasher::new();
        let mut cacheable_inputs = runtime_cacheable;
        runtime_hash.hash(&mut hasher);
        node.type_name.hash(&mut hasher);
        match serde_json::to_vec(node_type) {
            Ok(definition) => definition.hash(&mut hasher),
            Err(_) => cacheable_inputs = false,
        }
        let external = node_type.tool() != "core";
        if external {
            let binary = ctx
                .tools
                .get(node_type.tool())
                .cloned()
                .or_else(|| find_on_path(node_type.tool()));
            match binary {
                Some(path) => {
                    path.hash(&mut hasher);
                    cacheable_inputs &= hash_file(&path, &mut hasher);
                }
                None => {
                    "missing tool".hash(&mut hasher);
                    cacheable_inputs = false;
                }
            }
        }
        if node.type_name.starts_with("font-ml.") {
            ctx.device.hash(&mut hasher);
        }
        for port in &node_type.inputs {
            let value = if let Some(link) = graph.link_into(id, &port.name) {
                match results.get(&link.from()) {
                    Some(up) if matches!(up.status, Status::Ran | Status::Skipped) => {
                        up.hash.hash(&mut hasher);
                        up.outputs.get(link.output()).cloned()
                    }
                    _ => {
                        blocked = true;
                        None
                    }
                }
            } else if let Some(v) = node.values.get(&port.name) {
                value_of(port.kind, v, ctx.models_dir.as_deref())
            } else if let Some(d) = &port.default {
                value_of(port.kind, d, ctx.models_dir.as_deref())
            } else {
                None
            };
            if let Some(v) = value {
                port.name.hash(&mut hasher);
                cacheable_inputs &= v.fingerprint(&mut hasher);
                values.insert(port.name.clone(), v);
            }
        }
        if matches!(node.type_name.as_str(), "core.source" | "core.master") {
            ctx.font.hash(&mut hasher);
            if ctx.font.is_file() {
                cacheable_inputs &= hash_file(ctx.font, &mut hasher);
            }
            if node.type_name == "core.source" {
                ctx.master.hash(&mut hasher);
                ctx.glyphs.hash(&mut hasher);
                match source_master(ctx) {
                    Ok(path) => {
                        path.hash(&mut hasher);
                        cacheable_inputs &= hash_tree(&path, &mut hasher);
                    }
                    Err(error) => {
                        error.hash(&mut hasher);
                        cacheable_inputs = false;
                    }
                }
            }
        }
        if blocked {
            cache.nodes.remove(&id);
            cache.output_fingerprints.remove(&id);
            let result = NodeResult {
                id,
                type_name: node.type_name.clone(),
                status: Status::Blocked,
                hash: String::new(),
                outputs: BTreeMap::new(),
                report: Value::Null,
                seconds: 0.0,
            };
            (ctx.on_event)(Event::End {
                id,
                status: Status::Blocked,
                seconds: 0.0,
                error: None,
            });
            results.insert(id, result);
            ok = false;
            continue;
        }
        let hash = format!("{:016x}", hasher.finish());

        // Cache reuse is governed by the declared execution policy and
        // by the current content of every retained output.
        let cached = cache.nodes.get(&id);
        if !ctx.force
            && !ctx.cancellation.is_cancelled()
            && node_type.execution.cacheable()
            && cacheable_inputs
            && let Some(c) = cached
            && c.hash == hash
            && c.status == Status::Ran
            && cache
                .output_fingerprints
                .get(&id)
                .is_some_and(|fingerprints| {
                    output_fingerprints(&c.outputs).is_some_and(|current| current == *fingerprints)
                })
        {
            let mut result = c.clone();
            result.status = Status::Skipped;
            result.seconds = 0.0;
            (ctx.on_event)(Event::End {
                id,
                status: Status::Skipped,
                seconds: 0.0,
                error: None,
            });
            results.insert(id, result);
            continue;
        }

        let inputs = Inputs { values };
        let outcome = run_node(node.id, node_type, &inputs, ctx);
        let seconds = started.elapsed().as_secs_f64();
        let result = match outcome {
            Ok((outputs, report)) => NodeResult {
                id,
                type_name: node.type_name.clone(),
                status: Status::Ran,
                hash: hash.clone(),
                outputs,
                report,
                seconds,
            },
            Err(e) => {
                ok = false;
                failed(id, &node.type_name, &e, seconds)
            }
        };
        (ctx.on_event)(Event::End {
            id,
            status: result.status,
            seconds,
            error: match &result.status {
                Status::Failed => result
                    .report
                    .get("error")
                    .and_then(Value::as_str)
                    .map(String::from),
                _ => None,
            },
        });
        if result.status == Status::Ran && node_type.execution.cacheable() && cacheable_inputs {
            let mut stored = result.clone();
            stored.status = Status::Ran;
            if let Some(fingerprints) = output_fingerprints(&result.outputs) {
                cache.nodes.insert(id, stored);
                cache.output_fingerprints.insert(id, fingerprints);
            } else {
                cache.nodes.remove(&id);
                cache.output_fingerprints.remove(&id);
            }
        } else {
            cache.nodes.remove(&id);
            cache.output_fingerprints.remove(&id);
        }
        results.insert(id, result);
    }
    if let Some(path) = &ctx.cache
        && let Ok(text) = serde_json::to_string(&cache)
    {
        // A cache that cannot be written is a slower next run, not
        // a failed one.
        let _ = std::fs::write(path, text);
    }
    RunReport {
        ok: ok && !ctx.cancellation.is_cancelled(),
        nodes: order.iter().filter_map(|id| results.remove(id)).collect(),
    }
}

/// Reject a workflow before execution if it contains foreground-writing or unknown nodes.
/// Local `font-ml` tasks retain their proposal-writer contract; this is not a sandbox
/// for an untrusted executable. Call before running agent-supplied workflows.
pub fn validate_proposal_workflow(graph: &NodeGraph) -> Result<(), String> {
    for node in &graph.nodes {
        if !matches!(
            node.type_name.as_str(),
            "core.source"
                | "core.master"
                | "core.model"
                | "core.adapter"
                | "core.layer"
                | "core.compose"
                | "core.compare"
                | "core.proof"
                | "core.note"
        ) && !node.type_name.starts_with("font-ml.")
        {
            return Err(format!(
                "{} is not allowed in a proposal-only workflow",
                node.type_name
            ));
        }
    }
    Ok(())
}

/// Content fingerprints for retained outputs. Missing or unreadable
/// artifacts prevent reuse, including when their paths stay the same.
fn output_fingerprints(outputs: &BTreeMap<String, RunValue>) -> Option<BTreeMap<String, String>> {
    let mut fingerprints = BTreeMap::new();
    for (name, value) in outputs {
        let mut hasher = std::hash::DefaultHasher::new();
        let complete = match value {
            RunValue::Layer { source, name } => {
                source.hash(&mut hasher);
                name.hash(&mut hasher);
                layer_dir(source, name).is_some_and(|dir| {
                    dir.join("contents.plist").is_file() && hash_tree(source, &mut hasher)
                })
            }
            _ => value.fingerprint(&mut hasher),
        };
        if !complete {
            return None;
        }
        fingerprints.insert(name.clone(), format!("{:016x}", hasher.finish()));
    }
    Some(fingerprints)
}

fn failed(id: u32, type_name: &str, error: &str, seconds: f64) -> NodeResult {
    NodeResult {
        id,
        type_name: type_name.to_string(),
        status: Status::Failed,
        hash: String::new(),
        outputs: BTreeMap::new(),
        report: json!({ "error": error }),
        seconds,
    }
}

/// The UFO the Font node stands for.
fn source_master(ctx: &RunContext<'_>) -> Result<PathBuf, String> {
    let project = Project::load(ctx.font)?;
    master_path(&project, ctx.master)
}

/// A master's UFO path by style name, or the first.
fn master_path(project: &Project, name: Option<&str>) -> Result<PathBuf, String> {
    if let Some(name) = name {
        return project
            .document_sources()
            .find(|source| source.name() == name)
            .map(|source| source.path().to_path_buf())
            .ok_or_else(|| {
                let names = project
                    .document_sources()
                    .map(|source| source.name())
                    .collect::<Vec<_>>();
                format!(
                    "no master named {name}; the family has: {}",
                    names.join(", ")
                )
            });
    }
    project
        .document_sources()
        .next()
        .map(|source| source.path().to_path_buf())
        .ok_or_else(|| "the family has no master".to_string())
}

/// Load a document operation that requires one unambiguous source.
///
/// A `core.source` value normally names one UFO selected from a family.
/// Typed graphs can also supply a Designspace path directly, so downstream
/// nodes must reject that ambiguity instead of silently choosing a master.
fn load_single_source(path: &Path) -> Result<(Project, SourceId), String> {
    let project = Project::load(path)?;
    let source = single_source_id(&project, path)?;
    Ok((project, source))
}

fn single_source_id(project: &Project, path: &Path) -> Result<SourceId, String> {
    let sources = project
        .document_sources()
        .map(|source| source.id())
        .collect::<Vec<_>>();
    match sources.as_slice() {
        [source] => Ok(*source),
        [] => Err(format!("{}: the document has no sources", path.display())),
        _ => Err(format!(
            "{}: expected one source, found {}; select a master before this node",
            path.display(),
            sources.len()
        )),
    }
}

type Outputs = BTreeMap<String, RunValue>;

/// Runs one node.
fn run_node(
    id: u32,
    node_type: &NodeType,
    inputs: &Inputs,
    ctx: &mut RunContext<'_>,
) -> Result<(Outputs, Value), String> {
    if ctx.cancellation.is_cancelled() {
        return Err("cancelled before node execution".into());
    }
    let mut out = Outputs::new();
    match node_type.name.as_str() {
        "core.source" => {
            let path = source_master(ctx)?;
            out.insert("source".into(), RunValue::Source { path: path.clone() });
            out.insert(
                "glyphs".into(),
                RunValue::Glyphs {
                    names: ctx.glyphs.clone(),
                },
            );
            Ok((out, json!({ "source": path, "glyphs": ctx.glyphs.len() })))
        }
        "core.master" => {
            let name = inputs.text("name").ok_or("name is required")?;
            let project = Project::load(ctx.font)?;
            let path = master_path(&project, Some(name))?;
            out.insert("source".into(), RunValue::Source { path: path.clone() });
            Ok((out, json!({ "source": path })))
        }
        "core.model" => {
            let path = match inputs.get("name") {
                Some(RunValue::Model { path, .. }) => path.clone(),
                Some(RunValue::Text { value }) => resolve_model(value, ctx.models_dir.as_deref()),
                _ => return Err("name is required".into()),
            };
            if !path.join("config.json").is_file() {
                return Err(format!("{}: not a model directory", path.display()));
            }
            out.insert(
                "model".into(),
                RunValue::Model {
                    path: path.clone(),
                    adapters: Vec::new(),
                },
            );
            Ok((out, json!({ "model": path })))
        }
        "core.adapter" => {
            let (path, mut adapters) = match inputs.get("model") {
                Some(RunValue::Model { path, adapters }) => (path.clone(), adapters.clone()),
                _ => return Err("model is required".into()),
            };
            let dir = match inputs.get("name") {
                Some(RunValue::Adapter { path }) => path.clone(),
                Some(RunValue::Text { value }) => resolve_model(value, ctx.models_dir.as_deref()),
                _ => return Err("name is required".into()),
            };
            if !dir.join("adapter.json").is_file() {
                return Err(format!("{}: not an adapter directory", dir.display()));
            }
            let strength = match inputs.get("strength") {
                Some(RunValue::Number { value }) => *value,
                _ => 1.0,
            };
            adapters.push((dir.clone(), strength));
            out.insert(
                "model".into(),
                RunValue::Model {
                    path: path.clone(),
                    adapters: adapters.clone(),
                },
            );
            Ok((out, json!({ "model": path, "adapters": adapters })))
        }
        "core.layer" => {
            let source = inputs.source("source").ok_or("source is required")?;
            let name = inputs.text("name").ok_or("name is required")?;
            let _ = load_single_source(source)?;
            if layer_dir(source, name).is_none() {
                return Err(format!("{}: no layer named {name}", source.display()));
            }
            out.insert(
                "layer".into(),
                RunValue::Layer {
                    source: source.to_path_buf(),
                    name: name.to_string(),
                },
            );
            Ok((out, json!({ "layer": name })))
        }
        "core.features" => {
            use crate::text::features;
            let source = inputs.source("source").ok_or("source is required")?;
            let (project, source_id) = load_single_source(source)?;
            let generated = features::generate_project(&project, source_id)
                .ok_or_else(|| format!("{}: source is not in the document", source.display()))?;
            let (path, included) = features::write(source, &generated, true)?;
            out.insert("path".into(), RunValue::Path { path: path.clone() });
            Ok((
                out,
                json!({
                    "path": path,
                    "included": included,
                    "classes": generated.classes,
                    "marks": generated.marks,
                    "bases": generated.bases,
                    "stacked": generated.stacked,
                }),
            ))
        }
        "core.compose" => {
            let source = inputs.source("source").ok_or("source is required")?;
            let only = inputs.glyphs("glyphs");
            let (mut project, source_id) = load_single_source(source)?;
            let plan = crate::font::compose::plan_project(
                &project,
                source_id,
                (!only.is_empty()).then_some(only.as_slice()),
            )
            .map_err(|error| error.to_string())?;
            let report = if plan.replacements.is_empty() {
                plan.report
            } else {
                proposal::write_composition_project(&mut project, source_id, plan)
                    .map_err(|error| error.to_string())?
            };
            if report.proposal.is_some() {
                project.save()?;
            }
            let rows: Vec<Value> = report
                .derived
                .iter()
                .map(|d| json!({ "glyph": d.glyph, "up_to_date": d.up_to_date, "components": d.components }))
                .chain(
                    report
                        .skipped
                        .iter()
                        .map(|(g, why)| json!({ "glyph": g, "why": why })),
                )
                .collect();
            out.insert(
                "layer".into(),
                RunValue::Layer {
                    source: source.to_path_buf(),
                    name: proposal::layer_name(crate::font::compose::TASK),
                },
            );
            out.insert("rows".into(), RunValue::Rows { rows });
            Ok((
                out,
                json!({
                    "proposed": report.proposed().len(),
                    "up_to_date": report.derived.iter().filter(|d| d.up_to_date).count(),
                    "skipped": report.skipped.len(),
                }),
            ))
        }
        "core.install" => {
            let (source, layer) = inputs.layer("layer").ok_or("layer is required")?;
            let task = proposal::task_of_layer(layer)
                .ok_or_else(|| format!("{layer} is not a proposal layer; install takes one"))?;
            let only = inputs.glyphs("glyphs");
            let keep = inputs.flag("keep_structure").unwrap_or(true);
            let (mut project, source_id) = load_single_source(source)?;
            let done = proposal::install_project(
                &mut project,
                source_id,
                task,
                (!only.is_empty()).then_some(only.as_slice()),
                keep,
            )
            .map_err(|e| e.to_string())?;
            project.save()?;
            let done = done.installed;
            let rows: Vec<Value> = done
                .installed
                .iter()
                .map(|g| json!({ "glyph": g, "installed": true }))
                .chain(
                    done.skipped
                        .iter()
                        .map(|(g, why)| json!({ "glyph": g, "installed": false, "why": why })),
                )
                .collect();
            out.insert("rows".into(), RunValue::Rows { rows });
            Ok((out, serde_json::to_value(&done).unwrap_or_default()))
        }
        "core.compare" => {
            let (source, layer) = inputs.layer("layer").ok_or("layer is required")?;
            let against = inputs.source("against").ok_or("against is required")?;
            let rows = compare_layer(source, layer, against)?;
            let n = rows.iter().filter(|r| r.get("model").is_some()).count();
            let mean = |key: &str| {
                let sum: f64 = rows.iter().filter_map(|r| r.get(key)?.as_f64()).sum();
                if n == 0 { 0.0 } else { sum / n as f64 }
            };
            let wins = rows
                .iter()
                .filter(|r| r.get("better").and_then(Value::as_bool) == Some(true))
                .count();
            let summary = json!({
                "glyphs": n,
                "model": mean("model"),
                "unchanged": mean("unchanged"),
                "shift": mean("shift"),
                "wins": wins,
            });
            out.insert("rows".into(), RunValue::Rows { rows });
            Ok((out, summary))
        }
        "core.proof" => {
            let (path, layer) = match (inputs.layer("layer"), inputs.source("source")) {
                (Some((s, l)), _) => (s, Some(l)),
                (None, Some(s)) => (s, None),
                (None, None) => return Err("source or layer is required".into()),
            };
            let (project, source) = load_single_source(path)?;
            let default_layer = project
                .document_source(source)
                .ok_or("source is not in the document")?
                .default_layer();
            let selected_layer = layer.map_or_else(
                || default_layer.clone(),
                |name| LayerId {
                    source,
                    name: name.to_owned(),
                },
            );
            let candidates = project
                .glyph_names()
                .filter(|name| project.document_layer(name, &selected_layer).is_some())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let mut names = Vec::new();
            for name in candidates {
                if layer.is_none() {
                    let address = GlyphLayerAddress {
                        glyph: name.clone(),
                        layer: default_layer.clone(),
                    };
                    if project
                        .document_layer_path(&address)
                        .map_err(|error| error.to_string())?
                        .is_empty()
                    {
                        continue;
                    }
                }
                names.push(name);
            }
            let sheet = proof_project(&project, source, &selected_layer, &names, 8)?;
            let out_path = match inputs.text("out") {
                Some(o) => PathBuf::from(o),
                None => path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(format!("proof-{id}.svg")),
            };
            std::fs::write(&out_path, sheet.svg)
                .map_err(|e| format!("{}: {e}", out_path.display()))?;
            out.insert(
                "path".into(),
                RunValue::Path {
                    path: out_path.clone(),
                },
            );
            Ok((out, json!({ "path": out_path, "glyphs": names.len() })))
        }
        "core.note" => Ok((out, Value::Null)),
        _ => run_tool_node(id, node_type, inputs, ctx),
    }
}

/// Runs a tool's task as a subprocess: `<tool> run <task> --<input>
/// <value>... --write --json`, forwarding its progress lines.
fn run_tool_node(
    id: u32,
    node_type: &NodeType,
    inputs: &Inputs,
    ctx: &mut RunContext<'_>,
) -> Result<(Outputs, Value), String> {
    let tool = node_type.tool();
    let task = node_type.task();
    let binary = ctx
        .tools
        .get(tool)
        .cloned()
        .or_else(|| find_on_path(tool))
        .ok_or_else(|| format!("{tool} is not installed"))?;
    let mut cmd = helper_process::command(&binary, &[]);
    cmd.arg("run").arg(task);
    let mut source: Option<PathBuf> = None;
    let mut rows_bytes = 0;
    for port in &node_type.inputs {
        let Some(value) = inputs.get(&port.name) else {
            continue;
        };
        // A port is `adapter_out`; its flag is `--adapter-out`, the
        // way clap spells them.
        let port = &Port {
            name: port.name.replace('_', "-"),
            ..port.clone()
        };
        match value {
            RunValue::Source { path } => {
                if port.name == "source" {
                    source = Some(path.clone());
                }
                cmd.arg(format!("--{}", port.name)).arg(path);
            }
            RunValue::Model { path, adapters } => {
                cmd.arg(format!("--{}", port.name)).arg(path);
                for (dir, strength) in adapters {
                    cmd.arg("--adapter")
                        .arg(format!("{}:{strength}", dir.display()));
                }
            }
            RunValue::Adapter { path } | RunValue::Path { path } => {
                cmd.arg(format!("--{}", port.name)).arg(path);
            }
            RunValue::Glyphs { names } => {
                if names.is_empty() {
                    cmd.arg("--all");
                } else {
                    for g in names {
                        cmd.arg("--glyph").arg(g);
                    }
                }
            }
            RunValue::Number { value } => {
                cmd.arg(format!("--{}", port.name)).arg(format!("{value}"));
            }
            RunValue::Flag { value } => {
                if *value {
                    cmd.arg(format!("--{}", port.name));
                }
            }
            RunValue::Text { value } => {
                cmd.arg(format!("--{}", port.name)).arg(value);
            }
            RunValue::Layer { name, .. } => {
                cmd.arg(format!("--{}", port.name)).arg(name);
            }
            RunValue::Rows { rows } => {
                if rows.len() > 4096 {
                    return Err(format!(
                        "{}: Rows input has {} rows; maximum is 4096",
                        port.name,
                        rows.len()
                    ));
                }
                let encoded = serde_json::to_string(rows)
                    .map_err(|error| format!("{}: cannot serialize Rows: {error}", port.name))?;
                rows_bytes += encoded.len();
                if rows_bytes > 64 * 1024 {
                    return Err(format!(
                        "Rows inputs total {rows_bytes} bytes; maximum is 65536"
                    ));
                }
                match node_type.execution.rows_input {
                    RowsInputEncoding::JsonArgument => {
                        cmd.arg(format!("--{}", port.name)).arg(encoded);
                    }
                    RowsInputEncoding::Unsupported => {
                        return Err(format!(
                            "{}: Rows input requires json_argument execution support",
                            port.name
                        ));
                    }
                }
            }
        }
    }
    if tool == "font-ml"
        && let Some(device) = &ctx.device
    {
        cmd.arg("--device").arg(device);
    }
    cmd.arg("--write").arg("--json");
    let output = process::run(
        &mut cmd,
        &[],
        ctx.process_limits,
        &ctx.cancellation,
        |stream, line| {
            if stream == OutputStream::Stderr
                && let Some((done, total, label)) = parse_progress(line)
            {
                (ctx.on_event)(Event::Progress {
                    id,
                    done,
                    total,
                    label: label.to_string(),
                });
            }
        },
    );
    // A host can cancel while the last progress callback is being delivered.
    // Do not publish or cache a detached candidate after that request.
    if ctx.cancellation.is_cancelled() {
        return Err("cancelled".into());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: Value = stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
        .unwrap_or_else(|| json!({ "raw": stdout.trim() }));
    match output.outcome {
        ProcessOutcome::Exited { success: true, .. } => {}
        ProcessOutcome::Exited { code, .. } => {
            let diagnostics = String::from_utf8_lossy(&output.stderr);
            let message = report
                .get("error")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| {
                    diagnostics
                        .lines()
                        .filter(|line| parse_progress(line).is_none())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
            return Err(format!(
                "{tool} {task} exited {}: {message}",
                code.unwrap_or(-1)
            ));
        }
        outcome => return Err(format!("{tool} {task}: {outcome}")),
    }
    let mut out = Outputs::new();
    for port in &node_type.outputs {
        match port.kind {
            Kind::Layer => {
                let Some(source) = source.clone() else {
                    continue;
                };
                // The tool names the layer in its report when it wrote
                // one; the task name is the fallback.
                let name = report
                    .get("proposal")
                    .and_then(|p| p.get("layer"))
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| proposal::layer_name(task));
                out.insert(port.name.clone(), RunValue::Layer { source, name });
            }
            Kind::Rows => {
                let rows = report
                    .get(&port.name)
                    .and_then(Value::as_array)
                    .cloned()
                    .ok_or_else(|| {
                        format!(
                            "{tool} {task}: declared Rows output {} is missing or is not an array",
                            port.name
                        )
                    })?;
                out.insert(port.name.clone(), RunValue::Rows { rows });
            }
            Kind::Path => {
                if let Some(p) = report.get(&port.name).and_then(Value::as_str) {
                    out.insert(
                        port.name.clone(),
                        RunValue::Path {
                            path: PathBuf::from(p),
                        },
                    );
                }
            }
            // A tool that writes a model or an adapter (train) names
            // the directory in its report under the port's name.
            Kind::Model => {
                if let Some(p) = report.get(&port.name).and_then(Value::as_str) {
                    out.insert(
                        port.name.clone(),
                        RunValue::Model {
                            path: PathBuf::from(p),
                            adapters: Vec::new(),
                        },
                    );
                }
            }
            Kind::Adapter => {
                if let Some(p) = report.get(&port.name).and_then(Value::as_str) {
                    out.insert(
                        port.name.clone(),
                        RunValue::Adapter {
                            path: PathBuf::from(p),
                        },
                    );
                }
            }
            _ => {}
        }
    }
    Ok((out, report))
}

/// `progress <done>/<total> <label>`, the line font-ml prints.
pub fn parse_progress(line: &str) -> Option<(usize, usize, &str)> {
    let rest = line.strip_prefix("progress ")?;
    let (count, label) = rest.split_once(' ').unwrap_or((rest, ""));
    let (done, total) = count.split_once('/')?;
    Some((done.parse().ok()?, total.parse().ok()?, label.trim()))
}

/// A binary by name on PATH, or `$RUNEBENDER_<NAME>`.
fn find_on_path(tool: &str) -> Option<PathBuf> {
    let var = format!("RUNEBENDER_{}", tool.to_uppercase().replace('-', "_"));
    if let Some(t) = std::env::var_os(&var).filter(|t| !t.is_empty()) {
        return Some(PathBuf::from(t));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(tool))
        .find(|candidate| candidate.is_file())
}

/// Render an eight-column proof from exact canonical layers and resolved component paths.
fn proof_project(
    project: &Project,
    source: SourceId,
    selected: &LayerId,
    names: &[String],
    columns: usize,
) -> Result<crate::formats::svg::ProofSheet, String> {
    if names.is_empty() {
        return Err("no glyph to draw".into());
    }
    let info = project
        .document_font_info(source)
        .ok_or("missing source font info")?;
    let resolved = info.metrics.resolved();
    let upm = resolved.units_per_em;
    let cell_w = upm * 1.2;
    let cell_h = upm * 1.4;
    let columns = columns.clamp(1, names.len());
    let rows = names.len().div_ceil(columns);
    use crate::ui::color::output::proof::{
        SVG_BASELINE, SVG_EXTENT, SVG_HEIGHT, SVG_INK, SVG_PAPER,
    };
    let mut svg = String::new();
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" \
         viewBox=\"0 0 {} {}\">\n<rect width=\"100%\" height=\"100%\" fill=\"{SVG_PAPER}\"/>\n",
        (cell_w * columns as f64 / 4.0).round(),
        (cell_h * rows as f64 / 4.0).round(),
        cell_w * columns as f64,
        cell_h * rows as f64
    ));
    let mut metrics = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let layer = project
            .document_layer(name, selected)
            .ok_or_else(|| format!("no glyph named {name}"))?;
        let path = project
            .document_layer_path(&GlyphLayerAddress {
                glyph: name.clone(),
                layer: selected.clone(),
            })
            .map_err(|error| error.to_string())?;
        let column = (index % columns) as f64;
        let row = (index / columns) as f64;
        let x0 = column * cell_w + upm * 0.1;
        let baseline = row * cell_h + upm * 1.05;
        let label = name
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        svg.push_str(&format!(
            "<text x=\"{x0}\" y=\"{}\" font-family=\"sans-serif\" \
             font-size=\"40\">{label}</text>\n",
            row * cell_h + 60.0
        ));
        let line = |y: f64, color: &str| {
            format!(
                "<line x1=\"{x0:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" \
                 stroke=\"{color}\" stroke-width=\"2\"/>\n",
                baseline - y,
                x0 + layer.width(),
                baseline - y
            )
        };
        svg.push_str(&line(0.0, SVG_BASELINE));
        svg.push_str(&line(resolved.ascender, SVG_EXTENT));
        svg.push_str(&line(resolved.descender, SVG_EXTENT));
        if let Some(x_height) = info.metrics.x_height {
            svg.push_str(&line(x_height, SVG_HEIGHT));
        }
        if let Some(cap_height) = info.metrics.cap_height {
            svg.push_str(&line(cap_height, SVG_HEIGHT));
        }
        svg.push_str(&format!(
            "<path transform=\"translate({x0:.1} {baseline:.1}) scale(1 -1)\" \
             d=\"{}\" fill=\"{SVG_INK}\"/>\n",
            path.to_svg()
        ));
        use kurbo::Shape as _;
        let bounds = path.bounding_box();
        let drawn = !path.is_empty();
        metrics.push(json!({
            "glyph": name,
            "advance": layer.width(),
            "lsb": if drawn { Some(bounds.x0.round()) } else { None },
            "rsb": if drawn { Some((layer.width() - bounds.x1).round()) } else { None },
            "bounds": if drawn { Some([bounds.x0, bounds.y0, bounds.x1, bounds.y1]) } else { None },
            "points": layer.contours().map(|contour| contour.points().count()).sum::<usize>(),
            "contours": layer.contours().count(),
            "components": layer.components().count(),
        }));
    }
    svg.push_str("</svg>\n");
    Ok(crate::formats::svg::ProofSheet { svg, metrics })
}

/// Scores a layer against a master drawn by hand.
///
/// For every glyph in the layer that the other master also has, with
/// the same point structure: the mean distance from each proposed
/// point to the hand-drawn one (`model`); the same for the foreground
/// the proposal came from (`unchanged`), which is the score of doing
/// nothing; and the same for the foreground moved by the mean offset
/// between the two masters over the glyphs that differ (`shift`), which is the
/// cheapest thing that is not nothing and the bar a model has to
/// clear. `better` is whether the proposal beat the shift.
pub fn compare_layer(source: &Path, layer: &str, against: &Path) -> Result<Vec<Value>, String> {
    if layer_dir(source, layer).is_none() {
        return Err(format!("{}: no layer named {layer}", source.display()));
    }
    let (project, source_id) = load_single_source(source)?;
    let (other, other_source) = load_single_source(against)?;
    compare_project_layer(&project, source_id, layer, &other, other_source)
}

fn compare_project_layer(
    project: &Project,
    source: SourceId,
    layer_name: &str,
    other: &Project,
    other_source: SourceId,
) -> Result<Vec<Value>, String> {
    let foreground = project
        .document_source(source)
        .ok_or("source is not in the document")?
        .default_layer();
    let target = other
        .document_source(other_source)
        .ok_or("comparison source is not in the document")?
        .default_layer();
    let proposed = LayerId {
        source,
        name: layer_name.to_owned(),
    };
    // The mean offset from foreground to the other master, over every
    // glyph drawn compatibly in both. A font-wide number, so it does
    // not peek at the glyphs being scored more than at the rest.
    let (mut sx, mut sy, mut n) = (0.0, 0.0, 0_usize);
    for name in project.glyph_names() {
        let Some(glyph) = project.document_layer(name, &foreground) else {
            continue;
        };
        let Some(target_layer) = other.document_layer(name, &target) else {
            continue;
        };
        if !proposal::compatible_layers(glyph, target_layer) {
            continue;
        }
        // A glyph still identical in both masters is work not done,
        // not a zero offset; it stays out of the mean.
        let moved = layer_points(glyph)
            .zip(layer_points(target_layer))
            .any(|(a, b)| (b.x - a.x).abs() >= 8.0 || (b.y - a.y).abs() >= 8.0);
        if !moved {
            continue;
        }
        for (a, b) in layer_points(glyph).zip(layer_points(target_layer)) {
            sx += b.x - a.x;
            sy += b.y - a.y;
            n += 1;
        }
    }
    let shift = if n == 0 {
        (0.0, 0.0)
    } else {
        (sx / n as f64, sy / n as f64)
    };
    let mut rows = Vec::new();
    for name in project.glyph_names() {
        let Some(glyph) = project.document_layer(name, &proposed) else {
            continue;
        };
        let Some(target_layer) = other.document_layer(name, &target) else {
            rows.push(json!({ "glyph": name, "why": "not in the other master" }));
            continue;
        };
        let before = project.document_layer(name, &foreground);
        if !proposal::compatible_layers(glyph, target_layer) {
            rows.push(json!({ "glyph": name, "why": "point structure differs" }));
            continue;
        }
        let model = mean_distance(glyph, target_layer, (0.0, 0.0));
        let before = before.filter(|before| proposal::compatible_layers(*before, target_layer));
        let unchanged = before.map(|before| mean_distance(before, target_layer, (0.0, 0.0)));
        let shifted = before.map(|before| mean_distance(before, target_layer, shift));
        rows.push(json!({
            "glyph": name,
            "points": layer_points(glyph).count(),
            "model": model,
            "unchanged": unchanged,
            "shift": shifted,
            "better": shifted.map(|s| model < s),
        }));
    }
    Ok(rows)
}

/// Mean distance between matching points of two structure-compatible
/// glyphs, with `a` moved by `offset` first.
fn layer_points(layer: LayerView<'_>) -> impl Iterator<Item = kurbo::Point> + '_ {
    layer
        .contours()
        .flat_map(|contour| contour.points().map(|point| point.position()))
}

fn mean_distance(a: LayerView<'_>, b: LayerView<'_>, offset: (f64, f64)) -> f64 {
    let mut sum = 0.0;
    let mut n = 0_usize;
    for (a, b) in layer_points(a).zip(layer_points(b)) {
        let (ax, ay) = (a.x + offset.0, a.y + offset.1);
        sum += ((ax - b.x).powi(2) + (ay - b.y).powi(2)).sqrt();
        n += 1;
    }
    if n == 0 { 0.0 } else { sum / n as f64 }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::font::project::SourceInput;
    use crate::workflows::graph::{NodeCachePolicy, NodeEffects, NodeExecution};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "runebender-graph-run-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn worker(scratch: &Scratch, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = scratch.0.join("worker");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    fn worker_node() -> NodeType {
        NodeType {
            name: "fixture.transform".into(),
            title: "Fixture".into(),
            help: String::new(),
            implemented: true,
            inputs: Vec::new(),
            outputs: Vec::new(),
            execution: NodeExecution::default(),
        }
    }

    fn fixture_context<'a>(
        scratch: &'a Scratch,
        binary: PathBuf,
        cache: Option<PathBuf>,
        on_event: &'a mut dyn FnMut(Event),
    ) -> RunContext<'a> {
        RunContext {
            font: &scratch.0,
            master: None,
            glyphs: Vec::new(),
            tools: BTreeMap::from([("fixture".into(), binary)]),
            models_dir: None,
            device: None,
            force: false,
            cache,
            cancellation: ProcessCancellation::default(),
            process_limits: ProcessLimits::default(),
            on_event,
        }
    }

    #[test]
    fn projector_only_folders_are_not_listed_as_chat_models() {
        let scratch = Scratch::new();
        let folder = scratch.0.join("runebender-projector-test");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("MMPROJ-F16.gguf"), b"x").unwrap();
        assert!(
            !installed_chat_models(Some(&scratch.0))
                .iter()
                .any(|(_, path)| *path == folder)
        );
        std::fs::write(folder.join("gemma-4-E4B.gguf"), b"x").unwrap();
        assert!(
            installed_chat_models(Some(&scratch.0))
                .iter()
                .any(|(_, path)| *path == folder)
        );
    }

    #[test]
    fn public_runner_reports_the_cycle_without_running_nodes_or_writing_cache() {
        let scratch = Scratch::new();
        let cache = scratch.0.join("cache.json");
        let mut graph = NodeGraph::default();
        let downstream = graph.add("core.layer", [0.0, 0.0]);
        let a = graph.add("core.layer", [0.0, 0.0]);
        let b = graph.add("core.layer", [0.0, 0.0]);
        graph.connect(a, "layer", downstream, "source");
        graph.connect(a, "layer", b, "source");
        graph.connect(b, "layer", a, "source");
        let mut events = Vec::new();
        let mut on_event = |event| events.push(event);
        let mut ctx = fixture_context(&scratch, PathBuf::new(), Some(cache.clone()), &mut on_event);
        let report = run(&graph, &Registry::core(), &mut ctx);
        assert!(!report.ok);
        let mut ids: Vec<_> = report.nodes.iter().map(|result| result.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, [a, b]);
        assert!(
            report
                .nodes
                .iter()
                .all(|result| result.status == Status::Failed
                    && result.report["error"].as_str().unwrap().contains("cycle:"))
        );
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| matches!(
            event,
            Event::End {
                status: Status::Failed,
                ..
            }
        )));
        assert!(!cache.exists());
    }

    #[cfg(unix)]
    #[test]
    fn default_and_font_writing_workers_run_each_time_and_unknown_versions_never_spawn() {
        let scratch = Scratch::new();
        let binary = worker(&scratch, "printf 'x' >> \"$0.calls\"; printf '{}\\n'");
        let calls = scratch.0.join("worker.calls");
        let cache = scratch.0.join("cache.json");
        let mut graph = NodeGraph::default();
        graph.add("fixture.transform", [0.0, 0.0]);
        let mut events = |_| {};
        let mut run_with = |node: NodeType| {
            let registry = Registry { types: vec![node] };
            let mut ctx =
                fixture_context(&scratch, binary.clone(), Some(cache.clone()), &mut events);
            run(&graph, &registry, &mut ctx)
        };

        let node = worker_node();
        assert_eq!(run_with(node.clone()).nodes[0].status, Status::Ran);
        assert_eq!(run_with(node.clone()).nodes[0].status, Status::Ran);
        assert_eq!(std::fs::read(&calls).unwrap(), b"xx");
        let mut mutator = node.clone();
        mutator.execution =
            NodeExecution::new(NodeCachePolicy::InputFingerprint, NodeEffects::WriteFont);
        assert_eq!(run_with(mutator.clone()).nodes[0].status, Status::Ran);
        assert_eq!(run_with(mutator).nodes[0].status, Status::Ran);
        assert_eq!(std::fs::read(&calls).unwrap(), b"xxxx");

        let mut future = node;
        future.execution.schema_version = 99;
        let report = run_with(future);
        assert!(!report.ok);
        assert!(
            report.nodes[0].report["error"]
                .as_str()
                .unwrap()
                .contains("schema version 99")
        );
        assert_eq!(std::fs::read(&calls).unwrap(), b"xxxx");
        let retained: Cache = serde_json::from_slice(&std::fs::read(cache).unwrap()).unwrap();
        assert!(retained.nodes.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn model_and_adapter_artifact_edits_reach_downstream_worker() {
        let scratch = Scratch::new();
        let model = scratch.0.join("model");
        std::fs::create_dir(&model).unwrap();
        std::fs::write(model.join("config.json"), b"{}").unwrap();
        std::fs::write(
            model.join("manifest.json"),
            br#"{"weights_sha256":"stale"}"#,
        )
        .unwrap();
        std::fs::write(model.join("weights.safetensors"), b"first").unwrap();
        let adapter = scratch.0.join("adapter");
        std::fs::create_dir(&adapter).unwrap();
        std::fs::write(adapter.join("adapter.json"), b"{}").unwrap();
        std::fs::write(adapter.join("adapter.safetensors"), b"first").unwrap();

        let binary = worker(&scratch, "printf 'x' >> \"$0.calls\"; printf '{}\\n'");
        let calls = scratch.0.join("worker.calls");
        let mut node = worker_node();
        node.execution = NodeExecution::new(
            NodeCachePolicy::InputFingerprint,
            NodeEffects::TrustedProcess,
        );
        node.inputs.push(Port {
            name: "model".into(),
            kind: Kind::Model,
            required: true,
            default: None,
            help: String::new(),
        });
        let registry = Registry {
            types: vec![
                crate::workflows::graph::core_types()
                    .into_iter()
                    .find(|node| node.name == "core.model")
                    .unwrap(),
                crate::workflows::graph::core_types()
                    .into_iter()
                    .find(|node| node.name == "core.adapter")
                    .unwrap(),
                node,
            ],
        };
        let mut graph = NodeGraph::default();
        let model_id = graph.add("core.model", [0.0, 0.0]);
        graph.node_mut(model_id).unwrap().values.insert(
            "name".into(),
            Value::String(model.to_string_lossy().into_owned()),
        );
        let adapter_id = graph.add("core.adapter", [100.0, 0.0]);
        graph.node_mut(adapter_id).unwrap().values.insert(
            "name".into(),
            Value::String(adapter.to_string_lossy().into_owned()),
        );
        graph.connect(model_id, "model", adapter_id, "model");
        let worker_id = graph.add("fixture.transform", [200.0, 0.0]);
        graph.connect(adapter_id, "model", worker_id, "model");
        let mut events = |_| {};
        let mut run_graph = || {
            let mut ctx = fixture_context(
                &scratch,
                binary.clone(),
                Some(scratch.0.join("cache.json")),
                &mut events,
            );
            run(&graph, &registry, &mut ctx)
        };
        let first = run_graph();
        assert!(first.ok, "{first:?}");
        assert_eq!(first.nodes[2].status, Status::Ran);
        let second = run_graph();
        assert_eq!(second.nodes[0].status, Status::Skipped);
        assert_eq!(second.nodes[1].status, Status::Skipped);
        assert_eq!(second.nodes[2].status, Status::Skipped);
        std::fs::write(model.join("weights.safetensors"), b"other").unwrap();
        let changed = run_graph();
        assert!(changed.ok, "{changed:?}");
        assert_eq!(changed.nodes[0].status, Status::Ran);
        assert_eq!(changed.nodes[1].status, Status::Ran);
        assert_eq!(changed.nodes[2].status, Status::Ran);
        assert_eq!(first.nodes[0].hash, changed.nodes[0].hash);
        assert_ne!(first.nodes[2].hash, changed.nodes[2].hash);
        std::fs::write(model.join("tokenizer.json"), b"changed tokenizer").unwrap();
        let extra_model = run_graph();
        assert_eq!(extra_model.nodes[2].status, Status::Ran);
        std::fs::write(adapter.join("extra.safetensors"), b"additional shard").unwrap();
        let extra_adapter = run_graph();
        assert!(extra_adapter.ok, "{extra_adapter:?}");
        assert_eq!(extra_adapter.nodes[0].status, Status::Skipped);
        assert_eq!(extra_adapter.nodes[1].status, Status::Ran);
        assert_eq!(extra_adapter.nodes[2].status, Status::Ran);
        assert_eq!(std::fs::read(calls).unwrap(), b"xxxx");
    }

    #[cfg(unix)]
    #[test]
    fn rows_inputs_are_bounded_and_require_opt_in_before_spawn() {
        let scratch = Scratch::new();
        let binary = worker(&scratch, "printf 'x' >> \"$0.calls\"; printf '{}\\n'");
        let mut node = worker_node();
        node.inputs.push(Port {
            name: "report_rows".into(),
            kind: Kind::Rows,
            required: true,
            default: None,
            help: String::new(),
        });
        let mut events = |_| {};
        let mut ctx = fixture_context(&scratch, binary, None, &mut events);
        let inputs = |rows| Inputs {
            values: BTreeMap::from([("report_rows".into(), RunValue::Rows { rows })]),
        };
        let unsupported = run_tool_node(1, &node, &inputs(vec![]), &mut ctx).unwrap_err();
        assert!(
            unsupported.contains("requires json_argument"),
            "{unsupported}"
        );
        node.execution.rows_input = RowsInputEncoding::JsonArgument;
        let count =
            run_tool_node(1, &node, &inputs(vec![Value::Null; 4097]), &mut ctx).unwrap_err();
        assert!(count.contains("maximum is 4096"), "{count}");
        let bytes = run_tool_node(
            1,
            &node,
            &inputs(vec![Value::String("a".repeat(65536))]),
            &mut ctx,
        )
        .unwrap_err();
        assert!(bytes.contains("maximum is 65536"), "{bytes}");
        node.inputs.push(Port {
            name: "other_rows".into(),
            kind: Kind::Rows,
            required: true,
            default: None,
            help: String::new(),
        });
        let aggregate = Inputs {
            values: BTreeMap::from([
                (
                    "report_rows".into(),
                    RunValue::Rows {
                        rows: vec![Value::String("a".repeat(32768))],
                    },
                ),
                (
                    "other_rows".into(),
                    RunValue::Rows {
                        rows: vec![Value::String("b".repeat(32768))],
                    },
                ),
            ]),
        };
        let total = run_tool_node(1, &node, &aggregate, &mut ctx).unwrap_err();
        assert!(total.contains("maximum is 65536"), "{total}");
        assert!(!scratch.0.join("worker.calls").exists());
    }

    #[cfg(unix)]
    #[test]
    fn declared_rows_output_requires_an_array() {
        let scratch = Scratch::new();
        let binary = worker(&scratch, "printf '{\"rows\":null}\\n'");
        let mut node = worker_node();
        node.outputs.push(Port {
            name: "rows".into(),
            kind: Kind::Rows,
            required: false,
            default: None,
            help: String::new(),
        });
        let mut events = |_| {};
        let mut ctx = fixture_context(&scratch, binary, None, &mut events);
        let inputs = Inputs {
            values: BTreeMap::new(),
        };
        let error = run_tool_node(1, &node, &inputs, &mut ctx).unwrap_err();
        assert!(error.contains("missing or is not an array"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn external_worker_preserves_progress_and_report_and_bounds_failures() {
        let scratch = Scratch::new();
        let binary = worker(
            &scratch,
            "printf 'progress 1/1 A\\n' >&2; printf '{\"answer\":42}\\n'",
        );
        let mut events = Vec::new();
        let mut on_event = |event| events.push(event);
        let mut ctx = RunContext {
            font: &scratch.0,
            master: None,
            glyphs: Vec::new(),
            tools: BTreeMap::from([("fixture".into(), binary)]),
            models_dir: None,
            device: None,
            force: true,
            cache: None,
            cancellation: ProcessCancellation::default(),
            process_limits: ProcessLimits {
                deadline: std::time::Duration::from_secs(2),
                stdout_bytes: 512,
                stderr_bytes: 512,
                ..ProcessLimits::default()
            },
            on_event: &mut on_event,
        };
        let node = worker_node();
        let inputs = Inputs {
            values: BTreeMap::new(),
        };
        let (_, report) = run_tool_node(7, &node, &inputs, &mut ctx).unwrap();
        assert_eq!(report["answer"], 42);
        worker(
            &scratch,
            "printf '{\"error\":\"fixture failure\"}\\n'; exit 7",
        );
        assert!(
            run_tool_node(7, &node, &inputs, &mut ctx)
                .unwrap_err()
                .contains("fixture failure")
        );
        for (body, expected) in [
            ("exec sleep 10", "deadline"),
            ("printf '%01024d' 0", "stdout"),
            ("printf '%01024d' 0 >&2", "stderr"),
        ] {
            worker(&scratch, body);
            ctx.process_limits.deadline = if expected == "deadline" {
                std::time::Duration::from_millis(200)
            } else {
                std::time::Duration::from_secs(2)
            };
            let started = Instant::now();
            let error = run_tool_node(7, &node, &inputs, &mut ctx).unwrap_err();
            assert!(
                error.contains(expected),
                "unexpected worker failure: {error}"
            );
            assert!(
                started.elapsed() < std::time::Duration::from_secs(3),
                "bounded worker did not terminate"
            );
        }
        assert!(events.iter().any(|event| matches!(event, Event::Progress { id: 7, done: 1, total: 1, label } if label == "A")), "worker progress did not reach the host");
    }

    #[cfg(unix)]
    #[test]
    fn cancelled_external_node_does_not_publish_cache_or_run_downstream() {
        let scratch = Scratch::new();
        let binary = worker(&scratch, "printf 'progress 1/2 A\\n' >&2; exec sleep 30");
        let cancellation = ProcessCancellation::default();
        let events = std::cell::RefCell::new(Vec::new());
        let mut on_event = |event| {
            if matches!(event, Event::Progress { id: 1, .. }) {
                cancellation.cancel();
            }
            events.borrow_mut().push(event);
        };
        let cache = scratch.0.join("cache.json");
        let mut ctx = RunContext {
            font: &scratch.0,
            master: None,
            glyphs: Vec::new(),
            tools: BTreeMap::from([("fixture".into(), binary)]),
            models_dir: None,
            device: None,
            force: true,
            cache: Some(cache.clone()),
            cancellation: cancellation.clone(),
            process_limits: ProcessLimits {
                deadline: std::time::Duration::from_secs(5),
                ..ProcessLimits::default()
            },
            on_event: &mut on_event,
        };
        let registry = Registry {
            types: vec![worker_node()],
        };
        let mut graph = NodeGraph::default();
        graph.add("fixture.transform", [0.0, 0.0]);
        graph.add("fixture.transform", [100.0, 0.0]);
        let report = run(&graph, &registry, &mut ctx);
        assert!(!report.ok);
        assert_eq!(report.nodes.len(), 2);
        let events = events.borrow();
        assert!(
            events.iter().any(|event| matches!(event, Event::Progress { id: 1, done: 1, total: 2, label } if label == "A")),
            "fixture did not reach the cancellation callback: {events:?}; nodes: {:?}", report.nodes
        );
        assert!(
            cancellation.is_cancelled(),
            "progress did not cancel the graph: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Start { id: 2, .. })),
            "downstream worker started after cancellation: {events:?}; nodes: {:?}",
            report.nodes
        );
        assert!(
            report
                .nodes
                .iter()
                .all(|node| node.status == Status::Failed && node.outputs.is_empty()),
            "cancelled graph retained candidate outputs: {:?}; events: {events:?}",
            report.nodes
        );
        assert!(
            report.nodes[1].report["error"]
                .as_str()
                .is_some_and(|error| error.contains("before node start")),
            "downstream failure was not a pre-start cancellation: {:?}; events: {events:?}",
            report.nodes
        );
        let cached: Cache = serde_json::from_slice(&std::fs::read(cache).unwrap()).unwrap();
        assert!(
            cached.nodes.is_empty(),
            "cancelled external output entered the cache"
        );
    }

    fn source_selection_project() -> Project {
        let document = crate::font::persistence::memory::designspace_from_str(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<designspace format="5.0">
  <axes>
    <axis name="Weight" tag="wght" minimum="400" default="400" maximum="700"/>
  </axes>
  <sources>
    <source filename="Regular.ufo" stylename="Regular">
      <location><dimension name="Weight" xvalue="400"/></location>
    </source>
    <source filename="Bold.ufo" stylename="Bold">
      <location><dimension name="Weight" xvalue="700"/></location>
    </source>
  </sources>
</designspace>"#,
        )
        .unwrap();
        Project::from_designspace(document, |filename| {
            Ok(SourceInput::from_font(
                norad::Font::new(),
                PathBuf::from(filename),
            ))
        })
        .unwrap()
    }

    #[test]
    fn progress_lines_parse() {
        assert_eq!(parse_progress("progress 3/40 H"), Some((3, 40, "H")));
        assert_eq!(parse_progress("progress 40/40"), Some((40, 40, "")));
        assert_eq!(parse_progress("wrote layer"), None);
    }

    #[test]
    fn typed_values_take_their_kind() {
        assert!(matches!(
            value_of(Kind::Glyphs, &json!("a, b"), None),
            Some(RunValue::Glyphs { names }) if names == ["a", "b"]
        ));
        assert!(matches!(
            value_of(Kind::Number, &json!(1.5), None),
            Some(RunValue::Number { value }) if value == 1.5
        ));
        assert!(value_of(Kind::Number, &json!("loud"), None).is_none());
        assert!(matches!(
            value_of(Kind::Model, &json!("m"), Some(Path::new("/models"))),
            Some(RunValue::Model { path, .. }) if path == Path::new("/models/m")
        ));
    }

    #[test]
    fn cache_sits_hidden_beside_the_file() {
        let p = cache_path(Path::new("/x/bolden.graph.json"));
        assert_eq!(p, Path::new("/x/.bolden.graph.json.cache"));
    }

    #[test]
    fn row_fingerprint_changes_when_a_report_value_changes() {
        let fingerprint = |rows| {
            let mut hasher = std::hash::DefaultHasher::new();
            RunValue::Rows { rows }.fingerprint(&mut hasher);
            hasher.finish()
        };
        assert_ne!(
            fingerprint(vec![json!({ "glyph": "H", "score": 1 })]),
            fingerprint(vec![json!({ "glyph": "H", "score": 2 })]),
        );
    }

    #[test]
    fn cached_artifact_fingerprint_changes_when_bytes_change_at_same_path() {
        let scratch = Scratch::new();
        let path = scratch.0.join("proof.svg");
        std::fs::write(&path, b"first").unwrap();
        let outputs = BTreeMap::from([("path".into(), RunValue::Path { path: path.clone() })]);
        let first = output_fingerprints(&outputs).unwrap();
        std::fs::write(&path, b"other").unwrap();
        assert_ne!(output_fingerprints(&outputs).unwrap(), first);
        std::fs::remove_file(path).unwrap();
        assert!(output_fingerprints(&outputs).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn source_fingerprint_refuses_a_directory_symlink_loop() {
        let scratch = Scratch::new();
        let source = scratch.0.join("Loop.ufo");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("fontinfo.plist"), b"info").unwrap();
        std::os::unix::fs::symlink(".", source.join("loop")).unwrap();
        let mut hasher = std::hash::DefaultHasher::new();
        assert!(!RunValue::Source { path: source }.fingerprint(&mut hasher));
    }

    #[test]
    fn master_selection_uses_canonical_source_views() {
        let project = source_selection_project();
        assert_eq!(
            master_path(&project, None).unwrap(),
            Path::new("Regular.ufo")
        );
        assert_eq!(
            master_path(&project, Some("Bold")).unwrap(),
            Path::new("Bold.ufo")
        );
        assert_eq!(
            master_path(&project, Some("Missing")).unwrap_err(),
            "no master named Missing; the family has: Regular, Bold"
        );
    }

    #[test]
    fn single_source_operations_reject_ambiguous_families() {
        let project = source_selection_project();
        assert_eq!(
            single_source_id(&project, Path::new("Family.designspace")).unwrap_err(),
            "Family.designspace: expected one source, found 2; select a master before this node"
        );

        let project = Project::from_source(SourceInput::from_font(
            norad::Font::new(),
            PathBuf::from("Regular.ufo"),
        ))
        .expect("valid source fixture");
        assert_eq!(
            single_source_id(&project, Path::new("Regular.ufo")).unwrap(),
            SourceId(0)
        );
    }

    fn comparison_glyph(name: &str, x: f64) -> norad::Glyph {
        let mut glyph = norad::Glyph::new(name);
        glyph.contours.push(norad::Contour::new(
            vec![
                norad::ContourPoint::new(x, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(x + 100.0, 0.0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(
                    x + 100.0,
                    100.0,
                    norad::PointType::Line,
                    false,
                    None,
                    None,
                ),
                norad::ContourPoint::new(x, 100.0, norad::PointType::Line, false, None, None),
            ],
            None,
        ));
        glyph
    }

    #[test]
    fn comparison_scores_canonical_layers_and_retains_the_shift_baseline() {
        let mut source = norad::Font::new();
        source
            .default_layer_mut()
            .insert_glyph(comparison_glyph("n", 0.0));
        source
            .layers
            .new_layer("com.runebender.proposal.test")
            .unwrap()
            .insert_glyph(comparison_glyph("n", 50.0));
        let source =
            Project::from_source(SourceInput::from_font(source, PathBuf::from("Regular.ufo")))
                .expect("valid source fixture");

        let mut target = norad::Font::new();
        target
            .default_layer_mut()
            .insert_glyph(comparison_glyph("n", 100.0));
        let target =
            Project::from_source(SourceInput::from_font(target, PathBuf::from("Bold.ufo")))
                .expect("valid source fixture");

        let rows = compare_project_layer(
            &source,
            SourceId(0),
            "com.runebender.proposal.test",
            &target,
            SourceId(0),
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["glyph"], "n");
        assert_eq!(rows[0]["points"], 4);
        assert_eq!(rows[0]["model"], 50.0);
        assert_eq!(rows[0]["unchanged"], 100.0);
        assert_eq!(rows[0]["shift"], 0.0);
        assert_eq!(rows[0]["better"], false);
    }

    #[test]
    fn proof_reads_selected_layers_and_component_fallback_canonically() {
        let mut font = norad::Font::new();
        font.font_info.ascender = Some(800.0);
        font.font_info.descender = Some(-200.0);
        let mut base = comparison_glyph("base", 0.0);
        base.width = 500.0;
        font.default_layer_mut().insert_glyph(base);
        let mut foreground = norad::Glyph::new("A");
        foreground.width = 600.0;
        foreground.components.push(norad::Component::new(
            norad::Name::new("base").unwrap(),
            norad::AffineTransform::default(),
            None,
        ));
        font.default_layer_mut().insert_glyph(foreground);
        let mut proposed = norad::Glyph::new("A");
        proposed.width = 640.0;
        proposed.components.push(norad::Component::new(
            norad::Name::new("base").unwrap(),
            norad::AffineTransform {
                x_scale: 1.25,
                y_scale: 0.75,
                x_offset: 40.0,
                y_offset: 20.0,
                ..Default::default()
            },
            None,
        ));
        font.layers
            .new_layer("preview")
            .unwrap()
            .insert_glyph(proposed);
        let project = Project::from_source(SourceInput::from_font(
            font,
            PathBuf::from("CanonicalProof.ufo"),
        ))
        .expect("valid source fixture");
        let expected = crate::formats::svg::proof_sheet_project(
            &project,
            SourceId(0),
            Some("preview"),
            &["A".into()],
            8,
        )
        .unwrap();
        let selected = LayerId {
            source: SourceId(0),
            name: "preview".into(),
        };
        let actual = proof_project(&project, SourceId(0), &selected, &["A".into()], 8).unwrap();
        assert_eq!(actual.svg, expected.svg, "canonical proof SVG changed");
        assert_eq!(
            actual.metrics, expected.metrics,
            "canonical proof metrics changed"
        );
    }

    #[test]
    fn compose_node_writes_only_a_canonical_proposal() {
        let scratch = Scratch::new();
        let path = scratch.0.join("Compose.ufo");
        let anchor = |name: &str, x, y| {
            norad::Anchor::new(x, y, Some(norad::Name::new(name).unwrap()), None, None)
        };
        let mut font = norad::Font::new();
        let mut base = norad::Glyph::new("A");
        base.width = 700.0;
        base.codepoints.insert('A');
        base.anchors.push(anchor("top", 350.0, 700.0));
        font.default_layer_mut().insert_glyph(base);
        let mut acute = norad::Glyph::new("acute");
        acute.codepoints.insert('\u{00B4}');
        acute.anchors.push(anchor("_top", 150.0, 560.0));
        font.default_layer_mut().insert_glyph(acute);
        let mut target = norad::Glyph::new("Aacute");
        target.codepoints.insert('\u{00C1}');
        font.default_layer_mut().insert_glyph(target);
        font.save(&path).unwrap();

        let node = NodeType {
            name: "core.compose".into(),
            title: "Compose".into(),
            help: String::new(),
            implemented: true,
            inputs: Vec::new(),
            outputs: Vec::new(),
            execution: NodeExecution::new(NodeCachePolicy::Never, NodeEffects::WriteFont),
        };
        let inputs = Inputs {
            values: BTreeMap::from([
                ("source".into(), RunValue::Source { path: path.clone() }),
                (
                    "glyphs".into(),
                    RunValue::Glyphs {
                        names: vec!["Aacute".into()],
                    },
                ),
            ]),
        };
        let mut events = |_| {};
        let mut context = RunContext {
            font: &path,
            master: None,
            glyphs: Vec::new(),
            tools: BTreeMap::new(),
            models_dir: None,
            device: None,
            force: true,
            cache: None,
            cancellation: ProcessCancellation::default(),
            process_limits: ProcessLimits::default(),
            on_event: &mut events,
        };
        context.cancellation.cancel();
        assert_eq!(
            run_node(7, &node, &inputs, &mut context).unwrap_err(),
            "cancelled before node execution"
        );
        let untouched = Project::load(&path).unwrap();
        assert!(
            matches!(
                proposal::find_project(&untouched, SourceId(0), crate::font::compose::TASK),
                Err(proposal::ProposalError::NoProposal { .. })
            ),
            "cancelled core node wrote a proposal"
        );
        context.cancellation = ProcessCancellation::default();
        let (outputs, report) = run_node(7, &node, &inputs, &mut context).unwrap();
        assert_eq!(report["proposed"], 1);
        assert_eq!(
            outputs["layer"],
            RunValue::Layer {
                source: path.clone(),
                name: proposal::layer_name(crate::font::compose::TASK),
            }
        );
        let project = Project::load(&path).unwrap();
        let source = project.source_id(0).unwrap();
        assert_eq!(
            proposal::find_project(&project, source, crate::font::compose::TASK)
                .unwrap()
                .glyphs,
            ["Aacute"]
        );
        assert_eq!(
            project
                .document_layer(
                    "Aacute",
                    &project.document_source(source).unwrap().default_layer()
                )
                .unwrap()
                .components()
                .count(),
            0,
            "compose node must not install into the foreground"
        );
    }
}
