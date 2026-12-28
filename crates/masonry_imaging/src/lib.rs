// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Keep Masonry's window and presentation path, including on Windows software adapters.
//! The pinned Masonry version selects its texture renderer internally, before the app can
//! supply one. Remove this patch when the window host accepts a custom renderer.

pub use upstream::*;

/// Render into Masonry's existing intermediate texture on Windows.
#[cfg(any(windows, test))]
pub mod texture_render;
