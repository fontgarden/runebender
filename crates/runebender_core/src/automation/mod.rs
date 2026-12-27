// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Guarded operations for language models, scripts, and live editor connections.
//!
//! This module defines automation contracts and bounded operation state.
//! It does not own font data, persistence, or application state.

pub mod agent;
pub mod agent_cancellation;
pub mod agent_edit;
pub mod agent_graph;
pub mod agent_proof;
pub mod agent_session;
pub mod context;
pub mod glyph_grading;
pub mod live;
#[cfg(unix)]
pub mod live_socket;
pub mod prompts;
pub mod script_context;
pub mod script_recipe;
pub mod tool_contracts;

/// Maximum number of tool calls the MCP stdio server queues for its ordered worker.
/// A call that arrives while the queue is full is rejected without running.
pub const MAX_MCP_QUEUED_REQUESTS: usize = 32;
