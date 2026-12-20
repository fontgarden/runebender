// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Screen-space trajectory picking and source-safe canvas gestures.

use super::*;
use crate::application::controller::features::interpolation::InterpolationEvent;
use crate::application::design::{Space, point_marker};
use kurbo::{CubicBez, ParamCurve, ParamCurveNearest, Shape};
use runebender::font::model::hoi_trajectories::HoiEasing;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    index: usize,
    control: Option<usize>,
    t: f64,
}

pub(super) struct InterpolationDrag {
    start: Point,
    hit: Hit,
    controls: Vec<(usize, [[f64; 2]; 2])>,
}

fn cubic(points: [Point; 4]) -> CubicBez {
    CubicBez::new(points[0], points[1], points[2], points[3])
}

fn eased_progress(easing: HoiEasing, t: f64) -> f64 {
    match easing {
        HoiEasing::Linear => t,
        HoiEasing::EaseIn => t * t,
        HoiEasing::EaseOut => t * (2.0 - t),
        HoiEasing::EaseInOut => t * t * (3.0 - 2.0 * t),
    }
}

impl EditorWidget {
    pub(super) fn fit_interpolation(&mut self) -> bool {
        let Some(data) = &self.hoi else {
            return false;
        };
        let bounds = data.reference_bounds();
        let padding = Space::Xl.px() * 4.0;
        let zoom = ((self.size.width - padding) / bounds.width().max(1.0))
            .min((self.size.height - padding) / bounds.height().max(1.0))
            .clamp(0.02, 8.0);
        self.session.viewport.zoom = zoom;
        let center = bounds.center();
        self.session.viewport.offset = kurbo::Vec2::new(
            self.size.width / 2.0 - center.x * zoom,
            self.size.height / 2.0 + center.y * zoom,
        );
        self.session.fitted = true;
        true
    }

    pub(super) fn paint_interpolation(&self, painter: &mut Painter<'_>) {
        let Some(data) = &self.hoi else {
            return;
        };
        let pal = &self.palette;
        let affine = self.session.viewport.affine();

        if data.preview_only {
            for step in &data.step_outlines {
                painter
                    .stroke(
                        &(affine * &**step),
                        &Stroke::new(pal.stroke),
                        pal.role("reference").with_alpha(pal.opacity.disabled),
                    )
                    .draw();
            }
            if let Some(linear) = &data.linear_ghost {
                painter
                    .stroke(
                        &(affine * &**linear),
                        &Stroke::new(pal.stroke).with_dashes(0.0, [4.0, 4.0]),
                        pal.text_muted.with_alpha(pal.opacity.disabled),
                    )
                    .draw();
            }
            painter
                .fill(&(affine * &*data.preview), pal.editor_ink())
                .draw();
            if let Some(compiled) = &data.compiled {
                painter
                    .stroke(
                        &(affine * &**compiled),
                        &Stroke::new(pal.stroke),
                        pal.role("warning"),
                    )
                    .draw();
            }
            return;
        }

        // Semantic master outlines: lower master in cool blue (`pointSmooth`), upper in violet (`component`).
        let lower_color = pal.role("pointSmooth");
        let upper_color = pal.role("component");
        painter
            .stroke(
                &(affine * &*data.endpoints[0]),
                &Stroke::new(pal.stroke),
                lower_color.with_alpha(pal.opacity.disabled),
            )
            .draw();
        painter
            .stroke(
                &(affine * &*data.endpoints[1]),
                &Stroke::new(pal.stroke),
                upper_color.with_alpha(pal.opacity.disabled),
            )
            .draw();

        // Optional onion-skin intermediate HOI outlines (25 / 50 / 75%).
        for step in &data.step_outlines {
            painter
                .stroke(
                    &(affine * &**step),
                    &Stroke::new(pal.stroke),
                    pal.role("reference"),
                )
                .draw();
        }

        // Optional dashed linear baseline outline so the HOI improvement is visible directly on canvas.
        if let Some(linear) = &data.linear_ghost {
            painter
                .stroke(
                    &(affine * &**linear),
                    &Stroke::new(pal.stroke).with_dashes(0.0, [4.0, 4.0]),
                    pal.text_muted.with_alpha(pal.opacity.disabled),
                )
                .draw();
        }

        // Live HOI interpolated outline at the current scrubber location.
        painter
            .fill(
                &(affine * &*data.preview),
                pal.editor_ink().with_alpha(pal.opacity.underlay),
            )
            .draw();
        painter
            .stroke(
                &(affine * &*data.preview),
                &Stroke::new(pal.stroke_emphasis),
                pal.role("pathStroke"),
            )
            .draw();

        if let Some(compiled) = &data.compiled {
            painter
                .stroke(
                    &(affine * &**compiled),
                    &Stroke::new(pal.stroke),
                    pal.role("warning"),
                )
                .draw();
        }

        // Pass 1: quiet untouched linear trajectories (dashed + subtle midpoint pull-knob).
        let linear_stroke = Stroke::new(pal.stroke).with_dashes(0.0, [3.0, 3.0]);
        for (index, connection) in data.connections.iter().enumerate() {
            let selected = data.selected.contains(&index);
            let hovered = self.hoi_hover.is_some_and(|hit| hit.index == index);
            if selected || hovered || connection.is_curved() {
                continue;
            }
            let points = connection.points.map(|point| affine * point);
            let curve = cubic(points);
            painter
                .stroke(curve, &linear_stroke, pal.role("reference"))
                .draw();
            let mid = curve.eval(0.5);
            painter.fill(Circle::new(mid, 2.5), pal.canvas).draw();
            painter
                .stroke(
                    Circle::new(mid, 2.5),
                    &Stroke::new(pal.stroke),
                    pal.text_muted.with_alpha(pal.opacity.disabled),
                )
                .draw();
        }

        // Pass 2: curved, hovered, and selected HOI trajectories on top.
        for (index, connection) in data.connections.iter().enumerate() {
            let selected = data.selected.contains(&index);
            let hovered = self.hoi_hover.is_some_and(|hit| hit.index == index);
            let curved = connection.is_curved();
            if !selected && !hovered && !curved {
                continue;
            }
            let points = connection.points.map(|point| affine * point);
            let curve = cubic(points);
            let rail_color = if selected {
                pal.role("pathSelected")
            } else {
                pal.role("selection")
            };
            let rail_width = if selected || hovered {
                pal.stroke_emphasis
            } else {
                pal.stroke * 1.25
            };
            painter
                .stroke(curve, &Stroke::new(rail_width), rail_color)
                .draw();

            // Color-coded lower (blue) and upper (purple) endpoint markers.
            for (endpoint, color) in [(points[0], lower_color), (points[3], upper_color)] {
                let r = POINT_CURVE_RADIUS * 0.85;
                painter.fill(Circle::new(endpoint, r), pal.canvas).draw();
                painter
                    .stroke(Circle::new(endpoint, r), &Stroke::new(pal.stroke), color)
                    .draw();
            }

            // Live progress bead showing where the node currently sits along its trajectory.
            let s = eased_progress(connection.record.easing, data.progress);
            let bead = curve.eval(s);
            let bead_r = if selected || hovered { 4.0 } else { 3.0 };
            let bead_fill = if selected {
                pal.role("pointSelected")
            } else {
                pal.role("selection")
            };
            painter.fill(Circle::new(bead, bead_r), bead_fill).draw();
            painter
                .stroke(
                    Circle::new(bead, bead_r),
                    &Stroke::new(pal.stroke),
                    pal.canvas,
                )
                .draw();

            // Midpoint pull-knob on hover when not yet selected.
            if hovered && !selected {
                let mid = curve.eval(0.5);
                painter.fill(Circle::new(mid, 4.0), pal.canvas).draw();
                painter
                    .stroke(
                        Circle::new(mid, 4.0),
                        &Stroke::new(pal.stroke_emphasis),
                        pal.role("selection"),
                    )
                    .draw();
            }

            // Independent cubic Bézier handles for selected trajectories.
            if selected {
                for (ctrl_idx, (start, control)) in [(points[0], points[1]), (points[3], points[2])]
                    .into_iter()
                    .enumerate()
                {
                    point_marker::paint_handle(painter, pal, Line::new(start, control));
                    let ctrl_hovered = self
                        .hoi_hover
                        .is_some_and(|hit| hit.index == index && hit.control == Some(ctrl_idx));
                    let r = if ctrl_hovered {
                        POINT_CORNER_RADIUS * 1.25
                    } else {
                        POINT_CORNER_RADIUS
                    };
                    let marker = Circle::new(control, r);
                    painter.fill(marker, pal.canvas).draw();
                    painter
                        .stroke(
                            marker,
                            &Stroke::new(pal.stroke_emphasis),
                            pal.role("pointOffcurve"),
                        )
                        .draw();
                }
            }
        }

        // Marquee drag-selection box.
        if let Some((start, end)) = self.hoi_marquee {
            let rect = Rect::from_points(start, end);
            painter
                .fill(
                    rect,
                    pal.role("selection").with_alpha(pal.opacity.text_selection),
                )
                .draw();
            painter
                .stroke(rect, &Stroke::new(pal.stroke), pal.role("selection"))
                .draw();
        }
    }

    pub(super) fn interpolation_hit(&self, at: Point) -> Option<Hit> {
        let data = self.hoi.as_ref()?;
        if data.preview_only {
            return None;
        }
        let affine = self.session.viewport.affine();
        // Selected controls take precedence over the trajectory underneath them.
        for &index in &data.selected {
            for control in 0..2 {
                if (affine * data.connections[index].points[control + 1]).distance(at)
                    <= HIT_RADIUS_PX
                {
                    return Some(Hit {
                        index,
                        control: Some(control),
                        t: 0.5,
                    });
                }
            }
        }
        // Check midpoint pull-knobs and trajectory curves.
        data.connections
            .iter()
            .enumerate()
            .filter_map(|(index, connection)| {
                let curve = cubic(connection.points.map(|point| affine * point));
                let nearest = curve.nearest(at, 0.1);
                let mid_dist_sq = curve.eval(0.5).distance_squared(at);
                let best_sq = nearest.distance_sq.min(mid_dist_sq);
                let hit_t = if mid_dist_sq <= nearest.distance_sq {
                    0.5
                } else {
                    nearest.t
                };
                (best_sq <= HIT_RADIUS_PX * HIT_RADIUS_PX).then_some((
                    best_sq,
                    Hit {
                        index,
                        control: None,
                        t: hit_t,
                    },
                ))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, hit)| hit)
    }

    fn emit_interpolation(&self, ctx: &mut EventCtx<'_>, event: InterpolationEvent) {
        ctx.submit_action::<EditorEvent>(EditorEvent::Interpolation(event));
        ctx.request_render();
        ctx.set_handled();
    }

    pub(super) fn interpolation_pointer(
        &mut self,
        ctx: &mut EventCtx<'_>,
        event: &PointerEvent,
    ) -> bool {
        if self.hoi.as_ref().is_some_and(|data| data.preview_only) {
            if matches!(
                event,
                PointerEvent::Down(PointerButtonEvent {
                    button: Some(PointerButton::Primary | PointerButton::Secondary),
                    ..
                })
            ) {
                ctx.request_focus();
                ctx.set_handled();
                return true;
            }
            return false;
        }
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                state,
                ..
            }) => {
                ctx.request_focus();
                let at = ctx.local_position(state.position);
                let Some(data) = &self.hoi else {
                    ctx.set_handled();
                    return true;
                };
                let mut selected = data.selected.clone();
                if let Some(hit) = self.interpolation_hit(at) {
                    if state.count >= 2 && hit.control.is_none() {
                        self.hoi_drag = None;
                        self.hoi_marquee = None;
                        self.emit_interpolation(ctx, InterpolationEvent::ResetIndex(hit.index));
                        return true;
                    }
                    if state.modifiers.shift()
                        && selected.contains(&hit.index)
                        && hit.control.is_none()
                    {
                        selected.remove(&hit.index);
                        self.emit_interpolation(
                            ctx,
                            InterpolationEvent::Select(selected.into_iter().collect()),
                        );
                        return true;
                    }
                    if !selected.contains(&hit.index) {
                        if !state.modifiers.shift() {
                            selected.clear();
                        }
                        selected.insert(hit.index);
                    }
                    let controls = selected
                        .iter()
                        .map(|&index| (index, data.connections[index].record.controls))
                        .collect();
                    self.hoi_drag = Some(InterpolationDrag {
                        start: self.session.viewport.affine().inverse() * at,
                        hit,
                        controls,
                    });
                    self.hoi_control = hit.control;
                    self.hoi_marquee = None;
                    ctx.capture_pointer();
                    self.emit_interpolation(
                        ctx,
                        InterpolationEvent::Begin(selected.into_iter().collect()),
                    );
                } else {
                    self.hoi_control = None;
                    self.hoi_marquee = Some((at, at));
                    ctx.capture_pointer();
                    ctx.request_render();
                    ctx.set_handled();
                }
                true
            }
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Secondary),
                ..
            }) => {
                ctx.set_handled();
                true
            }
            PointerEvent::Move(PointerUpdate { current, .. }) => {
                let screen_at = ctx.local_position(current.position);
                if let Some(drag) = &self.hoi_drag {
                    let at = self.session.viewport.affine().inverse() * screen_at;
                    let mut delta = at - drag.start;
                    if current.modifiers.shift() {
                        if delta.x.abs() > delta.y.abs() {
                            delta.y = 0.0;
                        } else {
                            delta.x = 0.0;
                        }
                    }
                    // Translating both controls moves the picked path point by 3t(1-t) times that delta.
                    if drag.hit.control.is_none() {
                        let t = if !(0.05..=0.95).contains(&drag.hit.t) {
                            0.5
                        } else {
                            drag.hit.t.clamp(0.15, 0.85)
                        };
                        delta /= 3.0 * t * (1.0 - t);
                    }
                    let updates = drag
                        .controls
                        .iter()
                        .map(|&(index, mut controls)| {
                            for (i, control) in controls.iter_mut().enumerate() {
                                if drag.hit.control.is_none_or(|picked| picked == i) {
                                    control[0] += delta.x;
                                    control[1] += delta.y;
                                }
                            }
                            (index, controls)
                        })
                        .collect();
                    self.emit_interpolation(ctx, InterpolationEvent::Controls(updates));
                    true
                } else if let Some((_, end)) = &mut self.hoi_marquee {
                    *end = screen_at;
                    ctx.request_render();
                    ctx.set_handled();
                    true
                } else {
                    let hit = self.interpolation_hit(screen_at);
                    if hit != self.hoi_hover {
                        self.hoi_hover = hit;
                        ctx.request_render();
                        ctx.request_cursor_icon_change();
                    }
                    false
                }
            }
            PointerEvent::Up(PointerButtonEvent { state, .. }) if self.hoi_marquee.is_some() => {
                if let Some((start, end)) = self.hoi_marquee.take() {
                    let rect = Rect::from_points(start, end);
                    if rect.width() < 4.0 && rect.height() < 4.0 {
                        if !state.modifiers.shift() {
                            self.emit_interpolation(ctx, InterpolationEvent::Select(Vec::new()));
                        } else {
                            ctx.request_render();
                            ctx.set_handled();
                        }
                    } else if let Some(data) = &self.hoi {
                        let affine = self.session.viewport.affine();
                        let mut selected = if state.modifiers.shift() {
                            data.selected.clone()
                        } else {
                            std::collections::BTreeSet::new()
                        };
                        for (index, connection) in data.connections.iter().enumerate() {
                            let curve = cubic(connection.points.map(|point| affine * point));
                            let inside = [0.0, 0.25, 0.5, 0.75, 1.0]
                                .into_iter()
                                .any(|t| rect.contains(curve.eval(t)))
                                || rect.intersect(curve.bounding_box()).area() > 0.0
                                    && [0.1, 0.3, 0.5, 0.7, 0.9]
                                        .into_iter()
                                        .any(|t| rect.contains(curve.eval(t)));
                            if inside {
                                selected.insert(index);
                            }
                        }
                        self.emit_interpolation(
                            ctx,
                            InterpolationEvent::Select(selected.into_iter().collect()),
                        );
                    }
                }
                true
            }
            PointerEvent::Up(_) | PointerEvent::Cancel(_) if self.hoi_drag.is_some() => {
                self.hoi_drag = None;
                self.emit_interpolation(
                    ctx,
                    if matches!(event, PointerEvent::Cancel(_)) {
                        InterpolationEvent::Cancel
                    } else {
                        InterpolationEvent::Finish
                    },
                );
                true
            }
            PointerEvent::Cancel(_) if self.hoi_marquee.is_some() => {
                self.hoi_marquee = None;
                ctx.request_render();
                ctx.set_handled();
                true
            }
            PointerEvent::Leave(_) => {
                if self.hoi_hover.take().is_some() {
                    ctx.request_render();
                }
                false
            }
            _ => false,
        }
    }

    pub(super) fn interpolation_key(&mut self, ctx: &mut EventCtx<'_>, event: &TextEvent) -> bool {
        let TextEvent::Keyboard(key) = event else {
            return false;
        };
        if key.state != KeyState::Down {
            return false;
        }
        let command = key.modifiers.meta() || key.modifiers.ctrl();
        if command {
            match &key.key {
                Key::Character(letter) if letter.eq_ignore_ascii_case("a") => {
                    self.emit_interpolation(ctx, InterpolationEvent::SelectAll);
                    return true;
                }
                Key::Character(letter)
                    if letter.eq_ignore_ascii_case("z") || letter.eq_ignore_ascii_case("y") =>
                {
                    if self.hoi_drag.take().is_some() {
                        self.emit_interpolation(ctx, InterpolationEvent::Cancel);
                    } else {
                        ctx.submit_action::<EditorEvent>(
                            if key.modifiers.shift() || letter.eq_ignore_ascii_case("y") {
                                EditorEvent::Redo
                            } else {
                                EditorEvent::Undo
                            },
                        );
                        ctx.set_handled();
                    }
                    return true;
                }
                _ => return false,
            }
        }
        if self.hoi.as_ref().is_some_and(|data| data.preview_only) {
            return false;
        }
        let amount = if key.modifiers.shift() { 10.0 } else { 1.0 };
        let delta = match key.key {
            Key::Named(NamedKey::ArrowLeft) => Some(kurbo::Vec2::new(-amount, 0.0)),
            Key::Named(NamedKey::ArrowRight) => Some(kurbo::Vec2::new(amount, 0.0)),
            Key::Named(NamedKey::ArrowUp) => Some(kurbo::Vec2::new(0.0, amount)),
            Key::Named(NamedKey::ArrowDown) => Some(kurbo::Vec2::new(0.0, -amount)),
            Key::Named(NamedKey::Escape) => {
                self.hoi_drag = None;
                self.hoi_marquee = None;
                self.emit_interpolation(ctx, InterpolationEvent::Cancel);
                return true;
            }
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                self.hoi_drag = None;
                self.emit_interpolation(ctx, InterpolationEvent::Reset);
                return true;
            }
            _ => None,
        };
        if let Some(delta) = delta {
            self.emit_interpolation(
                ctx,
                InterpolationEvent::Nudge {
                    delta,
                    control: self.hoi_control,
                },
            );
            return true;
        }
        false
    }
}
