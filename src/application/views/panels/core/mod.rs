// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Core editor, inspector, navigation, export, QA, and preview panels.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod export;
pub(crate) mod glyph_editor;
pub(crate) mod glyph_editor_info;
pub(crate) mod graph;
pub(crate) mod info;
pub(crate) mod live_proof;
pub(crate) mod preview;
pub(crate) mod qa;
pub(crate) mod sections;
pub(crate) mod tabs;
