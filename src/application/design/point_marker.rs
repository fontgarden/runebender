// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Point markers: the colors and the painting order that every point, handle and anchor shares.
//!
//! A marker is a halo, when the theme asks for one, then an interior, then a ring.
//! The halo keeps the marker's edge visible over the outline under it.
//! The interior masks what runs under the marker, and the ring has a constant width.

use masonry::imaging::{PaintShape, Painter};
use masonry::kurbo::Stroke;
use runebender::analysis::curve::GLevel;
use runebender::font::{LayerPointType, PreviewContour};
use xilem::Color;

use super::theme::Palette;
use super::{
    POINT_CORNER_RADIUS, POINT_CURVE_RADIUS, POINT_HALO_EXTRA, POINT_RING_WIDTH, point_marker_scale,
};

/// What a point is, which sets its hue, its shape and its radius.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointKind {
    /// An off-curve control point: a circle.
    OffCurve,
    /// A smooth on-curve point: a circle.
    Smooth,
    /// A corner on-curve point: a square.
    Corner,
}

impl PointKind {
    /// The kind of a point from its on-curve and smooth flags.
    pub(crate) fn of(on_curve: bool, smooth: bool) -> Self {
        match (on_curve, smooth) {
            (false, _) => Self::OffCurve,
            (true, true) => Self::Smooth,
            (true, false) => Self::Corner,
        }
    }

    /// Whether the marker is a square.
    pub(crate) fn is_square(self) -> bool {
        self == Self::Corner
    }

    /// The marker radius at unit scale.
    pub(crate) fn radius(self) -> f64 {
        if self.is_square() {
            POINT_CORNER_RADIUS
        } else {
            POINT_CURVE_RADIUS
        }
    }

    /// The theme hue for this kind.
    pub(crate) fn hue(self, pal: &Palette) -> Color {
        pal.role(match self {
            Self::OffCurve => "pointOffcurve",
            Self::Smooth => "pointSmooth",
            Self::Corner => "pointCorner",
        })
    }
}

/// The colors of one marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ink {
    /// The constant-width ring.
    pub(crate) ring: Color,
    /// The fill inside the ring.
    pub(crate) interior: Color,
    /// Optional dark border flanking the ring to separate it from the interior and canvas.
    pub(crate) separator: Option<Color>,
}

/// The keyline color that a filled marker and a selected marker use for the ring.
pub(crate) fn outline(pal: &Palette) -> Color {
    pal.point_outline.unwrap_or(pal.text)
}

/// The ink of a marker whose hue is `hue`, on `ground`.
///
/// A selected marker pairs the selection interior with the orange `selection` ring and a dark
/// separator border flanking the ring.
/// A theme with filled points fills the hue inside the keyline; any other theme draws a hue ring
/// around the ground.
pub(crate) fn ink(pal: &Palette, hue: Color, selected: bool, ground: Color) -> Ink {
    if selected {
        Ink {
            ring: pal.role("selection"),
            interior: pal.role("pointSelected"),
            separator: Some(pal.point_halo_fill()),
        }
    } else if pal.points_filled {
        Ink {
            ring: outline(pal),
            interior: hue,
            separator: None,
        }
    } else {
        Ink {
            ring: hue,
            interior: ground,
            separator: None,
        }
    }
}

/// Anchors keep a pink ring in both states. Selection fills the diamond as well.
pub(crate) fn anchor_ink(pal: &Palette, selected: bool) -> Ink {
    let ring = pal.mark("pink").unwrap_or_else(|| pal.role("danger"));
    Ink {
        ring,
        interior: if selected { ring } else { pal.canvas },
        separator: None,
    }
}

/// The stroke widths of the markers at one zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Widths {
    /// The factor that marker radii are multiplied by.
    pub(crate) scale: f64,
    /// The ring width.
    pub(crate) ring: f64,
    /// The halo width.
    pub(crate) halo: f64,
}

impl Widths {
    /// A selected node and its separator still fit inside this ring.
    fn continuity_radius(self) -> f64 {
        (POINT_CURVE_RADIUS + super::POINT_SELECTED_GROW) * self.scale + self.halo
    }

    /// Keep the contour index clear of the outer ring as the user zooms in.
    pub(crate) fn contour_label_offset(self, continuity: bool) -> f64 {
        if continuity {
            self.continuity_radius() + super::Space::Sm.px()
        } else {
            super::Space::Md.px()
        }
    }
}

/// The marker widths at `zoom`.
pub(crate) fn widths(zoom: f64) -> Widths {
    let scale = point_marker_scale(zoom);
    let ring = (POINT_RING_WIDTH * scale).max(super::Stroke::Hairline.px());
    Widths {
        scale,
        ring,
        halo: ring + POINT_HALO_EXTRA,
    }
}

/// The halo color, when the theme draws a halo.
pub(crate) fn halo(pal: &Palette) -> Option<Color> {
    pal.point_halo.then(|| pal.point_halo_fill())
}

/// Paint the halo, when there is one, and the interior.
pub(crate) fn paint_ground<S: ?Sized>(
    painter: &mut Painter<'_>,
    shape: &S,
    interior: Color,
    halo: Option<Color>,
    widths: Widths,
) where
    for<'b> &'b S: PaintShape<'b>,
{
    if let Some(halo) = halo {
        painter
            .stroke(shape, &Stroke::new(widths.halo), halo)
            .draw();
    }
    painter.fill(shape, interior).draw();
}

/// Paint the ring and, when present, the dark separator flanking it.
pub(crate) fn paint_ring<S: ?Sized>(
    painter: &mut Painter<'_>,
    shape: &S,
    ring: Color,
    separator: Option<Color>,
    widths: Widths,
) where
    for<'b> &'b S: PaintShape<'b>,
{
    if let Some(separator) = separator {
        let sep_width = widths.ring + 2.0 * super::Stroke::Hairline.px() * widths.scale;
        painter
            .stroke(shape, &Stroke::new(sep_width), separator)
            .draw();
    }
    painter
        .stroke(shape, &Stroke::new(widths.ring), ring)
        .draw();
}

/// Separate handles from colored analysis fills with the marker ground.
pub(crate) fn paint_handle(
    painter: &mut Painter<'_>,
    pal: &Palette,
    line: kurbo::Line,
    over_color: bool,
) {
    if over_color {
        painter
            .stroke(line, &Stroke::new(pal.stroke_emphasis), pal.canvas)
            .draw();
    }
    painter
        .stroke(line, &Stroke::new(pal.stroke), pal.handle_line)
        .draw();
}

/// Use the theme's node keyline against a clean canvas-colored interior.
pub(crate) fn paint_continuity_ring(
    painter: &mut Painter<'_>,
    pal: &Palette,
    center: kurbo::Point,
    widths: Widths,
    level: GLevel,
) {
    let hue = match level {
        GLevel::Corner => return,
        GLevel::Kink => pal.role("continuityKink"),
        GLevel::G1 => pal.role("continuityG1"),
        GLevel::G1Line => pal.role("continuityLine"),
        GLevel::G2 | GLevel::G3 => pal
            .point_outline
            .unwrap_or_else(|| PointKind::Corner.hue(pal)),
    };
    let ring = kurbo::Circle::new(center, widths.continuity_radius());
    let ink = Ink {
        ring: hue,
        interior: pal.canvas,
        separator: Some(pal.canvas),
    };
    paint(painter, &ring, ink, None, widths);
}

/// Paint a whole marker: the halo, when there is one, the interior and the ring.
pub(crate) fn paint<S: ?Sized>(
    painter: &mut Painter<'_>,
    shape: &S,
    ink: Ink,
    halo: Option<Color>,
    widths: Widths,
) where
    for<'b> &'b S: PaintShape<'b>,
{
    paint_ground(painter, shape, ink.interior, halo, widths);
    paint_ring(painter, shape, ink.ring, ink.separator, widths);
}

/// Draw a read-only layer's control handles and nodes in screen coordinates.
pub(crate) fn paint_contours(
    p: &mut Painter<'_>,
    pal: &Palette,
    contours: &[PreviewContour],
    t: kurbo::Affine,
    background: Color,
    scale: f64,
) {
    use masonry::kurbo::{Circle, Line, Rect};
    let stroke = Stroke::new(pal.stroke);
    for contour in contours {
        let n = contour.len();
        for (i, point) in contour.iter().enumerate() {
            if point.point_type != LayerPointType::OffCurve {
                continue;
            }
            let off = t * point.position;
            for j in [(i + n - 1) % n, (i + 1) % n] {
                let neighbor = contour[j];
                if neighbor.point_type != LayerPointType::OffCurve {
                    paint_handle(p, pal, Line::new(off, t * neighbor.position), false);
                }
            }
        }
        for point in contour {
            let at = t * point.position;
            let kind = PointKind::of(point.point_type != LayerPointType::OffCurve, point.smooth);
            let ink = ink(pal, kind.hue(pal), false, background);
            let radius = kind.radius() * scale;
            if kind.is_square() {
                let shape = Rect::new(at.x - radius, at.y - radius, at.x + radius, at.y + radius);
                p.fill(shape, ink.interior).draw();
                p.stroke(shape, &stroke, ink.ring).draw();
            } else {
                let shape = Circle::new(at, radius);
                p.fill(shape, ink.interior).draw();
                p.stroke(shape, &stroke, ink.ring).draw();
            }
        }
    }
}
