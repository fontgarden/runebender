// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Opt-in source geometry views accompanying a proof of the compiled font.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Geometry or measurement drawn over the requested outlines.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Annotation {
    /// Canonical editable point identities.
    Points,
    /// Canonical editable anchor identities.
    Anchors,
    /// Advance limits, ascender, baseline and descender.
    Metrics,
    /// Contacts or narrow gaps between ink islands.
    Collisions,
    /// Backward-compatible name for stroke width.
    Thickness,
    /// Width between opposing edges on the source scale.
    StrokeWidth,
    /// Diameter of the largest inscribed disc covering each point.
    InkThickness,
    /// Signed curvature comb.
    Curvature,
    /// Join continuity classification.
    Continuity,
    /// Smooth grayscale background image attached to the glyph layer.
    Underlay,
}

/// Arrangement of the reference drawing and inspected drawing at a shared scale.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    /// Red reference, blue inspected drawing, purple shared ink.
    OnionSkin,
    /// Reference on the left and inspected drawing on the right.
    SideBySide,
}

/// Source geometry decorations shared by the shell, live proofs and compiled proof jobs.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct VisionOptions {
    /// Requested analysis and geometry overlays.
    pub annotate: Vec<Annotation>,
    /// Compare against the reference glyph, or foreground when inspecting a proposal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare_overlay: Option<Comparison>,
    /// Optional comparison glyph from the source foreground.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_glyph: Option<String>,
    /// Arrange the glyphs in a labeled grid of up to 24 cells.
    pub contact_sheet: bool,
}

impl VisionOptions {
    /// Whether the caller explicitly requested a model-facing proof.
    pub fn enabled(&self) -> bool {
        self != &Self::default()
    }
}

/// Canonical master and glyphs captured beside a compiled, shaped context.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisionRecipe {
    /// Stable source identity for the editable point and anchor IDs.
    pub source: usize,
    /// Exact ordered glyph names.
    pub glyphs: Vec<String>,
    /// UFO layer name, when comparing a proposal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// Appearance of the source proof.
    pub options: VisionOptions,
}
