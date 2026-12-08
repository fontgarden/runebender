// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The Xilem application around Runebender's font engine.
//!
//! The package's reusable font behavior lives in the library modules rooted at
//! `src/lib.rs`. This module owns runtime concerns: application state, editing
//! interactions, platform services, views, and the small widgets those views
//! need. See `https://runebender.org/docs/architecture.html` for the dependency
//! map and change routing guide.

pub(crate) mod actions;
pub(crate) mod app_action;
#[cfg(target_arch = "wasm32")]
pub(crate) mod browser;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod cli;
pub(crate) mod controller;
pub(crate) mod design;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod launch;
pub(crate) mod launch_options;
pub(crate) mod services;
pub(crate) mod state;
pub(crate) mod views;
pub(crate) mod widgets;
