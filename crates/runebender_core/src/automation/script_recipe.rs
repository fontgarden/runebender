// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Immutable inputs and guarded outputs for external editing recipes.
//!
//! A recipe receives only this bounded capture, never a live [`Project`](crate::font::project::Project).
//! Its result is data for an application preview.
//! Applying a validated proposal remains the responsibility of the existing authorized edit path.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::workflows::digest::hex_digest;

use super::agent_edit::{AgentEditOperation, AgentLayerEdits, AgentLayerGuard};
use crate::font::canonical_metadata::{KerningParticipant, KerningSide};
use crate::font::model::font_info::CanonicalFontInfo;
use crate::font::{CanonicalLayerSnapshot, edit_batch, project, variable};
use crate::outline::drawing::DrawingPointType;

/// The current recipe input and result JSON schema emitted by Runebender.
pub const SCRIPT_RECIPE_SCHEMA_VERSION: u32 = 2;
const LEGACY_SCRIPT_RECIPE_SCHEMA_VERSION: u32 = 1;

/// Shared authoring guidance for local chat, MCP clients and graph discovery.
pub const AUTHORING_INSTRUCTIONS: &str = "Python recipes are optional clients of the Rust editor. \
Read one JSON object with json.load(sys.stdin); there is no mutable font object or implicit input \
variable. Input schema_version is 2 and has job_id, input_hash, source, parameters and layers, \
plus optional read-only kerning, groups and font_info summaries. \
Each layer has guard, width and anchors; nonempty contours and components are included, and \
missing arrays mean empty. guard.glyph is its glyph name. \
Contours list stable IDs, closed/hyper flags and ordered points with id, x, y, type and smooth. \
Components list references and transforms; their outlines are not flattened into contour points. \
Each anchor has id, optional name, x and y. Preserve every supplied guard and identity. Emit \
exactly one JSON object to stdout with the input schema_version, job_id and input_hash echoed \
unchanged, report as a string, reads as an \
array of unmodified layer guards, edits as an array of {target: layer.guard, operations: [...]}, \
and optional operations for font-level proposals. \
Use edits=[] for reports; include consulted non-edited layers in reads. Supported layer operations \
include {op: set_width, width: number}, {op: set_anchor, anchor_id: anchor.id, x: number, y: number} \
and {op: set_point, point_id: point.id, x: number, y: number} for captured contour points. \
Supported font-level operations in operations include \
{op: set_kerning_pair, first: string, second: string, value: number|null} and \
{op: set_glyph_exported, glyph: string, exported: bool}. \
Use {op: append_contours, contours: [{points: [{x: number, y: number, type: string, smooth: bool}]}]} \
for new ordinary contours; use replace_contours with the same contour payload to replace all \
ordinary contours, or an empty list to clear them. Do not supply IDs. \
Point types are move, line, curve, qcurve and offcurve. \
A leading move starts an open contour; closed contours contain no moves. Cubics need two controls; \
quadratics need one or more. Generated edits share 256 contours and 4096 points in the whole result, with \
coordinates within one million font units. Append retains existing contours; replacement retains \
components, anchors, advance and metadata while minting fresh contour and point IDs. \
Old scripts emitting schema_version 1 remain accepted for width and anchor edits only; \
point, structural, or font-level edits require version 2. \
JSON keys and string values must be quoted. Do not invent IDs, open font source files, or import \
an editable Babelfont wrapper. Send diagnostics to stderr, not stdout. The user chooses an explicit \
source and 1 to 2048 glyphs; captures are bounded to 8192 contours and 65536 points in total, and \
at most 2048 edit operations are accepted. Run creates a report or \
proposal only; Apply is separate and uses ordinary editor Undo. When asked to write a script, \
return a complete python fenced block for Open in Scripts, without running or saving it unless \
requested. Graph uses this same recipe contract and retained before/after proof images.";

const MAX_STRING_BYTES: usize = 256;
const MAX_PARAMETER_BYTES: usize = 64 * 1024;
/// Maximum guarded layers accepted in one recipe capture or proposal.
pub const MAX_RECIPE_LAYERS: usize = 2_048;
/// Maximum anchors captured across all layers in one recipe input.
pub const MAX_RECIPE_ANCHORS: usize = 32_768;
/// Maximum contours captured across all layers in one recipe input.
pub const MAX_RECIPE_CONTOURS: usize = 8_192;
/// Maximum points captured across all layers in one recipe input.
pub const MAX_RECIPE_POINTS: usize = 65_536;
/// Maximum components captured across all layers in one recipe input.
pub const MAX_RECIPE_COMPONENTS: usize = 16_384;
/// Maximum kerning pairs captured in one recipe input.
pub const MAX_RECIPE_KERNING_PAIRS: usize = 32_768;
/// Maximum glyph groups captured in one recipe input.
pub const MAX_RECIPE_GROUPS: usize = 2_048;
/// Maximum total group members captured across all groups in one recipe input.
pub const MAX_RECIPE_GROUP_MEMBERS: usize = 32_768;
/// Maximum total edit operations accepted in one recipe result.
pub const MAX_RECIPE_OPERATIONS: usize = 2_048;
const MAX_REPORT_BYTES: usize = 256 * 1024;
const MAX_ABS_METRIC: f64 = 1_000_000.0;

/// One existing anchor in an immutable recipe capture.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeAnchor {
    /// Opaque stable anchor identity from the canonical layer.
    pub id: String,
    /// Optional anchor name.
    pub name: Option<String>,
    /// Horizontal coordinate in font units.
    pub x: f64,
    /// Vertical coordinate in font units.
    pub y: f64,
}

/// One existing point in an immutable canonical contour capture.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipePoint {
    /// Opaque stable point identity from the canonical layer.
    pub id: String,
    /// Horizontal coordinate in font units.
    pub x: f64,
    /// Vertical coordinate in font units.
    pub y: f64,
    /// Canonical segment role.
    #[serde(rename = "type")]
    pub point_type: DrawingPointType,
    /// Whether the stored point is marked smooth; not a measured continuity guarantee.
    pub smooth: bool,
}

/// One canonical contour in storage order, without component expansion.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeContour {
    /// Opaque stable contour identity.
    pub id: String,
    /// Whether the last point connects to the first.
    pub closed: bool,
    /// Whether the contour uses editable hyperbezier semantics.
    pub hyper: bool,
    /// Canonical points in contour order.
    pub points: Vec<ScriptRecipePoint>,
}

/// Component dependency context, kept separate from direct contour points.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeComponent {
    /// Opaque stable component identity.
    pub id: String,
    /// Referenced glyph name.
    pub reference: String,
    /// Exact six-coefficient affine transform in font coordinates.
    pub transform: [f64; 6],
}

/// One immutable guarded layer supplied to a recipe.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeLayer {
    /// Exact layer identity and revision captured by the host.
    pub guard: AgentLayerGuard,
    /// Exact horizontal advance in font units.
    pub width: f64,
    /// Existing anchors addressable by a recipe.
    pub anchors: Vec<ScriptRecipeAnchor>,
    /// Direct canonical contours, absent from legacy version 1 captures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contours: Vec<ScriptRecipeContour>,
    /// Component references, kept separate from direct contours.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<ScriptRecipeComponent>,
}

/// Read-only font metadata summary captured for one source.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeFontInfo {
    /// Family name from the source's font info.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family_name: Option<String>,
    /// Style name from the source's font info.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_name: Option<String>,
    /// Units per em from the source's metrics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units_per_em: Option<f64>,
    /// Ascender height in font units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ascender: Option<f64>,
    /// Descender depth in font units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descender: Option<f64>,
    /// Lowercase x-height in font units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_height: Option<f64>,
    /// Capital letter height in font units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_height: Option<f64>,
}

impl ScriptRecipeFontInfo {
    /// Build a read-only summary from canonical source font info.
    pub fn from_canonical(info: &CanonicalFontInfo) -> Self {
        Self {
            family_name: info.names.family_name.clone(),
            style_name: info.names.style_name.clone(),
            units_per_em: info.metrics.units_per_em,
            ascender: info.metrics.ascender,
            descender: info.metrics.descender,
            x_height: info.metrics.x_height,
            cap_height: info.metrics.cap_height,
        }
    }

    /// Return whether every summary field is absent.
    pub fn is_empty(&self) -> bool {
        self.family_name.is_none()
            && self.style_name.is_none()
            && self.units_per_em.is_none()
            && self.ascender.is_none()
            && self.descender.is_none()
            && self.x_height.is_none()
            && self.cap_height.is_none()
    }
}

/// Complete bounded input written to one recipe's standard input.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeInput {
    /// Version 2 for new captures; version 1 remains readable without outlines.
    pub schema_version: u32,
    /// Host-generated identity for one run.
    pub job_id: String,
    /// SHA-256 of every other typed field in this input.
    pub input_hash: String,
    /// Explicit stable source ID shared by every captured layer.
    pub source: usize,
    /// Bounded user parameters for this run.
    pub parameters: BTreeMap<String, Value>,
    /// Immutable guarded layers in the explicitly selected scope.
    pub layers: Vec<ScriptRecipeLayer>,
    /// Read-only kerning pairs captured from the selected source.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kerning: BTreeMap<String, BTreeMap<String, f64>>,
    /// Read-only glyph groups captured from the selected source.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, Vec<String>>,
    /// Read-only font metadata summary captured from the selected source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_info: Option<ScriptRecipeFontInfo>,
}

/// Capture an explicit glyph scope from one canonical source for any recipe client.
/// No live font wrapper or mutable source object crosses the Python boundary.
pub fn capture(
    project: &project::Project,
    source: variable::SourceId,
    glyphs: &[String],
    job_id: String,
    parameters: BTreeMap<String, Value>,
) -> Result<ScriptRecipeInput, String> {
    capture_with(project, source, glyphs, job_id, parameters, |address| {
        project
            .capture_document_layer(address)
            .ok_or_else(|| format!("glyph {} has no selected-source layer", address.glyph))
    })
}

/// Capture the detached state after a staged transaction without publishing it to the document.
/// Guards and object IDs describe the parent's exact overlay, including generated contours.
pub fn capture_staged(
    project: &project::Project,
    parent: &project::CanonicalDocumentEditTransaction,
    source: variable::SourceId,
    glyphs: &[String],
    job_id: String,
    parameters: BTreeMap<String, Value>,
) -> Result<ScriptRecipeInput, String> {
    capture_with(project, source, glyphs, job_id, parameters, |address| {
        project
            .capture_document_edit_layer(parent, address)
            .map_err(|error| error.to_string())
    })
}

fn capture_with(
    project: &project::Project,
    source: variable::SourceId,
    glyphs: &[String],
    job_id: String,
    parameters: BTreeMap<String, Value>,
    mut snapshot_for: impl FnMut(&variable::GlyphLayerAddress) -> Result<CanonicalLayerSnapshot, String>,
) -> Result<ScriptRecipeInput, String> {
    // An empty scope is a proof-only run; the host refuses it for Python.
    if glyphs.len() > MAX_RECIPE_LAYERS {
        return Err(format!("select at most {MAX_RECIPE_LAYERS} glyphs"));
    }
    let layer_id = project
        .document_source(source)
        .ok_or("source is unavailable")?
        .default_layer();
    let mut layers = Vec::with_capacity(glyphs.len());
    let mut contour_count = 0_usize;
    let mut point_count = 0_usize;
    let mut component_count = 0_usize;
    for name in glyphs {
        let glyph = project
            .document_glyph(name)
            .ok_or_else(|| format!("glyph {name} is unavailable"))?;
        let address = variable::GlyphLayerAddress {
            glyph: name.clone(),
            layer: layer_id.clone(),
        };
        let snapshot = snapshot_for(&address)?;
        let layer = snapshot.view();
        let mut contours = Vec::new();
        for contour in layer.contours() {
            contour_count += 1;
            if contour_count > MAX_RECIPE_CONTOURS {
                return Err(format!(
                    "recipe capture exceeds {MAX_RECIPE_CONTOURS} contours"
                ));
            }
            let mut points = Vec::new();
            for point in contour.points() {
                point_count += 1;
                if point_count > MAX_RECIPE_POINTS {
                    return Err(format!("recipe capture exceeds {MAX_RECIPE_POINTS} points"));
                }
                let position = point.position();
                points.push(ScriptRecipePoint {
                    id: point.id().to_wire(),
                    x: position.x,
                    y: position.y,
                    point_type: point.point_type().into(),
                    smooth: point.is_smooth(),
                });
            }
            contours.push(ScriptRecipeContour {
                id: contour.id().to_wire(),
                closed: contour.is_closed(),
                hyper: contour.is_hyper(),
                points,
            });
        }
        let mut components = Vec::new();
        for component in layer.components() {
            component_count += 1;
            if component_count > MAX_RECIPE_COMPONENTS {
                return Err(format!(
                    "recipe capture exceeds {MAX_RECIPE_COMPONENTS} components"
                ));
            }
            components.push(ScriptRecipeComponent {
                id: component.id().to_wire(),
                reference: component.reference().into(),
                transform: component.transform().as_coeffs(),
            });
        }
        layers.push(ScriptRecipeLayer {
            guard: AgentLayerGuard {
                glyph: name.clone(),
                glyph_id: glyph.id().to_wire(),
                layer: layer_id.name.clone(),
                expected_revision: edit_batch::canonical_glyph_revision(layer)?,
            },
            width: layer.width(),
            anchors: layer
                .anchors()
                .map(|anchor| {
                    let position = anchor.position();
                    ScriptRecipeAnchor {
                        id: anchor.id().to_wire(),
                        name: (!anchor.name().is_empty()).then(|| anchor.name().to_owned()),
                        x: position.x,
                        y: position.y,
                    }
                })
                .collect(),
            contours,
            components,
        });
    }
    let (kerning, groups) = project
        .document_font_metadata(source)
        .map(|metadata| (metadata.raw_kerning(), metadata.groups().clone()))
        .unwrap_or_default();
    let font_info = project
        .document_font_info(source)
        .map(ScriptRecipeFontInfo::from_canonical)
        .filter(|info| !info.is_empty());
    ScriptRecipeInput::new_with_metadata(
        job_id, source.0, parameters, layers, kerning, groups, font_info,
    )
    .map_err(|error| error.to_string())
}

/// Font-level proposal operation outside per-layer outline edits.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScriptOperation {
    /// Set or remove one kerning pair on the captured source.
    SetKerningPair {
        /// First glyph name or left kerning group name.
        first: String,
        /// Second glyph name or right kerning group name.
        second: String,
        /// New kerning value in font units, or `None` to remove the pair.
        #[serde(default)]
        value: Option<f64>,
    },
    /// Set whether one captured glyph is exported across document sources.
    SetGlyphExported {
        /// Glyph name within the captured scope.
        glyph: String,
        /// Whether the glyph is exported (`false` adds it to `public.skipExportGlyphs`).
        exported: bool,
    },
}

/// Strict recipe output read from one standard-output JSON value.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeResult {
    /// Echo version 2 for current recipes; legacy version 1 has limited operations.
    pub schema_version: u32,
    /// Exact echoed input job identity.
    pub job_id: String,
    /// Exact echoed input hash.
    pub input_hash: String,
    /// Bounded human-readable report shown before any apply action.
    pub report: String,
    /// Captured layers on which the proposal depends but does not edit.
    #[serde(default)]
    pub reads: Vec<AgentLayerGuard>,
    /// Optional guarded proposal using the canonical live-edit schema.
    #[serde(default)]
    pub edits: Vec<AgentLayerEdits>,
}

/// Extended recipe output accepting guarded layer edits and font-level operations.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptRecipeOutput {
    /// Echo version 2 for current recipes; legacy version 1 has limited operations.
    pub schema_version: u32,
    /// Exact echoed input job identity.
    pub job_id: String,
    /// Exact echoed input hash.
    pub input_hash: String,
    /// Bounded human-readable report shown before any apply action.
    pub report: String,
    /// Captured layers on which the proposal depends but does not edit.
    #[serde(default)]
    pub reads: Vec<AgentLayerGuard>,
    /// Optional guarded layer proposal using the canonical live-edit schema.
    #[serde(default)]
    pub edits: Vec<AgentLayerEdits>,
    /// Optional font-level operations such as kerning pairs and glyph export flags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<ScriptOperation>,
}

impl From<ScriptRecipeResult> for ScriptRecipeOutput {
    fn from(result: ScriptRecipeResult) -> Self {
        Self {
            schema_version: result.schema_version,
            job_id: result.job_id,
            input_hash: result.input_hash,
            report: result.report,
            reads: result.reads,
            edits: result.edits,
            operations: Vec::new(),
        }
    }
}

/// Apply validated font-level recipe operations to `project` with full undo history.
///
/// Returns how many operations changed the live document.
pub fn apply_font_operations(
    project: &mut project::Project,
    source: variable::SourceId,
    operations: &[ScriptOperation],
) -> Result<usize, String> {
    if operations.is_empty() {
        return Ok(0);
    }
    let mut kerning_updates = Vec::new();
    let mut export_updates = Vec::new();
    for operation in operations {
        match operation {
            ScriptOperation::SetKerningPair {
                first,
                second,
                value,
            } => {
                if let Some(value) = value
                    && (!value.is_finite() || value.abs() > MAX_ABS_METRIC)
                {
                    return Err(
                        "proposed kerning value must be finite and within one million font units"
                            .into(),
                    );
                }
                let left = parse_kerning_participant(first, KerningSide::First)
                    .map_err(|error| error.to_string())?;
                let right = parse_kerning_participant(second, KerningSide::Second)
                    .map_err(|error| error.to_string())?;
                kerning_updates.push((left, right, *value));
            }
            ScriptOperation::SetGlyphExported { glyph, exported } => {
                validate_string("exported glyph name", glyph).map_err(|error| error.to_string())?;
                if project.document_glyph(glyph).is_none() {
                    return Err(format!("glyph {glyph} is unavailable"));
                }
                export_updates.push((glyph.as_str(), *exported));
            }
        }
    }
    let mut applied = 0_usize;
    if !kerning_updates.is_empty() {
        let mut metadata = project
            .document_font_metadata(source)
            .ok_or("source is unavailable")?
            .clone();
        let mut kerning_applied = 0_usize;
        for (left, right, value) in &kerning_updates {
            if metadata
                .set_kerning_pair(left.clone(), right.clone(), *value)
                .map_err(|error| error.to_string())?
            {
                kerning_applied += 1;
            }
        }
        if kerning_applied > 0 {
            let history = project.begin_document_source_metadata_history();
            let outcome = project
                .edit_document_source_metadata(source, |draft| {
                    draft.set_font_metadata(metadata);
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
            if matches!(outcome, project::DocumentEditOutcome::Changed { .. }) {
                let _ = project.record_document_source_metadata_history(history);
                applied += kerning_applied;
            }
        }
    }
    for (glyph, exported) in export_updates {
        if project.set_document_glyph_exported(glyph, exported)? {
            applied += 1;
        }
    }
    Ok(applied)
}

/// A malformed, forged, stale, or oversized recipe value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptRecipeValidationError {
    message: String,
}

impl ScriptRecipeValidationError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ScriptRecipeValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ScriptRecipeValidationError {}

#[derive(Serialize)]
struct InputHashPayload<'a> {
    schema_version: u32,
    job_id: &'a str,
    source: usize,
    parameters: &'a BTreeMap<String, Value>,
    layers: &'a [ScriptRecipeLayer],
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    kerning: &'a BTreeMap<String, BTreeMap<String, f64>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    groups: &'a BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    font_info: Option<&'a ScriptRecipeFontInfo>,
}

impl ScriptRecipeInput {
    /// Build and hash one immutable current-version capture.
    pub fn new(
        job_id: String,
        source: usize,
        parameters: BTreeMap<String, Value>,
        layers: Vec<ScriptRecipeLayer>,
    ) -> Result<Self, ScriptRecipeValidationError> {
        Self::new_with_metadata(
            job_id,
            source,
            parameters,
            layers,
            BTreeMap::new(),
            BTreeMap::new(),
            None,
        )
    }

    /// Build and hash one immutable current-version capture with read-only font metadata.
    pub fn new_with_metadata(
        job_id: String,
        source: usize,
        parameters: BTreeMap<String, Value>,
        layers: Vec<ScriptRecipeLayer>,
        kerning: BTreeMap<String, BTreeMap<String, f64>>,
        groups: BTreeMap<String, Vec<String>>,
        font_info: Option<ScriptRecipeFontInfo>,
    ) -> Result<Self, ScriptRecipeValidationError> {
        let mut input = Self {
            schema_version: SCRIPT_RECIPE_SCHEMA_VERSION,
            job_id,
            input_hash: String::new(),
            source,
            parameters,
            layers,
            kerning,
            groups,
            font_info,
        };
        input.input_hash = input.computed_hash()?;
        input.validate_capture()?;
        Ok(input)
    }

    /// Validate an input before it reaches Python, which always needs a
    /// glyph scope.
    pub fn validate(&self) -> Result<(), ScriptRecipeValidationError> {
        if self.layers.is_empty() {
            return Err(ScriptRecipeValidationError::new(format!(
                "recipe input must contain 1..={MAX_RECIPE_LAYERS} layers"
            )));
        }
        self.validate_capture()
    }

    /// Recompute the content hash and validate the complete bounded capture.
    fn validate_capture(&self) -> Result<(), ScriptRecipeValidationError> {
        if !matches!(
            self.schema_version,
            LEGACY_SCRIPT_RECIPE_SCHEMA_VERSION | SCRIPT_RECIPE_SCHEMA_VERSION
        ) {
            return Err(ScriptRecipeValidationError::new(
                "unsupported recipe input schema_version",
            ));
        }
        validate_string("job_id", &self.job_id)?;
        // An empty scope is a proof-only capture; `validate` refuses it for Python.
        if self.layers.len() > MAX_RECIPE_LAYERS {
            return Err(ScriptRecipeValidationError::new(format!(
                "recipe input must contain at most {MAX_RECIPE_LAYERS} layers"
            )));
        }
        let parameter_bytes = serde_json::to_vec(&self.parameters)
            .map_err(|error| ScriptRecipeValidationError::new(error.to_string()))?;
        if parameter_bytes.len() > MAX_PARAMETER_BYTES {
            return Err(ScriptRecipeValidationError::new(
                "recipe parameters exceed 65536 serialized bytes",
            ));
        }
        for key in self.parameters.keys() {
            validate_string("parameter name", key)?;
        }
        if self.schema_version == LEGACY_SCRIPT_RECIPE_SCHEMA_VERSION
            && (!self.kerning.is_empty() || !self.groups.is_empty() || self.font_info.is_some())
        {
            return Err(ScriptRecipeValidationError::new(
                "version 1 recipe inputs cannot contain font metadata captures",
            ));
        }

        let mut guards = BTreeSet::new();
        let mut anchor_count = 0_usize;
        let mut contour_count = 0_usize;
        let mut point_count = 0_usize;
        let mut component_count = 0_usize;
        for layer in &self.layers {
            validate_guard(&layer.guard)?;
            if !layer.width.is_finite() {
                return Err(ScriptRecipeValidationError::new(
                    "captured layer width must be finite",
                ));
            }
            if !guards.insert(guard_key(&layer.guard)) {
                return Err(ScriptRecipeValidationError::new(
                    "recipe input repeats a guarded layer",
                ));
            }
            let mut anchor_ids = BTreeSet::new();
            for anchor in &layer.anchors {
                anchor_count = anchor_count.saturating_add(1);
                if anchor_count > MAX_RECIPE_ANCHORS {
                    return Err(ScriptRecipeValidationError::new(format!(
                        "recipe input exceeds {MAX_RECIPE_ANCHORS} captured anchors"
                    )));
                }
                validate_string("anchor id", &anchor.id)?;
                if let Some(name) = &anchor.name
                    && name.len() > MAX_STRING_BYTES
                {
                    return Err(ScriptRecipeValidationError::new(
                        "anchor name exceeds 256 UTF-8 bytes",
                    ));
                }
                if !anchor.x.is_finite() || !anchor.y.is_finite() {
                    return Err(ScriptRecipeValidationError::new(
                        "captured anchor coordinates must be finite",
                    ));
                }
                if !anchor_ids.insert(anchor.id.as_str()) {
                    return Err(ScriptRecipeValidationError::new(
                        "recipe input repeats an anchor identity in one layer",
                    ));
                }
            }
            if self.schema_version == LEGACY_SCRIPT_RECIPE_SCHEMA_VERSION
                && (!layer.contours.is_empty() || !layer.components.is_empty())
            {
                return Err(ScriptRecipeValidationError::new(
                    "version 1 recipe inputs cannot contain outline captures",
                ));
            }
            let mut contour_ids = BTreeSet::new();
            let mut point_ids = BTreeSet::new();
            for contour in &layer.contours {
                contour_count = contour_count.saturating_add(1);
                if contour_count > MAX_RECIPE_CONTOURS {
                    return Err(ScriptRecipeValidationError::new(format!(
                        "recipe input exceeds {MAX_RECIPE_CONTOURS} contours or {MAX_RECIPE_POINTS} points"
                    )));
                }
                validate_string("contour id", &contour.id)?;
                if !contour_ids.insert(contour.id.as_str()) {
                    return Err(ScriptRecipeValidationError::new(
                        "recipe input repeats a contour identity in one layer",
                    ));
                }
                for point in &contour.points {
                    point_count = point_count.saturating_add(1);
                    if point_count > MAX_RECIPE_POINTS {
                        return Err(ScriptRecipeValidationError::new(format!(
                            "recipe input exceeds {MAX_RECIPE_CONTOURS} contours or {MAX_RECIPE_POINTS} points"
                        )));
                    }
                    validate_string("point id", &point.id)?;
                    if !point.x.is_finite() || !point.y.is_finite() {
                        return Err(ScriptRecipeValidationError::new(
                            "captured point coordinates must be finite",
                        ));
                    }
                    if !point_ids.insert(point.id.as_str()) {
                        return Err(ScriptRecipeValidationError::new(
                            "recipe input repeats a point identity in one layer",
                        ));
                    }
                }
            }
            let mut component_ids = BTreeSet::new();
            for component in &layer.components {
                component_count = component_count.saturating_add(1);
                if component_count > MAX_RECIPE_COMPONENTS {
                    return Err(ScriptRecipeValidationError::new(format!(
                        "recipe input exceeds {MAX_RECIPE_COMPONENTS} components"
                    )));
                }
                validate_string("component id", &component.id)?;
                validate_string("component reference", &component.reference)?;
                if !component.transform.iter().all(|value| value.is_finite()) {
                    return Err(ScriptRecipeValidationError::new(
                        "captured component transform must be finite",
                    ));
                }
                if !component_ids.insert(component.id.as_str()) {
                    return Err(ScriptRecipeValidationError::new(
                        "recipe input repeats a component identity in one layer",
                    ));
                }
            }
        }
        let mut kerning_pair_count = 0_usize;
        for (first, seconds) in &self.kerning {
            validate_string("kerning first", first)?;
            for (second, value) in seconds {
                kerning_pair_count = kerning_pair_count.saturating_add(1);
                if kerning_pair_count > MAX_RECIPE_KERNING_PAIRS {
                    return Err(ScriptRecipeValidationError::new(format!(
                        "recipe input exceeds {MAX_RECIPE_KERNING_PAIRS} kerning pairs"
                    )));
                }
                validate_string("kerning second", second)?;
                if !value.is_finite() {
                    return Err(ScriptRecipeValidationError::new(
                        "captured kerning values must be finite",
                    ));
                }
            }
        }
        if self.groups.len() > MAX_RECIPE_GROUPS {
            return Err(ScriptRecipeValidationError::new(format!(
                "recipe input exceeds {MAX_RECIPE_GROUPS} groups or {MAX_RECIPE_GROUP_MEMBERS} group members"
            )));
        }
        let mut group_member_count = 0_usize;
        for (group, members) in &self.groups {
            validate_string("group name", group)?;
            for member in members {
                group_member_count = group_member_count.saturating_add(1);
                if group_member_count > MAX_RECIPE_GROUP_MEMBERS {
                    return Err(ScriptRecipeValidationError::new(format!(
                        "recipe input exceeds {MAX_RECIPE_GROUPS} groups or {MAX_RECIPE_GROUP_MEMBERS} group members"
                    )));
                }
                validate_string("group member", member)?;
            }
        }
        if let Some(info) = &self.font_info {
            validate_font_info(info)?;
        }
        if self.input_hash != self.computed_hash()? {
            return Err(ScriptRecipeValidationError::new(
                "input_hash does not match the immutable recipe capture",
            ));
        }
        Ok(())
    }

    fn computed_hash(&self) -> Result<String, ScriptRecipeValidationError> {
        let payload = InputHashPayload {
            schema_version: self.schema_version,
            job_id: &self.job_id,
            source: self.source,
            parameters: &self.parameters,
            layers: &self.layers,
            kerning: &self.kerning,
            groups: &self.groups,
            font_info: self.font_info.as_ref(),
        };
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| ScriptRecipeValidationError::new(error.to_string()))?;
        Ok(hex_digest(Sha256::digest(bytes)))
    }
}

impl ScriptRecipeResult {
    /// Validate identity, limits, and every proposed target against one capture.
    pub fn validate_against(
        &self,
        input: &ScriptRecipeInput,
    ) -> Result<(), ScriptRecipeValidationError> {
        validate_result_parts(
            input,
            self.schema_version,
            &self.job_id,
            &self.input_hash,
            &self.report,
            &self.reads,
            &self.edits,
            &[],
        )
    }
}

impl ScriptRecipeOutput {
    /// Validate identity, limits, layer edits, and font-level operations against one capture.
    pub fn validate_against(
        &self,
        input: &ScriptRecipeInput,
    ) -> Result<(), ScriptRecipeValidationError> {
        validate_result_parts(
            input,
            self.schema_version,
            &self.job_id,
            &self.input_hash,
            &self.report,
            &self.reads,
            &self.edits,
            &self.operations,
        )
    }

    /// Convert into the layer-edit [`ScriptRecipeResult`] wire type.
    pub fn into_result(self) -> ScriptRecipeResult {
        ScriptRecipeResult {
            schema_version: self.schema_version,
            job_id: self.job_id,
            input_hash: self.input_hash,
            report: self.report,
            reads: self.reads,
            edits: self.edits,
        }
    }
}

fn validate_font_info(info: &ScriptRecipeFontInfo) -> Result<(), ScriptRecipeValidationError> {
    for (field, value) in [
        ("font_info family_name", info.family_name.as_deref()),
        ("font_info style_name", info.style_name.as_deref()),
    ] {
        if let Some(value) = value
            && value.len() > MAX_STRING_BYTES
        {
            return Err(ScriptRecipeValidationError::new(format!(
                "{field} exceeds {MAX_STRING_BYTES} UTF-8 bytes"
            )));
        }
    }
    for value in [
        info.units_per_em,
        info.ascender,
        info.descender,
        info.x_height,
        info.cap_height,
    ] {
        if value.is_some_and(|metric| !metric.is_finite()) {
            return Err(ScriptRecipeValidationError::new(
                "captured font_info metrics must be finite",
            ));
        }
    }
    if info.units_per_em.is_some_and(|upm| upm < 0.0) {
        return Err(ScriptRecipeValidationError::new(
            "captured units_per_em must not be negative",
        ));
    }
    Ok(())
}

fn validate_result_parts(
    input: &ScriptRecipeInput,
    schema_version: u32,
    job_id: &str,
    input_hash: &str,
    report: &str,
    reads: &[AgentLayerGuard],
    edits: &[AgentLayerEdits],
    operations: &[ScriptOperation],
) -> Result<(), ScriptRecipeValidationError> {
    input.validate()?;
    if schema_version != input.schema_version
        && !(schema_version == LEGACY_SCRIPT_RECIPE_SCHEMA_VERSION
            && input.schema_version == SCRIPT_RECIPE_SCHEMA_VERSION)
    {
        return Err(ScriptRecipeValidationError::new(
            "unsupported recipe result schema_version",
        ));
    }
    if job_id != input.job_id || input_hash != input.input_hash {
        return Err(ScriptRecipeValidationError::new(
            "recipe result does not echo the captured job_id and input_hash",
        ));
    }
    if report.len() > MAX_REPORT_BYTES {
        return Err(ScriptRecipeValidationError::new(format!(
            "recipe report exceeds {MAX_REPORT_BYTES} UTF-8 bytes"
        )));
    }
    if reads.len() + edits.len() > MAX_RECIPE_LAYERS {
        return Err(ScriptRecipeValidationError::new(format!(
            "recipe result exceeds {MAX_RECIPE_LAYERS} guarded layer entries"
        )));
    }

    for guard in reads {
        captured_layer(input, guard)?;
    }
    let mut edited_guards = BTreeSet::new();
    let mut operation_count = 0_usize;
    let (mut generated_contours, mut generated_points) = (0_usize, 0_usize);
    for edit in edits {
        let layer = captured_layer(input, &edit.target)?;
        if edit.operations.is_empty() {
            return Err(ScriptRecipeValidationError::new(
                "each edited layer must contain at least one operation",
            ));
        }
        if !edited_guards.insert(guard_key(&edit.target)) {
            return Err(ScriptRecipeValidationError::new(
                "recipe result repeats an edited layer",
            ));
        }
        operation_count = operation_count.saturating_add(edit.operations.len());
        for operation in &edit.operations {
            match operation {
                AgentEditOperation::AddExtrema
                | AgentEditOperation::CorrectContourDirection { .. }
                | AgentEditOperation::FixCompatibility
                | AgentEditOperation::RemoveOverlaps
                | AgentEditOperation::AlignAnchor { .. } => {
                    if schema_version != SCRIPT_RECIPE_SCHEMA_VERSION {
                        return Err(ScriptRecipeValidationError::new(
                            "semantic operations require recipe result schema_version 2",
                        ));
                    }
                    if let AgentEditOperation::AlignAnchor {
                        anchor_id,
                        component_id,
                        offset_x,
                        offset_y,
                        ..
                    } = operation
                        && (!offset_x.is_finite()
                            || !offset_y.is_finite()
                            || !layer.anchors.iter().any(|a| a.id == *anchor_id)
                            || component_id
                                .as_ref()
                                .is_some_and(|id| !layer.components.iter().any(|c| c.id == *id)))
                    {
                        return Err(ScriptRecipeValidationError::new(
                            "alignment needs captured identities and finite offsets",
                        ));
                    }
                }
                AgentEditOperation::SetWidth { width } if width.is_finite() => {}
                AgentEditOperation::SetWidth { .. } => {
                    return Err(ScriptRecipeValidationError::new(
                        "proposed width must be finite",
                    ));
                }
                AgentEditOperation::SetAnchor { anchor_id, x, y } => {
                    validate_string("proposed anchor id", anchor_id)?;
                    if !x.is_finite() || !y.is_finite() {
                        return Err(ScriptRecipeValidationError::new(
                            "proposed anchor coordinates must be finite",
                        ));
                    }
                    if !layer.anchors.iter().any(|anchor| anchor.id == *anchor_id) {
                        return Err(ScriptRecipeValidationError::new(
                            "proposed anchor is outside the captured layer scope",
                        ));
                    }
                }
                AgentEditOperation::SetPoint { point_id, x, y } => {
                    if schema_version != SCRIPT_RECIPE_SCHEMA_VERSION {
                        return Err(ScriptRecipeValidationError::new(
                            "point edits require recipe result schema_version 2",
                        ));
                    }
                    validate_string("proposed point id", point_id)?;
                    if !x.is_finite() || !y.is_finite() {
                        return Err(ScriptRecipeValidationError::new(
                            "proposed point coordinates must be finite",
                        ));
                    }
                    if !layer
                        .contours
                        .iter()
                        .flat_map(|contour| &contour.points)
                        .any(|point| point.id == *point_id)
                    {
                        return Err(ScriptRecipeValidationError::new(
                            "proposed point is outside the captured layer scope",
                        ));
                    }
                }
                AgentEditOperation::AppendContours { contours }
                | AgentEditOperation::ReplaceContours { contours } => {
                    use crate::font::generated;
                    if schema_version != SCRIPT_RECIPE_SCHEMA_VERSION {
                        return Err(ScriptRecipeValidationError::new(
                            "generated contour edits require recipe result schema_version 2",
                        ));
                    }
                    generated_contours = generated_contours.saturating_add(contours.len());
                    for contour in contours {
                        generated_points = generated_points.saturating_add(contour.points.len());
                    }
                    if generated_contours > generated::MAX_GENERATED_CONTOURS
                        || generated_points > generated::MAX_GENERATED_POINTS
                    {
                        return Err(ScriptRecipeValidationError::new(
                            "recipe result exceeds the whole-batch generated geometry limit",
                        ));
                    }
                    let contours = contours.iter().map(Into::into).collect::<Vec<_>>();
                    if contours.is_empty()
                        && matches!(operation, AgentEditOperation::AppendContours { .. })
                    {
                        return Err(ScriptRecipeValidationError::new(
                            "contour append needs at least one contour",
                        ));
                    }
                    if !contours.is_empty() {
                        generated::validate_contours(&contours)
                            .map_err(|error| ScriptRecipeValidationError::new(error.to_string()))?;
                    }
                }
            }
        }
    }
    if !operations.is_empty() && schema_version != SCRIPT_RECIPE_SCHEMA_VERSION {
        return Err(ScriptRecipeValidationError::new(
            "font operations require recipe result schema_version 2",
        ));
    }
    operation_count = operation_count.saturating_add(operations.len());
    for operation in operations {
        validate_font_operation(input, operation)?;
    }
    if operation_count > MAX_RECIPE_OPERATIONS {
        return Err(ScriptRecipeValidationError::new(format!(
            "recipe result exceeds {MAX_RECIPE_OPERATIONS} operations"
        )));
    }
    Ok(())
}

fn validate_font_operation(
    input: &ScriptRecipeInput,
    operation: &ScriptOperation,
) -> Result<(), ScriptRecipeValidationError> {
    match operation {
        ScriptOperation::SetKerningPair {
            first,
            second,
            value,
        } => {
            validate_string("kerning pair first", first)?;
            validate_string("kerning pair second", second)?;
            let _ = parse_kerning_participant(first, KerningSide::First)?;
            let _ = parse_kerning_participant(second, KerningSide::Second)?;
            if let Some(value) = value
                && (!value.is_finite() || value.abs() > MAX_ABS_METRIC)
            {
                return Err(ScriptRecipeValidationError::new(
                    "proposed kerning value must be finite and within one million font units",
                ));
            }
            Ok(())
        }
        ScriptOperation::SetGlyphExported { glyph, .. } => {
            validate_string("exported glyph name", glyph)?;
            if !input.layers.iter().any(|layer| layer.guard.glyph == *glyph) {
                return Err(ScriptRecipeValidationError::new(
                    "proposed export change is outside the captured layer scope",
                ));
            }
            Ok(())
        }
    }
}

fn parse_kerning_participant(
    name: &str,
    side: KerningSide,
) -> Result<KerningParticipant, ScriptRecipeValidationError> {
    if name.starts_with(side.prefix()) {
        KerningParticipant::group(side, name)
    } else {
        KerningParticipant::glyph(name)
    }
    .map_err(|error| ScriptRecipeValidationError::new(error.to_string()))
}

fn captured_layer<'a>(
    input: &'a ScriptRecipeInput,
    guard: &AgentLayerGuard,
) -> Result<&'a ScriptRecipeLayer, ScriptRecipeValidationError> {
    validate_guard(guard)?;
    input
        .layers
        .iter()
        .find(|layer| guards_equal(&layer.guard, guard))
        .ok_or_else(|| {
            ScriptRecipeValidationError::new(
                "recipe result references a layer outside the captured guarded scope",
            )
        })
}

fn validate_guard(guard: &AgentLayerGuard) -> Result<(), ScriptRecipeValidationError> {
    validate_string("guard glyph", &guard.glyph)?;
    validate_string("guard glyph_id", &guard.glyph_id)?;
    validate_string("guard layer", &guard.layer)?;
    validate_string("guard expected_revision", &guard.expected_revision)
}

fn validate_string(name: &str, value: &str) -> Result<(), ScriptRecipeValidationError> {
    if value.is_empty() || value.len() > MAX_STRING_BYTES {
        return Err(ScriptRecipeValidationError::new(format!(
            "{name} must contain 1..=256 UTF-8 bytes"
        )));
    }
    Ok(())
}

fn guards_equal(left: &AgentLayerGuard, right: &AgentLayerGuard) -> bool {
    left.glyph == right.glyph
        && left.glyph_id == right.glyph_id
        && left.layer == right.layer
        && left.expected_revision == right.expected_revision
}

fn guard_key(guard: &AgentLayerGuard) -> (&str, &str, &str, &str) {
    (
        &guard.glyph,
        &guard.glyph_id,
        &guard.layer,
        &guard.expected_revision,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard(revision: &str) -> AgentLayerGuard {
        AgentLayerGuard {
            glyph: "A".into(),
            glyph_id: "glyph-a".into(),
            layer: "public.default".into(),
            expected_revision: revision.into(),
        }
    }

    fn input() -> ScriptRecipeInput {
        ScriptRecipeInput::new(
            "job-1".into(),
            3,
            BTreeMap::new(),
            vec![ScriptRecipeLayer {
                guard: guard("revision-1"),
                width: 600.0,
                anchors: vec![ScriptRecipeAnchor {
                    id: "anchor-top".into(),
                    name: Some("top".into()),
                    x: 300.0,
                    y: 700.0,
                }],
                contours: Vec::new(),
                components: Vec::new(),
            }],
        )
        .expect("valid input")
    }

    #[test]
    fn input_hash_covers_parameters_and_scope() {
        let mut changed = input();
        changed.parameters.insert("dx".into(), Value::from(10));
        assert_ne!(changed.computed_hash().expect("hash"), changed.input_hash);
        assert!(changed.validate().is_err());
    }

    #[test]
    fn validates_captured_anchor_edit_without_live_mutation() {
        let input = input();
        let result = ScriptRecipeResult {
            schema_version: SCRIPT_RECIPE_SCHEMA_VERSION,
            job_id: input.job_id.clone(),
            input_hash: input.input_hash.clone(),
            report: "Moved top".into(),
            reads: Vec::new(),
            edits: vec![AgentLayerEdits {
                target: guard("revision-1"),
                operations: vec![AgentEditOperation::SetAnchor {
                    anchor_id: "anchor-top".into(),
                    x: 310.0,
                    y: 700.0,
                }],
            }],
        };
        result.validate_against(&input).expect("valid proposal");
    }

    #[test]
    fn rejects_forged_or_stale_scope() {
        let input = input();
        let result = ScriptRecipeResult {
            schema_version: SCRIPT_RECIPE_SCHEMA_VERSION,
            job_id: input.job_id.clone(),
            input_hash: input.input_hash.clone(),
            report: String::new(),
            reads: vec![guard("forged-revision")],
            edits: Vec::new(),
        };
        assert!(result.validate_against(&input).is_err());
    }

    #[test]
    fn rejects_uncaptured_objects_and_point_edits() {
        let input = input();
        let unknown_anchor = ScriptRecipeResult {
            schema_version: SCRIPT_RECIPE_SCHEMA_VERSION,
            job_id: input.job_id.clone(),
            input_hash: input.input_hash.clone(),
            report: String::new(),
            reads: Vec::new(),
            edits: vec![AgentLayerEdits {
                target: guard("revision-1"),
                operations: vec![AgentEditOperation::SetAnchor {
                    anchor_id: "anchor-outside-capture".into(),
                    x: 0.0,
                    y: 0.0,
                }],
            }],
        };
        assert!(unknown_anchor.validate_against(&input).is_err());

        let point = ScriptRecipeResult {
            edits: vec![AgentLayerEdits {
                target: guard("revision-1"),
                operations: vec![AgentEditOperation::SetPoint {
                    point_id: "point-1".into(),
                    x: 0.0,
                    y: 0.0,
                }],
            }],
            ..unknown_anchor
        };
        assert!(point.validate_against(&input).is_err());
    }

    #[test]
    fn canonical_outline_capture_allows_only_its_point_id() {
        let mut project = project::Project::new_font("recipe-capture-never-saved.ufo".into());
        project.add_document_glyph("A", 600.0, None).unwrap();
        let source = variable::SourceId(0);
        let layer_id = project.document_source(source).unwrap().default_layer();
        project
            .edit_document_layer("A", &layer_id, |draft| {
                draft.add_shape_contour(kurbo::Rect::new(0.0, 0.0, 100.0, 100.0), false)?;
                Ok(())
            })
            .unwrap();
        let input = capture(
            &project,
            source,
            &["A".into()],
            "point-job".into(),
            BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(input.schema_version, 2);
        assert_eq!(input.layers[0].contours.len(), 1);
        assert!(input.layers[0].contours[0].closed);
        assert!(!input.layers[0].contours[0].hyper);
        assert_eq!(input.layers[0].contours[0].points.len(), 4);
        assert!(input.layers[0].components.is_empty());
        let point_id = input.layers[0].contours[0].points[0].id.clone();
        let make_result = |point_id: String| ScriptRecipeResult {
            schema_version: 2,
            job_id: input.job_id.clone(),
            input_hash: input.input_hash.clone(),
            report: "Move captured point".into(),
            reads: Vec::new(),
            edits: vec![AgentLayerEdits {
                target: input.layers[0].guard.clone(),
                operations: vec![AgentEditOperation::SetPoint {
                    point_id,
                    x: 12.0,
                    y: 15.0,
                }],
            }],
        };
        make_result(point_id).validate_against(&input).unwrap();
        assert!(
            make_result("forged-point".into())
                .validate_against(&input)
                .is_err()
        );

        let mut changed = input.clone();
        changed.layers[0].contours[0].points[0].x += 1.0;
        assert_ne!(changed.computed_hash().unwrap(), input.input_hash);
        assert!(changed.validate().is_err());
    }

    #[test]
    fn rejects_oversized_nonfinite_and_duplicate_outline_captures() {
        let mut input = input();
        input.layers[0].contours = (0..=MAX_RECIPE_CONTOURS)
            .map(|index| ScriptRecipeContour {
                id: format!("contour-{index}"),
                closed: false,
                hyper: false,
                points: vec![ScriptRecipePoint {
                    id: format!("point-{index}"),
                    x: 0.0,
                    y: 0.0,
                    point_type: DrawingPointType::Move,
                    smooth: false,
                }],
            })
            .collect();
        assert!(
            input
                .validate()
                .unwrap_err()
                .to_string()
                .contains(&format!("{MAX_RECIPE_CONTOURS} contours")),
            "oversized contour capture must mention the contour cap"
        );

        input.layers[0].contours.truncate(1);
        input.layers[0].contours[0].points[0].x = f64::INFINITY;
        assert!(
            input.validate().unwrap_err().to_string().contains("finite"),
            "non-finite point coordinates must be rejected"
        );

        input.layers[0].contours[0].points[0].x = 0.0;
        let duplicate = input.layers[0].contours[0].points[0].clone();
        input.layers[0].contours[0].points.push(duplicate);
        assert!(
            input
                .validate()
                .unwrap_err()
                .to_string()
                .contains("repeats a point"),
            "duplicate point identities must be rejected"
        );

        input.layers[0].contours[0].points = (0..=MAX_RECIPE_POINTS)
            .map(|index| ScriptRecipePoint {
                id: format!("point-{index}"),
                x: 0.0,
                y: 0.0,
                point_type: DrawingPointType::Line,
                smooth: false,
            })
            .collect();
        assert!(
            input
                .validate()
                .unwrap_err()
                .to_string()
                .contains(&format!("{MAX_RECIPE_POINTS} points")),
            "oversized point capture must mention the point cap"
        );
    }

    #[test]
    fn component_dependency_context_is_not_flattened_and_is_hashed() {
        let mut input = input();
        input.layers[0].components.push(ScriptRecipeComponent {
            id: "component-1".into(),
            reference: "base".into(),
            transform: [1.0, 0.0, 0.0, 1.0, 20.0, 30.0],
        });
        input.input_hash = input.computed_hash().unwrap();
        input.validate().unwrap();
        assert!(input.layers[0].contours.is_empty());

        input.layers[0].components[0].reference = "other-base".into();
        assert_ne!(input.computed_hash().unwrap(), input.input_hash);
        assert!(input.validate().is_err());
        input.layers[0].components[0].transform[4] = f64::NAN;
        assert!(input.validate().unwrap_err().to_string().contains("finite"));
    }

    #[test]
    fn version_one_capture_keeps_original_hash_and_wire_shape() {
        let input: ScriptRecipeInput = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/recipes/fixture-move-input.json"
        ))
        .unwrap();
        input.validate().unwrap();
        assert_eq!(input.schema_version, 1);
        assert_eq!(
            input.input_hash,
            "81b724e9788b5bb4c365095867ee81766d095b00201d63c578c3b5867cb5d8d6"
        );
        let wire = serde_json::to_value(&input).unwrap();
        assert!(
            wire["layers"].as_array().unwrap().iter().all(|layer| {
                layer.get("contours").is_none() && layer.get("components").is_none()
            })
        );
        let mut forged = input;
        forged.layers[0].contours.push(ScriptRecipeContour {
            id: "forged".into(),
            closed: false,
            hyper: false,
            points: Vec::new(),
        });
        assert!(forged.validate().is_err());
    }

    #[test]
    fn legacy_result_on_version_two_capture_is_limited_to_width_and_anchor() {
        let input = input();
        let mut result = ScriptRecipeResult {
            schema_version: 1,
            job_id: input.job_id.clone(),
            input_hash: input.input_hash.clone(),
            report: "Legacy width".into(),
            reads: Vec::new(),
            edits: vec![AgentLayerEdits {
                target: input.layers[0].guard.clone(),
                operations: vec![AgentEditOperation::SetWidth { width: 620.0 }],
            }],
        };
        result.validate_against(&input).unwrap();
        result.edits[0].operations = vec![AgentEditOperation::SetAnchor {
            anchor_id: "anchor-top".into(),
            x: 310.0,
            y: 700.0,
        }];
        result.validate_against(&input).unwrap();
        result.edits[0].operations = vec![AgentEditOperation::SetPoint {
            point_id: "point-1".into(),
            x: 0.0,
            y: 0.0,
        }];
        assert!(result.validate_against(&input).is_err());
    }

    #[test]
    fn generated_recipes_validate_geometry_scope_version_and_aggregate_bounds() {
        let input = input();
        let contour = serde_json::json!({"points":[
            {"x":0,"y":0,"type":"line"},
            {"x":100,"y":0,"type":"line"},
            {"x":0,"y":100,"type":"line"}
        ]});
        let mut result: ScriptRecipeResult = serde_json::from_value(serde_json::json!({
            "schema_version":2,"job_id":input.job_id,"input_hash":input.input_hash,"report":"shape",
            "edits":[{"target":input.layers[0].guard,"operations":[
                {"op":"append_contours","contours":[contour]}
            ]}]
        }))
        .unwrap();
        result.validate_against(&input).unwrap();
        result.schema_version = 1;
        assert!(result.validate_against(&input).is_err());
        result.schema_version = 2;
        result.edits[0].target.glyph = "outside-capture".into();
        assert!(result.validate_against(&input).is_err());
        result.edits[0].target = input.layers[0].guard.clone();
        let AgentEditOperation::AppendContours { contours } = &mut result.edits[0].operations[0]
        else {
            unreachable!();
        };
        contours[0].points[0].kind = DrawingPointType::Curve;
        assert!(result.validate_against(&input).is_err());
        let valid = serde_json::from_value(contour).unwrap();
        result.edits[0].operations = vec![
            AgentEditOperation::AppendContours {
                contours: vec![valid; 129]
            };
            2
        ];
        assert!(
            result.validate_against(&input).is_err(),
            "multiple appends share one geometry budget"
        );
    }

    #[test]
    fn capture_includes_read_only_kerning_groups_and_font_info_in_hash() {
        let mut project = project::Project::new_font("recipe-metadata-never-saved.ufo".into());
        project.add_document_glyph("V", 580.0, None).unwrap();
        let source = variable::SourceId(0);
        project
            .edit_document_source_metadata(source, |draft| {
                let mut info = draft.font_info().clone();
                info.names.family_name = Some("Recipe Sans".into());
                info.names.style_name = Some("Medium".into());
                info.metrics.units_per_em = Some(1000.0);
                info.metrics.ascender = Some(820.0);
                info.metrics.descender = Some(-210.0);
                info.metrics.x_height = Some(520.0);
                info.metrics.cap_height = Some(720.0);
                draft.set_font_info(info);

                let mut metadata = draft.font_metadata().clone();
                metadata
                    .set_kerning_group("A", KerningSide::First, Some("A"))
                    .unwrap();
                metadata
                    .set_kerning_group("V", KerningSide::Second, Some("V"))
                    .unwrap();
                metadata
                    .set_kerning_pair(
                        KerningParticipant::group(KerningSide::First, "A").unwrap(),
                        KerningParticipant::group(KerningSide::Second, "V").unwrap(),
                        Some(-65.0),
                    )
                    .unwrap();
                draft.set_font_metadata(metadata);
                Ok(())
            })
            .unwrap();

        let captured = capture(
            &project,
            source,
            &["A".into(), "V".into()],
            "metadata-job".into(),
            BTreeMap::new(),
        )
        .unwrap();
        let info = captured
            .font_info
            .as_ref()
            .expect("capture includes font_info");
        assert_eq!(
            info.family_name.as_deref(),
            Some("Recipe Sans"),
            "family_name should match captured font info"
        );
        assert_eq!(
            info.style_name.as_deref(),
            Some("Medium"),
            "style_name should match captured font info"
        );
        assert_eq!(
            info.units_per_em,
            Some(1000.0),
            "units_per_em should match captured font info"
        );
        assert_eq!(
            info.ascender,
            Some(820.0),
            "ascender should match captured font info"
        );
        assert_eq!(
            info.descender,
            Some(-210.0),
            "descender should match captured font info"
        );
        assert_eq!(
            info.x_height,
            Some(520.0),
            "x_height should match captured font info"
        );
        assert_eq!(
            info.cap_height,
            Some(720.0),
            "cap_height should match captured font info"
        );
        assert_eq!(
            captured.groups.get("public.kern1.A").map(Vec::as_slice),
            Some(&["A".to_owned()][..]),
            "kerning group membership should be captured"
        );
        assert_eq!(
            captured
                .kerning
                .get("public.kern1.A")
                .and_then(|seconds| seconds.get("public.kern2.V")),
            Some(&-65.0),
            "kerning pair value should be captured"
        );

        let mut altered_kerning = captured.clone();
        altered_kerning
            .kerning
            .get_mut("public.kern1.A")
            .unwrap()
            .insert("public.kern2.V".into(), -50.0);
        assert_ne!(
            altered_kerning.computed_hash().unwrap(),
            captured.input_hash,
            "kerning must be covered by input_hash"
        );
        assert!(
            altered_kerning.validate().is_err(),
            "stale hash after kerning change must fail validation"
        );

        let mut altered_group = captured.clone();
        altered_group
            .groups
            .get_mut("public.kern1.A")
            .unwrap()
            .push("Aacute".into());
        assert_ne!(
            altered_group.computed_hash().unwrap(),
            captured.input_hash,
            "groups must be covered by input_hash"
        );

        let mut altered_info = captured.clone();
        altered_info.font_info.as_mut().unwrap().cap_height = Some(730.0);
        assert_ne!(
            altered_info.computed_hash().unwrap(),
            captured.input_hash,
            "font_info must be covered by input_hash"
        );

        let mut invalid_info = captured;
        invalid_info.font_info.as_mut().unwrap().units_per_em = Some(-10.0);
        invalid_info.input_hash = invalid_info.computed_hash().unwrap();
        assert!(
            invalid_info.validate().is_err(),
            "negative units_per_em must be rejected"
        );
    }

    #[test]
    fn version_one_capture_rejects_font_metadata_extensions() {
        let mut legacy: ScriptRecipeInput = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/recipes/fixture-move-input.json"
        ))
        .unwrap();
        legacy.font_info = Some(ScriptRecipeFontInfo {
            family_name: Some("Legacy".into()),
            ..ScriptRecipeFontInfo::default()
        });
        legacy.input_hash = legacy.computed_hash().unwrap();
        assert!(
            legacy.validate().is_err(),
            "version 1 capture must reject font_info metadata"
        );
    }

    #[test]
    fn validates_and_applies_kerning_and_export_operations() {
        let mut project = project::Project::new_font("recipe-font-ops-never-saved.ufo".into());
        project.add_document_glyph("V", 580.0, None).unwrap();
        let source = variable::SourceId(0);
        let captured = capture(
            &project,
            source,
            &["A".into(), "V".into()],
            "font-ops-job".into(),
            BTreeMap::new(),
        )
        .unwrap();

        let mut output: ScriptRecipeOutput = serde_json::from_value(serde_json::json!({
            "schema_version": 2,
            "job_id": captured.job_id,
            "input_hash": captured.input_hash,
            "report": "Kern A/V and skip export for V",
            "reads": [captured.layers[0].guard, captured.layers[1].guard],
            "edits": [],
            "operations": [
                {"op": "set_kerning_pair", "first": "A", "second": "V", "value": -45.0},
                {"op": "set_kerning_pair", "first": "public.kern1.A", "second": "public.kern2.V", "value": null},
                {"op": "set_glyph_exported", "glyph": "V", "exported": false}
            ]
        }))
        .unwrap();
        output
            .validate_against(&captured)
            .expect("valid font-level operations pass validation");

        let changed = apply_font_operations(&mut project, source, &output.operations).unwrap();
        assert_eq!(changed, 2, "new pair and export toggle both apply");
        assert_eq!(
            project
                .document_font_metadata(source)
                .unwrap()
                .raw_kerning()
                .get("A")
                .and_then(|seconds| seconds.get("V")),
            Some(&-45.0),
            "kerning pair is stored in canonical source metadata"
        );
        assert!(
            !project
                .document_source_glyph_metadata(source, "V")
                .unwrap()
                .exported(),
            "glyph export flag is updated through Project"
        );

        let removed = apply_font_operations(
            &mut project,
            source,
            &[ScriptOperation::SetKerningPair {
                first: "A".into(),
                second: "V".into(),
                value: None,
            }],
        )
        .unwrap();
        assert_eq!(removed, 1, "removing an existing kerning pair counts as 1");
        assert!(
            project
                .document_font_metadata(source)
                .unwrap()
                .raw_kerning()
                .is_empty(),
            "removed kerning pair is cleared"
        );

        output.schema_version = 1;
        assert!(
            output.validate_against(&captured).is_err(),
            "version 1 results must reject font-level operations"
        );
        output.schema_version = 2;

        output.operations = vec![ScriptOperation::SetKerningPair {
            first: "public.kern2.V".into(),
            second: "A".into(),
            value: Some(-20.0),
        }];
        assert!(
            output.validate_against(&captured).is_err(),
            "wrong-side kerning group must be rejected"
        );

        output.operations = vec![ScriptOperation::SetKerningPair {
            first: "A".into(),
            second: "V".into(),
            value: Some(f64::NAN),
        }];
        assert!(
            output.validate_against(&captured).is_err(),
            "non-finite kerning value must be rejected"
        );

        output.operations = vec![ScriptOperation::SetGlyphExported {
            glyph: "outside-capture".into(),
            exported: false,
        }];
        assert!(
            output.validate_against(&captured).is_err(),
            "export toggle outside captured glyph scope must be rejected"
        );
    }

    #[test]
    fn production_budgets_accept_large_captures_and_proposals() {
        let layers: Vec<ScriptRecipeLayer> = (0..128)
            .map(|index| ScriptRecipeLayer {
                guard: AgentLayerGuard {
                    glyph: format!("g{index}"),
                    glyph_id: format!("glyph-{index}"),
                    layer: "public.default".into(),
                    expected_revision: format!("rev-{index}"),
                },
                width: 600.0,
                anchors: Vec::new(),
                contours: vec![ScriptRecipeContour {
                    id: format!("c-{index}"),
                    closed: true,
                    hyper: false,
                    points: (0..40)
                        .map(|point_index| ScriptRecipePoint {
                            id: format!("p-{index}-{point_index}"),
                            x: f64::from(point_index),
                            y: 0.0,
                            point_type: DrawingPointType::Line,
                            smooth: false,
                        })
                        .collect(),
                }],
                components: Vec::new(),
            })
            .collect();
        // 128 layers, 128 contours, 5,120 points exceeds the old 64-layer / 4,096-point caps.
        let large_input =
            ScriptRecipeInput::new("large-job".into(), 0, BTreeMap::new(), layers).unwrap();
        let edits: Vec<AgentLayerEdits> = large_input
            .layers
            .iter()
            .map(|layer| AgentLayerEdits {
                target: layer.guard.clone(),
                operations: vec![
                    AgentEditOperation::SetWidth { width: 610.0 },
                    AgentEditOperation::SetPoint {
                        point_id: layer.contours[0].points[0].id.clone(),
                        x: 1.0,
                        y: 2.0,
                    },
                    AgentEditOperation::SetPoint {
                        point_id: layer.contours[0].points[1].id.clone(),
                        x: 3.0,
                        y: 4.0,
                    },
                ],
            })
            .collect();
        // 384 operations exceeds the old 256-operation cap while staying within MAX_RECIPE_OPERATIONS.
        let large_result = ScriptRecipeOutput {
            schema_version: SCRIPT_RECIPE_SCHEMA_VERSION,
            job_id: large_input.job_id.clone(),
            input_hash: large_input.input_hash.clone(),
            report: "Batch width and point pass".into(),
            reads: Vec::new(),
            edits,
            operations: Vec::new(),
        };
        large_result
            .validate_against(&large_input)
            .expect("expanded production budgets accept 128 layers / 5120 points / 384 ops");

        let mut oversized_ops = large_result;
        oversized_ops.operations = (0..=MAX_RECIPE_OPERATIONS)
            .map(|index| ScriptOperation::SetKerningPair {
                first: "A".into(),
                second: format!("g{index}"),
                value: Some(-10.0),
            })
            .collect();
        assert!(
            oversized_ops.validate_against(&large_input).is_err(),
            "proposals exceeding MAX_RECIPE_OPERATIONS must be rejected"
        );
    }
}
