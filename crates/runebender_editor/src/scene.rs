// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Toolkit-free paintable canvas scene model.
//!
//! Any frontend (Xilem, GPUI, React/Canvas, or headless SVG/PNG renderer) can paint a
//! [`CanvasScene`] without knowing how tools or hit-testing work.

use kurbo::{BezPath, Point, Rect};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::command::PointTarget;

/// Visual classification of a point on a contour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScenePointKind {
    /// Corner on-curve point.
    Corner,
    /// Smooth on-curve point.
    Smooth,
    /// Off-curve Bézier control handle.
    OffCurve,
}

/// A single point to paint on the canvas.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenePoint {
    /// Logical address of the point in the glyph.
    pub target: PointTarget,
    /// Stable source identifier (such as `"outer.right"`), if present.
    pub source_id: Option<String>,
    /// Position in font design units.
    pub pos: Point,
    /// Visual point style.
    pub kind: ScenePointKind,
    /// Whether this point is currently selected.
    pub selected: bool,
}

/// A single contour with its outline path and points.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneContour {
    /// Stable source identifier (such as `"outer"`), if present.
    pub source_id: Option<String>,
    /// Outline geometry in font design units.
    pub path: BezPath,
    /// Points belonging to this contour.
    pub points: Vec<ScenePoint>,
    /// Whether the contour is closed.
    pub closed: bool,
}

/// A snap or metric guideline to paint on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneGuide {
    /// Start point in font design units.
    pub start: Point,
    /// End point in font design units.
    pub end: Point,
}

/// Complete toolkit-free paintable snapshot of the active glyph canvas.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasScene {
    /// Active glyph name, if any.
    pub glyph_name: Option<String>,
    /// Contours in the active glyph layer.
    pub contours: Vec<SceneContour>,
    /// Active marquee selection rectangle in font design units, if dragging.
    pub marquee: Option<Rect>,
    /// Active snap or alignment guides.
    pub guides: Vec<SceneGuide>,
}
