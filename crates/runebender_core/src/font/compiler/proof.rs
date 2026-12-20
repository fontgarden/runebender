// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Immutable compiled-font proof inputs and results.
//!
//! The application captures [`CompileProofInput`] while it owns the canonical
//! document, then moves it to a worker for [`compile`].
//! Proof rendering never borrows a [`Project`]: `HarfRust` shaping, `Skrifa`
//! outlines and the PNG all derive from the one compiled OpenType byte buffer.
//! The live-session adapter owns snapshot handles, epochs and late-result
//! rejection around these values.

pub mod vision;

use std::sync::Arc;

use crate::formats::designbot::render_with_identity;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::super::project::{CanonicalDocumentEditTransaction, Project};
use super::CompiledFont;
use crate::text::buffer::TextProofSelection;
use crate::text::shape::ShapingFont;
mod output_colors {
    #![expect(
        dead_code,
        reason = "proof rendering reads only the generated proof paper and ink tokens"
    )]
    #![expect(
        unreachable_pub,
        reason = "shared build.rs token file declares public constants for crate::ui::color::output"
    )]
    include!(concat!(env!("OUT_DIR"), "/output_colors.rs"));
}

use output_colors::proof;

const MAX_TEXT_BYTES: usize = 4 * 1024;
const MAX_SHAPED_GLYPHS: usize = 1024;
const MAX_FEATURES: usize = 64;
const MAX_LANGUAGE_BYTES: usize = 35;
const PROOF_WIDTH: u32 = 1024;
const PROOF_HEIGHT: u32 = 1024;
const PROOF_MARGIN: f64 = 32.0;
const PROOF_LINE_HEIGHT: f64 = 180.0;
const MAX_PAGE_LINES: usize = 64;

/// Failure to validate, shape, lay out or render an immutable compiled proof.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProofError {
    /// The requested pixel dimensions, scale, or layout settings are invalid.
    InvalidRendering(&'static str),
    /// The proof text, shaping settings, or detail target is invalid.
    InvalidRecipe(&'static str),
    /// The number of explicit page lines exceeds the proof limit.
    TooManyPageLines,
    /// The proof text is empty or exceeds the byte limit.
    InvalidTextLength,
    /// The number of feature overrides exceeds the proof limit.
    TooManyFeatures,
    /// The shaping language is not an accepted BCP 47 tag.
    InvalidLanguage,
    /// The number of explicit vertical columns exceeds the proof limit.
    TooManyColumns,
    /// The number of page line settings differs from the number of text lines.
    PageLineMismatch,
    /// A designer-provided script failed validation.
    InvalidSpecimenScript(String),
    /// The requested normalized location does not have one coordinate per compiled axis.
    AxisCount {
        /// Number of requested coordinates.
        coordinates: usize,
        /// Number of axes in the compiled font.
        axes: usize,
    },
    /// Scripted pages do not produce a text-shaping trace.
    NoShapedRun,
    /// The shaper could not read the font or shape the requested text.
    Shaping(String),
    /// The shaped run exceeds the bounded glyph budget.
    TooManyGlyphs,
    /// The selected occurrence is no longer at the recorded UTF-8 cluster.
    ChangedOccurrence,
    /// The proof has no image for the requested detail view.
    DetailUnavailable,
    /// Compiled font bytes could not be read or their outlines could not be drawn.
    CompiledFont(super::CompileError),
    /// The selected glyph ID had no corresponding compiled outline entry.
    MissingOutline(u16),
    /// The font reported an invalid units-per-em value.
    InvalidUnitsPerEm,
    /// The proof's computed font-to-pixel scale is non-finite.
    InvalidScale,
    /// A shaped glyph has a non-finite position or advance.
    InvalidGlyphPosition,
    /// The shaped glyphs could not fit the requested proof bounds.
    Layout(&'static str),
    /// The retained detail crop could not be constructed.
    DetailLayout(&'static str),
    /// The Designbot renderer or specimen script failed.
    Renderer(String),
    /// Context and detail rendered with different Designbot executables.
    ChangedRenderer,
    /// The proof renderer returned bytes other than PNG.
    InvalidPng(ProofView),
    /// The proof recipe could not be encoded for its content digest.
    RecipeEncoding(serde_json::Error),
}

impl std::fmt::Display for ProofError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRendering(message)
            | Self::InvalidRecipe(message)
            | Self::Layout(message)
            | Self::DetailLayout(message) => f.write_str(message),
            Self::TooManyPageLines => write!(f, "a proof page has at most {MAX_PAGE_LINES} lines"),
            Self::InvalidTextLength => write!(
                f,
                "proof text must contain 1 to {MAX_TEXT_BYTES} UTF-8 bytes"
            ),
            Self::TooManyFeatures => {
                write!(f, "proof accepts at most {MAX_FEATURES} feature overrides")
            }
            Self::InvalidLanguage => write!(
                f,
                "proof language must be 1 to {MAX_LANGUAGE_BYTES} ASCII BCP 47 bytes"
            ),
            Self::TooManyColumns => write!(
                f,
                "a proof accepts at most {MAX_PAGE_LINES} explicit columns"
            ),
            Self::PageLineMismatch => {
                f.write_str("a proof page needs one line setting per line of text")
            }
            Self::InvalidSpecimenScript(message)
            | Self::Shaping(message)
            | Self::Renderer(message) => f.write_str(message),
            Self::AxisCount { coordinates, axes } => write!(
                f,
                "proof location has {coordinates} coordinates, but compiled font has {axes} axes"
            ),
            Self::NoShapedRun => f.write_str("a scripted specimen has no shaped text run"),
            Self::TooManyGlyphs => write!(f, "proof shapes at most {MAX_SHAPED_GLYPHS} glyphs"),
            Self::ChangedOccurrence => {
                f.write_str("selected shaped occurrence changed in the compiled proof")
            }
            Self::DetailUnavailable => f.write_str("proof has no selected-target detail"),
            Self::CompiledFont(error) => error.fmt(f),
            Self::MissingOutline(id) => write!(f, "compiled outline missing for glyph {id}"),
            Self::InvalidUnitsPerEm => {
                f.write_str("compiled font has an invalid units-per-em value")
            }
            Self::InvalidScale => f.write_str("proof scale is non-finite"),
            Self::InvalidGlyphPosition => {
                f.write_str("compiled glyph positioning contains a non-finite value")
            }
            Self::ChangedRenderer => {
                f.write_str("Designbot executable changed between proof views")
            }
            Self::InvalidPng(ProofView::Context) => {
                f.write_str("proof renderer did not return a PNG")
            }
            Self::InvalidPng(ProofView::Vision) => {
                f.write_str("renderer returned an invalid vision PNG")
            }
            Self::InvalidPng(ProofView::Detail) => {
                f.write_str("detail renderer did not return a PNG")
            }
            Self::RecipeEncoding(error) => write!(f, "could not encode recipe: {error}"),
        }
    }
}

impl std::error::Error for ProofError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CompiledFont(error) => Some(error),
            Self::RecipeEncoding(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ProofError> for String {
    fn from(error: ProofError) -> Self {
        error.to_string()
    }
}

/// Pixel dimensions and colors used to paint one compiled proof.
///
/// Coordinates in a Designbot scene are y-up. The first baseline is measured
/// from the bottom edge; subsequent wrapped lines move upward by `line_height_px`.
/// Wrapping is a bounded advance-based preview, not paragraph layout or line breaking.
/// RTL runs must fit one line; wrapping them would require cluster-aware layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CompiledProofRendering {
    /// Raster width in pixels.
    pub width_px: u32,
    /// Raster height in pixels.
    pub height_px: u32,
    /// Rendered pixels per font em, independent of the font's units per em.
    pub pixels_per_em: f64,
    /// Inset from the left and right edges, and from the top and bottom edges in vertical text.
    pub margin_px: f64,
    /// First line baseline in pixels from the bottom edge.
    pub first_baseline_px: f64,
    /// Distance between wrapped line baselines, or between vertical columns, in pixels.
    pub line_height_px: f64,
    /// RGB paper color, painted beneath the glyphs.
    pub background_rgb: [u8; 3],
    /// RGB glyph color.
    pub ink_rgb: [u8; 3],
    /// A page layout: one entry per line of the recipe text, split at
    /// `\n`, each set at its own size and baseline. Lines that run past
    /// the page are clipped by it. Empty means the single wrapped run above.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<CompiledProofLine>,
}

/// How one line of a page is set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompiledProofLine {
    /// Rendered pixels per font em for this line.
    pub pixels_per_em: f64,
    /// The line's baseline in pixels from the bottom edge.
    pub baseline_px: f64,
    /// Where the line sits across the page.
    #[serde(default)]
    pub align: CompiledProofAlign,
}

/// Reading direction for one compiled proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum CompiledProofDirection {
    /// Horizontal text progressing left to right.
    #[serde(rename = "ltr")]
    LeftToRight,
    /// Horizontal text progressing right to left.
    #[serde(rename = "rtl")]
    RightToLeft,
    /// Vertical text progressing down each column, with columns ordered from right to left.
    #[serde(rename = "ttb")]
    TopToBottom,
}

impl CompiledProofDirection {
    /// Resolve an optional direction against the older horizontal direction flag.
    pub fn resolve(direction: Option<Self>, right_to_left: bool) -> Self {
        direction.unwrap_or(if right_to_left {
            Self::RightToLeft
        } else {
            Self::LeftToRight
        })
    }

    /// The direction tag used by proof manifests and `HarfBuzz` traces.
    pub fn tag(self) -> &'static str {
        match self {
            Self::LeftToRight => "ltr",
            Self::RightToLeft => "rtl",
            Self::TopToBottom => "ttb",
        }
    }
}

/// Horizontal placement of a page line.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CompiledProofAlign {
    /// Start at the left margin.
    #[default]
    Start,
    /// Center on the page.
    Center,
}

impl Default for CompiledProofRendering {
    fn default() -> Self {
        Self {
            width_px: PROOF_WIDTH,
            height_px: PROOF_HEIGHT,
            pixels_per_em: 160.0,
            margin_px: PROOF_MARGIN,
            first_baseline_px: 180.0,
            line_height_px: PROOF_LINE_HEIGHT,
            background_rgb: proof::PAPER,
            ink_rgb: {
                let [r, g, b, _] = proof::INK;
                [r, g, b]
            },
            lines: Vec::new(),
        }
    }
}

impl CompiledProofRendering {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// Lines shaped independently, each with its starting UTF-8 offset in the recipe text.
    /// Page settings split at newlines; ordinary wrapped proofs use the whole input.
    pub fn shaping_lines<'a>(
        &self,
        text: &'a str,
    ) -> impl Iterator<Item = (usize, &'a str)> + use<'a> {
        self.shaping_spans(text, CompiledProofDirection::LeftToRight)
    }

    /// Shape each explicitly positioned line or vertical column independently.
    pub fn shaping_spans<'a>(
        &self,
        text: &'a str,
        direction: CompiledProofDirection,
    ) -> impl Iterator<Item = (usize, &'a str)> + use<'a> {
        let split = !self.lines.is_empty() || direction == CompiledProofDirection::TopToBottom;
        let limit = if split { usize::MAX } else { 1 };
        text.splitn(limit, '\n').scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len() + 1;
            Some((start, line))
        })
    }

    /// Reject settings that could overflow the scene or make the layout unusable.
    pub fn validate(&self) -> Result<(), ProofError> {
        if !(128..=2048).contains(&self.width_px) || !(128..=2048).contains(&self.height_px) {
            return Err(ProofError::InvalidRendering(
                "proof dimensions must be 128 to 2048 pixels",
            ));
        }
        if !self.pixels_per_em.is_finite() || !(4.0..=512.0).contains(&self.pixels_per_em) {
            return Err(ProofError::InvalidRendering(
                "proof pixels per em must be finite and between 4 and 512",
            ));
        }
        if !self.margin_px.is_finite()
            || self.margin_px < 0.0
            || self.margin_px > 256.0
            || self.margin_px * 2.0 >= f64::from(self.width_px)
        {
            return Err(ProofError::InvalidRendering(
                "proof margin must be finite and leave positive line width",
            ));
        }
        if !self.first_baseline_px.is_finite()
            || self.first_baseline_px <= 0.0
            || self.first_baseline_px >= f64::from(self.height_px)
        {
            return Err(ProofError::InvalidRendering(
                "proof first baseline must be finite and inside the image",
            ));
        }
        if !self.line_height_px.is_finite() || !(4.0..=1024.0).contains(&self.line_height_px) {
            return Err(ProofError::InvalidRendering(
                "proof line height must be finite and between 4 and 1024 pixels",
            ));
        }
        if self.lines.len() > MAX_PAGE_LINES {
            return Err(ProofError::TooManyPageLines);
        }
        for line in &self.lines {
            if !line.pixels_per_em.is_finite() || !(4.0..=512.0).contains(&line.pixels_per_em) {
                return Err(ProofError::InvalidRendering(
                    "page line pixels per em must be finite and between 4 and 512",
                ));
            }
            if !line.baseline_px.is_finite()
                || line.baseline_px < 0.0
                || line.baseline_px > f64::from(self.height_px)
            {
                return Err(ProofError::InvalidRendering(
                    "page line baseline must be finite and inside the image",
                ));
            }
        }
        Ok(())
    }
}

/// A compiler identity for a proof snapshot.
///
/// This identifies the pinned compiler sources used to make the bytes.
/// It is not a hash of an application executable; session adapters add that
/// stronger process identity when one is available.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CompilerIdentity {
    /// Stable label for this Cargo build and its resolved `Cargo.lock`.
    pub label: String,
    /// SHA-256 digest of [`Self::label`].
    pub sha256: String,
}

impl CompilerIdentity {
    fn current() -> Self {
        let lock_sha256 = env!("RUNEBENDER_CARGO_LOCK_SHA256");
        let label = format!(
            "runebender={};cargo-lock={lock_sha256}",
            env!("CARGO_PKG_VERSION"),
        );
        let sha256 = sha256(label.as_bytes());
        Self { label, sha256 }
    }
}

/// Immutable canonical compile inputs captured from one document revision.
///
/// The source font is private so callers cannot change it between capture and
/// compilation or mistake it for a second editable document model.
#[derive(Clone, Debug)]
pub struct CompileProofInput {
    document_revision: u64,
    compiler: CompilerIdentity,
    canonical_input_sha256: String,
    font: babelfont::Font,
    vision_scene: Option<(vision::VisionRecipe, serde_json::Value)>,
}

impl CompileProofInput {
    /// Attach the editable geometry scene captured from the same project before compilation.
    pub fn with_vision_scene(
        mut self,
        recipe: vision::VisionRecipe,
        scene: serde_json::Value,
    ) -> Self {
        self.vision_scene = Some((recipe, scene));
        self
    }

    /// Canonical revision from which the input was captured.
    pub fn document_revision(&self) -> u64 {
        self.document_revision
    }

    /// Compiler identity captured with the canonical input.
    pub fn compiler(&self) -> &CompilerIdentity {
        &self.compiler
    }

    /// SHA-256 of the captured canonical compiler source, including resolved features.
    pub fn canonical_input_sha256(&self) -> &str {
        &self.canonical_input_sha256
    }

    /// Compile a captured reading specimen with the editor's unfinished-glyph preview policy.
    ///
    /// Run this after deriving the proposal so both the working and proposed reading fonts
    /// receive the same compatibility adjustments before shaping with their OpenType features.
    pub fn compile_preview(mut self) -> Result<Arc<CompiledFont>, super::CompileError> {
        super::preview_tolerance::make_tolerant(&mut self.font)?;
        CompiledFont::build(self.font).map(Arc::new)
    }

    /// Encode a captured reading specimen for compilation in the browser worker.
    #[cfg(target_arch = "wasm32")]
    pub fn into_worker_snapshot(
        mut self,
        tolerate_unfinished: bool,
    ) -> Result<Vec<u8>, super::CompileError> {
        if tolerate_unfinished {
            super::preview_tolerance::make_tolerant(&mut self.font)?;
        }
        serde_json::to_vec(&self.font)
            .map_err(|error| super::CompileError::Input(error.to_string()))
    }

    /// Derive a full-font specimen with only the reviewed persisted proposal glyph replaced.
    /// Foreground revision guards are identical to Apply; the canonical project is unchanged.
    pub fn with_proposal_glyph(
        &self,
        project: &Project,
        source: crate::font::variable::SourceId,
        task: &str,
        glyph: &str,
    ) -> Result<Self, String> {
        use crate::font::variable::GlyphLayerAddress;
        if project.document_revision() != self.document_revision {
            return Err("document changed after proof capture".into());
        }
        if capture(project)?.canonical_input_sha256 != self.canonical_input_sha256 {
            return Err("compiler inputs changed after proof capture".into());
        }
        crate::font::proposal::validate_project_glyph_install(project, source, task, glyph, true)
            .map_err(|error| error.to_string())?;
        let address = GlyphLayerAddress {
            glyph: glyph.into(),
            layer: project
                .document_source(source)
                .ok_or("unknown source")?
                .default_layer(),
        };
        let before = project
            .capture_document_layer(&address)
            .ok_or("missing foreground")?;
        let proposed = project
            .document_layer(glyph, &crate::font::proposal::proposal_layer(source, task))
            .ok_or("missing proposal")?;
        let replacement = crate::font::proposal::install_replacement(&address, proposed, &before);
        let mut derived = self.clone();
        let key = crate::font::babelfont::layer_key(&address.layer);
        let target = derived
            .font
            .glyphs
            .0
            .iter_mut()
            .find(|item| item.name.as_str() == glyph)
            .and_then(|item| item.get_layer_mut(&key))
            .ok_or("missing compiler layer")?;
        let (layer, _) = replacement.into_parts();
        target.width = layer.width;
        target.shapes = layer.shapes;
        target.anchors = layer.anchors;
        derived.canonical_input_sha256 =
            sha256(&serde_json::to_vec(&derived.font).map_err(|error| error.to_string())?);
        Ok(derived)
    }

    /// Derive a complete family proof input from one guarded, unpublished edit transaction.
    ///
    /// The original input remains the baseline for both branches.
    /// All sources, axes, features and compiler metadata remain captured; only the transaction's
    /// widths, anchors and contours change in this private compilation projection.
    /// Replacement topology must remain compatible with the captured sources for compilation.
    /// The application must also bind this operation to the captured document epoch.
    /// A fresh capture is used only to reject changed inputs, including external feature includes;
    /// it never replaces the retained baseline or supplies the derived proof's compiler source.
    pub fn with_staged_edit(
        &self,
        project: &Project,
        transaction: &CanonicalDocumentEditTransaction,
    ) -> Result<Self, String> {
        if project.document_revision() != self.document_revision {
            return Err("document changed after the baseline proof capture".into());
        }
        let replacements = project
            .preview_document_edit_transaction(transaction)
            .map_err(|error| error.to_string())?;
        if capture(project)?.canonical_input_sha256 != self.canonical_input_sha256 {
            return Err("compiler inputs changed after the baseline proof capture".into());
        }
        let mut derived = self.clone();
        for replacement in replacements {
            let address = replacement.address().clone();
            let key = super::super::babelfont::layer_key(&address.layer);
            let target = derived
                .font
                .glyphs
                .0
                .iter_mut()
                .find(|glyph| glyph.name.as_str() == address.glyph)
                .and_then(|glyph| glyph.get_layer_mut(&key))
                .ok_or("staged layer is absent from the captured compiler input")?;
            let (layer, _) = replacement.into_parts();
            target.width = layer.width;
            target.shapes = layer.shapes;
            target.anchors = layer.anchors;
        }
        derived.canonical_input_sha256 = sha256(
            &serde_json::to_vec(&derived.font)
                .map_err(|error| format!("could not encode derived compiler input: {error}"))?,
        );
        Ok(derived)
    }
}

/// Capture canonical compile inputs without compiling or borrowing UI state.
///
/// Move the returned value to a worker and call [`compile`].
pub fn capture(project: &Project) -> Result<CompileProofInput, super::CompileError> {
    let mut font = project.babelfont_snapshot()?;
    font.source = None;
    font.features.include_paths.clear();
    let canonical_input_sha256 = sha256(
        &serde_json::to_vec(&font)
            .map_err(|error| format!("could not encode captured compiler input: {error}"))?,
    );
    Ok(CompileProofInput {
        document_revision: project.document_revision(),
        compiler: CompilerIdentity::current(),
        canonical_input_sha256,
        font,
        vision_scene: None,
    })
}

/// An immutable compiled-font snapshot suitable for any number of proofs.
#[derive(Clone, Debug)]
pub struct CompiledProofSnapshot {
    document_revision: u64,
    compiler: CompilerIdentity,
    canonical_input_sha256: String,
    font_sha256: String,
    font: Arc<CompiledFont>,
    vision_scene: Option<(vision::VisionRecipe, serde_json::Value)>,
}

impl CompiledProofSnapshot {
    /// Canonical document revision captured before this compilation began.
    pub fn document_revision(&self) -> u64 {
        self.document_revision
    }

    /// Identity of the compiler that made the OpenType bytes.
    pub fn compiler(&self) -> &CompilerIdentity {
        &self.compiler
    }

    /// SHA-256 of the canonical compiler source captured before worker compilation.
    pub fn canonical_input_sha256(&self) -> &str {
        &self.canonical_input_sha256
    }

    /// SHA-256 of the exact OpenType bytes shaped and rendered by this snapshot.
    pub fn font_sha256(&self) -> &str {
        &self.font_sha256
    }

    /// The exact compiled font for native selectable specimens and shaping.
    pub fn compiled_font(&self) -> Arc<CompiledFont> {
        self.font.clone()
    }

    /// Final compiler glyph order, indexed by OpenType glyph ID.
    pub fn glyph_order(&self) -> &[String] {
        &self.font.glyph_order
    }
}

/// Compile captured inputs into an immutable byte snapshot.
///
/// A failure returns no snapshot, so a caller cannot accidentally attach a
/// previous image or hash to a failed current compilation.
pub fn compile(input: CompileProofInput) -> Result<CompiledProofSnapshot, super::CompileError> {
    let font = Arc::new(CompiledFont::build(input.font)?);
    let font_sha256 = sha256(&font.bytes);
    Ok(CompiledProofSnapshot {
        document_revision: input.document_revision,
        compiler: input.compiler,
        canonical_input_sha256: input.canonical_input_sha256,
        font_sha256,
        font,
        vision_scene: input.vision_scene,
    })
}

/// A bounded shaping and rendering recipe for one compiled proof.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompiledProofRecipe {
    /// UTF-8 text to shape.
    pub text: String,
    /// Normalized variation coordinates in the compiled font's axis order.
    pub normalized_location: Vec<f64>,
    /// Legacy horizontal direction when no explicit direction is supplied.
    #[serde(default)]
    pub right_to_left: bool,
    /// Optional direction that takes precedence over the legacy flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<CompiledProofDirection>,
    /// Explicit OpenType feature overrides over the complete text run.
    pub features: Vec<(String, bool)>,
    /// Optional ISO 15924 script override such as `arab`.
    pub script: Option<String>,
    /// Optional BCP 47 language override such as `ar`.
    pub language: Option<String>,
    /// Bounded raster scale, wrapping geometry and proof colors.
    /// Absent settings retain the original 1024-pixel, 160-pixel-per-em scene.
    #[serde(default, skip_serializing_if = "CompiledProofRendering::is_default")]
    pub rendering: CompiledProofRendering,
    /// Selected glyph form and occurrence captured from editor text, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<CompiledProofTarget>,
    /// Optional source geometry view accompanying the compiled text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<vision::VisionRecipe>,
    /// Drawing code that paints the whole proof in place of the shaped text, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specimen_script: Option<crate::formats::specimen_script::SpecimenScript>,
}

/// A selected shaped occurrence that must survive compilation of both proof branches.
///
/// Name, cluster and paint-order occurrence identify a form without reusing a snapshot-specific
/// numeric glyph ID. A changed substitution fails explicitly instead of selecting another glyph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompiledProofTarget {
    /// Compiler glyph name of the selected contextual form.
    pub glyph_name: String,
    /// UTF-8 byte offset of the selected source cluster.
    pub cluster: u32,
    /// Paint-order occurrence among glyphs with this name.
    pub occurrence: u32,
    /// Frozen pen position from the selected text run, used to align detail views across edits.
    /// Older recipes omit it and continue to render context proofs only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_pen_x: Option<f64>,
}

impl CompiledProofRecipe {
    /// Preserve a widget-owned text selection as an exact proof recipe.
    pub fn from_text_selection(selection: TextProofSelection) -> Result<Self, ProofError> {
        let recipe = Self {
            text: selection.text,
            normalized_location: selection.normalized_location,
            right_to_left: selection.right_to_left,
            direction: None,
            features: selection.features,
            script: selection.script,
            language: selection.language,
            rendering: CompiledProofRendering {
                pixels_per_em: 32.0,
                ..CompiledProofRendering::default()
            },
            target: Some(CompiledProofTarget {
                glyph_name: selection.glyph_name,
                cluster: selection.cluster,
                occurrence: selection.occurrence,
                reference_pen_x: Some(selection.reference_pen_x),
            }),
            vision: None,
            specimen_script: None,
        };
        recipe.validate()?;
        Ok(recipe)
    }

    /// Direction used for shaping and placement.
    pub fn direction(&self) -> CompiledProofDirection {
        CompiledProofDirection::resolve(self.direction, self.right_to_left)
    }

    /// Validate bounded, finite inputs before expensive outline extraction.
    pub fn validate(&self) -> Result<(), ProofError> {
        self.rendering.validate()?;
        if let Some(vision) = &self.vision
            && (self.specimen_script.is_some() || !(1..=24).contains(&vision.glyphs.len()))
        {
            return Err(ProofError::InvalidRecipe(
                "source vision requires 1 to 24 glyphs and an ordinary compiled proof",
            ));
        }
        if let Some(script) = &self.specimen_script {
            script
                .validate()
                .map_err(ProofError::InvalidSpecimenScript)?;
        }
        if self.text.is_empty() || self.text.len() > MAX_TEXT_BYTES {
            return Err(ProofError::InvalidTextLength);
        }
        if !self
            .normalized_location
            .iter()
            .all(|value| value.is_finite() && (-1.0..=1.0).contains(value))
        {
            return Err(ProofError::InvalidRecipe(
                "proof location must contain finite normalized values from -1 through 1",
            ));
        }
        if self.features.len() > MAX_FEATURES {
            return Err(ProofError::TooManyFeatures);
        }
        if self
            .features
            .iter()
            .any(|(tag, _)| tag.len() != 4 || !tag.is_ascii())
        {
            return Err(ProofError::InvalidRecipe(
                "proof feature tags must be four ASCII bytes",
            ));
        }
        if self
            .script
            .as_deref()
            .is_some_and(|script| script.len() != 4 || !script.is_ascii())
        {
            return Err(ProofError::InvalidRecipe(
                "proof script must be a four-byte ISO 15924 tag",
            ));
        }
        if self.language.as_deref().is_some_and(|language| {
            language.is_empty()
                || language.len() > MAX_LANGUAGE_BYTES
                || !language
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }) {
            return Err(ProofError::InvalidLanguage);
        }
        if self.target.as_ref().is_some_and(|target| {
            let cluster = usize::try_from(target.cluster).ok();
            let occurrence = usize::try_from(target.occurrence).ok();
            target.glyph_name.is_empty()
                || target.glyph_name.len() > 255
                || cluster.is_none_or(|cluster| {
                    cluster >= self.text.len() || !self.text.is_char_boundary(cluster)
                })
                || occurrence.is_none_or(|occurrence| occurrence >= MAX_SHAPED_GLYPHS)
                || target
                    .reference_pen_x
                    .is_some_and(|pen| !pen.is_finite() || pen.abs() > 1.0e9)
        }) {
            return Err(ProofError::InvalidRecipe(
                "proof target has an invalid glyph name, cluster or occurrence",
            ));
        }
        let direction = self.direction();
        if direction == CompiledProofDirection::TopToBottom {
            if self.target.is_some() {
                return Err(ProofError::InvalidRecipe(
                    "a vertical proof does not support a horizontal detail target",
                ));
            }
            if self.text.split('\n').count() > MAX_PAGE_LINES {
                return Err(ProofError::TooManyColumns);
            }
            if 2.0 * self.rendering.margin_px >= f64::from(self.rendering.height_px) {
                return Err(ProofError::InvalidRecipe(
                    "proof margin must leave positive column height",
                ));
            }
        }
        if !self.rendering.lines.is_empty() {
            if self.text.split('\n').count() != self.rendering.lines.len() {
                return Err(ProofError::PageLineMismatch);
            }
            if direction != CompiledProofDirection::LeftToRight || self.target.is_some() {
                return Err(ProofError::InvalidRecipe(
                    "a proof page sets left-to-right text without a target",
                ));
            }
        }
        Ok(())
    }
}

/// One shaped glyph in a compiled proof.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CompiledProofGlyph {
    /// OpenType glyph ID in the compiled snapshot.
    pub glyph_id: u16,
    /// Compiler glyph name resolved from the snapshot glyph order by glyph ID.
    pub glyph_name: Option<String>,
    /// UTF-8 byte offset of the source cluster.
    pub cluster: u32,
    /// Positioned horizontal advance in font units.
    pub x_advance: f64,
    /// Signed vertical advance in font units.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub y_advance: f64,
    /// Positioned horizontal offset in font units.
    pub x_offset: f64,
    /// Positioned vertical offset in font units.
    pub y_offset: f64,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "Serde passes a field reference to skip_serializing_if"
)]
fn is_zero(value: &f64) -> bool {
    value.classify() == std::num::FpCategory::Zero
}

/// Complete compiled proof data, including PNG bytes.
#[derive(Clone, Debug)]
pub struct CompiledProof {
    /// Identity of the immutable source bytes.
    pub font_sha256: String,
    /// Document revision captured before the compiler began.
    pub document_revision: u64,
    /// Compiler identity of the byte snapshot.
    pub compiler: CompilerIdentity,
    /// SHA-256 of the canonical compiler source captured before compilation.
    pub canonical_input_sha256: String,
    /// Exact recipe used for shaping and painting.
    pub recipe: CompiledProofRecipe,
    /// SHA-256 of the exact serialized recipe shared by context and detail.
    pub recipe_sha256: String,
    /// Measured identity of the Designbot executable used for both rasters.
    pub renderer: crate::formats::designbot::RendererIdentity,
    /// Positioned glyphs from `HarfRust`, in paint order.
    pub glyphs: Vec<CompiledProofGlyph>,
    /// Paint-order selected occurrence in the full shaped run, if any.
    pub target_glyph_index: Option<usize>,
    /// Bounded PNG rasterized from Skrifa outlines of those glyphs.
    pub png: Vec<u8>,
    /// Enlarged crop around the selected occurrence, when the recipe has a target.
    pub detail: Option<CompiledProofDetail>,
    /// Optional separate canonical source view, including its pixel dimensions.
    pub vision: Option<(CompiledProofRendering, Vec<u8>)>,
}

/// Enlarged selected-target raster from the same shaped glyph sequence.
#[derive(Clone, Debug)]
pub struct CompiledProofDetail {
    /// Bounded raster settings of the detail view.
    pub rendering: CompiledProofRendering,
    /// Paint-order index in the full shaped proof, never a re-shaped occurrence.
    pub target_glyph_index: usize,
    /// Fixed translation and scale derived from the captured text pen, not candidate ink bounds.
    pub crop: ProofDetailCrop,
    /// Detail PNG bytes.
    pub png: Vec<u8>,
}

/// Geometry needed to compare context-preserving enlarged views.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProofDetailCrop {
    /// Translation of the run's font-unit origin into detail pixels.
    pub origin_px: [f64; 2],
    /// Pixel scale per font unit.
    pub font_units_to_px: f64,
    /// Immutable selected pen from the editor's original shaped run.
    pub reference_pen_x: f64,
}

/// Retained view of one immutable compiled proof.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ProofView {
    /// Full shaped text at the recipe's context scale.
    #[default]
    Context,
    /// Enlarged crop around the exact selected occurrence.
    Detail,
    /// Labeled canonical master geometry captured with this compiled proof.
    Vision,
}

impl ProofView {
    /// Whether this selector retains the legacy full-context request encoding.
    pub fn is_context(&self) -> bool {
        *self == Self::Context
    }
}

/// Borrowed raster and placement metadata from one retained proof view.
#[derive(Debug)]
pub struct CompiledProofImage<'a> {
    /// Already-rendered PNG bytes.
    pub bytes: &'a [u8],
    /// Raster size, scale, colors and layout settings.
    pub rendering: &'a CompiledProofRendering,
    /// Paint-order index of the selected glyph in the complete shaped run.
    pub target_glyph_index: Option<usize>,
    /// Fixed selected-pen crop transform, present only for detail.
    pub crop: Option<&'a ProofDetailCrop>,
}

impl CompiledProof {
    /// Select retained image bytes and rendering settings without rerendering.
    pub fn image(&self, view: ProofView) -> Result<CompiledProofImage<'_>, ProofError> {
        match view {
            ProofView::Context => Ok(CompiledProofImage {
                bytes: &self.png,
                rendering: &self.recipe.rendering,
                target_glyph_index: self.target_glyph_index,
                crop: None,
            }),
            ProofView::Vision => {
                let (rendering, bytes) = self.vision.as_ref().ok_or(ProofError::InvalidRecipe(
                    "this proof has no source vision view",
                ))?;
                Ok(CompiledProofImage {
                    bytes,
                    rendering,
                    target_glyph_index: None,
                    crop: None,
                })
            }
            ProofView::Detail => {
                let detail = self.detail.as_ref().ok_or(ProofError::DetailUnavailable)?;
                Ok(CompiledProofImage {
                    bytes: &detail.png,
                    rendering: &detail.rendering,
                    target_glyph_index: Some(detail.target_glyph_index),
                    crop: Some(&detail.crop),
                })
            }
        }
    }
}

/// Shape the text of a compiled proof without extracting outlines or launching a renderer.
pub fn shape_text(
    snapshot: &CompiledProofSnapshot,
    recipe: &CompiledProofRecipe,
) -> Result<Vec<CompiledProofGlyph>, ProofError> {
    recipe.validate()?;
    if recipe.specimen_script.is_some() {
        return Err(ProofError::NoShapedRun);
    }
    shape_runs(snapshot, recipe).map(|(glyphs, _)| glyphs)
}

fn shape_runs(
    snapshot: &CompiledProofSnapshot,
    recipe: &CompiledProofRecipe,
) -> Result<(Vec<CompiledProofGlyph>, Vec<usize>), ProofError> {
    if recipe.normalized_location.len() != snapshot.font.axis_tags.len() {
        return Err(ProofError::AxisCount {
            coordinates: recipe.normalized_location.len(),
            axes: snapshot.font.axis_tags.len(),
        });
    }
    let shaper = ShapingFont::from_shared_bytes(Arc::clone(&snapshot.font.bytes))
        .map_err(ProofError::Shaping)?
        .at_normalized(recipe.normalized_location.clone());
    let (glyphs, spans) = shape_spans(snapshot, recipe, &shaper)?;
    if recipe.direction() == CompiledProofDirection::TopToBottom
        && let Some(shaper) = shaper
            .with_compiled_vertical_origins(glyphs.iter().map(|glyph| glyph.glyph_id))
            .map_err(ProofError::Shaping)?
    {
        // Resolve substitutions first so a short specimen only visits the glyphs it uses.
        return shape_spans(snapshot, recipe, &shaper);
    }
    Ok((glyphs, spans))
}

fn shape_spans(
    snapshot: &CompiledProofSnapshot,
    recipe: &CompiledProofRecipe,
    shaper: &ShapingFont,
) -> Result<(Vec<CompiledProofGlyph>, Vec<usize>), ProofError> {
    // A page shapes each line on its own; clusters stay offsets into the
    // whole recipe text. `line_ends` holds where each line's glyphs end.
    let mut glyphs = Vec::new();
    let mut line_ends = Vec::new();
    let direction = recipe.direction();
    for (offset, run) in recipe.rendering.shaping_spans(&recipe.text, direction) {
        let offset = u32::try_from(offset).expect("a validated proof fits its cluster type");
        let script = recipe.script.as_deref();
        let language = recipe.language.as_deref();
        let shaped = if direction == CompiledProofDirection::TopToBottom {
            shaper
                .shape_vertical(run, &recipe.features, script, language)
                .map_err(ProofError::Shaping)?
        } else {
            shaper
                .shape_with_options(
                    run,
                    direction == CompiledProofDirection::RightToLeft,
                    &recipe.features,
                    script,
                    language,
                )
                .map_err(ProofError::Shaping)?
        };
        if glyphs.len() + shaped.len() > MAX_SHAPED_GLYPHS {
            return Err(ProofError::TooManyGlyphs);
        }
        glyphs.extend(shaped.iter().map(|glyph| {
            CompiledProofGlyph {
                glyph_id: glyph.glyph_id,
                glyph_name: snapshot
                    .font
                    .glyph_order
                    .get(usize::from(glyph.glyph_id))
                    .cloned(),
                cluster: glyph.cluster + offset,
                x_advance: glyph.x_advance,
                y_advance: glyph.y_advance,
                x_offset: glyph.x_offset,
                y_offset: glyph.y_offset,
            }
        }));
        line_ends.push(glyphs.len());
    }
    Ok((glyphs, line_ends))
}

/// Whether `skrifa` selects the embedded hinting interpreter rather than its automatic hinter.
///
/// TrueType binaries with non-empty `fpgm` or `prep` tables and CFF binaries return `true`.
/// Invalid font bytes return `false`.
pub fn font_prefers_hinting_interpreter(bytes: &[u8]) -> bool {
    use skrifa::MetadataProvider as _;

    skrifa::FontRef::new(bytes).is_ok_and(|font| font.outline_glyphs().prefer_interpreter())
}

/// Draw one glyph's hinted outline in pixel coordinates at `pixels_per_em`.
///
/// Uses `skrifa` smooth hinting with linear metrics preserved so horizontal advances match
/// unhinted shaping while contours snap to the pixel grid.
pub fn hinted_outline_for_glyph(
    bytes: &[u8],
    glyph_id: u32,
    pixels_per_em: f64,
    normalized_location: &[f64],
) -> Result<kurbo::BezPath, ProofError> {
    use skrifa::MetadataProvider as _;

    validate_hinted_inputs(pixels_per_em, normalized_location)?;
    let font = skrifa::FontRef::new(bytes).map_err(|error| {
        ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
    })?;
    let outlines = font.outline_glyphs();
    let coords = normalized_coords(normalized_location);
    let hinting = smooth_hinting_instance(&outlines, pixels_per_em, &coords)?;
    draw_hinted_glyph(&outlines, &hinting, glyph_id)
}

/// Extract hinted outlines in pixel coordinates for every glyph in `snapshot` at `pixels_per_em`.
///
/// Uses `skrifa` smooth hinting with linear metrics preserved, running embedded instructions
/// when present or falling back to `skrifa`'s automatic hinter otherwise.
pub fn hinted_outlines(
    snapshot: &CompiledProofSnapshot,
    pixels_per_em: f64,
    normalized_location: &[f64],
) -> Result<Vec<Arc<kurbo::BezPath>>, ProofError> {
    use skrifa::MetadataProvider as _;

    validate_hinted_inputs(pixels_per_em, normalized_location)?;
    if normalized_location.len() != snapshot.font.axis_tags.len() {
        return Err(ProofError::AxisCount {
            coordinates: normalized_location.len(),
            axes: snapshot.font.axis_tags.len(),
        });
    }
    let font = skrifa::FontRef::new(&snapshot.font.bytes).map_err(|error| {
        ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
    })?;
    let outlines = font.outline_glyphs();
    let coords = normalized_coords(normalized_location);
    let hinting = smooth_hinting_instance(&outlines, pixels_per_em, &coords)?;
    (0..snapshot.font.glyph_order.len())
        .map(|index| {
            let glyph_id = u32::try_from(index).map_err(|_| {
                ProofError::CompiledFont(super::CompileError::InvalidBinary(
                    "glyph id overflow".into(),
                ))
            })?;
            draw_hinted_glyph(&outlines, &hinting, glyph_id).map(Arc::new)
        })
        .collect()
}

fn validate_hinted_inputs(
    pixels_per_em: f64,
    normalized_location: &[f64],
) -> Result<(), ProofError> {
    if !pixels_per_em.is_finite() || pixels_per_em <= 0.0 {
        return Err(ProofError::InvalidRendering(
            "proof pixels per em must be finite and positive",
        ));
    }
    if !normalized_location.iter().copied().all(f64::is_finite) {
        return Err(ProofError::InvalidRecipe(
            "proof location must contain finite normalized values",
        ));
    }
    Ok(())
}

fn normalized_coords(normalized: &[f64]) -> Vec<skrifa::instance::NormalizedCoord> {
    normalized
        .iter()
        .map(|value| skrifa::instance::NormalizedCoord::from_f32(*value as f32))
        .collect()
}

fn smooth_hinting_instance(
    outlines: &skrifa::outline::OutlineGlyphCollection<'_>,
    pixels_per_em: f64,
    coords: &[skrifa::instance::NormalizedCoord],
) -> Result<skrifa::outline::HintingInstance, ProofError> {
    let size = skrifa::instance::Size::new(pixels_per_em as f32);
    let location = skrifa::instance::LocationRef::new(coords);
    skrifa::outline::HintingInstance::new(
        outlines,
        size,
        location,
        skrifa::outline::HintingMode::Smooth {
            lcd_subpixel: None,
            preserve_linear_metrics: true,
        },
    )
    .map_err(|error| {
        ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
    })
}

fn draw_hinted_glyph(
    outlines: &skrifa::outline::OutlineGlyphCollection<'_>,
    hinting: &skrifa::outline::HintingInstance,
    glyph_id: u32,
) -> Result<kurbo::BezPath, ProofError> {
    #[derive(Default)]
    struct Pen(kurbo::BezPath);

    impl skrifa::outline::OutlinePen for Pen {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to((f64::from(x), f64::from(y)));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to((f64::from(x), f64::from(y)));
        }
        fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
            self.0.quad_to(
                (f64::from(cx0), f64::from(cy0)),
                (f64::from(x), f64::from(y)),
            );
        }
        fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
            self.0.curve_to(
                (f64::from(cx0), f64::from(cy0)),
                (f64::from(cx1), f64::from(cy1)),
                (f64::from(x), f64::from(y)),
            );
        }
        fn close(&mut self) {
            self.0.close_path();
        }
    }

    let mut pen = Pen::default();
    if let Some(glyph) = outlines.get(skrifa::GlyphId::new(glyph_id)) {
        glyph
            .draw(
                skrifa::outline::DrawSettings::hinted(hinting, false),
                &mut pen,
            )
            .map_err(|error| {
                ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
            })?;
    }
    Ok(pen.0)
}

/// Shape and render a bounded PNG using only one immutable compiled snapshot.
///
/// This operation is intentionally independent of [`Project`].
/// Call it off the application thread; the local Designbot renderer receives
/// only a data-only scene containing outlines already extracted from the bytes.
pub fn prove(
    snapshot: &CompiledProofSnapshot,
    recipe: CompiledProofRecipe,
) -> Result<CompiledProof, ProofError> {
    prove_with_hinting(snapshot, recipe, false)
}

/// Shape and render a bounded PNG using hinted `skrifa` outlines from one immutable snapshot.
///
/// This mirrors [`prove`] while grid-fitting outlines at each run's `pixels_per_em`
/// with smooth hinting and linear metrics preserved.
pub fn render_proof_hinted(
    snapshot: &CompiledProofSnapshot,
    recipe: CompiledProofRecipe,
) -> Result<CompiledProof, ProofError> {
    prove_with_hinting(snapshot, recipe, true)
}

fn prove_with_hinting(
    snapshot: &CompiledProofSnapshot,
    recipe: CompiledProofRecipe,
    hinted: bool,
) -> Result<CompiledProof, ProofError> {
    recipe.validate()?;
    if let Some(script) = &recipe.specimen_script {
        return prove_specimen_script(snapshot, script.clone(), recipe);
    }
    let (glyphs, line_ends) = shape_runs(snapshot, &recipe)?;
    let mut target_glyph_index = None;
    if let Some(target) = &recipe.target {
        let mut occurrence = 0_u32;
        for (index, glyph) in glyphs.iter().enumerate() {
            if glyph.glyph_name.as_deref() == Some(target.glyph_name.as_str()) {
                if occurrence == target.occurrence {
                    if glyph.cluster == target.cluster {
                        target_glyph_index = Some(index);
                    }
                    break;
                }
                occurrence += 1;
            }
        }
        if target_glyph_index.is_none() {
            return Err(ProofError::ChangedOccurrence);
        }
    }
    let unhinted_outlines = if hinted {
        None
    } else {
        Some(
            snapshot
                .font
                .outlines(&recipe.normalized_location)
                .map_err(ProofError::CompiledFont)?
                .into_iter()
                .map(|(_, outline)| outline)
                .collect::<Vec<_>>(),
        )
    };
    let units_per_em = units_per_em(&snapshot.font.bytes)?;
    let direction = recipe.direction();
    let scene = if direction == CompiledProofDirection::TopToBottom {
        if hinted {
            let outlines = hinted_outlines(
                snapshot,
                recipe.rendering.pixels_per_em,
                &recipe.normalized_location,
            )?;
            vertical_scene_with_scale(
                &glyphs,
                &line_ends,
                &outlines,
                units_per_em,
                &recipe.rendering,
                true,
            )?
        } else {
            let outlines = unhinted_outlines
                .as_deref()
                .expect("unhinted proof extracts outlines");
            vertical_scene(
                &glyphs,
                &line_ends,
                outlines,
                units_per_em,
                &recipe.rendering,
            )?
        }
    } else if recipe.rendering.lines.is_empty() {
        if hinted {
            let outlines = hinted_outlines(
                snapshot,
                recipe.rendering.pixels_per_em,
                &recipe.normalized_location,
            )?;
            scene_with_scale(
                &glyphs,
                &outlines,
                units_per_em,
                direction == CompiledProofDirection::RightToLeft,
                &recipe.rendering,
                true,
            )?
        } else {
            let outlines = unhinted_outlines
                .as_deref()
                .expect("unhinted proof extracts outlines");
            scene(
                &glyphs,
                outlines,
                units_per_em,
                direction == CompiledProofDirection::RightToLeft,
                &recipe.rendering,
            )?
        }
    } else if hinted {
        hinted_page_scene(
            &glyphs,
            &line_ends,
            snapshot,
            &recipe.normalized_location,
            units_per_em,
            &recipe.rendering,
        )?
    } else {
        let outlines = unhinted_outlines
            .as_deref()
            .expect("unhinted proof extracts outlines");
        page_scene(
            &glyphs,
            &line_ends,
            outlines,
            units_per_em,
            &recipe.rendering,
        )?
    };
    let rendered = render_with_identity(&scene, false).map_err(ProofError::Renderer)?;
    let png = rendered.bytes;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(ProofError::InvalidPng(ProofView::Context));
    }
    let vision = recipe
        .vision
        .as_ref()
        .map(|vision| {
            let (_, scene) = snapshot
                .vision_scene
                .as_ref()
                .filter(|(captured, _)| captured == vision)
                .ok_or(ProofError::InvalidRecipe(
                    "source geometry must be captured with the requested vision recipe",
                ))?;
            let image = render_with_identity(scene, false).map_err(ProofError::Renderer)?;
            if image.renderer != rendered.renderer {
                return Err(ProofError::ChangedRenderer);
            }
            if !image.bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                return Err(ProofError::InvalidPng(ProofView::Vision));
            }
            let dimension = |key: &str| {
                scene[key]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or(ProofError::InvalidRecipe("invalid vision scene dimensions"))
            };
            let rendering = CompiledProofRendering {
                width_px: dimension("width")?,
                height_px: dimension("height")?,
                ..CompiledProofRendering::default()
            };
            Ok((rendering, image.bytes))
        })
        .transpose()?;
    let detail = target_glyph_index
        .zip(
            recipe
                .target
                .as_ref()
                .and_then(|target| target.reference_pen_x),
        )
        .map(
            |(index, reference_pen_x)| -> Result<CompiledProofDetail, ProofError> {
                let rendering = CompiledProofRendering {
                    width_px: 512,
                    height_px: 512,
                    pixels_per_em: 320.0,
                    margin_px: 16.0,
                    first_baseline_px: 256.0,
                    line_height_px: 320.0,
                    background_rgb: recipe.rendering.background_rgb,
                    ink_rgb: recipe.rendering.ink_rgb,
                    lines: Vec::new(),
                };
                let (detail_scene, crop) = if hinted {
                    let outlines = hinted_outlines(
                        snapshot,
                        rendering.pixels_per_em,
                        &recipe.normalized_location,
                    )?;
                    detail_scene_with_scale(
                        &glyphs,
                        &outlines,
                        units_per_em,
                        index,
                        reference_pen_x,
                        &rendering,
                        true,
                    )?
                } else {
                    let outlines = unhinted_outlines
                        .as_deref()
                        .expect("unhinted proof extracts outlines");
                    detail_scene(
                        &glyphs,
                        outlines,
                        units_per_em,
                        index,
                        reference_pen_x,
                        &rendering,
                    )?
                };
                let detail =
                    render_with_identity(&detail_scene, false).map_err(ProofError::Renderer)?;
                if detail.renderer != rendered.renderer {
                    return Err(ProofError::ChangedRenderer);
                }
                if !detail.bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    return Err(ProofError::InvalidPng(ProofView::Detail));
                }
                Ok(CompiledProofDetail {
                    rendering,
                    target_glyph_index: index,
                    crop,
                    png: detail.bytes,
                })
            },
        )
        .transpose()?;
    let recipe_sha256 = sha256(&serde_json::to_vec(&recipe).map_err(ProofError::RecipeEncoding)?);
    Ok(CompiledProof {
        font_sha256: snapshot.font_sha256.clone(),
        document_revision: snapshot.document_revision,
        compiler: snapshot.compiler.clone(),
        canonical_input_sha256: snapshot.canonical_input_sha256.clone(),
        recipe,
        recipe_sha256,
        renderer: rendered.renderer,
        glyphs,
        target_glyph_index,
        png,
        detail,
        vision,
    })
}

/// Render a recipe's specimen script: designer code draws the whole page with the compiled font.
fn prove_specimen_script(
    snapshot: &CompiledProofSnapshot,
    script: crate::formats::specimen_script::SpecimenScript,
    recipe: CompiledProofRecipe,
) -> Result<CompiledProof, ProofError> {
    let rendered = crate::formats::specimen_script::render(&script, &snapshot.font.bytes)
        .map_err(ProofError::Renderer)?;
    let recipe_sha256 = sha256(&serde_json::to_vec(&recipe).map_err(ProofError::RecipeEncoding)?);
    Ok(CompiledProof {
        font_sha256: snapshot.font_sha256.clone(),
        document_revision: snapshot.document_revision,
        compiler: snapshot.compiler.clone(),
        canonical_input_sha256: snapshot.canonical_input_sha256.clone(),
        recipe,
        recipe_sha256,
        renderer: rendered.renderer,
        glyphs: Vec::new(),
        target_glyph_index: None,
        png: rendered.png,
        detail: None,
        vision: None,
    })
}

fn scene(
    glyphs: &[CompiledProofGlyph],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    right_to_left: bool,
    rendering: &CompiledProofRendering,
) -> Result<serde_json::Value, ProofError> {
    scene_with_scale(
        glyphs,
        outlines,
        units_per_em,
        right_to_left,
        rendering,
        false,
    )
}

fn scene_with_scale(
    glyphs: &[CompiledProofGlyph],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    right_to_left: bool,
    rendering: &CompiledProofRendering,
    outlines_in_pixels: bool,
) -> Result<serde_json::Value, ProofError> {
    let scale = proof_scale(units_per_em, rendering)?;
    // HarfRust returns RTL glyphs in visual order with positive advances. Start their pen at
    // the left edge of the right-anchored run, then move forward through that exact order.
    // A zero-advance mark can precede its base and still use its original GPOS offset.
    let mut x = rendering.margin_px;
    if right_to_left {
        let total_advance = glyphs.iter().try_fold(0.0, |total, glyph| {
            if !glyph.x_advance.is_finite() {
                return Err(ProofError::InvalidGlyphPosition);
            }
            let next = total + glyph.x_advance * scale;
            if !next.is_finite() {
                return Err(ProofError::Layout(
                    "RTL proof has a non-finite total advance",
                ));
            }
            Ok(next)
        })?;
        if total_advance < 0.0
            || total_advance > f64::from(rendering.width_px) - 2.0 * rendering.margin_px
        {
            return Err(ProofError::Layout(
                "RTL proof exceeds the bounded line width; wrapping is unsupported",
            ));
        }
        x = f64::from(rendering.width_px) - rendering.margin_px - total_advance;
    }
    let mut baseline = rendering.first_baseline_px;
    let mut positions = Vec::with_capacity(glyphs.len());
    for glyph in glyphs {
        if !glyph.x_advance.is_finite() {
            return Err(ProofError::InvalidGlyphPosition);
        }
        let advance = if right_to_left {
            glyph.x_advance * scale
        } else {
            glyph.x_advance.max(0.0) * scale
        };
        if !right_to_left && advance > f64::from(rendering.width_px) - 2.0 * rendering.margin_px {
            return Err(ProofError::Layout(
                "one shaped glyph exceeds the bounded proof width",
            ));
        }
        if !right_to_left && x + advance > f64::from(rendering.width_px) - rendering.margin_px {
            x = rendering.margin_px;
            baseline += rendering.line_height_px;
        }
        if baseline + rendering.line_height_px > f64::from(rendering.height_px) {
            return Err(ProofError::Layout("proof exceeds the bounded image height"));
        }
        positions.push((x, baseline));
        x += advance;
    }
    bounded_scene(
        glyphs,
        outlines,
        scale,
        &positions,
        rendering,
        outlines_in_pixels,
    )
}

/// Set vertical runs top to bottom, wrapping at cluster boundaries into columns to the left.
fn vertical_scene(
    glyphs: &[CompiledProofGlyph],
    column_ends: &[usize],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    rendering: &CompiledProofRendering,
) -> Result<serde_json::Value, ProofError> {
    vertical_scene_with_scale(
        glyphs,
        column_ends,
        outlines,
        units_per_em,
        rendering,
        false,
    )
}

fn vertical_scene_with_scale(
    glyphs: &[CompiledProofGlyph],
    column_ends: &[usize],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    rendering: &CompiledProofRendering,
    outlines_in_pixels: bool,
) -> Result<serde_json::Value, ProofError> {
    let scale = proof_scale(units_per_em, rendering)?;
    let inset = rendering.margin_px;
    let top = f64::from(rendering.height_px) - inset;
    let mut x = f64::from(rendering.width_px) - inset - rendering.pixels_per_em / 2.0;
    let mut start = 0;
    let mut positions = Vec::with_capacity(glyphs.len());
    for &end in column_ends {
        let mut y = top;
        for cluster in glyphs[start..end].chunk_by(|a, b| a.cluster == b.cluster) {
            let delta = cluster
                .iter()
                .map(|glyph| glyph.y_advance * scale)
                .sum::<f64>();
            if !delta.is_finite() {
                return Err(ProofError::InvalidGlyphPosition);
            }
            if top + delta < inset {
                return Err(ProofError::Layout(
                    "one shaped cluster exceeds the bounded proof height",
                ));
            }
            if y + delta < inset {
                x -= rendering.line_height_px;
                y = top;
            }
            if x < inset {
                return Err(ProofError::Layout(
                    "vertical proof exceeds the bounded image width",
                ));
            }
            for glyph in cluster {
                positions.push((x, y));
                y += glyph.y_advance * scale;
            }
        }
        start = end;
        x -= rendering.line_height_px;
    }
    bounded_scene(
        glyphs,
        outlines,
        scale,
        &positions,
        rendering,
        outlines_in_pixels,
    )
}

fn proof_scale(units_per_em: f64, rendering: &CompiledProofRendering) -> Result<f64, ProofError> {
    if !units_per_em.is_finite() || units_per_em <= 0.0 {
        return Err(ProofError::InvalidUnitsPerEm);
    }
    rendering.validate()?;
    let scale = rendering.pixels_per_em / units_per_em;
    if !scale.is_finite() {
        return Err(ProofError::InvalidScale);
    }
    Ok(scale)
}

fn bounded_scene(
    glyphs: &[CompiledProofGlyph],
    outlines: &[Arc<kurbo::BezPath>],
    scale: f64,
    positions: &[(f64, f64)],
    rendering: &CompiledProofRendering,
    outlines_in_pixels: bool,
) -> Result<serde_json::Value, ProofError> {
    use kurbo::{Affine, Shape as _};
    use serde_json::json;

    let mut paths = Vec::with_capacity(glyphs.len());
    // Designbot omits white paper and black ink in its wire format.
    if rendering.background_rgb != [255; 3] {
        paths.push(json!({
            "d": format!("M0 0H{}V{}H0Z", rendering.width_px, rendering.height_px),
            "color": rendering.background_rgb,
        }));
    }
    for (glyph, &(x, y)) in glyphs.iter().zip(positions) {
        let path = outlines
            .get(usize::from(glyph.glyph_id))
            .ok_or(ProofError::MissingOutline(glyph.glyph_id))?;
        if !glyph.x_offset.is_finite() || !glyph.y_offset.is_finite() {
            return Err(ProofError::InvalidGlyphPosition);
        }
        let translate = Affine::translate((x + glyph.x_offset * scale, y + glyph.y_offset * scale));
        let translated = if outlines_in_pixels {
            translate * path.as_ref()
        } else {
            translate * Affine::scale(scale) * path.as_ref()
        };
        let bounds = translated.bounding_box();
        if !translated.is_empty()
            && (bounds.x0 < 0.0
                || bounds.y0 < 0.0
                || bounds.x1 > f64::from(rendering.width_px)
                || bounds.y1 > f64::from(rendering.height_px))
        {
            return Err(ProofError::Layout(
                "proof outline would be clipped by the bounded image",
            ));
        }
        if rendering.ink_rgb == [0; 3] {
            paths.push(json!({"d": translated.to_svg()}));
        } else {
            paths.push(json!({"d": translated.to_svg(), "color": rendering.ink_rgb}));
        }
    }
    Ok(json!({
        "version": 1,
        "width": rendering.width_px,
        "height": rendering.height_px,
        "paths": paths,
        "labels": [],
    }))
}

/// Set each line of a page at its own size and baseline.
///
/// `line_ends` gives where each line's glyphs end in `glyphs`. Ink past the
/// page edge is clipped by the renderer, so an edit that widens a line
/// never fails the proof.
fn page_scene(
    glyphs: &[CompiledProofGlyph],
    line_ends: &[usize],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    rendering: &CompiledProofRendering,
) -> Result<serde_json::Value, ProofError> {
    use kurbo::Affine;
    use serde_json::json;

    if !units_per_em.is_finite() || units_per_em <= 0.0 {
        return Err(ProofError::InvalidUnitsPerEm);
    }
    rendering.validate()?;
    let mut paths = vec![json!({
        "d": format!("M0 0H{}V{}H0Z", rendering.width_px, rendering.height_px),
        "color": rendering.background_rgb,
    })];
    let mut start = 0;
    for (line, &end) in rendering.lines.iter().zip(line_ends) {
        let run = &glyphs[start..end];
        start = end;
        let scale = line.pixels_per_em / units_per_em;
        let mut advance = 0.0;
        for glyph in run {
            if !glyph.x_advance.is_finite()
                || !glyph.x_offset.is_finite()
                || !glyph.y_offset.is_finite()
            {
                return Err(ProofError::InvalidGlyphPosition);
            }
            advance += glyph.x_advance.max(0.0) * scale;
        }
        let mut x = match line.align {
            CompiledProofAlign::Start => rendering.margin_px,
            CompiledProofAlign::Center => (f64::from(rendering.width_px) - advance) / 2.0,
        };
        for glyph in run {
            let path = outlines
                .get(usize::from(glyph.glyph_id))
                .ok_or(ProofError::MissingOutline(glyph.glyph_id))?;
            let translated = Affine::translate((
                x + glyph.x_offset * scale,
                line.baseline_px + glyph.y_offset * scale,
            )) * Affine::scale(scale)
                * path.as_ref();
            x += glyph.x_advance.max(0.0) * scale;
            if translated.is_empty() {
                continue;
            }
            paths.push(json!({"d": translated.to_svg(), "color": rendering.ink_rgb}));
        }
    }
    Ok(json!({
        "version": 1,
        "width": rendering.width_px,
        "height": rendering.height_px,
        "paths": paths,
        "labels": [],
    }))
}

/// Set each line of a page using hinted `skrifa` outlines grid-fitted at that line's size.
fn hinted_page_scene(
    glyphs: &[CompiledProofGlyph],
    line_ends: &[usize],
    snapshot: &CompiledProofSnapshot,
    normalized_location: &[f64],
    units_per_em: f64,
    rendering: &CompiledProofRendering,
) -> Result<serde_json::Value, ProofError> {
    use kurbo::Affine;
    use serde_json::json;
    use skrifa::MetadataProvider as _;

    if !units_per_em.is_finite() || units_per_em <= 0.0 {
        return Err(ProofError::InvalidUnitsPerEm);
    }
    rendering.validate()?;
    let font = skrifa::FontRef::new(&snapshot.font.bytes).map_err(|error| {
        ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
    })?;
    let outlines = font.outline_glyphs();
    let coords = normalized_coords(normalized_location);
    let glyph_count = snapshot.font.glyph_order.len();
    let mut paths = vec![json!({
        "d": format!("M0 0H{}V{}H0Z", rendering.width_px, rendering.height_px),
        "color": rendering.background_rgb,
    })];
    let mut start = 0;
    for (line, &end) in rendering.lines.iter().zip(line_ends) {
        let run = &glyphs[start..end];
        start = end;
        let scale = line.pixels_per_em / units_per_em;
        let mut advance = 0.0;
        for glyph in run {
            if !glyph.x_advance.is_finite()
                || !glyph.x_offset.is_finite()
                || !glyph.y_offset.is_finite()
            {
                return Err(ProofError::InvalidGlyphPosition);
            }
            advance += glyph.x_advance.max(0.0) * scale;
        }
        let mut x = match line.align {
            CompiledProofAlign::Start => rendering.margin_px,
            CompiledProofAlign::Center => (f64::from(rendering.width_px) - advance) / 2.0,
        };
        let hinting = smooth_hinting_instance(&outlines, line.pixels_per_em, &coords)?;
        for glyph in run {
            if usize::from(glyph.glyph_id) >= glyph_count {
                return Err(ProofError::MissingOutline(glyph.glyph_id));
            }
            let path = draw_hinted_glyph(&outlines, &hinting, u32::from(glyph.glyph_id))?;
            let translated = Affine::translate((
                x + glyph.x_offset * scale,
                line.baseline_px + glyph.y_offset * scale,
            )) * &path;
            x += glyph.x_advance.max(0.0) * scale;
            if translated.is_empty() {
                continue;
            }
            paths.push(json!({"d": translated.to_svg(), "color": rendering.ink_rgb}));
        }
    }
    Ok(json!({
        "version": 1,
        "width": rendering.width_px,
        "height": rendering.height_px,
        "paths": paths,
        "labels": [],
    }))
}

/// Crop the unchanged shaped run around a frozen selected pen at a larger scale.
/// Neighboring glyphs may cross the crop edge; selected ink, when present, must fit completely.
fn detail_scene(
    glyphs: &[CompiledProofGlyph],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    target: usize,
    reference_pen_x: f64,
    rendering: &CompiledProofRendering,
) -> Result<(serde_json::Value, ProofDetailCrop), ProofError> {
    detail_scene_with_scale(
        glyphs,
        outlines,
        units_per_em,
        target,
        reference_pen_x,
        rendering,
        false,
    )
}

fn detail_scene_with_scale(
    glyphs: &[CompiledProofGlyph],
    outlines: &[Arc<kurbo::BezPath>],
    units_per_em: f64,
    target: usize,
    reference_pen_x: f64,
    rendering: &CompiledProofRendering,
    outlines_in_pixels: bool,
) -> Result<(serde_json::Value, ProofDetailCrop), ProofError> {
    use kurbo::{Affine, Shape as _};
    use serde_json::json;

    rendering.validate()?;
    if !units_per_em.is_finite() || units_per_em <= 0.0 {
        return Err(ProofError::InvalidUnitsPerEm);
    }
    let scale = rendering.pixels_per_em / units_per_em;
    if !scale.is_finite() {
        return Err(ProofError::InvalidScale);
    }
    let mut pen = 0.0;
    let mut positions = Vec::with_capacity(glyphs.len());
    for glyph in glyphs {
        if !glyph.x_advance.is_finite()
            || !glyph.x_offset.is_finite()
            || !glyph.y_offset.is_finite()
        {
            return Err(ProofError::InvalidGlyphPosition);
        }
        positions.push(pen);
        pen += glyph.x_advance;
        if !pen.is_finite() {
            return Err(ProofError::DetailLayout(
                "detail proof has a non-finite total advance",
            ));
        }
    }
    let selected = glyphs.get(target).ok_or(ProofError::DetailLayout(
        "selected proof occurrence is unavailable",
    ))?;
    outlines
        .get(usize::from(selected.glyph_id))
        .ok_or(ProofError::DetailLayout(
            "compiled target outline is missing",
        ))?;
    if !reference_pen_x.is_finite() || reference_pen_x.abs() > 1.0e9 {
        return Err(ProofError::DetailLayout(
            "detail proof reference pen is invalid",
        ));
    }
    let origin_x = f64::from(rendering.width_px) / 2.0 - reference_pen_x * scale;
    let origin_y = rendering.first_baseline_px;
    let crop = ProofDetailCrop {
        origin_px: [origin_x, origin_y],
        font_units_to_px: scale,
        reference_pen_x,
    };
    let mut paths = Vec::new();
    // Designbot omits white paper and black ink in its wire format.
    if rendering.background_rgb != [255; 3] {
        paths.push(json!({
            "d": format!("M0 0H{}V{}H0Z", rendering.width_px, rendering.height_px),
            "color": rendering.background_rgb,
        }));
    }
    for (index, glyph) in glyphs.iter().enumerate() {
        let path = outlines
            .get(usize::from(glyph.glyph_id))
            .ok_or(ProofError::DetailLayout(
                "compiled detail outline is missing",
            ))?;
        if path.is_empty() {
            continue;
        }
        let translate = Affine::translate((
            origin_x + (positions[index] + glyph.x_offset) * scale,
            origin_y + glyph.y_offset * scale,
        ));
        let translated = if outlines_in_pixels {
            translate * path.as_ref()
        } else {
            translate * Affine::scale(scale) * path.as_ref()
        };
        let bounds = translated.bounding_box();
        if !bounds.x0.is_finite()
            || !bounds.y0.is_finite()
            || !bounds.x1.is_finite()
            || !bounds.y1.is_finite()
        {
            return Err(ProofError::DetailLayout(
                "detail proof has non-finite outline bounds",
            ));
        }
        if index == target
            && (bounds.x0 < rendering.margin_px
                || bounds.x1 > f64::from(rendering.width_px) - rendering.margin_px
                || bounds.y0 < rendering.margin_px
                || bounds.y1 > f64::from(rendering.height_px) - rendering.margin_px)
        {
            return Err(ProofError::DetailLayout(
                "selected proof occurrence exceeds enlarged detail bounds",
            ));
        }
        if bounds.x1 > 0.0
            && bounds.y1 > 0.0
            && bounds.x0 < f64::from(rendering.width_px)
            && bounds.y0 < f64::from(rendering.height_px)
        {
            if rendering.ink_rgb == [0; 3] {
                paths.push(json!({"d": translated.to_svg()}));
            } else {
                paths.push(json!({"d": translated.to_svg(), "color": rendering.ink_rgb}));
            }
        }
    }
    Ok((
        json!({
            "version": 1,
            "width": rendering.width_px,
            "height": rendering.height_px,
            "paths": paths,
            "labels": [],
        }),
        crop,
    ))
}

fn units_per_em(bytes: &[u8]) -> Result<f64, ProofError> {
    use skrifa::raw::TableProvider as _;
    let font = skrifa::FontRef::new(bytes).map_err(|error| {
        ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
    })?;
    Ok(f64::from(
        font.head()
            .map_err(|error| {
                ProofError::CompiledFont(super::CompileError::InvalidBinary(error.to_string()))
            })?
            .units_per_em(),
    ))
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn build_time_cargo_lock_sha256_matches_sha2_digest() {
        let lock = fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("Cargo.lock"),
        )
        .expect("read workspace Cargo.lock");
        assert_eq!(
            env!("RUNEBENDER_CARGO_LOCK_SHA256"),
            sha256(&lock),
            "build.rs SHA-256 must match sha2::Sha256"
        );
    }

    fn project() -> Project {
        Project::load(&crate::testing::fonts::designspace()).expect("fixture designspace loads")
    }

    fn recipe(
        text: &str,
        normalized_location: f64,
        right_to_left: bool,
        script: Option<&str>,
    ) -> CompiledProofRecipe {
        CompiledProofRecipe {
            text: text.into(),
            normalized_location: vec![normalized_location],
            right_to_left,
            direction: None,
            features: Vec::new(),
            script: script.map(str::to_owned),
            language: None,
            rendering: CompiledProofRendering::default(),
            target: None,
            vision: None,
            specimen_script: None,
        }
    }

    #[test]
    fn captured_compile_input_can_move_to_a_worker() {
        fn assert_send<T: Send>() {}
        assert_send::<CompileProofInput>();
        assert_send::<CompiledProofSnapshot>();
    }

    #[test]
    fn recipe_rejects_unbounded_location_features_and_language() {
        let mut recipe = recipe("A", 1.1, false, Some("latn"));
        assert!(recipe.validate().is_err());

        recipe.normalized_location = vec![0.0];
        recipe.features = vec![("kern".into(), true); MAX_FEATURES + 1];
        assert!(recipe.validate().is_err());

        recipe.features.clear();
        recipe.language = Some("x".repeat(MAX_LANGUAGE_BYTES + 1));
        assert!(recipe.validate().is_err());
    }

    #[test]
    fn old_recipe_json_keeps_the_original_rendering_and_serialization() {
        let old = serde_json::json!({
            "text": "A",
            "normalized_location": [0.0],
            "right_to_left": false,
            "features": [],
            "script": "latn",
            "language": null,
        });
        let recipe: CompiledProofRecipe = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(recipe.rendering, CompiledProofRendering::default());
        assert_eq!(serde_json::to_value(recipe).unwrap(), old);
    }

    #[test]
    fn vertical_recipe_shapes_columns_with_global_byte_clusters() {
        let recipe: CompiledProofRecipe = serde_json::from_value(serde_json::json!({
            "text": "A\nA",
            "normalized_location": [0.0],
            "features": [],
            "direction": "ttb",
        }))
        .unwrap();
        assert_eq!(recipe.direction(), CompiledProofDirection::TopToBottom);
        let snapshot = compile(capture(&project()).unwrap()).unwrap();
        let glyphs = shape_text(&snapshot, &recipe).unwrap();
        assert_eq!(
            glyphs.iter().map(|glyph| glyph.cluster).collect::<Vec<_>>(),
            [0, 2]
        );
        assert!(glyphs.iter().all(|glyph| glyph.y_advance < 0.0));
        assert!(serde_json::to_value(&glyphs[0]).unwrap()["y_advance"].is_number());
    }

    #[test]
    fn vertical_scene_moves_down_and_wraps_left_without_splitting_clusters() {
        use kurbo::{BezPath, Rect, Shape as _};

        let base = CompiledProofGlyph {
            glyph_id: 0,
            glyph_name: Some("A".into()),
            cluster: 0,
            x_advance: 0.0,
            y_advance: -500.0,
            x_offset: -50.0,
            y_offset: -300.0,
        };
        let second = CompiledProofGlyph {
            cluster: 1,
            ..base.clone()
        };
        let mark = CompiledProofGlyph {
            y_advance: 0.0,
            y_offset: 200.0,
            ..second.clone()
        };
        let third = CompiledProofGlyph {
            cluster: 2,
            ..base.clone()
        };
        let rendering = CompiledProofRendering {
            width_px: 256,
            height_px: 128,
            pixels_per_em: 100.0,
            margin_px: 8.0,
            first_baseline_px: 40.0,
            line_height_px: 80.0,
            ..CompiledProofRendering::default()
        };
        let outlines = [Arc::new(Rect::new(0.0, 20.0, 100.0, 100.0).to_path(0.1))];
        let output = vertical_scene(
            &[base, second, mark, third],
            &[4],
            &outlines,
            1000.0,
            &rendering,
        )
        .unwrap();
        let bounds = |index| {
            let path: &serde_json::Value = &output["paths"][index];
            BezPath::from_svg(path["d"].as_str().unwrap())
                .unwrap()
                .bounding_box()
        };
        assert_eq!(bounds(0_usize), Rect::new(193.0, 92.0, 203.0, 100.0));
        assert_eq!(bounds(1_usize), Rect::new(193.0, 42.0, 203.0, 50.0));
        assert_eq!(bounds(2_usize), bounds(1_usize));
        assert_eq!(bounds(3_usize), Rect::new(113.0, 92.0, 123.0, 100.0));
    }

    #[test]
    fn rendering_rejects_nonfinite_oversized_and_unusable_layout() {
        let mut recipe = recipe("A", 0.0, false, None);
        recipe.rendering.pixels_per_em = f64::NAN;
        assert!(recipe.validate().is_err());
        recipe.rendering.pixels_per_em = 513.0;
        assert!(recipe.validate().is_err());
        recipe.rendering.pixels_per_em = 16.0;
        recipe.rendering.width_px = 2049;
        assert!(recipe.validate().is_err());
        recipe.rendering.width_px = 2048;
        recipe.rendering.height_px = 2048;
        assert!(
            recipe.validate().is_ok(),
            "a square 2048-pixel page is allowed"
        );
        recipe.rendering.height_px = 2049;
        assert!(recipe.validate().is_err());
        recipe.rendering.width_px = 128;
        recipe.rendering.height_px = 512;
        recipe.rendering.margin_px = 64.0;
        assert!(recipe.validate().is_err());
        recipe.rendering.margin_px = 8.0;
        recipe.rendering.line_height_px = f64::INFINITY;
        assert!(recipe.validate().is_err());
    }

    #[test]
    fn rendering_scale_and_layout_change_path_placement() {
        use kurbo::{BezPath, Rect, Shape as _};

        let glyph = CompiledProofGlyph {
            glyph_id: 0,
            glyph_name: Some("A".into()),
            cluster: 0,
            x_advance: 500.0,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
        };
        let outlines = [Arc::new(Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1))];
        let mut rendering = CompiledProofRendering {
            width_px: 128,
            height_px: 512,
            pixels_per_em: 100.0,
            margin_px: 8.0,
            first_baseline_px: 100.0,
            line_height_px: 120.0,
            background_rgb: [240, 240, 240],
            ink_rgb: [20, 20, 20],
            lines: Vec::new(),
        };
        let fit = scene(
            &[glyph.clone(), glyph.clone()],
            &outlines,
            1000.0,
            false,
            &rendering,
        )
        .unwrap();
        assert_eq!(fit["width"], 128);
        assert_eq!(fit["height"], 512);
        assert_eq!(fit["paths"][0]["color"], serde_json::json!([240, 240, 240]));
        assert_eq!(fit["paths"][1]["color"], serde_json::json!([20, 20, 20]));
        let fit_second = BezPath::from_svg(fit["paths"][2]["d"].as_str().unwrap())
            .unwrap()
            .bounding_box();
        assert_eq!(fit_second.x0, 58.0);
        assert_eq!(fit_second.y0, 100.0);

        rendering.pixels_per_em = 200.0;
        let wrapped = scene(
            &[glyph.clone(), glyph],
            &outlines,
            1000.0,
            false,
            &rendering,
        )
        .unwrap();
        let wrapped_second = BezPath::from_svg(wrapped["paths"][2]["d"].as_str().unwrap())
            .unwrap()
            .bounding_box();
        assert_eq!(wrapped_second.x0, 8.0);
        assert_eq!(wrapped_second.y0, 220.0);
        assert_eq!(wrapped_second.width(), 20.0);
    }

    #[test]
    fn a_page_sets_each_line_at_its_own_size_and_clips_overflow() {
        use kurbo::{BezPath, Rect, Shape as _};

        let glyph = CompiledProofGlyph {
            glyph_id: 0,
            glyph_name: None,
            cluster: 0,
            x_advance: 500.0,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
        };
        let outlines = [Arc::new(Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1))];
        let rendering = CompiledProofRendering {
            width_px: 256,
            height_px: 256,
            margin_px: 16.0,
            background_rgb: [15, 15, 15],
            ink_rgb: [235, 235, 235],
            lines: vec![
                CompiledProofLine {
                    pixels_per_em: 100.0,
                    baseline_px: 150.0,
                    align: CompiledProofAlign::Center,
                },
                CompiledProofLine {
                    pixels_per_em: 50.0,
                    baseline_px: 40.0,
                    align: CompiledProofAlign::Start,
                },
            ],
            ..CompiledProofRendering::default()
        };
        // Two glyphs on the first line, twelve on the second: wider than the page.
        let glyphs = vec![glyph; 14];
        let page = page_scene(&glyphs, &[2, 14], &outlines, 1000.0, &rendering).unwrap();
        let paths = page["paths"].as_array().unwrap();
        assert_eq!(paths.len(), 15, "paper and fourteen glyphs, none rejected");
        assert_eq!(paths[0]["color"], serde_json::json!([15, 15, 15]));
        let bounds = |index: usize| {
            BezPath::from_svg(paths[index]["d"].as_str().unwrap())
                .unwrap()
                .bounding_box()
        };
        // The first line is 100 px wide in all, centered on 256.
        assert_eq!(bounds(1).x0, 78.0);
        assert_eq!(bounds(1).y0, 150.0);
        assert_eq!(bounds(1).height(), 70.0);
        assert_eq!(bounds(3).x0, 16.0);
        assert_eq!(bounds(3).y0, 40.0);
        assert!(bounds(14).x1 > 256.0, "the last glyph runs off the page");
    }

    #[test]
    fn a_page_needs_one_setting_per_line_and_no_target() {
        let mut recipe = recipe("one\ntwo", 0.0, false, None);
        recipe.rendering.lines = vec![CompiledProofLine {
            pixels_per_em: 40.0,
            baseline_px: 100.0,
            align: CompiledProofAlign::Start,
        }];
        assert!(matches!(
            recipe.validate(),
            Err(ProofError::PageLineMismatch)
        ));
        recipe.text = "one".into();
        recipe.validate().unwrap();
    }

    #[test]
    fn rtl_scene_keeps_harfrust_order_and_mark_offset_on_one_right_anchored_run() {
        use kurbo::{BezPath, Rect, Shape as _};

        let rendering = CompiledProofRendering {
            width_px: 128,
            height_px: 512,
            pixels_per_em: 100.0,
            margin_px: 8.0,
            first_baseline_px: 100.0,
            line_height_px: 120.0,
            ..CompiledProofRendering::default()
        };
        let outlines = [
            Arc::new(Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1)),
            Arc::new(Rect::new(0.0, 0.0, 20.0, 20.0).to_path(0.1)),
        ];
        let mark = CompiledProofGlyph {
            glyph_id: 1,
            glyph_name: Some("kasra".into()),
            cluster: 2,
            x_advance: 0.0,
            y_advance: 0.0,
            x_offset: 40.0,
            y_offset: 60.0,
        };
        let base = CompiledProofGlyph {
            glyph_id: 0,
            glyph_name: Some("beh".into()),
            cluster: 0,
            x_advance: 500.0,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
        };
        let image = scene(&[mark, base.clone()], &outlines, 1000.0, true, &rendering).unwrap();
        assert_eq!(image["paths"].as_array().unwrap().len(), 2);
        let mark_bounds = BezPath::from_svg(image["paths"][0]["d"].as_str().unwrap())
            .unwrap()
            .bounding_box();
        let base_bounds = BezPath::from_svg(image["paths"][1]["d"].as_str().unwrap())
            .unwrap()
            .bounding_box();
        assert_eq!((mark_bounds.x0, mark_bounds.y0), (74.0, 106.0));
        assert_eq!((base_bounds.x0, base_bounds.y0), (70.0, 100.0));

        let mut too_wide = base.clone();
        too_wide.x_advance = 2000.0;
        assert!(
            scene(&[too_wide], &outlines, 1000.0, true, &rendering)
                .unwrap_err()
                .to_string()
                .contains("wrapping is unsupported")
        );
        let mut huge = base;
        huge.x_advance = f64::MAX;
        assert!(
            scene(&vec![huge; 11], &outlines, 1000.0, true, &rendering)
                .unwrap_err()
                .to_string()
                .contains("non-finite total advance")
        );
    }

    #[test]
    fn detail_crop_uses_frozen_pen_and_rejects_selected_ink_clipping() {
        use kurbo::{BezPath, Rect, Shape as _};

        let rendering = CompiledProofRendering {
            width_px: 512,
            height_px: 512,
            pixels_per_em: 320.0,
            margin_px: 16.0,
            first_baseline_px: 256.0,
            ..CompiledProofRendering::default()
        };
        let glyphs = [
            CompiledProofGlyph {
                glyph_id: 0,
                glyph_name: Some("preceding".into()),
                cluster: 0,
                x_advance: 500.0,
                y_advance: 0.0,
                x_offset: 0.0,
                y_offset: 0.0,
            },
            CompiledProofGlyph {
                glyph_id: 1,
                glyph_name: Some("selected".into()),
                cluster: 1,
                x_advance: 500.0,
                y_advance: 0.0,
                x_offset: 0.0,
                y_offset: 0.0,
            },
        ];
        let preceding = Arc::new(Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1));
        let original = Arc::new(Rect::new(0.0, 0.0, 100.0, 100.0).to_path(0.1));
        let changed = Arc::new(Rect::new(100.0, 0.0, 200.0, 100.0).to_path(0.1));
        let (before, before_crop) = detail_scene(
            &glyphs,
            &[preceding.clone(), original],
            1000.0,
            1,
            500.0,
            &rendering,
        )
        .unwrap();
        let (after, after_crop) = detail_scene(
            &glyphs,
            &[preceding.clone(), changed],
            1000.0,
            1,
            500.0,
            &rendering,
        )
        .unwrap();
        assert_eq!(before_crop, after_crop);
        assert_eq!(before_crop.origin_px, [96.0, 256.0]);
        assert_eq!(before_crop.font_units_to_px, 0.32);
        let before_ink = BezPath::from_svg(before["paths"][1]["d"].as_str().unwrap())
            .unwrap()
            .bounding_box();
        let after_ink = BezPath::from_svg(after["paths"][1]["d"].as_str().unwrap())
            .unwrap()
            .bounding_box();
        assert_eq!(before_ink.x0, 256.0);
        assert_eq!(after_ink.x0, 288.0);

        let empty = Arc::new(BezPath::new());
        let (blank, blank_crop) = detail_scene(
            &glyphs,
            &[preceding.clone(), empty],
            1000.0,
            1,
            500.0,
            &rendering,
        )
        .unwrap();
        assert_eq!(blank_crop, before_crop);
        assert_eq!(blank["paths"].as_array().unwrap().len(), 1);

        let oversized = Arc::new(Rect::new(0.0, 0.0, 1000.0, 100.0).to_path(0.1));
        assert!(
            detail_scene(
                &glyphs,
                &[preceding, oversized],
                1000.0,
                1,
                500.0,
                &rendering
            )
            .unwrap_err()
            .to_string()
            .contains("selected proof occurrence exceeds")
        );
    }

    #[test]
    fn scene_rejects_missing_or_clipped_outlines() {
        use kurbo::{Rect, Shape as _};

        let glyph = CompiledProofGlyph {
            glyph_id: 0,
            glyph_name: Some("A".into()),
            cluster: 0,
            x_advance: 500.0,
            y_advance: 0.0,
            x_offset: 0.0,
            y_offset: 0.0,
        };
        let rendering = CompiledProofRendering::default();
        assert!(scene(std::slice::from_ref(&glyph), &[], 1000.0, false, &rendering).is_err());

        let too_wide = Arc::new(Rect::new(0.0, 0.0, 10_000.0, 1.0).to_path(0.1));
        assert!(scene(&[glyph], &[too_wide], 1000.0, false, &rendering).is_err());
    }

    #[test]
    fn capture_freezes_feature_include_content_before_worker_compilation() {
        use super::super::super::project::{DocumentEditOperation, DocumentLayerEdit};
        use super::super::super::variable::GlyphLayerAddress;

        let root = std::env::temp_dir().join(format!(
            "runebender-compiled-proof-features-{}",
            std::process::id()
        ));
        let ufo = root.join("Fixture.ufo");
        fs::create_dir_all(ufo.join("includes")).unwrap();
        let include = ufo.join("includes/captured.fea");
        fs::write(&include, "# captured include\n").unwrap();
        let mut font = norad::Font::new();
        font.features = "include(includes/captured.fea);\n".into();
        font.default_layer_mut()
            .insert_glyph(norad::Glyph::new("A"));
        let project = Project::from_source(super::super::super::project::SourceInput::from_font(
            font, ufo,
        ))
        .expect("valid source fixture");

        let input = capture(&project).unwrap();
        let source = project.document_sources().next().unwrap();
        let address = GlyphLayerAddress {
            glyph: "A".into(),
            layer: source.default_layer(),
        };
        let transaction = project
            .begin_document_edit_transaction(
                source.id(),
                "Preview",
                Vec::new(),
                vec![DocumentLayerEdit::new(
                    project.capture_document_layer(&address).unwrap(),
                    vec![DocumentEditOperation::SetWidth(100.0)],
                )],
            )
            .unwrap();
        fs::write(&include, "# changed after capture\n").unwrap();
        assert_eq!(project.document_revision(), input.document_revision());
        assert!(
            input
                .with_staged_edit(&project, &transaction)
                .unwrap_err()
                .contains("compiler inputs changed")
        );

        let captured = input.font.features.to_fea();
        assert!(captured.contains("captured include"));
        assert!(!captured.contains("changed after capture"));
        assert!(!captured.contains("include("));
        assert!(input.font.source.is_none());
        assert!(input.font.features.include_paths.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn capture_freezes_whitespace_feature_includes() {
        let root = std::env::temp_dir().join(format!(
            "runebender-compiled-proof-whitespace-features-{}",
            std::process::id()
        ));
        let ufo = root.join("Test.ufo");
        let include = ufo.join("includes/captured.fea");
        fs::create_dir_all(include.parent().unwrap()).unwrap();
        fs::write(&include, "# captured include\n").unwrap();
        let mut font = norad::Font::new();
        font.features = "include (includes/captured.fea);\n".into();
        let project = Project::from_source(super::super::super::project::SourceInput::from_font(
            font, ufo,
        ))
        .expect("valid source fixture");

        let captured = capture(&project).unwrap().font.features.to_fea();
        assert!(captured.contains("# captured include"));
        assert!(!captured.contains("include ("));
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(feature = "integration-fonts")]
    #[test]
    fn compiled_proof_uses_one_immutable_byte_snapshot_for_multilingual_text() {
        let project = Project::load(&crate::testing::fonts::virtua_designspace()).unwrap();
        let snapshot = compile(capture(&project).unwrap()).unwrap();
        let latin = prove(
            &snapshot,
            recipe("AVATAR office", -1.0, false, Some("latn")),
        )
        .unwrap();
        let hebrew = prove(&snapshot, recipe("שָׁלוֹם", 0.0, true, Some("hebr"))).unwrap();
        let arabic = prove(&snapshot, recipe("سلام", 0.0, true, Some("arab"))).unwrap();
        let unencoded = prove(&snapshot, recipe("\u{10ffff}", 0.0, false, Some("latn"))).unwrap();
        assert!(unencoded.glyphs.iter().all(|glyph| glyph.glyph_id == 0));
        for proof in [&latin, &hebrew, &arabic, &unencoded] {
            assert_eq!(proof.font_sha256, snapshot.font_sha256());
            assert_eq!(proof.document_revision, snapshot.document_revision());
            assert_eq!(
                proof.canonical_input_sha256,
                snapshot.canonical_input_sha256()
            );
            assert!(proof.png.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert!(!proof.glyphs.is_empty());
            assert!(proof.glyphs.iter().all(|glyph| {
                glyph.glyph_name.as_deref()
                    == snapshot
                        .glyph_order()
                        .get(usize::from(glyph.glyph_id))
                        .map(String::as_str)
            }));
        }
        assert!(
            hebrew
                .glyphs
                .iter()
                .all(|glyph| glyph.glyph_name.as_deref() != Some(".notdef"))
        );
        assert!(
            arabic
                .glyphs
                .iter()
                .all(|glyph| glyph.glyph_name.as_deref() != Some(".notdef"))
        );
    }

    #[cfg(feature = "integration-fonts")]
    #[test]
    fn selected_arabic_occurrence_survives_real_compiled_proof_and_rejects_drift() {
        use crate::text::buffer::{TextBuffer, TextDirection, TextGlyphInventory};

        let project = Project::load(&crate::testing::fonts::virtua_designspace()).unwrap();
        let source = project.document_sources().next().unwrap().id();
        let snapshot = compile(capture(&project).unwrap()).unwrap();
        let mut buffer = TextBuffer::new();
        buffer.set_glyph_inventory(TextGlyphInventory::from_project(&project, source).unwrap());
        buffer.set_compiled_font(Some(snapshot.font.bytes.clone()), vec![0.0]);
        buffer.set_direction(TextDirection::RightToLeft);
        for character in "سلامسلام".chars() {
            assert!(buffer.insert_character(character));
        }
        buffer.shape_arabic_if_rtl();
        assert!(buffer.sort(6).unwrap().is_absorbed());
        buffer.select_range(6, 7);
        assert!(buffer.proof_selection().is_err());
        buffer.select_range(5, 6);
        let selection = buffer.proof_selection().unwrap();
        assert!(
            selection.cluster > 0,
            "second word has its own byte cluster"
        );
        let recipe = CompiledProofRecipe::from_text_selection(selection.clone()).unwrap();
        let proof = prove(&snapshot, recipe.clone()).unwrap();
        assert_eq!(recipe.rendering.pixels_per_em, 32.0);
        let detail = proof.detail.as_ref().expect("selected detail was retained");
        assert_eq!(detail.rendering.pixels_per_em, 320.0);
        assert_eq!(detail.crop.reference_pen_x, selection.reference_pen_x);
        assert_eq!(proof.image(ProofView::Context).unwrap().bytes, proof.png);
        assert_eq!(proof.image(ProofView::Detail).unwrap().bytes, detail.png);
        assert_eq!(
            proof.image(ProofView::Context).unwrap().target_glyph_index,
            proof.image(ProofView::Detail).unwrap().target_glyph_index
        );
        assert_eq!(proof.font_sha256, snapshot.font_sha256);
        assert_eq!(
            proof.recipe_sha256,
            sha256(&serde_json::to_vec(&recipe).unwrap())
        );
        let target = recipe.target.as_ref().unwrap();
        assert!(proof.glyphs.iter().any(|glyph| {
            glyph.glyph_name.as_deref() == Some(target.glyph_name.as_str())
                && glyph.cluster == target.cluster
        }));
        let mut drifted = recipe;
        drifted.target.as_mut().unwrap().cluster = 0;
        assert!(matches!(
            prove(&snapshot, drifted),
            Err(ProofError::ChangedOccurrence)
        ));

        buffer.select_range(5, 7);
        assert!(buffer.proof_selection().is_err());
        buffer.select_range(5, 6);
        buffer.insert_glyph("manual-only", None, 500.0);
        assert!(buffer.proof_selection().is_err());

        buffer.clear();
        for character in "بِ".chars() {
            assert!(buffer.insert_character(character));
        }
        buffer.shape_arabic_if_rtl();
        buffer.select_range(1, 2);
        let mark = buffer.proof_selection().unwrap();
        assert!(
            mark.right_to_left,
            "auto direction follows the Arabic line after clear"
        );
        assert!(mark.glyph_name.contains("kasra"));
        let mark_recipe = CompiledProofRecipe::from_text_selection(mark).unwrap();
        prove(&snapshot, mark_recipe).expect("selected Arabic mark proof");
    }

    #[test]
    fn staged_edit_proofs_preserve_the_family_and_do_not_publish() {
        use super::super::super::project::{DocumentEditOperation, DocumentLayerEdit};
        use super::super::super::variable::GlyphLayerAddress;

        let project = project();
        let source = project.document_sources().next().unwrap();
        let source_id = source.id();
        let layer = source.default_layer();
        let address = GlyphLayerAddress {
            glyph: "n".into(),
            layer: layer.clone(),
        };
        let expected = project.capture_document_layer(&address).unwrap();
        let revision = project.document_revision();
        let width = project.document_layer("n", &layer).unwrap().width();
        let (anchor_id, anchor_position) = {
            let anchor = project
                .document_layer("n", &layer)
                .unwrap()
                .anchors()
                .find(|anchor| anchor.name() == "top")
                .expect("fixture n top anchor");
            (anchor.id(), anchor.position())
        };
        let baseline = capture(&project).unwrap();
        let original_hash = baseline.canonical_input_sha256().to_owned();
        let transaction = project
            .begin_document_edit_transaction(
                source_id,
                "Preview width",
                Vec::new(),
                vec![DocumentLayerEdit::new(
                    expected.clone(),
                    vec![
                        DocumentEditOperation::SetWidth(width + 12.0),
                        DocumentEditOperation::SetAnchor {
                            anchor: anchor_id,
                            position: anchor_position + kurbo::Vec2::new(20.0, 10.0),
                        },
                    ],
                )],
            )
            .unwrap();
        let derived = baseline.with_staged_edit(&project, &transaction).unwrap();
        assert_eq!(project.document_revision(), revision);
        assert_eq!(project.capture_document_layer(&address).unwrap(), expected);
        assert_eq!(baseline.canonical_input_sha256(), original_hash);
        assert_ne!(derived.canonical_input_sha256(), original_hash);
        assert_eq!(derived.document_revision(), baseline.document_revision());
        assert_eq!(
            serde_json::to_value(&derived.font.masters).unwrap(),
            serde_json::to_value(&baseline.font.masters).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&derived.font.axes).unwrap(),
            serde_json::to_value(&baseline.font.axes).unwrap()
        );
        assert_eq!(
            derived.font.features.to_fea(),
            baseline.font.features.to_fea()
        );
        let old = compile(baseline).unwrap();
        let changed = compile(derived).unwrap();
        assert_ne!(old.font_sha256(), changed.font_sha256());
        let advance = |font: &CompiledProofSnapshot, location: f64| {
            font.font
                .advances(&[location])
                .unwrap()
                .into_iter()
                .find(|(name, _)| name == "n")
                .unwrap()
                .1
        };
        assert_eq!(advance(&changed, 0.0) - advance(&old, 0.0), 12.0);
        assert_eq!(advance(&changed, 1.0), advance(&old, 1.0));
        let specimen = recipe("n\u{030a}", 0.0, false, Some("latn"));
        let before_proof = prove(&old, specimen.clone()).unwrap();
        let after_proof = prove(&changed, specimen).unwrap();
        let mark_position = |proof: &CompiledProof| {
            let mut pen = 0.0;
            for glyph in &proof.glyphs {
                if glyph.glyph_name.as_deref() == Some("ringcomb") {
                    return kurbo::Point::new(pen + glyph.x_offset, glyph.y_offset);
                }
                pen += glyph.x_advance;
            }
            panic!("fixture specimen must contain ringcomb");
        };
        assert_eq!(
            mark_position(&after_proof) - mark_position(&before_proof),
            kurbo::Vec2::new(20.0, 10.0)
        );
        assert_ne!(before_proof.png, after_proof.png);
        assert_eq!(project.document_revision(), revision);
    }

    #[test]
    fn single_source_candidate_compiles_replaced_contours_without_publishing() {
        use kurbo::Shape as _;

        use super::super::super::generated::{GeneratedContour, GeneratedPoint};
        use super::super::super::project::{DocumentEditOperation, DocumentLayerEdit};
        use super::super::super::variable::GlyphLayerAddress;
        use crate::font::LayerPointType;

        let project = Project::load(&crate::testing::fonts::regular_ufo()).unwrap();
        let source = project.document_sources().next().unwrap();
        let address = GlyphLayerAddress {
            glyph: "n".into(),
            layer: source.default_layer(),
        };
        let before = project.capture_document_layer(&address).unwrap();
        let baseline = capture(&project).unwrap();
        let rectangle = GeneratedContour {
            points: [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]
                .into_iter()
                .map(|(x, y)| GeneratedPoint {
                    position: kurbo::Point::new(x, y),
                    point_type: LayerPointType::Line,
                    smooth: false,
                })
                .collect(),
        };
        let transaction = project
            .begin_document_edit_transaction(
                source.id(),
                "preview n replacement",
                Vec::new(),
                vec![DocumentLayerEdit::new(
                    before.clone(),
                    vec![DocumentEditOperation::ReplaceContours(vec![rectangle])],
                )],
            )
            .unwrap();
        let candidate = baseline.with_staged_edit(&project, &transaction).unwrap();
        assert_eq!(project.capture_document_layer(&address).unwrap(), before);
        let old = compile(baseline).unwrap();
        let changed = compile(candidate).unwrap();
        let old_n = old
            .font
            .outlines(&[])
            .unwrap()
            .into_iter()
            .find(|item| item.0 == "n")
            .unwrap()
            .1;
        let changed_n = changed
            .font
            .outlines(&[])
            .unwrap()
            .into_iter()
            .find(|item| item.0 == "n")
            .unwrap()
            .1;
        assert_ne!(old_n.bounding_box(), changed_n.bounding_box());
        assert_eq!(changed_n.bounding_box().width(), 100.0);
        assert_eq!(changed_n.bounding_box().height(), 100.0);
        assert_eq!(project.capture_document_layer(&address).unwrap(), before);
    }

    #[test]
    fn staged_edit_proof_rejects_a_changed_baseline() {
        use super::super::super::project::{DocumentEditOperation, DocumentLayerEdit};
        use super::super::super::variable::GlyphLayerAddress;

        let mut project = project();
        let source = project.document_sources().next().unwrap();
        let source_id = source.id();
        let layer = source.default_layer();
        let address = GlyphLayerAddress {
            glyph: "n".into(),
            layer: layer.clone(),
        };
        let expected = project.capture_document_layer(&address).unwrap();
        let baseline = capture(&project).unwrap();
        let transaction = project
            .begin_document_edit_transaction(
                source_id,
                "Preview width",
                Vec::new(),
                vec![DocumentLayerEdit::new(
                    expected,
                    vec![DocumentEditOperation::SetWidth(777.0)],
                )],
            )
            .unwrap();
        project
            .edit_document_layer("n", &layer, |draft| draft.set_width(888.0).map(|_| ()))
            .unwrap();
        assert!(baseline.with_staged_edit(&project, &transaction).is_err());
        assert!(
            project
                .preview_document_edit_transaction(&transaction)
                .is_err()
        );
        assert_eq!(project.document_layer("n", &layer).unwrap().width(), 888.0);
    }

    #[test]
    fn captured_input_is_not_changed_by_a_later_unsaved_width_edit() {
        let mut project = project();
        let source = project.document_sources().next().unwrap();
        let layer = source.default_layer();
        let before = capture(&project).unwrap();
        let width = project.document_layer("n", &layer).unwrap().width();
        let (anchor, anchor_position) = {
            let anchor = project
                .document_layer("n", &layer)
                .unwrap()
                .anchors()
                .find(|anchor| anchor.name() == "top")
                .expect("fixture n top anchor");
            (anchor.id(), anchor.position())
        };
        let glyphs = crate::testing::fonts::regular_ufo().join("glyphs");
        let contents: std::collections::BTreeMap<String, PathBuf> =
            plist::from_file(glyphs.join("contents.plist")).unwrap();
        let glyph_path = glyphs.join(&contents["n"]);
        let disk = fs::read(&glyph_path).unwrap();
        project
            .edit_document_layer("n", &layer, |draft| {
                draft.set_width(width + 12.0).map(|_| ())
            })
            .unwrap();
        project
            .edit_document_layer("n", &layer, |draft| {
                draft
                    .set_anchor_position(anchor, anchor_position + kurbo::Vec2::new(1.0, 0.0))
                    .map(|_| ())
            })
            .unwrap();
        let after = capture(&project).unwrap();
        assert_ne!(
            before.canonical_input_sha256(),
            after.canonical_input_sha256(),
            "the unsaved anchor change participates in the captured canonical source"
        );
        let old = compile(before).unwrap();
        let new = compile(after).unwrap();
        assert_ne!(old.font_sha256(), new.font_sha256());
        assert_eq!(disk, fs::read(glyph_path).unwrap());
    }

    #[test]
    fn failed_compile_returns_no_snapshot_or_image() {
        let project = Project::from_source(super::super::super::project::SourceInput::from_font(
            norad::Font::new(),
            "Empty.ufo".into(),
        ))
        .expect("valid source fixture");
        assert!(
            compile(capture(&project).unwrap()).is_err(),
            "empty font must fail compilation"
        );
    }

    #[test]
    fn hinted_outlines_extract_pixel_scale_paths_from_compiled_ttf() {
        use kurbo::Shape as _;

        let snapshot = compile(capture(&project()).unwrap()).unwrap();
        let outlines = hinted_outlines(&snapshot, 32.0, &[0.0]).unwrap();
        assert_eq!(
            outlines.len(),
            snapshot.glyph_order().len(),
            "hinted outlines should match compiled glyph order length"
        );
        let gid = snapshot
            .compiled_font()
            .glyph_ids
            .get("n")
            .copied()
            .expect("core fixture contains glyph n");
        let n_from_all = &outlines[usize::try_from(gid).unwrap()];
        let n_single =
            hinted_outline_for_glyph(&snapshot.compiled_font().bytes, gid, 32.0, &[0.0]).unwrap();
        assert_eq!(
            n_single.elements(),
            n_from_all.elements(),
            "single-glyph hinted outline should match snapshot batch extraction"
        );
        let bounds = n_single.bounding_box();
        assert!(
            !n_single.is_empty() && bounds.width() > 1.0 && bounds.width() < 64.0,
            "hinted glyph outline at 32 ppem should have pixel-scale bounds, got {bounds:?}"
        );
        assert!(
            !font_prefers_hinting_interpreter(&snapshot.compiled_font().bytes),
            "uninstructed compiled TrueType fixture should fall back to automatic hinting"
        );
        assert!(
            hinted_outline_for_glyph(&snapshot.compiled_font().bytes, gid, 0.0, &[0.0]).is_err(),
            "zero pixels per em must be rejected"
        );
    }

    #[test]
    fn render_proof_hinted_succeeds_on_compiled_ttf() {
        let snapshot = compile(capture(&project()).unwrap()).unwrap();
        let mut small = recipe("n", 0.0, false, Some("latn"));
        small.rendering.pixels_per_em = 32.0;
        let proof = render_proof_hinted(&snapshot, small).unwrap();
        assert!(
            proof.png.starts_with(b"\x89PNG\r\n\x1a\n"),
            "hinted proof renderer must return valid PNG bytes"
        );
        assert_eq!(
            proof.font_sha256,
            snapshot.font_sha256(),
            "hinted proof should record the compiled snapshot digest"
        );
        assert!(
            !proof.glyphs.is_empty(),
            "hinted proof should preserve shaped glyph records"
        );

        let mut page = recipe("n\nA", 0.0, false, Some("latn"));
        page.rendering.lines = vec![
            CompiledProofLine {
                pixels_per_em: 48.0,
                baseline_px: 200.0,
                align: CompiledProofAlign::Start,
            },
            CompiledProofLine {
                pixels_per_em: 24.0,
                baseline_px: 100.0,
                align: CompiledProofAlign::Center,
            },
        ];
        let page_proof = render_proof_hinted(&snapshot, page).unwrap();
        assert!(
            page_proof.png.starts_with(b"\x89PNG\r\n\x1a\n"),
            "hinted multi-line page proof must return valid PNG bytes"
        );
    }
}
