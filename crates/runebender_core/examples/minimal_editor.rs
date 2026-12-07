// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Minimal headless example showing how a custom font editor can build on `runebender_core`
//! without depending on the Runebender desktop application or GUI toolkit.
//!
//! Run with:
//! `cargo run -p runebender_core --example minimal_editor -- tests/fixtures/core/Core-Regular.ufo`

use std::path::PathBuf;

use runebender_core::font::project::Project;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("tests/fixtures/core/Core-Regular.ufo"));

    let project = Project::load(&path)?;
    let source_index = project.active_source_index();
    let source_id = project
        .source_id(source_index)
        .ok_or("project has no active source")?;
    let glyphs = project.document_source_glyph_entries(source_id)?;

    println!("Loaded {}", path.display());
    println!("Active source index: {source_index}");
    println!("Glyphs in active source: {}", glyphs.len());
    Ok(())
}
