// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The select and lasso tools: points, anchors, components, the picture and the sidebearings.
//! A press of a tool without its own press handling also lands here.

use super::super::*;
use masonry::core::KeyboardEvent;
use masonry::ui_events::pointer::PointerState;

/// Apply a primary press of the Select tool, or of a tool without its own press.
pub(in super::super) fn press(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    state: &PointerState,
) {
    let shift = state.modifiers.shift();
    editor.snap_guides.clear();
    if editor.tool == Tool::Select {
        let design = editor.screen_to_glyph_design(at);
        if editor.session.select_metaball_at(
            design,
            HIT_RADIUS_PX / editor.session.viewport.zoom,
            shift,
        ) {
            ctx.request_focus();
            editor.drag = Drag::Metaballs {
                last: design,
                changed: false,
            };
            editor.emit(ctx, false);
            ctx.request_render();
            return;
        }
    }
    // Sidebearing lines (only when not near a point).
    let affine = editor.glyph_affine();
    let hit_point = editor.hit_point(at);
    let hit_part = if hit_point.is_none() {
        editor.hit_part_point(at)
    } else {
        None
    };
    let tunni = (editor.tool == Tool::Select && hit_point.is_none() && hit_part.is_none())
        .then(|| editor.hit_tunni_midpoint(at))
        .flatten();
    let segment = (editor.tool == Tool::Select && hit_point.is_none() && hit_part.is_none())
        .then(|| {
            runebender::outline::segment_ops::nearest_ordinary_layer_segment_with_t(
                editor.session.current_layer()?,
                editor.screen_to_glyph_design(at),
                HIT_RADIUS_PX / editor.session.viewport.zoom,
            )
        })
        .flatten();
    let adv_x = (affine * Point::new(editor.session.advance(), 0.0)).x;
    let lsb_x = (affine * Point::new(0.0, 0.0)).x;
    if segment.is_none()
        && tunni.is_none()
        && hit_point.is_none()
        && hit_part.is_none()
        && !editor.session.neural
        && editor.session.host.is_none()
    {
        if (at.x - adv_x).abs() <= 4.0 {
            editor.drag = Drag::AdvanceLine;
            return;
        }
        if (at.x - lsb_x).abs() <= 4.0 {
            editor.drag = Drag::LeftLine { last_x: at.x };
            return;
        }
        if let Some((v_adv, v_org)) = editor.underlay.vertical_metrics
            && at.x >= lsb_x.min(adv_x) - 8.0
            && at.x <= lsb_x.max(adv_x) + 8.0
        {
            let origin_y = v_org.unwrap_or(editor.session.metrics.ascender);
            let org_sy = (affine * Point::new(0.0, origin_y)).y;
            if (at.y - org_sy).abs() <= 4.0 {
                editor.drag = Drag::VerticalOriginLine { value: origin_y };
                return;
            }
            if v_adv > 0.0 {
                let bot_sy = (affine * Point::new(0.0, origin_y - v_adv)).y;
                if (at.y - bot_sy).abs() <= 4.0 {
                    editor.drag = Drag::VerticalAdvanceLine {
                        origin_y,
                        value: v_adv,
                    };
                    return;
                }
            }
        }
    }
    // An anchor selects and drags like a point, and wins over a point
    // under it.
    if let Some(anchor) = editor.session.anchor_at(
        editor.screen_to_glyph_design(at),
        HIT_RADIUS_PX / editor.session.viewport.zoom,
    ) {
        editor.session.press_anchor(anchor, shift);
        editor.session.begin_point_drag();
        editor.drag = Drag::Points { start: at };
        editor.emit(ctx, false);
        return;
    }
    if let Some(seg) = tunni {
        if state.count >= 2 {
            let changed = editor
                .session
                .balance_cubic_segment(seg.p0, seg.c1_id, seg.c1, seg.c2_id, seg.c2, seg.p3);
            editor.emit(ctx, changed);
            ctx.request_render();
            return;
        }
        editor.session.begin_handle_pair_drag();
        editor.drag = Drag::Tunni {
            p0: seg.p0,
            p3: seg.p3,
            c1_id: seg.c1_id,
            c2_id: seg.c2_id,
            c1_orig: seg.c1,
            c2_orig: seg.c2,
            start: at,
        };
        ctx.request_cursor_icon_change();
        ctx.request_render();
        return;
    }
    if editor.tool == Tool::Select && state.modifiers.alt() && hit_point.is_none() {
        let position = editor.screen_to_glyph_design(at);
        let radius = HIT_RADIUS_PX / editor.session.viewport.zoom;
        let changed = if shift {
            editor.session.add_quadratic_handle_at(position, radius)
        } else {
            editor.session.add_segment_handles_at(position, radius)
        };
        if changed {
            editor.emit(ctx, true);
            return;
        }
    }
    if hit_point.is_none()
        && let Some((owner, point)) = hit_part
    {
        ctx.submit_action::<EditorEvent>(EditorEvent::EnterPart {
            owner,
            point: Some(point),
        });
        editor.drag = Drag::Enter { start: at };
        return;
    }
    match hit_point {
        // A double click on an on-curve point switches it between corner
        // and smooth, as in Glyphs.
        Some(id) if state.count >= 2 && editor.session.toggle_smooth(id) => {
            editor.session.replace_point_selection([id]);
            editor.emit(ctx, true);
        }
        Some(id) => {
            editor.session.press_point(id, shift);
            editor.session.begin_point_drag();
            editor.drag = Drag::Points { start: at };
            editor.emit(ctx, false);
        }
        None => {
            let design = editor.screen_to_glyph_design(at);
            if let Some((segment, t)) = segment {
                let ids = segment.point_ids();
                if !shift {
                    editor.session.select_only(SelectionTarget::Nothing);
                }
                if shift && ids.iter().all(|id| editor.session.selection.contains(id)) {
                    for id in ids {
                        editor.session.selection.remove(&id);
                    }
                } else {
                    editor.session.select_points(ids, true);
                }
                if !shift
                    && let (
                        runebender::font::DocumentSegmentEndpoint::Point(_),
                        runebender::font::DocumentSegmentEndpoint::Point(_),
                        [c1_id, c2_id],
                        kurbo::PathSeg::Cubic(cubic),
                    ) = (
                        segment.start,
                        segment.end,
                        segment.controls.as_slice(),
                        segment.seg,
                    )
                {
                    editor.session.begin_handle_pair_drag();
                    editor.drag = Drag::CurveReshape {
                        p0: cubic.p0,
                        p3: cubic.p3,
                        c1_id: *c1_id,
                        c2_id: *c2_id,
                        c1_orig: cubic.p1,
                        c2_orig: cubic.p2,
                        t,
                        start: at,
                    };
                    ctx.request_cursor_icon_change();
                } else {
                    editor.session.begin_point_drag();
                    editor.drag = Drag::Points { start: at };
                }
                editor.emit(ctx, false);
                ctx.request_render();
                return;
            }
            if let Some(component) = editor.session.component_at(design) {
                editor
                    .session
                    .select_only(SelectionTarget::Component(component));
                editor.drag = Drag::Component { last: design };
                editor.emit(ctx, false);
                return;
            }
            if !shift && let Some(drag) = editor.image_press(design) {
                editor.session.select_only(SelectionTarget::Image);
                editor.drag = drag;
                editor.emit(ctx, false);
                ctx.request_render();
                return;
            }
            if !shift {
                editor.session.select_only(SelectionTarget::Nothing);
                editor.emit(ctx, false);
            }
            editor.drag = Drag::Marquee {
                start: at,
                current: at,
                additive: shift,
            };
        }
    }
}

/// Start a freehand selection boundary.
pub(in super::super) fn press_lasso(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    state: &PointerState,
) {
    ctx.request_focus();
    editor.drag = Drag::Lasso {
        points: vec![at],
        additive: state.modifiers.shift(),
    };
}

/// Move what the press picked up, or extend the marquee or lasso.
pub(in super::super) fn drag(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    at: Point,
    glyph_design: Point,
    glyph_affine: Affine,
    current: &PointerState,
) {
    match &mut editor.drag {
        Drag::Image {
            start,
            origin,
            anchor,
            corner,
        } => {
            editor.image_preview = Some(EditorWidget::image_drag_transform(
                *start,
                *origin,
                *anchor,
                *corner,
                glyph_design,
            ));
            ctx.request_render();
        }
        Drag::AdvanceLine => {
            let d = glyph_design;
            editor.session.drag_advance(d.x.round());
            editor.follow_gesture();
            ctx.request_render();
        }
        Drag::LeftLine { last_x } => {
            // Only the whole units applied are consumed, so a slow drag
            // keeps its remainder for the next event.
            let zoom = editor.session.viewport.zoom;
            let dx = ((at.x - *last_x) / zoom).round();
            if dx != 0.0 {
                *last_x += dx * zoom;
                editor.session.shift_glyph(dx);
                editor.follow_gesture();
                ctx.request_render();
            }
        }
        Drag::VerticalOriginLine { value } => {
            *value = glyph_design.y.round();
            ctx.request_render();
        }
        Drag::VerticalAdvanceLine { origin_y, value } => {
            *value = (*origin_y - glyph_design.y).max(0.0).round();
            ctx.request_render();
        }
        Drag::Component { last } => {
            let design = glyph_design;
            let delta = design - *last;
            *last = design;
            if editor.session.drag_component_by(delta.x, delta.y) {
                editor.follow_gesture();
                ctx.request_render();
            }
        }
        Drag::Points { start } => {
            let start = *start;
            // Through the inverse, so a flipped or scaled component follows the
            // pointer too.
            let inverse = glyph_affine.inverse();
            let start_design = inverse * start;
            let raw_delta = inverse * at - start_design;
            let shift = current.modifiers.shift();
            let alt = current.modifiers.alt();
            let mut delta = if shift {
                runebender::outline::point_ops::constrain_delta_axis(raw_delta, true)
            } else {
                raw_delta
            };
            let mut guides = Vec::new();
            if !alt {
                let anchor = editor
                    .session
                    .point_drag_anchor(start_design)
                    .unwrap_or(start_design);
                if editor.drag_snap_targets.is_none() {
                    editor.drag_snap_targets = Some(editor.smart_snap_targets());
                }
                let targets = editor
                    .drag_snap_targets
                    .as_ref()
                    .expect("drag snap targets initialized");
                let tolerance = 6.0 / editor.session.viewport.zoom.max(1e-6);
                if shift {
                    // Keep the Shift-locked axis intact while allowing snaps along that axis.
                    let lock_x_only = delta.y == 0.0 && delta.x != 0.0;
                    let lock_y_only = delta.x == 0.0 && delta.y != 0.0;
                    if lock_x_only || lock_y_only {
                        let (snapped, candidate_guides) =
                            runebender::outline::point_ops::smart_snap_delta(
                                anchor, delta, targets, tolerance,
                            );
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
                    let (snapped, candidate_guides) =
                        runebender::outline::point_ops::smart_snap_delta(
                            anchor, delta, targets, tolerance,
                        );
                    delta = snapped;
                    guides = candidate_guides;
                }
            }
            let guides_changed = editor.snap_guides != guides;
            editor.snap_guides = guides;
            let total = (delta.x, delta.y);
            // Option moves on-curve points without their handles.
            if editor.session.drag_points_to(total, alt) {
                if editor.view.maintain_g2 {
                    editor.session.constrain_point_drag();
                }
                // Selected anchors move with the points, and marks in the line follow them.
                editor.follow_gesture();
                ctx.request_render();
            } else if guides_changed {
                ctx.request_render();
            }
        }
        Drag::Tunni {
            p0,
            p3,
            c1_id,
            c2_id,
            c1_orig,
            c2_orig,
            start,
        } => {
            let (p0, p3, c1_id, c2_id, c1_orig, c2_orig, start) =
                (*p0, *p3, *c1_id, *c2_id, *c1_orig, *c2_orig, *start);
            let inverse = glyph_affine.inverse();
            let delta = inverse * at - inverse * start;
            let (new_c1, new_c2) =
                runebender::outline::curve_ops::drag_tunni_line(p0, c1_orig, c2_orig, p3, delta);
            if editor
                .session
                .move_handle_pair_drag(c1_id, c2_id, new_c1, new_c2)
            {
                editor.follow_gesture();
                ctx.request_render();
            }
        }
        Drag::CurveReshape {
            p0,
            p3,
            c1_id,
            c2_id,
            c1_orig,
            c2_orig,
            t,
            start,
        } => {
            let (p0, p3, c1_id, c2_id, c1_orig, c2_orig, t, start) =
                (*p0, *p3, *c1_id, *c2_id, *c1_orig, *c2_orig, *t, *start);
            let inverse = glyph_affine.inverse();
            let raw_delta = inverse * at - inverse * start;
            let delta = if current.modifiers.shift() {
                runebender::outline::point_ops::constrain_delta_axis(raw_delta, true)
            } else {
                raw_delta
            };
            let (new_c1, new_c2) = runebender::outline::curve_ops::reshape_cubic_segment(
                p0, c1_orig, c2_orig, p3, t, delta,
            );
            if editor
                .session
                .move_handle_pair_drag(c1_id, c2_id, new_c1, new_c2)
            {
                editor.follow_gesture();
                ctx.request_render();
            }
        }
        Drag::Marquee { current, .. } => {
            *current = at;
            ctx.request_render();
        }
        Drag::Lasso { points, .. } if points.last().is_none_or(|last| last.distance(at) >= 2.0) => {
            points.push(at);
            ctx.request_render();
        }
        _ => {}
    }
}

/// Commit or cancel the drag, or select what the marquee or lasso holds.
pub(in super::super) fn release(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    cancelled: bool,
) {
    match &editor.drag {
        Drag::Points { .. } => {
            if cancelled {
                editor.session.cancel_point_drag();
            } else {
                if editor.view.maintain_g2 {
                    editor.session.constrain_point_drag();
                }
                editor.session.end_point_drag();
            }
            editor.drag = Drag::None;
            editor.snap_guides.clear();
            editor.drag_snap_targets = None;
            editor.end_gesture(cancelled);
            editor.emit(ctx, !cancelled);
        }
        Drag::Tunni { .. } => {
            let changed = if cancelled {
                editor.session.cancel_handle_pair_drag();
                false
            } else {
                editor.session.end_handle_pair_drag("tunni drag")
            };
            editor.drag = Drag::None;
            editor.snap_guides.clear();
            editor.end_gesture(cancelled);
            ctx.request_cursor_icon_change();
            editor.emit(ctx, changed);
        }
        Drag::CurveReshape { .. } => {
            let changed = if cancelled {
                editor.session.cancel_handle_pair_drag();
                false
            } else {
                editor.session.end_handle_pair_drag("reshape curve")
            };
            editor.drag = Drag::None;
            editor.snap_guides.clear();
            editor.end_gesture(cancelled);
            ctx.request_cursor_icon_change();
            editor.emit(ctx, changed);
        }
        // A cancelled marquee leaves the selection as it was.
        Drag::Marquee { .. } if cancelled => {
            editor.drag = Drag::None;
            editor.emit(ctx, false);
        }
        Drag::Marquee {
            start,
            current,
            additive,
        } => {
            let rect = Rect::from_points(*start, *current);
            let additive = *additive;
            let affine = editor.glyph_affine();
            editor
                .session
                .select_within(SelectionShape::Rect(rect), affine, additive);
            // A locked picture cannot be moved, so a drag over it is a marquee;
            // a click on it still selects it, to inspect or unlock it.
            let clicked = rect.width().max(rect.height()) < 3.0;
            if clicked && !additive && !editor.session.has_selection() {
                let design = editor.screen_to_glyph_design(*start);
                let on_image = editor.image_frame(true).is_some_and(|(t, w, h)| {
                    (t * Rect::new(0.0, 0.0, w, h).to_path(0.1))
                        .bounding_box()
                        .contains(design)
                });
                editor.session.set_image_selected(on_image);
            }
            editor.drag = Drag::None;
            editor.emit(ctx, false);
        }
        Drag::Image { origin, .. } => {
            let origin = *origin;
            let moved = editor.image_preview.take();
            let changed = !cancelled
                && moved.is_some_and(|transform| {
                    transform != origin && editor.session.set_image_transform(transform)
                });
            editor.drag = Drag::None;
            editor.emit(ctx, changed);
        }
        Drag::Lasso { points, additive } => {
            if !cancelled {
                let additive = *additive;
                if points.len() >= 3 {
                    let mut path = kurbo::BezPath::new();
                    path.move_to(points[0]);
                    for point in &points[1..] {
                        path.line_to(*point);
                    }
                    path.close_path();
                    let affine = editor.glyph_affine();
                    editor
                        .session
                        .select_within(SelectionShape::Path(&path), affine, additive);
                } else {
                    let chosen = points.last().and_then(|point| editor.hit_point(*point));
                    editor.session.select_points(chosen, additive);
                }
                editor.emit(ctx, false);
            }
            editor.drag = Drag::None;
            ctx.request_render();
        }
        Drag::AdvanceLine | Drag::LeftLine { .. } => {
            if cancelled {
                editor.session.cancel_metric_drag();
            } else {
                editor.session.end_metric_drag();
            }
            editor.drag = Drag::None;
            editor.end_gesture(cancelled);
            editor.emit(ctx, !cancelled);
        }
        Drag::VerticalOriginLine { value } => {
            let value = *value;
            editor.drag = Drag::None;
            if !cancelled {
                ctx.submit_action::<EditorEvent>(EditorEvent::SetVerticalOrigin(value));
            }
            ctx.request_render();
        }
        Drag::VerticalAdvanceLine { value, .. } => {
            let value = *value;
            editor.drag = Drag::None;
            if !cancelled {
                ctx.submit_action::<EditorEvent>(EditorEvent::SetVerticalAdvance(value));
            }
            ctx.request_render();
        }
        Drag::Enter { .. } => editor.drag = Drag::None,
        Drag::Component { .. } => {
            if cancelled {
                editor.session.cancel_component_drag();
            } else {
                editor.session.end_component_drag();
            }
            editor.drag = Drag::None;
            editor.end_gesture(cancelled);
            editor.emit(ctx, !cancelled);
        }
        _ => {}
    }
}

/// Handle a key while the layer picture is selected.
/// Returns true when the key was consumed.
pub(in super::super) fn image_key(
    editor: &mut EditorWidget,
    ctx: &mut EventCtx<'_>,
    key: &KeyboardEvent,
    cmd: bool,
    step: f64,
) -> bool {
    if editor.tool == Tool::Select
        && editor.session.image_selected
        && editor.session.selection.is_empty()
        && editor.field.is_none()
        && !cmd
        && let Some(transform) = editor.session.layer_image().map(|image| image.transform())
    {
        let nudge = |dx: f64, dy: f64| Affine::translate((dx, dy)) * transform;
        let locked = editor.session.image_locked();
        let (handled, edited) = match &key.key {
            Key::Named(NamedKey::Escape) => {
                editor.session.set_image_selected(false);
                (true, false)
            }
            // A locked picture can be selected and nothing more.
            _ if locked => (false, false),
            Key::Named(NamedKey::ArrowLeft) => {
                (true, editor.session.set_image_transform(nudge(-step, 0.0)))
            }
            Key::Named(NamedKey::ArrowRight) => {
                (true, editor.session.set_image_transform(nudge(step, 0.0)))
            }
            Key::Named(NamedKey::ArrowUp) => {
                (true, editor.session.set_image_transform(nudge(0.0, step)))
            }
            Key::Named(NamedKey::ArrowDown) => {
                (true, editor.session.set_image_transform(nudge(0.0, -step)))
            }
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                (true, editor.session.remove_image())
            }
            _ => (false, false),
        };
        if handled {
            editor.emit(ctx, edited);
            ctx.request_render();
            ctx.set_handled();
            return true;
        }
    }
    false
}
