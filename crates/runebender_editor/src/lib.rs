// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Toolkit-free headless editing session, tool state machines, and command engine.
//!
//! `runebender_editor` sits between [`runebender_core`] and any frontend (Xilem, GPUI, React/Wasm)
//! or headless automation host (MCP, CLI, batch scripts):
//!
//! - [`command`]: Serializable, undoable [`EditorCommand`]s — the single source of truth for
//!   both human tools and AI agents.
//! - [`input`]: Toolkit-agnostic pointer and keyboard events for interactive frontends.
//! - [`scene`]: Paintable [`CanvasScene`] primitives (contours, points, handles, marquee,
//!   guides, and overlays) that any renderer can draw.
//! - [`session`]: Stateful [`EditSession`] owning selection, active tool, undo/redo, and
//!   command execution against a [`runebender_core::font::project::Project`].

#![warn(clippy::print_stdout, clippy::print_stderr)]
#![cfg_attr(target_pointer_width = "64", warn(clippy::trivially_copy_pass_by_ref))]

pub mod batch;
pub mod command;
pub mod input;
pub mod scene;
pub mod session;
pub mod tools;

pub use batch::{BatchReport, SceneSummary, editor_command_schema_json, run_json_batch};

pub use command::{CommandOutcome, EditorCommand, PointTarget};
pub use input::{KeyEvent, Modifiers, PointerButton, PointerEvent, ToolKind};
pub use scene::{CanvasScene, SceneContour, SceneGuide, ScenePoint, ScenePointKind};
pub use session::{EditSession, Selection};
