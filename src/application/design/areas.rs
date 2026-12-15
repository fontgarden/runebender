// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Where an area of the window departs from the base design system.
//!
//! The base answers for every area: theme colors, the control states in
//! [`super::states`], the measurement scales in this module's parent.
//! An area that needs something else says so here, once, with its
//! reason, as a value derived from those tokens rather than a new
//! number. A view uses the area's value; it never writes the override
//! at its call site.
//!
//! An agent adding a new area starts with no overrides. Add one only
//! when the base visibly fails the area, and write down why.

/// Keep at least half of the edit rail body available for the glyph grid when filters overflow.
pub(crate) const EDIT_RAIL_FILTER_HEIGHT_FRACTION: f64 = 0.5;

/// The bar under the center column.
pub(crate) mod footer {
    use crate::application::design::{ControlSize, FOOTER_HEIGHT, Space};

    /// Controls in the footer are one step shorter than panel controls.
    ///
    /// Why: the footer is a 28 px bar that also holds 16 px icons; a
    /// 28 px button would touch both rules. The icon tile height leaves
    /// the same clearance above and below as the icons have.
    pub(crate) const CONTROL_HEIGHT: f64 = ControlSize::Icon.px();

    /// Space between a footer control's text and its sides.
    ///
    /// Why: at the compact height the panel inset would read as a
    /// squeezed pill; the medium step keeps the text optically centered.
    pub(crate) const CONTROL_INSET: f64 = Space::Md.px();

    const _: () = assert!(
        CONTROL_HEIGHT < FOOTER_HEIGHT,
        "a footer control fits inside the footer"
    );
}

/// Size of the bundled app icon on the loading screen.
pub(crate) const LOADING_LOGO_SIZE: f64 = 64.0;

/// Keep a visible curve when the panel inset nearly consumes the corner radius.
pub(crate) fn grid_tile_radius(pal: &super::theme::Palette, grid_inset: f64) -> f64 {
    let inset = pal.panel_stroke + grid_inset;
    let concentric = pal.panel_radius - inset;
    concentric.max(super::Space::Sm.px()).min(pal.corner_radius)
}

/// The graph canvas: nodes as cards, wires between them.
pub(crate) mod graph {
    use crate::application::design::theme::Palette;
    use crate::application::design::{GRID_CELL_SELECTED_SHADOW_OFFSET, GRID_CELL_SHADOW_OFFSET};

    /// A node's corner radius, at zoom 1.
    ///
    /// Why: a node is a card on a ground, like a glyph tile, so it takes
    /// the theme's card radius (`geometry.radius`) rather than the
    /// control radius. It scales with the node as the canvas zooms.
    pub(crate) fn node_radius(pal: &Palette) -> f64 {
        pal.corner_radius
    }

    /// A node's hard shadow, in screen pixels.
    ///
    /// Why: the same offsets as a glyph tile's, so cards read alike
    /// across the window. The selected node lifts one step, as a
    /// selected tile does.
    pub(crate) fn shadow_offset(selected: bool) -> f64 {
        if selected {
            GRID_CELL_SELECTED_SHADOW_OFFSET
        } else {
            GRID_CELL_SHADOW_OFFSET
        }
    }

    /// A wire's width in screen pixels at `zoom`.
    ///
    /// Why: a wire is what the graph says, not an outline, so it takes
    /// the theme's emphasized stroke. It scales with the canvas and never
    /// gets thinner than the normal stroke.
    pub(crate) fn wire_width(pal: &Palette, zoom: f64) -> f64 {
        (pal.stroke_emphasis * zoom).max(pal.stroke)
    }

    /// Canvas text size at `zoom`, in pixels: the body size scaled with
    /// the canvas.
    ///
    /// Why: node text belongs to the drawing, so it zooms with it, but
    /// it stops shrinking where it can no longer be read and stops
    /// growing where it would crowd the node.
    pub(crate) fn text_px(pal: &Palette, zoom: f64) -> f32 {
        const MIN: f64 = 6.0;
        const MAX: f64 = 40.0;
        crate::application::design::px32(
            (f64::from(pal.typography.body_size) * zoom).clamp(MIN, MAX),
        )
    }
}

/// The letter chips: one letter in each small circle.
pub(crate) mod letter_chips {
    /// The letter size.
    ///
    /// Why: a chip's circle is 20 px across, and a letter at the 13 px body size crowds it.
    pub(crate) const TEXT_SIZE: f32 = 11.0;
}

/// The neural model strip: a diagram of strands and nodes over the ink.
pub(crate) mod model_strip {
    /// The selected strand's line, and the keyline around it.
    ///
    /// Why: a strand is drawn over glyph ink of any weight; a 1.5 px line
    /// in a 3 px keyline stays visible on both the ink and the ground.
    pub(crate) const STRAND: f64 = 1.5;
    pub(crate) const STRAND_KEYLINE: f64 = 3.0;

    /// The active node's half ring, and the keyline around it.
    ///
    /// Why: it is the handle the pointer drags, so it reads heavier than
    /// the strand it sits on.
    pub(crate) const RING: f64 = 3.5;
    pub(crate) const RING_KEYLINE: f64 = 5.5;
}

/// A review page uses the same inset on its headings, rules, and specimen fields.
pub(crate) mod proof {
    use crate::application::design::Space;

    /// All proof spacing derives from the editor's standard eight-pixel unit.
    pub(crate) const UNIT: f64 = Space::Md.px();
    /// Half a unit separates adjacent buttons and closely related labels.
    pub(crate) const COMPACT_GAP: f64 = UNIT / 2.0;
    /// Two units separate groups of related content.
    pub(crate) const SECTION_GAP: f64 = UNIT * 2.0;
    /// Three units keep headings, rules, and specimens on one page margin.
    pub(crate) const PAGE_INSET: f64 = Space::Xxl.px();
    /// Space for a multiline custom reading sample.
    pub(crate) const SAMPLE_HEIGHT: f64 = 80.0;
    /// Equal-height glyph fields when references add scrollable comparison rows.
    pub(crate) const REFERENCE_HEIGHT: f64 = UNIT * 30.0;
    /// Separation between equal-width comparison columns.
    pub(crate) const COLUMN_GAP: f64 = SECTION_GAP;
    /// Keep ink clear of the field edges, including overhanging accents.
    pub(crate) const INK_INSET: f64 = SECTION_GAP;
}

/// The anchored Missing Glyphs popover beside a sidebar coverage row.
pub(crate) mod missing_popover {
    use crate::application::design::Space;

    /// Fixed width that fits long glyph names beside a character preview without crowding the grid.
    pub(crate) const WIDTH: f64 = 272.0;
    /// Maximum height before the list scrolls, keeping ~14 rows visible at once like Glyphs.
    pub(crate) const MAX_HEIGHT: f64 = 440.0;
    /// Half-height and depth of the left-pointing anchor caret.
    pub(crate) const CARET_SIZE: f64 = 7.0;
    /// Horizontal breathing room between the sidebar edge and the caret tip.
    pub(crate) const CARET_GAP: f64 = Space::Sm.px();
    /// Minimum margin from the window edges when clamping vertical placement.
    pub(crate) const EDGE_MARGIN: f64 = Space::Lg.px();
    /// Height of the popover header bar.
    pub(crate) const HEADER_HEIGHT: f64 = 34.0;
    /// Height of the popover footer bar holding Select All and Generate.
    pub(crate) const FOOTER_HEIGHT: f64 = 44.0;
    /// Text size of the right-aligned character preview so Arabic and mark shapes stay legible.
    pub(crate) const PREVIEW_TEXT_SIZE: f32 = 16.0;
}

/// Subpixel grid rules stay below outlines. Gestures and preview instances
/// sit between the normal contour and the emphasized selection stroke.
/// The floating panel uses a compact field height to keep the drawing visible.
/// In dot themes its title band carries the glyph mark so it identifies the
/// glyph without coloring selection values or adding a second marker.
pub(crate) mod editor {
    use crate::application::design::Stroke;

    pub(crate) const GRID_RULE: f64 = Stroke::Hairline.px() / 2.0;
    pub(crate) const GESTURE_RULE: f64 = (Stroke::Hairline.px() + Stroke::Thick.px()) / 2.0;
    pub(crate) const INSTANCE_RULE: f64 = (GESTURE_RULE + Stroke::Thick.px()) / 2.0;
}
