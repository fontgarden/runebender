// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared choices used by launch configuration and workspace controls.

/// The active editor tool.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tool {
    Select,
    /// Edit point trajectories between fixed neighboring sources.
    Interpolation,
    Lasso,
    /// Moves the editor viewport without changing the glyph or selection.
    Hand,
    Pen,
    Rect,
    Ellipse,
    Metaball,
    HyperPen,
    Knife,
    Measure,
    /// Say which ink of a neural item belongs to each letter of its text.
    Label,
    /// Draw temporary raster ink, separate from the glyph's outline.
    Sketch,
    /// Type glyphs into a line and edit them in context: the web
    /// editor's text tool, on Runebender's text engine.
    Text,
    /// The local AI shapes tool: drag a box, type a word, a model
    /// trained on your own drawings fills the box.
    AiShape,
}

/// What the proof strip shows for a neural source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PreviewView {
    /// The open canvas's outline, as for any font.
    #[default]
    Outline,
    /// The typed text assembled from labeled pieces.
    Pieces,
    /// The typed text drawn by the latest trained font.
    Model,
}

/// The editor rail's implemented navigation panels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rail {
    Glyphs,
    Shapes,
    /// Axes, masters, and the proof sections that read them.
    Proof,
    /// Local models installed for the editor.
    LocalAi,
    /// Chat availability, until the conversation backend is connected.
    Chat,
    /// Saved Python scripts and their currently open draft.
    Scripts,
}

/// The analysis overlays: what the editor draws on top of the outline
/// besides the points.
///
/// They read from Runebender's analysis modules so results remain consistent across
/// interfaces.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct ViewOptions {
    /// Draw design-grid lines instead of dots.
    pub grid_lines: bool,
    /// The curvature comb.
    pub comb: bool,
    /// Mirror comb teeth across the outline.
    pub comb_flipped: bool,
    /// Stroke thickness rungs across the ink, colored on a warm ramp.
    pub thickness: bool,
    /// Stroke width by default, with local ink diameter available for joins.
    pub width_mode: runebender::analysis::thickness::Measurement,
    /// Keep the color field and hover probe without the persistent numeric labels.
    pub hide_width_values: bool,
    /// A dot per on-curve node, colored by continuity level.
    pub continuity: bool,
    /// Draw single-control curves with the Pen until the designer selects Cubic.
    pub quadratic_pen: bool,
    /// Match curvature at the edited smooth cubic join on pointer release.
    pub maintain_g2: bool,
    /// Tint the outline and handles by segment length.
    pub colorize: bool,
    /// Label handle lengths.
    pub handles: bool,
    /// Label straight segment lengths.
    pub segments: bool,
    /// Draw bounding boxes and width×height labels for every segment.
    pub sizes: bool,
    /// Draw horizontal and vertical stem/counter spans.
    pub spans: bool,
    /// Draw and label the side bearings.
    pub bearings: bool,
    /// Spell lengths as sums of powers of two: 96 = 64+32.
    pub popcount: bool,
    /// Show every component's points in place, ready to edit.
    pub components: bool,
    /// A fixed stroke width for the thickness scale, so glyphs compare on one ramp.
    pub thickness_reference: Option<f64>,
    /// Measure thickness on the calling thread, as a one-frame capture needs.
    pub synchronous_analysis: bool,
}
