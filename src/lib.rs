// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Reusable font-editing code for Runebender.
//!
//! The graphical editor and headless commands share this library.
//! UFO and Designspace are Runebender's first-class formats.
//! Importers support most other common font formats.
//! A [`font::project::Project`] stores canonical Babelfont glyph layers plus exact-value and
//! metadata extensions, grouping them with one or more source records and their designspace data.
//! Text preview builds a temporary, outline-free OpenType font for shaping.
//!
//! - [`analysis`] computes measurements, curvature, and categories.
//!   It borrows the in-memory source model and does not change it.
//! - [`font`] owns canonical glyph layers, source records and designspace metadata.
//!   It also handles interpolation, edit history, and proposed changes.
//! - [`automation`] defines the guarded agent and live-editor operation contracts.
//! - [`workflows`] defines saved and live node graphs.
//! - [`formats`] interprets UFO lib keys and reads or writes data at the document boundary.
//!   Its converters cover Glyphs sources, OpenType binaries, SVG, and traced images.
//! - [`outline`] reads and mutates canonical paths and contains representation-neutral geometry
//!   algorithms.
//! - [`text`] builds layout from the source's glyphs, metrics, anchors, and OpenType feature code.
//!   It also owns the editable text buffer used by the Text tool.
//! - [`ui`] contains viewport, theme, sidebar, and node-layout data.
//!   Front-ends share these types without making the library depend on their GUI toolkits.

// LINEBENDER LINT SET - lib.rs - v5
// See https://linebender.org/wiki/canonical-lints/
// These lints shouldn't apply to examples.
#![warn(clippy::print_stdout, clippy::print_stderr)]
// Targeting e.g. 32-bit means structs containing usize can give false positives for 64-bit.
#![cfg_attr(target_pointer_width = "64", warn(clippy::trivially_copy_pass_by_ref))]
// END LINEBENDER LINT SET
#![cfg_attr(docsrs, feature(doc_cfg))]

// These modules form the public, domain-oriented font-engine API.
pub mod analysis;
pub mod automation;
pub mod font;
pub mod formats;
mod helper_process;
pub mod outline;
// Test fixtures stay private so downstream crates cannot depend on them.
#[cfg(test)]
mod testing;
pub mod text;
pub mod ui;
pub mod workflows;

// Common data types are available at the crate root; other APIs stay under their domain module.
pub use analysis::category::GlyphCategory;
pub use font::model::GlyphMetadata;
pub use formats::metadata::mark_color::MarkColor;
