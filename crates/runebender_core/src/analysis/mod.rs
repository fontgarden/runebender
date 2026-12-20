// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Everything that reads a font to answer a question.
//!
//! Measurement, curvature, Unicode categories, and collisions in a shaped line.
//! Nothing here changes a font.

pub mod binary_diff;
pub mod category;
pub mod collisions;
pub mod curve;
pub mod dimensions;
pub mod family_check;
pub mod fontspector;
pub mod glyph;
pub mod google_fonts;
pub mod kerning_audit;
pub mod measure;
pub mod report;
pub mod spacing;
pub mod spacing_sheet;
pub mod thickness;
pub mod vision;
pub mod weight_debt;
