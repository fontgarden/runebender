// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Toolkit-agnostic pointer and keyboard input events for interactive frontends.

use kurbo::Point;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Interactive canvas tool modes shared across frontends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Selection, dragging, marquee, and handle editing.
    #[default]
    Select,
    /// Path and contour drawing.
    Pen,
    /// Geometric primitives (rectangles, ellipses).
    Shapes,
    /// Contour slicing.
    Knife,
    /// Distance and stem measurement ruler.
    Measure,
    /// Metaball authoring.
    Metaball,
    /// Text preview and kerning cursor.
    Text,
}

/// Keyboard modifier flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct Modifiers {
    /// Shift key is held.
    pub shift: bool,
    /// Alt / Option key is held.
    pub alt: bool,
    /// Command (macOS) or Control (Linux/Windows) is held.
    pub primary: bool,
}

/// Mouse or pen button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PointerButton {
    /// Primary (left) button.
    Primary,
    /// Secondary (right) button.
    Secondary,
    /// Middle button.
    Middle,
}

/// Toolkit-agnostic pointer event in font-space coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerEvent {
    /// Pointer button pressed at `design_pos` (font units).
    Down {
        /// Position in font design units.
        design_pos: Point,
        /// Button pressed.
        button: PointerButton,
        /// Active keyboard modifiers.
        modifiers: Modifiers,
        /// Click count (1 = single, 2 = double).
        clicks: u8,
    },
    /// Pointer moved to `design_pos` (font units).
    Move {
        /// Position in font design units.
        design_pos: Point,
        /// Active keyboard modifiers.
        modifiers: Modifiers,
    },
    /// Pointer button released at `design_pos` (font units).
    Up {
        /// Position in font design units.
        design_pos: Point,
        /// Button released.
        button: PointerButton,
        /// Active keyboard modifiers.
        modifiers: Modifiers,
    },
}

/// Toolkit-agnostic key event for canvas tool shortcuts and nudging.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KeyEvent {
    /// Named key (e.g. `"ArrowLeft"`, `"Backspace"`, `"Escape"`).
    pub key: String,
    /// Active keyboard modifiers.
    pub modifiers: Modifiers,
}
