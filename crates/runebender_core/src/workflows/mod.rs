// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Saved and live node-graph workflows.
//!
//! Workflows describe and run typed operations over a font.
//! They do not own the canonical font or application session.

/// Lowercase hexadecimal SHA-256 digests shared by workflow, agent and file identities.
pub mod digest;
/// Native Google Fonts family export and integrations with installed build and QA tools.
#[cfg(not(target_arch = "wasm32"))]
pub mod google_fonts;
pub mod graph;
/// Canvas geometry and hit-testing for saved and live node graphs.
pub mod graph_layout;
/// Connected workflows over the editor's isolated font versions.
pub mod graph_live;
pub mod graph_run;
pub mod graph_session;
pub mod guarded_file;
/// Bounded requests to an externally managed local chat server.
pub mod llama_server;
pub mod local_chat;
/// Detached invocation of the installed sketch-to-outline model.
pub mod local_sketch;
mod model_server;
/// Bounded native subprocess execution shared by worker adapters.
pub mod process;
/// Runebender's own Python virtual environment, shared with tools outside the editor.
pub use crate::helper_process::python_environment;
/// Bounded retry receipts that evict the oldest finished entry.
pub mod receipt_ledger;
/// A supervised `whisper-server` child turning speech into chat text.
pub mod whisper_server;
