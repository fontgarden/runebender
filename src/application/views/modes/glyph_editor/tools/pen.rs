// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The pen and the hyperbezier pen: clicks add points, and a drag pulls out handles.

use super::super::*;
use masonry::core::keyboard::Modifiers;
use masonry::ui_events::pointer::PointerState;
use runebender::outline::point_ops::{SnapGuide, constrain_delta_axis, smart_snap_delta};

/// Return the last on-curve point of the active pen contour, if one is open.
fn active_pen_anchor(editor: &EditorWidget) -> Option<Point> {
    let (_, active_contour) = editor.session.pen_checkpoint();
    let contour_id = active_contour?;
    let layer = editor.session.current_layer()?;
    let contour = layer
        .contours()
        .find(|contour| contour.id() == contour_id)?;
    contour
        .points()
        .rev()
        .find(|point| point.point_type() != runebender::font::LayerPointType::OffCurve)
        .map(|point| point.position())
}

/// Resolve a raw design-space pen coordinate with Shift axis/diagonal constraint and smart snapping.
///
/// Holding Shift constrains the delta from `anchor_origin` to 0°, 45°, or 90° steps.
/// Unless Alt is held, the target also snaps to font metrics, guidelines, and existing on-curve points.
fn resolve_pen_point(
    editor: &EditorWidget,
    raw_point: Point,
    anchor_origin: Option<Point>,
    exclude_point: Option<Point>,
    modifiers: Modifiers,
) -> (Point, Vec<SnapGuide>) {
    let shift = modifiers.shift();
    let alt = modifiers.alt();
    let base = anchor_origin.unwrap_or(raw_point);
    let raw_delta = raw_point - base;
    let mut delta = if shift && anchor_origin.is_some() {
        constrain_delta_axis(raw_delta, true)
    } else {
        raw_delta
    };
    let mut guides = Vec::new();
    if !alt {
        let mut targets = editor.smart_snap_targets();
        if let Some(excluded) = exclude_point {
            targets
                .align_points
                .retain(|point| point.distance(excluded) > 1e-6);
        }
        let tolerance = 6.0 / editor.session.viewport.zoom.max(1e-6);
        if shift && anchor_origin.is_some() {
            // Keep the Shift-locked axis intact while allowing snaps along that axis.
            let lock_x_only = delta.y == 0.0 && delta.x != 0.0;
            let lock_y_only = delta.x == 0.0 && delta.y != 0.0;
            if lock_x_only || lock_y_only {
                let (snapped, candidate_guides) =
                    smart_snap_delta(base, delta, &targets, tolerance);
                if lock_x_only {
                    delta.x = snapped.x;
                    guides = candidate_guides
                        .into_iter()
                        .filter(|guide| !guide.horizontal)
                        .collect();
                } else {
                    delta.y = snapped.y;
                    guides = candidate_guides
                        .into_iter()
                        .filter(|guide| guide.horizontal)
                        .collect();
                }
            }
        } else {
            let (snapped, candidate_guides) = smart_snap_delta(base, delta, &targets, tolerance);
            delta = snapped;
            guides = candidate_guides;
        }
    }
    (base + delta, guides)
}

/// Apply a press of the pen.
pub(in super::super) fn press(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    state: &PointerState,
) {
    let affine = editor.glyph_affine();
    let near_first = editor
        .session
        .pen_first_point()
        .map(|p| (affine * p).distance(at) <= HIT_RADIUS_PX)
        .unwrap_or(false);
    let on_segment = !editor.session.pen_is_active()
        && editor.hit_point(at).is_none()
        && editor.session.insert_point_at(
            editor.screen_to_glyph_design(at),
            HIT_RADIUS_PX / editor.session.viewport.zoom,
        );
    if near_first && editor.session.pen_is_active() {
        editor.snap_guides.clear();
        editor.session.pen_close(editor.view.maintain_g2);
        editor.drag = Drag::None;
        editor.emit(ctx, true);
    } else if on_segment {
        editor.snap_guides.clear();
        editor.insert_preview = None;
        // A click on an outline adds a point to that
        // segment rather than starting a new contour.
        editor.drag = Drag::None;
        editor.emit(ctx, true);
        ctx.request_render();
    } else {
        let raw_origin = editor.screen_to_glyph_design(at);
        let anchor_origin = active_pen_anchor(editor);
        let (origin, guides) =
            resolve_pen_point(editor, raw_origin, anchor_origin, None, state.modifiers);
        let guides_changed = editor.snap_guides != guides;
        editor.snap_guides = guides;
        let (point_count, active_contour) = editor.session.pen_checkpoint();
        editor.drag = Drag::Pen {
            origin,
            quadratic: editor.view.quadratic_pen
                || (state.modifiers.alt() && editor.session.pen_can_append_quadratic()),
            dragging: false,
            point_count,
            active_contour,
        };
        if guides_changed {
            ctx.request_render();
        }
    }
}

/// Apply a press of the hyperbezier pen.
pub(in super::super) fn press_hyper(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    state: &PointerState,
) {
    let affine = editor.glyph_affine();
    let near_first = editor
        .session
        .first_contour_point()
        .map(|p| (affine * p).distance(at) <= HIT_RADIUS_PX)
        .unwrap_or(false);
    let corner = state.modifiers.alt();
    if near_first && editor.session.hyper_is_active() {
        editor.session.hyper_close();
    } else {
        let d = editor.screen_to_glyph_design(at);
        editor.session.hyper_add(d.x, d.y, corner);
    }
    editor.emit(ctx, true);
}

/// Update the pen preview segment and the point a click would add to a segment.
pub(in super::super) fn hover(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    glyph_design: Point,
) {
    let insert_preview = (editor.tool == Tool::Pen
        && matches!(editor.drag, Drag::None)
        && !editor.session.pen_is_active()
        && editor.hit_point(at).is_none())
    .then(|| {
        editor
            .session
            .segment_insert_at(glyph_design, HIT_RADIUS_PX / editor.session.viewport.zoom)
    })
    .flatten()
    .map(|insert| (insert.point, insert.curve));
    if insert_preview != editor.insert_preview {
        editor.insert_preview = insert_preview;
        ctx.request_render();
    }
    if editor.tool == Tool::Pen && matches!(editor.drag, Drag::None) {
        let (snapped, guides) = if insert_preview.is_some() {
            (glyph_design, Vec::new())
        } else {
            resolve_pen_point(
                editor,
                glyph_design,
                active_pen_anchor(editor),
                None,
                Modifiers::empty(),
            )
        };
        let guides_changed = editor.snap_guides != guides;
        editor.hover = Some(snapped);
        editor.snap_guides = guides;
        if editor.session.contour_drawing_is_active() || guides_changed {
            ctx.request_render();
        }
    } else if editor.tool == Tool::HyperPen {
        editor.hover = Some(glyph_design);
        if matches!(editor.drag, Drag::None) && !editor.snap_guides.is_empty() {
            editor.snap_guides.clear();
            ctx.request_render();
        } else if editor.session.contour_drawing_is_active() {
            ctx.request_render();
        }
    } else if matches!(editor.drag, Drag::None) && !editor.snap_guides.is_empty() {
        editor.snap_guides.clear();
        ctx.request_render();
    }
}

/// Pull out the handles of the new point once the drag passes a threshold.
pub(in super::super) fn drag(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    glyph_design: Point,
    glyph_affine: Affine,
) {
    let (origin, dragging, quadratic, point_count) = match editor.drag {
        Drag::Pen {
            origin,
            dragging,
            quadratic,
            point_count,
            ..
        } => (origin, dragging, quadratic, point_count),
        _ => return,
    };
    if !dragging && (glyph_affine * origin).distance(at) <= 4.0 {
        return;
    }
    let (target, guides) = resolve_pen_point(
        editor,
        glyph_design,
        Some(origin),
        Some(origin),
        Modifiers::empty(),
    );
    editor.snap_guides = guides;
    if quadratic {
        editor
            .session
            .pen_quadratic_drag(origin, target, point_count);
    } else if dragging {
        editor.session.pen_smooth_drag(origin, target);
    } else {
        editor.session.pen_smooth_begin(origin, target);
    }
    if let Drag::Pen { dragging, .. } = &mut editor.drag {
        *dragging = true;
    }
    ctx.request_render();
}

/// Finish the pen gesture: a click adds a corner point.
pub(in super::super) fn release(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    cancelled: bool,
) {
    if let Drag::Pen {
        origin,
        dragging,
        point_count,
        active_contour,
        quadratic,
    } = &editor.drag
    {
        if cancelled {
            editor
                .session
                .cancel_pen_gesture(*point_count, *active_contour);
        } else if !dragging {
            editor.session.pen_corner(origin.x, origin.y);
        }
        if !(cancelled || *quadratic && *dragging)
            && editor.view.maintain_g2
            && let Some(id) = editor.session.pen_checkpoint().1
        {
            editor.session.constrain_pen_join(id, false);
        }
        editor.snap_guides.clear();
        editor.drag = Drag::None;
        editor.emit(ctx, !cancelled);
    }
}
