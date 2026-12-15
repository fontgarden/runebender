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
use runebender::ui::theme::PointStyle;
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

    /// The canvas and preview share one mapping from point kind to marker ink.
    pub(crate) fn ink(self, pal: &Palette, selected: bool, ground: Color) -> Ink {
        if selected {
            return selected_ink(pal);
        }
        let hue = pal.role(match self {
            Self::OffCurve => "pointOffcurve",
            Self::Smooth => "pointSmooth",
            Self::Corner => "pointCorner",
        });
        let filled = pal.point_style == PointStyle::Fill;
        Ink {
            ring: if filled { outline(pal) } else { hue },
            interior: if filled { hue } else { ground },
            separator: None,
        }
    }
}

/// The colors of one marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ink {
    /// The constant-width ring.
    pub(crate) ring: Color,
    /// The fill inside the ring.
    pub(crate) interior: Color,
    /// Optional border flanking the ring to separate it from the interior and canvas.
    pub(crate) separator: Option<Color>,
}

/// The keyline color that a filled marker and a selected marker use for the ring.
pub(crate) fn outline(pal: &Palette) -> Color {
    pal.point_outline.unwrap_or(pal.text)
}

/// Selection takes precedence over point kind and join classification.
pub(crate) fn selected_ink(pal: &Palette) -> Ink {
    Ink {
        ring: pal.role("selection"),
        interior: pal.role("pointSelected"),
        separator: (pal.point_style != PointStyle::SingleRing).then(|| pal.point_halo_fill()),
    }
}

/// Anchors keep their diamond shape and share selection ink with points.
pub(crate) fn anchor_ink(pal: &Palette, selected: bool) -> Ink {
    if selected {
        return selected_ink(pal);
    }
    let ring = pal.mark("pink").unwrap_or_else(|| pal.role("danger"));
    Ink {
        ring,
        interior: pal.canvas,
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

/// Grow the marker radius with zoom while keeping the ring and halo in screen pixels.
pub(crate) fn widths(zoom: f64) -> Widths {
    Widths {
        scale: point_marker_scale(zoom),
        ring: POINT_RING_WIDTH,
        halo: POINT_RING_WIDTH + POINT_HALO_EXTRA,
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

/// Paint the ring and, when present, the separator flanking it.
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
        painter
            .stroke(shape, &Stroke::new(widths.halo), separator)
            .draw();
    }
    painter
        .stroke(shape, &Stroke::new(widths.ring), ring)
        .draw();
}

/// Draw a single control line under its point markers.
pub(crate) fn paint_handle(painter: &mut Painter<'_>, pal: &Palette, line: kurbo::Line) {
    painter
        .stroke(line, &Stroke::new(pal.stroke), pal.handle_line)
        .draw();
}

/// Keep continuity separate from the marker so a smooth point always reads as smooth.
pub(crate) fn paint_continuity(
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
        GLevel::G2 | GLevel::G3 => pal.role("continuityG2"),
    };
    if pal.point_style == PointStyle::SingleRing {
        use kurbo::Shape as _;
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
        let r = widths.continuity_radius();
        let arc = kurbo::Arc::new(center, (r, r), -3. * FRAC_PI_4, FRAC_PI_2, 0.);
        painter
            .stroke(arc.to_path(0.1), &Stroke::new(widths.ring), hue)
            .draw();
        return;
    }
    let ring = kurbo::Circle::new(center, widths.continuity_radius());
    let ink = Ink {
        ring: hue,
        interior: pal.canvas,
        separator: None,
    };
    paint(painter, &ring, ink, halo(pal), widths);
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
                    paint_handle(p, pal, Line::new(off, t * neighbor.position));
                }
            }
        }
        for point in contour {
            let at = t * point.position;
            let kind = PointKind::of(point.point_type != LayerPointType::OffCurve, point.smooth);
            let ink = kind.ink(pal, false, background);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_gray_points_share_kind_and_selection_colors_with_the_preview() {
        let pal = Palette::load("dark-gray");
        assert_eq!(halo(&pal), None);
        assert_eq!(anchor_ink(&pal, true), selected_ink(&pal));
        assert_eq!(anchor_ink(&pal, false).ring, pal.mark("pink").unwrap());
        for (kind, role) in [
            (PointKind::Smooth, "pointSmooth"),
            (PointKind::Corner, "pointCorner"),
            (PointKind::OffCurve, "pointOffcurve"),
        ] {
            for ground in [pal.canvas, pal.panel] {
                let idle = kind.ink(&pal, false, ground);
                assert_eq!(idle.ring, pal.role(role));
                assert_eq!(idle.interior, ground);
                assert_eq!(idle.separator, None);
                assert_eq!(
                    kind.ink(&pal, true, ground),
                    Ink {
                        ring: pal.role("selection"),
                        interior: pal.role("pointSelected"),
                        separator: None,
                    }
                );
            }
        }
    }
}
