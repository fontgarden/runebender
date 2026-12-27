// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The canonical open font and its persistent representation.
//!
//! `project` owns the variable font; `variable` owns glyph-local layers;
//! `source` supplies guarded UFO projections for existing tools.
//! `axis` and `var_model` wrap the private Babelfont/fontdrasil backend;
//! `interpolation` checks and combines each glyph's participating sources.
//! `composites` places components; `persistence` stages UFO and Designspace I/O
//! and provides in-memory construction; `compiler` builds detached OpenType and proof inputs.
//! `ligature_anchors` classifies anchor names and proposes the anchors of ligatures.
//! `new_font` builds fonts without a filesystem. `model` keeps the kerning lookup, glyph metadata,
//! and entity ids. `history` is the
//! one undo pile, and `proposal` is how a model or a tool offers an
//! edit the designer can install or discard.

pub mod axis;
mod babelfont;
pub use babelfont::{
    AlignAxis, AnchorId, AnchorView, CanonicalLayerSnapshot, ComponentId, ComponentView, ContourId,
    ContourView, CopiedContour, DocumentEditError, DocumentSegmentEndpoint, ImportedContours,
    LayerEditDraft, LayerImage, LayerPointType, LayerShapeView, LayerView, PastedContours, PointId,
    PointView, QuadraticSegmentInsertion,
};
pub use variable::{CanonicalSourceMetadataSnapshot, CanonicalSourceStructureSnapshot};
pub mod canonical_metadata;
pub mod compiler;
pub mod compose;
pub mod composites;
pub mod edit_batch;
pub(crate) mod feature_includes;
pub mod font_ops;
pub mod generated;
pub mod history;
pub mod hoi;
mod interpolation;
pub use interpolation::{
    InterpolationKink, contour_interpolation_kinks, contour_winding_mismatches, layer_compatibility,
};
pub mod ligature_anchors;
pub mod model;
pub mod new_font;
pub mod persistence;
pub mod project;
pub mod proposal;
pub mod reference;
pub mod source;
pub mod standard;
pub mod var_model;
pub mod variable;

pub mod experiments;

/// A contour's points in storage order for a read-only outline preview.
pub type PreviewContour = Vec<PreviewPoint>;

/// A point's geometry and marker attributes for an outline preview.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewPoint {
    /// Position in the glyph's design coordinates.
    pub position: kurbo::Point,
    /// Point type, including off-curve handles.
    pub point_type: LayerPointType,
    /// Whether an on-curve point is marked smooth.
    pub smooth: bool,
}
