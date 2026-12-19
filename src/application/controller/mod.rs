// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Editing interaction: commands, sessions, inspectors, and tools.
//!
//! Put a user-selectable editing tool in [`tools`]. Put behavior shared by
//! several tools in this module beside the session or command machinery it
//! extends.

pub(crate) mod agent_history;
pub(crate) mod commands;
pub(crate) mod component_host;
pub(crate) mod features;
pub(crate) mod inspector;
mod palette;
pub(crate) mod session;
pub(crate) mod sidebar;
pub(crate) mod sources;
