// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared transport descriptions of existing automation operations.
//!
//! These contracts describe effects and selected result shapes; they do not grant
//! permission or replace the typed engine and application request validation.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::agent;

/// The host on which a tool is called.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSurface {
    /// A font loaded from disk by a headless command.
    Disk,
    /// An unsaved document owned by an editor process.
    Live,
}

/// Observable effects of a tool call, including effects outside the font.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ToolEffects {
    /// Whether the call may alter canonical font data or its proposal layers.
    pub mutates_document: bool,
    /// Whether the call may alter editor, graph, job, or connection state.
    pub mutates_session: bool,
    /// Whether the call may create, change, or remove files.
    pub writes_files: bool,
    /// Whether the call may execute a local model, script, or workflow program.
    pub runs_local_code: bool,
    /// Whether the call may discard or replace existing data or retained artifacts.
    pub destructive: bool,
    /// Whether exact retries are stable while a document and its retry receipt are retained.
    pub idempotent: bool,
    /// Whether the call can interact with open-ended local programs or output paths.
    pub open_world: bool,
}

impl ToolEffects {
    const fn read() -> Self {
        Self {
            mutates_document: false,
            mutates_session: false,
            writes_files: false,
            runs_local_code: false,
            destructive: false,
            idempotent: true,
            open_world: false,
        }
    }

    const fn document() -> Self {
        Self {
            mutates_document: true,
            idempotent: false,
            ..Self::read()
        }
    }

    const fn session() -> Self {
        Self {
            mutates_session: true,
            idempotent: false,
            ..Self::read()
        }
    }

    const fn file() -> Self {
        Self {
            writes_files: true,
            idempotent: false,
            open_world: true,
            ..Self::read()
        }
    }

    const fn destructive(self) -> Self {
        Self {
            destructive: true,
            ..self
        }
    }

    const fn idempotent(self) -> Self {
        Self {
            idempotent: true,
            ..self
        }
    }

    const fn local_code(self) -> Self {
        Self {
            runs_local_code: true,
            writes_files: true,
            destructive: true,
            open_world: true,
            ..self
        }
    }

    /// True when the operation has no known font, session, or filesystem mutation.
    pub const fn is_read_only(self) -> bool {
        !self.mutates_document
            && !self.mutates_session
            && !self.writes_files
            && !self.runs_local_code
    }
}

/// One existing tool with versioned transport metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDescriptor {
    /// The original argument schema and description, unchanged.
    pub tool: agent::Tool,
    /// Version of this descriptor's metadata contract.
    pub contract_version: u32,
    /// The host whose implementation the effects and result shape describe.
    pub surface: ToolSurface,
    /// Absent for an unrecognized operation; callers should omit effect claims.
    pub effects: Option<ToolEffects>,
    /// A concrete success-or-error result schema, when verified.
    pub output_schema: Option<Value>,
}

impl ToolDescriptor {
    /// MCP tool annotations derived from actual effects, or empty for an unknown operation.
    pub fn annotations(&self) -> Value {
        self.effects.map_or_else(
            || json!({}),
            |effects| {
                json!({
                    "readOnlyHint": effects.is_read_only(),
                    "destructiveHint": effects.destructive,
                    "idempotentHint": effects.idempotent,
                    "openWorldHint": effects.open_world,
                })
            },
        )
    }
}

/// Describe one existing tool without changing its input contract.
pub fn describe(tool: agent::Tool, surface: ToolSurface) -> ToolDescriptor {
    let effects = effects_for(&tool.name, surface);
    let output_schema = match (tool.name.as_str(), surface) {
        ("project_info" | "editor_connect", ToolSurface::Live) => Some(live_project_info_schema()),
        ("project_info", ToolSurface::Disk) => Some(disk_project_info_schema()),
        (name, ToolSurface::Disk) => {
            super::agent_graph::results::disk_response_schema(name).map(operation_result_schema)
        }
        ("editor_sessions", ToolSurface::Live) => Some(editor_sessions_schema()),
        ("export_proof", ToolSurface::Live) => Some(export_proof_schema()),
        ("trace_image_proposal", ToolSurface::Live) => Some(trace_image_proposal_schema()),
        ("graph_apply", ToolSurface::Live) => {
            super::agent_edit::results::response_schema("agent_apply").map(operation_result_schema)
        }
        (name, ToolSurface::Live) => super::agent_proof::success_schema(name)
            .map(result_schema)
            .or_else(|| {
                super::agent_edit::results::response_schema(name).map(operation_result_schema)
            })
            .or_else(|| super::agent_graph::results::response_schema(name).map(result_schema)),
    };
    ToolDescriptor {
        tool,
        contract_version: 1,
        surface,
        effects,
        output_schema,
    }
}

fn effects_for(name: &str, surface: ToolSurface) -> Option<ToolEffects> {
    let effects = match surface {
        ToolSurface::Disk => match name {
            "project_info" | "font_info" | "read_glyph" | "analyze_glyph" | "proposal_list"
            | "docs" | "design_context" | "google_fonts_qa" | "gf_config_inspect" => {
                ToolEffects::read()
            }
            "proof" => ToolEffects::file(),
            "propose" => ToolEffects::document().local_code(),
            "graph_run" => ToolEffects::file().local_code(),
            "propose_edits" => ToolEffects {
                mutates_document: true,
                ..ToolEffects::file()
            },
            "proposal_discard" => ToolEffects {
                mutates_document: true,
                ..ToolEffects::file().destructive()
            },
            _ => return None,
        },
        ToolSurface::Live => match name {
            "project_info" | "font_info" | "read_glyph" | "proof" | "proposal_list"
            | "editor_context" | "editor_commands" | "review_proof" | "glyph_inventory"
            | "design_context" | "analyze_glyph" | "analyze_font" | "spacing_scan"
            | "experiment_list" | "read_kerning" | "specimen" | "agent_receipt"
            | "proof_status" | "graph_discover" | "graph_snapshot" | "graph_status"
            | "graph_trace_status" | "graph_image" | "editor_sessions" | "gf_config_inspect"
            | "google_fonts_qa" => ToolEffects::read(),
            "editor_connect"
            | "editor_set_source"
            | "editor_open_glyph"
            | "editor_review"
            | "editor_select_points"
            | "editor_set_text"
            | "experiment_fork"
            | "proof_cancel"
            | "agent_cancel"
            | "graph_cancel"
            | "graph_trace_cancel" => ToolEffects::session(),
            "proof_start" => ToolEffects::session().idempotent(),
            "graph_mutate" => ToolEffects::session().destructive().idempotent(),
            "proof_release" | "graph_release" | "graph_trace_release" => {
                ToolEffects::session().destructive()
            }
            "graph_run" | "graph_trace" => ToolEffects::session().local_code().idempotent(),
            "experiment_kern" => ToolEffects::session().destructive(),
            "propose_edits" | "flag_glyph" | "trace_image_proposal" | "specimen_populate" => {
                ToolEffects::document()
            }
            "proposal_discard" => ToolEffects::document().destructive(),
            "proposal_install"
            | "experiment_apply"
            | "experiment_undo_apply"
            | "agent_history"
            | "graph_apply" => ToolEffects::document().destructive(),
            "agent_apply" => ToolEffects::document().destructive().idempotent(),
            "export_proof" => ToolEffects::file(),
            _ => return None,
        },
    };
    Some(effects)
}

/// Convert schema dialects for clients while keeping server validation in the tool.
pub fn published_schema(schema: &Value) -> Value {
    fn normalize(value: &Value, root: &Value, depth: usize) -> Value {
        let Some(node) = value.as_object() else {
            return value.clone();
        };
        let mut output = serde_json::Map::new();
        if depth < 64
            && let Some(reference) = node.get("$ref").and_then(Value::as_str)
            && let Some(target) = reference
                .strip_prefix('#')
                .and_then(|path| root.pointer(path))
            && let Value::Object(resolved) = normalize(target, root, depth + 1)
        {
            output = resolved;
        }
        for (key, value) in node {
            match key.as_str() {
                "$ref" | "$defs" | "$schema" | "not" | "uniqueItems" => {}
                "const" => {
                    output.insert("enum".into(), json!([value]));
                }
                "type" if value.is_array() => {
                    let types = value.as_array().expect("array type");
                    let mut concrete = types.iter().filter(|kind| **kind != "null");
                    match (concrete.next(), concrete.next()) {
                        (Some(kind), None) => {
                            output.insert(key.clone(), kind.clone());
                        }
                        _ => {
                            output.insert(
                                "anyOf".into(),
                                json!(
                                    types
                                        .iter()
                                        .filter(|kind| **kind != "null")
                                        .map(|kind| json!({"type":kind}))
                                        .collect::<Vec<_>>()
                                ),
                            );
                        }
                    }
                    if types.iter().any(|kind| kind == "null") {
                        output.insert("nullable".into(), json!(true));
                    }
                }
                "properties" | "patternProperties" => {
                    let properties = value.as_object().map(|properties| {
                        properties
                            .iter()
                            .map(|(name, shape)| (name.clone(), normalize(shape, root, depth)))
                            .collect()
                    });
                    output.insert(
                        key.clone(),
                        properties.map_or_else(|| value.clone(), Value::Object),
                    );
                }
                "anyOf" | "allOf" | "oneOf" => {
                    if let Some(items) = value.as_array() {
                        let items = items
                            .iter()
                            .map(|item| normalize(item, root, depth))
                            .collect();
                        output.insert(key.clone(), Value::Array(items));
                    }
                }
                "prefixItems" => {
                    if let Some(items) = value.as_array() {
                        let normalized: Vec<Value> = items
                            .iter()
                            .map(|item| normalize(item, root, depth))
                            .collect();
                        if let Some(first) = normalized.first() {
                            if normalized.iter().all(|item| item == first) {
                                output.insert("items".into(), first.clone());
                            } else {
                                output.insert("items".into(), json!({"anyOf": normalized}));
                            }
                        }
                    }
                }
                "items" | "additionalProperties" | "contains" => {
                    output.insert(key.clone(), normalize(value, root, depth));
                }
                _ => {
                    output.insert(key.clone(), value.clone());
                }
            }
        }
        Value::Object(output)
    }
    normalize(schema, schema, 0)
}

fn error_schema() -> Value {
    json!({
        "type":"object",
        "properties":{"ok":{"const":false},"error":{"type":"string"}},
        "required":["ok","error"],
        "additionalProperties":true
    })
}

fn result_schema(mut success: Value) -> Value {
    success["properties"]["ok"] = json!({"const":true});
    compose_result_schema(success, "oneOf")
}

fn operation_result_schema(response: Value) -> Value {
    // A completed operation can report ok=false and still carry a valid receipt or cancellation
    // outcome. Keep that typed body distinct from admission/transport failures.
    compose_result_schema(response, "anyOf")
}

fn compose_result_schema(mut response: Value, alternatives: &str) -> Value {
    // Generated references are document-relative (#/$defs/...), so definitions must live at
    // the result schema root rather than inside the response branch.
    let object = response
        .as_object_mut()
        .expect("tool result schemas are objects");
    let definitions = object.remove("$defs");
    let dialect = object.remove("$schema");
    let mut result = json!({"type":"object"});
    result[alternatives] = json!([response, error_schema()]);
    if let Some(definitions) = definitions {
        result["$defs"] = definitions;
    }
    if let Some(dialect) = dialect {
        result["$schema"] = dialect;
    }
    result
}

fn disk_project_info_schema() -> Value {
    result_schema(json!({
        "type":"object",
        "properties":{
            "ok":{"const":true},
            "project":{"type":"string"},
            "masters":{"type":"array","items":{
                "type":"object",
                "properties":{"index":{"type":"integer","minimum":0},
                    "name":{"type":"string"},"source":{"type":"string"}},
                "required":["index","name","source"],
                "additionalProperties":true
            }}
        },
        "required":["ok","project","masters"],
        "additionalProperties":true
    }))
}

fn live_project_info_schema() -> Value {
    result_schema(json!({
        "type":"object",
        "properties":{
            "ok":{"const":true},
            "live":{"const":true},
            "project":{"type":["string","null"]},
            "active_source":{"type":["integer","null"],"minimum":0},
            "sources":{"type":"array","items":{
                "type":"object",
                "properties":{
                    "index":{"type":"integer","minimum":0},
                    "id":{"type":"integer","minimum":0},
                    "path":{"type":"string"},
                    "name":{"type":"string"},
                    "location":{"type":"object"}
                },
                "required":["index","id","path","name","location"],
                "additionalProperties":true
            }},
            "document_epoch":{"type":"string"},
            "document_revision":{"type":"integer","minimum":0}
        },
        "required":["ok","live","project","active_source","sources","document_epoch"],
        "additionalProperties":true
    }))
}

fn editor_sessions_schema() -> Value {
    result_schema(json!({
        "type":"object",
        "properties":{
            "ok":{"const":true},
            "sessions":{"type":"array","items":{"type":"string"}},
            "connected":{"type":["string","null"]}
        },
        "required":["ok","sessions","connected"],
        "additionalProperties":true
    }))
}

fn export_proof_schema() -> Value {
    result_schema(json!({
        "type":"object",
        "properties":{
            "ok":{"const":true},
            "output":{"type":"string"},
            "bytes":{"type":"integer","minimum":0},
            "source_id":{"type":"integer","minimum":0},
            "document_epoch":{"type":"string"},
            "document_revision":{"type":"integer","minimum":0},
            "branch":{"type":["string","null"]}
        },
        "required":["ok","output","bytes","source_id","document_epoch",
            "document_revision","branch"],
        "additionalProperties":true
    }))
}

fn trace_image_proposal_schema() -> Value {
    result_schema(json!({
        "type":"object",
        "properties":{
            "ok":{"const":true},
            "mode":{"type":"string"},
            "profile":{"type":"string"},
            "task":{"type":"string"},
            "staged":{"type":"boolean"},
            "glyphs":{"type":"array","items":{"type":"object"}},
            "saved":{"const":false}
        },
        "required":["ok","mode","profile","task","staged","glyphs","saved"],
        "additionalProperties":true
    }))
}

fn trace_image_proposal_parameters() -> Value {
    serde_json::from_str(
        r#"{
            "type": "object",
            "properties": {
                "image_path": {"type": "string", "description": "Absolute or workspace-relative path to the local raster image (PNG/JPEG/WebP, up to 16 MiB)."},
                "mode": {"type": "string", "enum": ["single", "strip", "sheet", "specimen"], "default": "strip"},
                "source": {"type": "integer", "minimum": 0, "description": "Stable source ID from project_info."},
                "glyph": {"type": "string", "description": "Target glyph name (required for single, strip, and specimen modes)."},
                "codepoint": {"type": "integer", "minimum": 0, "maximum": 1114111, "description": "Optional Unicode scalar when populate=true creates a missing glyph slot."},
                "left_reference": {"type": "string", "description": "Left flanking reference glyph name in strip mode (e.g. 'H' or 'n')."},
                "right_reference": {"type": "string", "description": "Right flanking reference glyph name in strip mode (e.g. 'O' or 'o')."},
                "rows": {"type": "integer", "minimum": 1, "description": "Grid row count in sheet mode."},
                "cols": {"type": "integer", "minimum": 1, "description": "Grid column count in sheet mode."},
                "cells": {"type": "array", "description": "Target cells to trace in sheet mode.", "items": {"type": "object", "properties": {"row": {"type": "integer", "minimum": 0}, "col": {"type": "integer", "minimum": 0}, "glyph": {"type": "string"}, "lsb": {"type": "number"}, "rsb": {"type": "number"}}, "required": ["row", "col", "glyph"]}},
                "reference_cell": {"type": "object", "description": "Optional reference glyph cell inside the sheet for exact calibration.", "properties": {"row": {"type": "integer", "minimum": 0}, "col": {"type": "integer", "minimum": 0}, "glyph": {"type": "string"}}, "required": ["row", "col", "glyph"]},
                "crop_px": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "integer", "minimum": 0}, "description": "Specimen crop rectangle [x, y, width, height] in sheet pixels for specimen mode."},
                "sibling_boxes_px": {"type": "array", "items": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "integer", "minimum": 0}}, "description": "Neighbor glyph rectangles [x, y, width, height] whose leaked ink is masked out in specimen mode."},
                "baseline_y_px": {"type": "number", "description": "Baseline y coordinate in sheet pixels for specimen mode."},
                "px_per_upm": {"type": "number", "description": "Specimen scale in pixels per font unit for specimen mode (e.g. 0.1286)."},
                "restored_image_path": {"type": "string", "description": "Optional high-resolution restored master image (e.g. Nano Banana 1024px PNG/JPEG) calibrated to crop_px."},
                "standard": {"type": "string", "enum": ["font-garden", "google-fonts"], "description": "Design standard governing grid quantization (defaults to the open font's detected standard)."},
                "design_style": {"type": "string", "enum": ["organic", "geometric", "chamfered", "monoline"], "description": "Optional outline styling preference (overrides default trace mode when set)."},
                "trace_mode": {"type": "string", "enum": ["default", "regular", "smooth", "organic", "balanced", "smooth-g2", "line", "line-only"], "default": "default", "description": "img2bez output shape mode: default/regular (corners, straight lines, and curves), smooth/organic (all-smooth curves), smooth-g2 (G2 periodic spline), or line/line-only (straight lines)."},
                "keep_corner_deg": {"type": "number", "default": 180.0, "description": "Minimum turn angle in degrees that keeps a sharp corner in organic trace mode (defaults to 180.0 for all-smooth curves)."},
                "recover_valleys": {"type": "boolean", "description": "Enable optical valley deconvolution for severely ink-bled mid-gray notches (defaults to false so native img2bez photo de-texturing runs cleanly)."},
                "margin_px": {"type": "integer", "minimum": 0},
                "cell_inset_px": {"type": "integer", "minimum": 0},
                "baseline_ratio": {"type": "number"},
                "cap_height_ratio": {"type": "number"},
                "band_bottom": {"type": "number", "description": "Bottom font y in single mode (defaults to 0)."},
                "band_top": {"type": "number", "description": "Top font y in single mode (defaults to cap height)."},
                "lsb": {"type": "number", "description": "Default left sidebearing in font units (default 64)."},
                "rsb": {"type": "number", "description": "Default right sidebearing in font units (default 64)."},
                "profile": {"type": "string", "enum": ["clean", "wild", "photo"], "description": "img2bez source profile (defaults to 'photo' in specimen mode and 'clean' in strip/sheet/single modes)."},
                "invert": {"type": "boolean", "default": false},
                "filter_colored_guides": {"type": "boolean", "default": true, "description": "Strip colored non-ink guide lines (e.g. cyan baselines/grid) before tracing."},
                "task": {"type": "string", "description": "Unique proposal task name (defaults to 'trace_<glyph>' or 'trace_sheet')."},
                "reason": {"type": "string", "description": "Design intent recorded on the proposal or glyph note."},
                "stage": {"type": "boolean", "default": true, "description": "Stage traced glyphs via propose_edits when true (ignored when populate=true)."},
                "populate": {"type": "boolean", "default": false, "description": "Stream traced glyph(s) and calibrated grayscale LayerImage crop directly into empty/purple live Glyph Grid slots via specimen_populate."},
                "authorization": {"type": "string", "enum": ["user-approved"], "description": "Required when populate=true to confirm user-authorized foreground draft population."}
            },
            "required": ["image_path"],
            "additionalProperties": false
        }"#,
    )
    .expect("trace_image_proposal parameter schema is valid JSON")
}

/// Additional tools supplied by the live MCP host rather than the editor engine.
pub fn live_host_tools() -> Vec<agent::Tool> {
    vec![
        agent::Tool {
            name: "export_proof".into(),
            description: "Export an explicit live or branch glyph/text proof using Designbot. Writes a new PNG or PDF file; refuses overwrite. Does not save the font. Supply either glyphs or text, a new filename ending in .png or .pdf inside the host-configured proof directory, and the matching format.".into(),
            parameters: json!({"type":"object","properties":{"source":{"type":"integer","minimum":0},"expected_document_epoch":{"type":"string"},"branch":{"type":"string"},"layer":{"type":"string"},"glyphs":{"type":"array","items":{"type":"string"}},"text":{"type":"string"},"output":{"type":"string"},"format":{"enum":["png","pdf"]}},"required":["output","format"],"additionalProperties":false}),
        },
        agent::Tool {
            name: "trace_image_proposal".into(),
            description: "Trace a local PNG/raster image (such as a specimen crop, Nano Banana generated strip, single glyph, or batch contact sheet) in-process with img2bez, calibrate it to the open master's font metrics, return per-glyph curve_audit diagnostics, and either stage purple draft proposals or stream directly into empty/purple Glyph Grid slots when populate=true. Never saves the font. Mode 'specimen' crops and traces a calibrated specimen box (with optional sibling_boxes_px masking, valley deconvolution, and restored_image_path); mode 'strip' calibrates [left_ref] [target] [right_ref] automatically from flanking reference glyphs; mode 'sheet' batch-traces multiple grid cells; mode 'single' fits an isolated glyph into a vertical band.".into(),
            parameters: trace_image_proposal_parameters(),
        },
        agent::Tool {
            name: "editor_sessions".into(),
            description: "List local editor endpoint paths. Connect to inspect the project. Never assume a different window is the requested font.".into(),
            parameters: json!({"type":"object", "properties":{}}),
        },
        agent::Tool {
            name: "editor_connect".into(),
            description: "Connect this agent to a listed editor endpoint and return its live project/source information. Opening another font closes the old connection; reconnect explicitly.".into(),
            parameters: json!({"type":"object", "properties":{"session":{"type":"string"}}, "required":["session"]}),
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::automation::live;
    use crate::font::project::Project;

    #[test]
    fn every_published_tool_has_effect_metadata() {
        let disk = agent::tools();
        let live = live::tools();
        let host = live_host_tools();
        for (surface, tools) in [
            (ToolSurface::Disk, &disk),
            (ToolSurface::Live, &live),
            (ToolSurface::Live, &host),
        ] {
            let names: BTreeSet<_> = tools.iter().map(|tool| tool.name.as_str()).collect();
            assert_eq!(names.len(), tools.len());
            for tool in tools {
                let descriptor = describe(tool.clone(), surface);
                assert!(
                    descriptor.effects.is_some(),
                    "unknown {surface:?} tool: {}",
                    tool.name
                );
                assert_eq!(descriptor.tool, *tool);
            }
        }
    }

    #[test]
    fn effects_distinguish_surface_and_destructive_operations() {
        let find = |name: &str, surface| {
            let tools = match surface {
                ToolSurface::Disk => agent::tools(),
                ToolSurface::Live => live::tools().into_iter().chain(live_host_tools()).collect(),
            };
            describe(
                tools.into_iter().find(|tool| tool.name == name).unwrap(),
                surface,
            )
        };
        assert!(
            !find("proof", ToolSurface::Disk)
                .effects
                .unwrap()
                .is_read_only()
        );
        assert!(
            find("proof", ToolSurface::Live)
                .effects
                .unwrap()
                .is_read_only()
        );
        assert!(
            find("graph_run", ToolSurface::Live)
                .effects
                .unwrap()
                .open_world
        );
        assert!(
            !find("editor_connect", ToolSurface::Live)
                .effects
                .unwrap()
                .is_read_only()
        );
        for name in ["proposal_discard", "proof_release", "graph_release"] {
            assert!(find(name, ToolSurface::Live).effects.unwrap().destructive);
        }
        assert_eq!(
            find("project_info", ToolSurface::Disk).annotations()["openWorldHint"],
            false
        );
    }

    #[test]
    fn unknown_tool_does_not_claim_safety_or_result_shape() {
        let unknown = describe(
            agent::Tool {
                name: "future_tool".into(),
                description: String::new(),
                parameters: json!({}),
            },
            ToolSurface::Live,
        );
        assert_eq!(unknown.effects, None);
        assert_eq!(unknown.annotations(), json!({}));
        assert_eq!(unknown.output_schema, None);
    }

    #[test]
    fn concrete_result_schemas_have_success_and_error_branches() {
        for (name, surface) in [
            ("project_info", ToolSurface::Disk),
            ("project_info", ToolSurface::Live),
            ("editor_connect", ToolSurface::Live),
            ("editor_sessions", ToolSurface::Live),
            ("export_proof", ToolSurface::Live),
        ] {
            let descriptor = describe(
                agent::Tool {
                    name: name.into(),
                    description: String::new(),
                    parameters: json!({}),
                },
                surface,
            );
            let schema = descriptor.output_schema.unwrap();
            assert_eq!(schema["type"], "object");
            assert_eq!(schema["oneOf"][0]["properties"]["ok"]["const"], true);
            assert_eq!(schema["oneOf"][1]["properties"]["error"]["type"], "string");
            assert_eq!(schema["oneOf"][0]["additionalProperties"], true);
        }
    }

    #[test]
    fn generated_result_definitions_resolve_after_transport_error_composition() {
        fn inspect_references(node: &Value, root: &Value, count: &mut usize) {
            match node {
                Value::Object(object) => {
                    if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
                        let pointer = reference.strip_prefix('#').expect("only local definitions");
                        assert!(
                            root.pointer(pointer).is_some(),
                            "unresolved schema reference {reference}"
                        );
                        *count += 1;
                    }
                    for value in object.values() {
                        inspect_references(value, root, count);
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        inspect_references(value, root, count);
                    }
                }
                _ => {}
            }
        }

        let mut references = 0;
        for tool in live::tools() {
            if !(tool.name.starts_with("proof_")
                || tool.name.starts_with("agent_")
                || tool.name.starts_with("graph_"))
            {
                continue;
            }
            let descriptor = describe(tool, ToolSurface::Live);
            let schema = descriptor
                .output_schema
                .unwrap_or_else(|| panic!("missing output schema for {}", descriptor.tool.name));
            assert_eq!(schema["type"], "object");
            inspect_references(&schema, &schema, &mut references);
        }
        assert!(
            references > 0,
            "operation payloads have concrete nested definitions"
        );
    }

    #[test]
    fn operational_failures_keep_their_receipts_and_cancellation_shapes() {
        let contract = |name: &str, surface| {
            describe(
                agent::Tool {
                    name: name.into(),
                    description: String::new(),
                    parameters: json!({}),
                },
                surface,
            )
            .output_schema
            .unwrap()
        };
        for name in [
            "agent_apply",
            "agent_receipt",
            "agent_history",
            "agent_cancel",
            "graph_apply",
        ] {
            let schema = contract(name, ToolSurface::Live);
            let body = &schema["anyOf"][0];
            assert_eq!(body["properties"]["ok"]["type"], "boolean");
            assert!(body["properties"]["ok"].get("const").is_none());
            let field = if name == "agent_cancel" {
                "cancellation_status"
            } else {
                "receipt"
            };
            assert!(body["required"].as_array().unwrap().contains(&json!(field)));
        }
        assert_eq!(
            contract("graph_apply", ToolSurface::Live),
            contract("agent_apply", ToolSurface::Live)
        );
        let disk = contract("graph_run", ToolSurface::Disk);
        assert_eq!(disk["anyOf"][0]["properties"]["ok"]["type"], "boolean");
        for field in ["file", "font", "nodes"] {
            assert!(
                disk["anyOf"][0]["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(field))
            );
        }
        assert_ne!(disk, contract("graph_run", ToolSurface::Live));
    }

    // Check the currently emitted fields rather than accepting a generic object contract.
    fn assert_fixture_matches_declared_shape(schema: &Value, value: &Value) {
        let branch = if value["ok"] == true { 0 } else { 1 };
        let shape = &schema["oneOf"][branch];
        for name in shape["required"].as_array().unwrap() {
            let name = name.as_str().unwrap();
            assert!(value.get(name).is_some(), "missing required field {name}");
        }
        for (name, expected) in shape["properties"].as_object().unwrap() {
            let Some(actual) = value.get(name) else {
                continue;
            };
            if let Some(constant) = expected.get("const") {
                assert_eq!(actual, constant, "wrong constant for {name}");
            }
            let types = match &expected["type"] {
                Value::String(kind) => vec![kind.as_str()],
                Value::Array(kinds) => kinds.iter().map(|kind| kind.as_str().unwrap()).collect(),
                _ => continue,
            };
            assert!(
                types.iter().any(|kind| match *kind {
                    "string" => actual.is_string(),
                    "integer" => actual.is_i64() || actual.is_u64(),
                    "array" => actual.is_array(),
                    "object" => actual.is_object(),
                    "null" => actual.is_null(),
                    other => panic!("fixture helper does not support {other}"),
                }),
                "wrong type for {name}: {actual}"
            );
        }
    }

    #[test]
    fn result_contracts_fit_current_success_and_error_payloads() {
        let mut project = Project::new_font("never-saved.ufo".into());
        let mut live_info = live::call(&mut project, "project_info", &json!({}));
        assert_eq!(live_info["ok"], true);
        // The socket attaches the endpoint lifetime after the Project adapter responds.
        live_info["document_epoch"] = json!("epoch");
        let cases = [
            (
                "project_info",
                ToolSurface::Disk,
                json!({"ok":true,"project":"/font.designspace","masters":[
                    {"index":0,"name":"Regular","source":"/Regular.ufo"}]}),
            ),
            ("project_info", ToolSurface::Live, live_info.clone()),
            // Connect returns project_info from the selected endpoint.
            ("editor_connect", ToolSurface::Live, live_info),
            (
                "editor_sessions",
                ToolSurface::Live,
                json!({"ok":true,"sessions":["/tmp/editor.sock"],"connected":null}),
            ),
            (
                "export_proof",
                ToolSurface::Live,
                json!({"ok":true,"output":"/tmp/proof.png","bytes":8192,"source_id":0,
                    "document_epoch":"epoch","document_revision":4,"branch":null}),
            ),
        ];
        for (name, surface, success) in cases {
            let schema = describe(
                agent::Tool {
                    name: name.into(),
                    description: String::new(),
                    parameters: json!({}),
                },
                surface,
            )
            .output_schema
            .unwrap();
            assert_fixture_matches_declared_shape(&schema, &success);
            assert_fixture_matches_declared_shape(
                &schema,
                &json!({"ok":false,"error":"stale document","error_code":"stale_document"}),
            );
        }
    }
}
