// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A spatial 1D/2D designspace map inspired by Superpolator and Skateboard.
//!
//! Masters sit at their proportional axis coordinates, connected by faint
//! axis-aligned lattice lines. Clicking a master switches to it; dragging
//! anywhere scrubs the live preview location across X and Y simultaneously,
//! snapping magnetically to master and instance nodes.

use std::sync::Arc;

use masonry::accesskit::{Node, Role};
use masonry::core::{
    AccessCtx, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, PaintCtx, PointerButton,
    PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx, Widget,
};
use masonry::kurbo::{Axis, BezPath, Circle, Line, Point, Rect, RoundedRect, Size, Stroke};
use masonry::layout::{LenReq, Length};
use masonry::peniko::{Extend, Gradient};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Color, Pod, ViewCtx};

use crate::application::design::Alpha;
use crate::application::design::theme::Palette;
use crate::application::widgets::primitives::text_label::{self, Anchor};

/// Width bounds for the map card inside the dock.
const MIN_WIDTH: f64 = 80.0;
const MAX_WIDTH: f64 = 220.0;
/// Height of the 2D plot area above the readout strip.
const PLOT_HEIGHT_2D: f64 = 126.0;
/// Height of the 1D track area above the readout strip.
const PLOT_HEIGHT_1D: f64 = 38.0;
/// Height of the bottom hover/location readout strip.
const READOUT_HEIGHT: f64 = 24.0;
/// Inset from the plot edges to the [0, 1] coordinate square.
const PAD_LEFT: f64 = 16.0;
const PAD_RIGHT: f64 = 16.0;
const PAD_TOP: f64 = 18.0;
const PAD_BOTTOM: f64 = 18.0;
/// Pointer hit/snap radii in logical pixels.
const MASTER_HIT_RADIUS: f64 = 10.0;
const MASTER_SNAP_RADIUS: f64 = 9.0;
const INSTANCE_HIT_RADIUS: f64 = 8.0;
const DRAG_THRESHOLD: f64 = 3.0;
/// Normalized tolerance for considering two masters aligned on the same grid line.
const LATTICE_EPS: f64 = 0.015;

/// One axis shown on the designspace map.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MapAxis {
    pub(crate) index: usize,
    pub(crate) tag: String,
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) current: f64,
}

impl MapAxis {
    fn normalize(&self, value: f64) -> f64 {
        let span = self.max - self.min;
        if span.abs() <= f64::EPSILON {
            0.5
        } else {
            ((value - self.min) / span).clamp(0.0, 1.0)
        }
    }

    fn denormalize(&self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        self.min + t * (self.max - self.min)
    }
}

/// One master node plotted on the designspace map.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MapMaster {
    pub(crate) index: usize,
    pub(crate) name: String,
    /// Normalized [0, 1] coordinates on the active X and Y axes.
    pub(crate) nx: f64,
    pub(crate) ny: f64,
    /// User-space coordinates on the active X and Y axes for the readout.
    pub(crate) x_val: f64,
    pub(crate) y_val: Option<f64>,
    /// True when all other axes (on 3+ axis fonts) match the current preview location.
    pub(crate) on_slice: bool,
    pub(crate) active: bool,
}

/// One named designspace instance plotted as a small diamond.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MapInstance {
    pub(crate) name: String,
    pub(crate) nx: f64,
    pub(crate) ny: f64,
    pub(crate) x_val: f64,
    pub(crate) y_val: Option<f64>,
    pub(crate) values: Vec<f64>,
    pub(crate) on_slice: bool,
}

/// Static snapshot of the designspace passed into the map widget each rebuild.
#[derive(Clone, PartialEq)]
pub(crate) struct DesignspaceMapModel {
    pub(crate) x_axis: MapAxis,
    pub(crate) y_axis: Option<MapAxis>,
    pub(crate) masters: Vec<MapMaster>,
    pub(crate) instances: Vec<MapInstance>,
    pub(crate) at_active_master: bool,
}

/// Events emitted by the designspace map back to `Workspace`.
#[derive(Debug, PartialEq)]
pub(crate) enum DesignspaceMapEvent {
    SelectMaster(usize),
    SelectInstance(Vec<f64>),
    SetLocation { x: f64, y: Option<f64> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoverTarget {
    Master(usize),
    Instance(usize),
}

pub(crate) struct DesignspaceMapWidget {
    model: DesignspaceMapModel,
    pal: Palette,
    hovered: Option<HoverTarget>,
    dragging: bool,
    press_pos: Option<Point>,
    pressed_master: Option<usize>,
    pressed_instance: Option<usize>,
    moved_past_threshold: bool,
}

impl DesignspaceMapWidget {
    fn total_height(&self) -> f64 {
        let plot = if self.model.y_axis.is_some() {
            PLOT_HEIGHT_2D
        } else {
            PLOT_HEIGHT_1D
        };
        plot + READOUT_HEIGHT
    }

    fn plot_rect(&self, size: Size) -> Rect {
        let plot_h = (size.height - READOUT_HEIGHT).max(20.0);
        if self.model.y_axis.is_some() {
            Rect::new(
                PAD_LEFT,
                PAD_TOP,
                (size.width - PAD_RIGHT).max(PAD_LEFT + 1.0),
                (plot_h - PAD_BOTTOM).max(PAD_TOP + 1.0),
            )
        } else {
            let cy = plot_h * 0.5;
            Rect::new(
                PAD_LEFT,
                cy,
                (size.width - PAD_RIGHT).max(PAD_LEFT + 1.0),
                cy,
            )
        }
    }

    /// Map normalized `(nx, ny)` in `[0, 1]` to widget-local screen coordinates.
    /// Y increases upward (bottom = min, top = max), matching standard charts and Superpolator.
    fn to_screen(&self, plot: Rect, nx: f64, ny: f64) -> Point {
        let x = plot.x0 + nx.clamp(0.0, 1.0) * plot.width();
        let y = if self.model.y_axis.is_some() {
            plot.y1 - ny.clamp(0.0, 1.0) * plot.height()
        } else {
            plot.y0
        };
        Point::new(x, y)
    }

    /// Map widget-local screen coordinates to normalized `(nx, ny)` in `[0, 1]`.
    fn from_screen(&self, plot: Rect, pos: Point) -> (f64, f64) {
        let nx = if plot.width() > f64::EPSILON {
            ((pos.x - plot.x0) / plot.width()).clamp(0.0, 1.0)
        } else {
            0.5
        };
        let ny = if self.model.y_axis.is_some() && plot.height() > f64::EPSILON {
            ((plot.y1 - pos.y) / plot.height()).clamp(0.0, 1.0)
        } else {
            0.5
        };
        (nx, ny)
    }

    fn hit_test(&self, plot: Rect, pos: Point) -> Option<HoverTarget> {
        let mut best_master: Option<(usize, f64)> = None;
        for (i, master) in self.model.masters.iter().enumerate() {
            let p = self.to_screen(plot, master.nx, master.ny);
            let dist = p.distance(pos);
            if dist <= MASTER_HIT_RADIUS {
                // Prefer on-slice masters over off-slice masters at the same spot.
                let score = if master.on_slice { dist } else { dist + 2.0 };
                if best_master.is_none_or(|(_, best)| score < best) {
                    best_master = Some((i, score));
                }
            }
        }
        if let Some((i, _)) = best_master {
            return Some(HoverTarget::Master(i));
        }

        let mut best_instance: Option<(usize, f64)> = None;
        for (i, inst) in self.model.instances.iter().enumerate() {
            if !inst.on_slice {
                continue;
            }
            let p = self.to_screen(plot, inst.nx, inst.ny);
            let dist = p.distance(pos);
            if dist <= INSTANCE_HIT_RADIUS && best_instance.is_none_or(|(_, best)| dist < best) {
                best_instance = Some((i, dist));
            }
        }
        best_instance.map(|(i, _)| HoverTarget::Instance(i))
    }

    fn snap_location(&self, plot: Rect, pos: Point) -> (f64, Option<f64>) {
        // Magnetic snap to on-slice masters first.
        let mut best_master: Option<(&MapMaster, f64)> = None;
        for master in &self.model.masters {
            if !master.on_slice {
                continue;
            }
            let p = self.to_screen(plot, master.nx, master.ny);
            let dist = p.distance(pos);
            if dist <= MASTER_SNAP_RADIUS && best_master.is_none_or(|(_, best)| dist < best) {
                best_master = Some((master, dist));
            }
        }
        if let Some((master, _)) = best_master {
            return (master.x_val, master.y_val);
        }

        // Otherwise snap gently to any master's X or Y grid line within 5px.
        let (mut nx, mut ny) = self.from_screen(plot, pos);
        if plot.width() > f64::EPSILON {
            let tol_x = 4.0 / plot.width();
            if let Some(snapped) = self
                .model
                .masters
                .iter()
                .map(|m| m.nx)
                .min_by(|a, b| (a - nx).abs().total_cmp(&(b - nx).abs()))
                .filter(|&target| (target - nx).abs() <= tol_x)
            {
                nx = snapped;
            }
        }
        if self.model.y_axis.is_some() && plot.height() > f64::EPSILON {
            let tol_y = 4.0 / plot.height();
            if let Some(snapped) = self
                .model
                .masters
                .iter()
                .map(|m| m.ny)
                .min_by(|a, b| (a - ny).abs().total_cmp(&(b - ny).abs()))
                .filter(|&target| (target - ny).abs() <= tol_y)
            {
                ny = snapped;
            }
        }

        let x = self.model.x_axis.denormalize(nx);
        let y = self.model.y_axis.as_ref().map(|axis| axis.denormalize(ny));
        (x, y)
    }

    fn readout_text(&self) -> String {
        if let Some(hover) = self.hovered {
            match hover {
                HoverTarget::Master(i) => {
                    if let Some(m) = self.model.masters.get(i) {
                        return match m.y_val {
                            Some(yv) => format!("{} · {:.0}, {:.0}", m.name, m.x_val, yv),
                            None => format!("{} · {:.0}", m.name, m.x_val),
                        };
                    }
                }
                HoverTarget::Instance(i) => {
                    if let Some(inst) = self.model.instances.get(i) {
                        return match inst.y_val {
                            Some(yv) => format!("{} · {:.0}, {:.0}", inst.name, inst.x_val, yv),
                            None => format!("{} · {:.0}", inst.name, inst.x_val),
                        };
                    }
                }
            }
        }
        if self.model.at_active_master
            && let Some(active) = self.model.masters.iter().find(|m| m.active)
        {
            return match active.y_val {
                Some(yv) => format!("{} · {:.0}, {:.0}", active.name, active.x_val, yv),
                None => format!("{} · {:.0}", active.name, active.x_val),
            };
        }
        match &self.model.y_axis {
            Some(y_axis) => format!(
                "{} {:.0}, {} {:.0}",
                self.model.x_axis.tag, self.model.x_axis.current, y_axis.tag, y_axis.current
            ),
            None => format!("{} {:.0}", self.model.x_axis.tag, self.model.x_axis.current),
        }
    }
}

impl Widget for DesignspaceMapWidget {
    type Action = DesignspaceMapEvent;

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        _cross: Option<Length>,
    ) -> Length {
        match axis {
            Axis::Horizontal => match len_req {
                LenReq::MinContent => Length::px(MIN_WIDTH),
                LenReq::MaxContent => Length::px(MAX_WIDTH),
                LenReq::FitContent(space) => space,
            },
            Axis::Vertical => Length::px(self.total_height()),
        }
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, _size: Size) {}

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        let size = ctx.content_box().size();
        let plot = self.plot_rect(size);
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                state,
                ..
            }) => {
                let pos = ctx.local_position(state.position);
                if pos.y > size.height - READOUT_HEIGHT {
                    return;
                }
                ctx.capture_pointer();
                self.dragging = true;
                self.press_pos = Some(pos);
                self.moved_past_threshold = false;
                let hit = self.hit_test(plot, pos);
                self.hovered = hit;
                match hit {
                    Some(HoverTarget::Master(i)) => {
                        self.pressed_master = Some(i);
                        self.pressed_instance = None;
                    }
                    Some(HoverTarget::Instance(i)) => {
                        self.pressed_master = None;
                        self.pressed_instance = Some(i);
                    }
                    None => {
                        self.pressed_master = None;
                        self.pressed_instance = None;
                        self.moved_past_threshold = true;
                        let (x, y) = self.snap_location(plot, pos);
                        ctx.submit_action::<DesignspaceMapEvent>(
                            DesignspaceMapEvent::SetLocation { x, y },
                        );
                    }
                }
                ctx.request_render();
                ctx.set_handled();
            }
            PointerEvent::Move(update) => {
                let pos = ctx.local_position(update.current.position);
                if self.dragging {
                    if !self.moved_past_threshold
                        && self
                            .press_pos
                            .is_some_and(|start| start.distance(pos) >= DRAG_THRESHOLD)
                    {
                        self.moved_past_threshold = true;
                    }
                    if self.moved_past_threshold {
                        self.hovered = self.hit_test(plot, pos);
                        let (x, y) = self.snap_location(plot, pos);
                        ctx.submit_action::<DesignspaceMapEvent>(
                            DesignspaceMapEvent::SetLocation { x, y },
                        );
                        ctx.request_render();
                    }
                    ctx.set_handled();
                } else {
                    let hit = if pos.y <= size.height - READOUT_HEIGHT {
                        self.hit_test(plot, pos)
                    } else {
                        None
                    };
                    if hit != self.hovered {
                        self.hovered = hit;
                        ctx.request_render();
                    }
                }
            }
            PointerEvent::Up(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                ..
            }) => {
                if self.dragging {
                    if !self.moved_past_threshold {
                        if let Some(i) = self.pressed_master
                            && let Some(master) = self.model.masters.get(i)
                        {
                            ctx.submit_action::<DesignspaceMapEvent>(
                                DesignspaceMapEvent::SelectMaster(master.index),
                            );
                        } else if let Some(i) = self.pressed_instance
                            && let Some(inst) = self.model.instances.get(i)
                        {
                            ctx.submit_action::<DesignspaceMapEvent>(
                                DesignspaceMapEvent::SelectInstance(inst.values.clone()),
                            );
                        }
                    }
                    self.dragging = false;
                    self.press_pos = None;
                    self.pressed_master = None;
                    self.pressed_instance = None;
                    self.moved_past_threshold = false;
                    ctx.request_render();
                    ctx.set_handled();
                }
            }
            PointerEvent::Leave(_) | PointerEvent::Cancel(_) => {
                let changed = self.hovered.take().is_some() || self.dragging;
                self.dragging = false;
                self.press_pos = None;
                self.pressed_master = None;
                self.pressed_instance = None;
                self.moved_past_threshold = false;
                if changed {
                    ctx.request_render();
                }
            }
            _ => {}
        }
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut masonry::imaging::Painter<'_>,
    ) {
        let size = ctx.content_box().size();
        let rect = size.to_rect();
        let pal = &self.pal;
        let radius = pal.control_radius;
        let card = RoundedRect::from_rect(rect.inset(-0.5), radius);

        let plot_bottom = (size.height - READOUT_HEIGHT).max(20.0);
        let plot = self.plot_rect(size);
        let has_y = self.model.y_axis.is_some();

        // Recessed card with subtle border matching text fields and previews.
        painter.fill(card, pal.field()).draw();

        // Superpolator / Skateboard-inspired ambient gradient field inside the plot area:
        // a quiet cool-to-warm dimensional wash plus a soft radial spotlight that tracks
        // the live preview location across the space.
        let plot_card = RoundedRect::new(
            0.5,
            0.5,
            (size.width - 0.5).max(1.0),
            plot_bottom,
            (radius, radius, 0.0, 0.0),
        );
        let highlight = pal.role("pointSelected");
        let cool_tint = pal
            .mark("blue")
            .map_or(pal.focus_ring, |c| pal.mark_accent(c));
        let warm_tint = pal
            .mark("purple")
            .map_or(highlight, |c| pal.mark_accent(c));
        let field_wash = Gradient::new_linear((0.0, 0.0), (size.width, plot_bottom))
            .with_extend(Extend::Pad)
            .with_stops([
                (0.0, cool_tint.with_alpha(Alpha::Underlay.value())),
                (0.55, Color::TRANSPARENT),
                (1.0, warm_tint.with_alpha(Alpha::Underlay.value())),
            ]);
        painter.fill(plot_card, &field_wash).draw();

        let cur_nx = self.model.x_axis.normalize(self.model.x_axis.current);
        let cur_ny = self
            .model
            .y_axis
            .as_ref()
            .map_or(0.5, |axis| axis.normalize(axis.current));
        let probe = self.to_screen(plot, cur_nx, cur_ny);

        let glow_radius = (size.width * 0.42).max(52.0) as f32;
        let peak_alpha = if self.dragging {
            Alpha::TextSelection.value()
        } else {
            Alpha::ScrollThumb.value()
        };
        let probe_glow = Gradient::new_radial(probe, glow_radius)
            .with_extend(Extend::Pad)
            .with_stops([
                (0.0, highlight.with_alpha(peak_alpha)),
                (0.5, highlight.with_alpha(Alpha::Underlay.value())),
                (1.0, Color::TRANSPARENT),
            ]);
        painter.fill(plot_card, &probe_glow).draw();

        // Subtle coordinate grid ticks across the plot area.
        if has_y {
            let grid_color = pal.text_muted.with_alpha(Alpha::Underlay.value());
            let grid_stroke = Stroke::new(pal.stroke);
            for step in 1..4 {
                let t = step as f64 / 4.0;
                let gx = plot.x0 + t * plot.width();
                let gy = plot.y0 + t * plot.height();
                painter
                    .stroke(
                        Line::new((gx, plot.y0), (gx, plot.y1)),
                        &grid_stroke,
                        grid_color,
                    )
                    .draw();
                painter
                    .stroke(
                        Line::new((plot.x0, gy), (plot.x1, gy)),
                        &grid_stroke,
                        grid_color,
                    )
                    .draw();
            }
        }

        // Card border and separator between plot and bottom readout strip.
        painter
            .stroke(card, &Stroke::new(pal.stroke), pal.field_outline)
            .draw();
        painter
            .stroke(
                Line::new((0.5, plot_bottom), (size.width - 0.5, plot_bottom)),
                &Stroke::new(pal.stroke),
                pal.divider,
            )
            .draw();

        // Subtle axis tags inside the plot corners.
        let tag_size = (pal.typography.caption_size - 1.5).max(9.0);
        let tag_color = pal.text_muted.with_alpha(Alpha::HeaderInk.value());
        text_label::draw(
            painter,
            Point::new(size.width - 6.0, plot_bottom - 8.0),
            &self.model.x_axis.tag,
            tag_size,
            tag_color,
            Anchor::End,
        );
        if let Some(y_axis) = &self.model.y_axis {
            text_label::draw(
                painter,
                Point::new(6.0, 9.0),
                &y_axis.tag,
                tag_size,
                tag_color,
                Anchor::Start,
            );
        }

        // Draw 1D track or 2D topological lattice connecting aligned masters.
        let lattice_color = pal.text_muted.with_alpha(Alpha::Disabled.value());
        let lattice_stroke = Stroke::new(pal.stroke);
        if !has_y {
            painter
                .stroke(
                    Line::new((plot.x0, plot.y0), (plot.x1, plot.y0)),
                    &lattice_stroke,
                    lattice_color,
                )
                .draw();
        } else {
            draw_lattice(
                painter,
                &self.model.masters,
                |nx, ny| self.to_screen(plot, nx, ny),
                lattice_color,
                &lattice_stroke,
            );
        }

        // Current preview location crosshairs when between masters or dragging.
        if !self.model.at_active_master || self.dragging {
            let guide_stroke = Stroke::new(pal.stroke);
            let v_grad = Gradient::new_linear((probe.x, 2.0), (probe.x, plot_bottom - 2.0))
                .with_extend(Extend::Pad)
                .with_stops([
                    (0.0, Color::TRANSPARENT),
                    (
                        ((probe.y - 2.0) / (plot_bottom - 4.0).max(1.0)).clamp(0.05, 0.95) as f32,
                        highlight.with_alpha(Alpha::Disabled.value()),
                    ),
                    (1.0, Color::TRANSPARENT),
                ]);
            painter
                .stroke(
                    Line::new((probe.x, 2.0), (probe.x, plot_bottom - 2.0)),
                    &guide_stroke,
                    &v_grad,
                )
                .draw();
            if has_y {
                let h_grad = Gradient::new_linear((2.0, probe.y), (size.width - 2.0, probe.y))
                    .with_extend(Extend::Pad)
                    .with_stops([
                        (0.0, Color::TRANSPARENT),
                        (
                            ((probe.x - 2.0) / (size.width - 4.0).max(1.0)).clamp(0.05, 0.95) as f32,
                            highlight.with_alpha(Alpha::Disabled.value()),
                        ),
                        (1.0, Color::TRANSPARENT),
                    ]);
                painter
                    .stroke(
                        Line::new((2.0, probe.y), (size.width - 2.0, probe.y)),
                        &guide_stroke,
                        &h_grad,
                    )
                    .draw();
            }
        }

        // Named designspace instances as small diamonds.
        for (i, inst) in self.model.instances.iter().enumerate() {
            let p = self.to_screen(plot, inst.nx, inst.ny);
            let hovered = self.hovered == Some(HoverTarget::Instance(i));
            let r = if hovered { 4.0 } else { 3.0 };
            let mut diamond = BezPath::new();
            diamond.move_to((p.x, p.y - r));
            diamond.line_to((p.x + r, p.y));
            diamond.line_to((p.x, p.y + r));
            diamond.line_to((p.x - r, p.y));
            diamond.close_path();
            let alpha = if inst.on_slice {
                Alpha::HeaderInk.value()
            } else {
                Alpha::ScrollThumb.value()
            };
            let stroke_color = if hovered {
                pal.text
            } else {
                pal.text_muted.with_alpha(alpha)
            };
            painter.fill(&diamond, pal.field()).draw();
            painter
                .stroke(&diamond, &Stroke::new(pal.stroke), stroke_color)
                .draw();
        }

        // Master nodes: off-slice first, then on-slice, then active master on top.
        for pass in 0..3 {
            for (i, master) in self.model.masters.iter().enumerate() {
                let is_pass = match pass {
                    0 => !master.on_slice && !master.active,
                    1 => master.on_slice && !master.active,
                    _ => master.active,
                };
                if !is_pass {
                    continue;
                }
                let p = self.to_screen(plot, master.nx, master.ny);
                let hovered = self.hovered == Some(HoverTarget::Master(i));
                if hovered {
                    let halo = Gradient::new_radial(p, 13.0)
                        .with_extend(Extend::Pad)
                        .with_stops([
                            (0.0, pal.text.with_alpha(Alpha::TextSelection.value())),
                            (1.0, Color::TRANSPARENT),
                        ]);
                    painter.fill(Circle::new(p, 13.0), &halo).draw();
                }
                if master.active {
                    // Active master: crisp outer ring + warm accent inner ring (Superpolator/sketch style).
                    let outer_r = if hovered { 7.5 } else { 6.5 };
                    painter.fill(Circle::new(p, outer_r), pal.field()).draw();
                    painter
                        .stroke(
                            Circle::new(p, outer_r),
                            &Stroke::new(pal.stroke_emphasis),
                            pal.text,
                        )
                        .draw();
                    painter
                        .stroke(
                            Circle::new(p, 3.6),
                            &Stroke::new(pal.stroke_emphasis),
                            highlight,
                        )
                        .draw();
                } else if master.on_slice {
                    let r = if hovered { 5.5 } else { 4.5 };
                    let ring = if hovered { pal.text } else { pal.text_muted };
                    painter.fill(Circle::new(p, r), pal.field()).draw();
                    painter
                        .stroke(Circle::new(p, r), &Stroke::new(pal.stroke_emphasis), ring)
                        .draw();
                } else {
                    let r = if hovered { 4.5 } else { 3.5 };
                    let ring = if hovered {
                        pal.text.with_alpha(Alpha::HeaderInk.value())
                    } else {
                        pal.text_muted.with_alpha(Alpha::Disabled.value())
                    };
                    painter.fill(Circle::new(p, r), pal.field()).draw();
                    painter
                        .stroke(Circle::new(p, r), &Stroke::new(pal.stroke), ring)
                        .draw();
                }
            }
        }

        // Live preview probe dot when scrubbed away from the active master.
        if !self.model.at_active_master {
            painter.fill(Circle::new(probe, 4.0), highlight).draw();
            painter
                .stroke(
                    Circle::new(probe, 4.0),
                    &Stroke::new(pal.stroke),
                    pal.field(),
                )
                .draw();
        }

        // Bottom readout bar.
        let readout = self.readout_text();
        let readout_color = if self.hovered.is_some() || self.dragging {
            pal.text
        } else {
            pal.text_muted
        };
        text_label::draw(
            painter,
            Point::new(8.0, plot_bottom + READOUT_HEIGHT * 0.5),
            &readout,
            pal.typography.caption_size,
            readout_color,
            Anchor::Start,
        );
    }

    fn accessibility_role(&self) -> Role {
        Role::Group
    }

    fn accessibility(&mut self, _ctx: &mut AccessCtx<'_>, _props: &PropertiesRef<'_>, node: &mut Node) {
        node.set_label("Designspace map");
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

/// Connect adjacent masters that share a horizontal or vertical coordinate line.
fn draw_lattice(
    painter: &mut masonry::imaging::Painter<'_>,
    masters: &[MapMaster],
    to_screen: impl Fn(f64, f64) -> Point,
    color: Color,
    stroke: &Stroke,
) {
    // Group into horizontal rows (shared ny) and connect consecutive X neighbors.
    let mut rows: Vec<Vec<(f64, f64)>> = Vec::new();
    for m in masters {
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.first().is_some_and(|(_, y)| (y - m.ny).abs() <= LATTICE_EPS))
        {
            row.push((m.nx, m.ny));
        } else {
            rows.push(vec![(m.nx, m.ny)]);
        }
    }
    for mut row in rows {
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        for pair in row.windows(2) {
            let a = to_screen(pair[0].0, pair[0].1);
            let b = to_screen(pair[1].0, pair[1].1);
            painter.stroke(Line::new(a, b), stroke, color).draw();
        }
    }

    // Group into vertical columns (shared nx) and connect consecutive Y neighbors.
    let mut cols: Vec<Vec<(f64, f64)>> = Vec::new();
    for m in masters {
        if let Some(col) = cols
            .iter_mut()
            .find(|c| c.first().is_some_and(|(x, _)| (x - m.nx).abs() <= LATTICE_EPS))
        {
            col.push((m.nx, m.ny));
        } else {
            cols.push(vec![(m.nx, m.ny)]);
        }
    }
    for mut col in cols {
        col.sort_by(|a, b| a.1.total_cmp(&b.1));
        for pair in col.windows(2) {
            let a = to_screen(pair[0].0, pair[0].1);
            let b = to_screen(pair[1].0, pair[1].1);
            painter.stroke(Line::new(a, b), stroke, color).draw();
        }
    }
}

/// Callback type for designspace map interactions.
pub(crate) type DesignspaceMapHandler<State> =
    Arc<dyn Fn(&mut State, DesignspaceMapEvent) + Send + Sync>;

pub(crate) struct DesignspaceMapView<State> {
    model: DesignspaceMapModel,
    pal: Palette,
    on_event: DesignspaceMapHandler<State>,
}

pub(crate) fn designspace_map<State: 'static>(
    pal: Palette,
    model: DesignspaceMapModel,
    on_event: DesignspaceMapHandler<State>,
) -> DesignspaceMapView<State> {
    DesignspaceMapView {
        model,
        pal,
        on_event,
    }
}

impl<State> ViewMarker for DesignspaceMapView<State> {}

impl<State: 'static> View<State, (), ViewCtx> for DesignspaceMapView<State> {
    type Element = Pod<DesignspaceMapWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _app: &mut State) -> (Self::Element, Self::ViewState) {
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(DesignspaceMapWidget {
                model: self.model.clone(),
                pal: self.pal.clone(),
                hovered: None,
                dragging: false,
                press_pos: None,
                pressed_master: None,
                pressed_instance: None,
                moved_past_threshold: false,
            })
        });
        (pod, ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        _state: &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _app: &mut State,
    ) {
        let mut changed = false;
        let height_changed = self.model.y_axis.is_some() != prev.model.y_axis.is_some();
        if self.model != prev.model {
            element.widget.model = self.model.clone();
            changed = true;
        }
        if self.pal.id != prev.pal.id || self.pal.field() != prev.pal.field() {
            element.widget.pal = self.pal.clone();
            changed = true;
        }
        if height_changed {
            element.ctx.request_layout();
        }
        if changed {
            element.ctx.request_render();
        }
    }

    fn teardown(
        &self,
        _state: &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        _element: Mut<'_, Self::Element>,
    ) {
    }

    fn message(
        &self,
        _state: &mut Self::ViewState,
        message: &mut MessageCtx,
        _element: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        match message.take_message::<DesignspaceMapEvent>() {
            Some(event) => {
                (self.on_event)(app, *event);
                MessageResult::Action(())
            }
            None => MessageResult::Stale,
        }
    }
}
