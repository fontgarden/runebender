// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Serializable, undoable editor commands shared by human tools and AI agents.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Identifies a single point inside a glyph's contours.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub struct PointTarget {
    /// Zero-based contour index in the active glyph layer.
    pub contour: usize,
    /// Zero-based point index within that contour.
    pub point: usize,
}

/// Every editing mutation a human tool or headless AI agent can execute against an [`crate::EditSession`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditorCommand {
    /// Open a glyph in the active source for editing.
    OpenGlyph {
        /// Canonical glyph name.
        glyph: String,
    },
    /// Replace the current point selection.
    SelectPoints {
        /// Points to select.
        points: Vec<PointTarget>,
    },
    /// Clear the current selection.
    ClearSelection,
    /// Translate the specified points (or the current selection when `points` is empty) by `(dx, dy)` in font units.
    TranslatePoints {
        /// Optional explicit point targets; uses the session selection when empty.
        #[serde(default)]
        points: Vec<PointTarget>,
        /// Horizontal delta in font units.
        dx: f64,
        /// Vertical delta in font units.
        dy: f64,
        /// Move off-curve handles independently of their on-curve neighbors.
        #[serde(default)]
        independent: bool,
    },
    /// Delete the specified points (or the current selection when `points` is empty).
    DeletePoints {
        /// Optional explicit point targets; uses the session selection when empty.
        #[serde(default)]
        points: Vec<PointTarget>,
    },
    /// Toggle smooth/corner continuity on the specified points (or the current selection).
    ToggleSmoothPoints {
        /// Optional explicit point targets; uses the session selection when empty.
        #[serde(default)]
        points: Vec<PointTarget>,
    },
    /// Reverse the winding direction of contours containing the specified points (or selection).
    ReverseContours {
        /// Optional explicit point targets; uses the session selection when empty.
        #[serde(default)]
        points: Vec<PointTarget>,
    },
    /// Make `point` the start point of its contour.
    SetContourStart {
        /// Point that becomes index 0 of its contour.
        point: PointTarget,
    },
    /// Toggle open/closed state of the contour containing `point`.
    ToggleContourOpen {
        /// Point identifying the target contour.
        point: PointTarget,
    },
    /// Set the advance width of the active glyph in font units.
    SetAdvanceWidth {
        /// New advance width in font units.
        width: f64,
    },
    /// Undo the most recent editing transaction in the active glyph.
    Undo,
    /// Redo the most recently undone editing transaction in the active glyph.
    Redo,
}

/// Structured result returned after executing an [`EditorCommand`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandOutcome {
    /// Whether the command mutated document or session state.
    pub changed: bool,
    /// Human- and agent-readable summary of what happened.
    pub summary: String,
}

impl CommandOutcome {
    /// Construct an outcome reporting a state change.
    #[must_use]
    pub fn changed(summary: impl Into<String>) -> Self {
        Self {
            changed: true,
            summary: summary.into(),
        }
    }

    /// Construct an outcome reporting a no-op.
    #[must_use]
    pub fn unchanged(summary: impl Into<String>) -> Self {
        Self {
            changed: false,
            summary: summary.into(),
        }
    }
}
