// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Filesystem, windowing, dialogs, configuration, themes, export, and document host services.

pub(crate) mod config;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod dialogs;
#[cfg(target_arch = "wasm32")]
#[path = "browser_dialogs.rs"]
pub(crate) mod dialogs;
pub(crate) mod export;
#[cfg(unix)]
pub(crate) mod graph_file;
pub(crate) mod host;
pub(crate) mod reference_fonts;
pub(crate) mod themes;
#[cfg(target_os = "macos")]
pub(crate) mod updates;
#[cfg(target_os = "macos")]
pub(crate) mod window;
