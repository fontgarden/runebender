// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Immutable PNG image data shared by proof reviews, live sockets, and graph nodes.

use std::sync::Arc;

/// Immutable proof pixels and the identity that makes them comparable.
#[derive(Debug, Clone, PartialEq)]
pub struct ImmutablePng {
    /// PNG bytes captured from a completed renderer result.
    pub bytes: Arc<[u8]>,
    /// Pixel width recorded by the renderer.
    pub width: u32,
    /// Pixel height recorded by the renderer.
    pub height: u32,
    /// Renderer and input identity visible in the canvas metadata.
    pub output_hash: String,
}
