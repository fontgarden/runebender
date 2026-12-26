// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Realtime clickable 5-step progression strip for Higher-Order Interpolation previews.

use std::sync::Arc;

use masonry::accesskit::{Node, Role};
use masonry::core::{
    AccessCtx, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, PaintCtx, PointerButton,
    PointerButtonEvent, PointerEvent, PointerUpdate, PropertiesMut, PropertiesRef, RegisterCtx,
    Widget,
};
use masonry::kurbo::{Affine, Axis, BezPath, Line, Point, Rect, Size, Stroke};
use masonry::layout::{LenReq, Length};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Color, Pod, ViewCtx};

use crate::application::design::{FOOTER_HEIGHT, Space};
use crate::application::widgets::font::preview_blur;
use crate::application::widgets::primitives::text_label::{self, Anchor};

/// One step rendered in the realtime HOI progression preview strip.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProgressionStep {
    pub(crate) progress: f64,
    pub(crate) user_value: f64,
    pub(crate) outline: Arc<BezPath>,
}

/// Snapshot of the progression strip's steps and resolved theme colors.
#[derive(Clone, PartialEq)]
pub(crate) struct ProgressionStripModel {
    pub(crate) steps: Vec<ProgressionStep>,
    pub(crate) bounds: Rect,
    pub(crate) progress: f64,
    pub(crate) blur: f64,
    pub(crate) fill: Color,
    pub(crate) background: Color,
    pub(crate) accent: Color,
    pub(crate) muted: Color,
    pub(crate) label_size: f32,
    pub(crate) stroke_emphasis: f64,
}

type ProgressionScrub<State> = Arc<dyn Fn(&mut State, f64) + Send + Sync>;

pub(crate) fn progression_strip<State: 'static>(
    model: ProgressionStripModel,
    on_scrub: impl Fn(&mut State, f64) + Send + Sync + 'static,
) -> ProgressionStripView<State> {
    ProgressionStripView {
        model,
        on_scrub: Arc::new(on_scrub),
    }
}

pub(crate) struct ProgressionStripWidget {
    model: ProgressionStripModel,
    dragging: bool,
}

impl ProgressionStripWidget {
    fn layout_columns(&self, size: Size) -> (f64, f64, f64) {
        let count = self.model.steps.len().max(1) as f64;
        let margin = Space::Lg.px();
        let avail_w = (size.width - margin * 2.0).max(1.0);
        let slot_w = avail_w / count;
        let total_w = slot_w * count;
        let start_x = margin;
        (start_x, slot_w, total_w)
    }

    fn progress_for_x(&self, size: Size, x: f64, snap_step: bool) -> f64 {
        let count = self.model.steps.len();
        if count <= 1 {
            return 0.5;
        }
        let (start_x, slot_w, total_w) = self.layout_columns(size);
        if snap_step {
            let idx = (((x - start_x) / slot_w).floor() as isize)
                .clamp(0, count.saturating_sub(1).cast_signed())
                .cast_unsigned();
            return self.model.steps[idx].progress;
        }
        let first_center = start_x + slot_w * 0.5;
        let last_center = start_x + total_w - slot_w * 0.5;
        let span = (last_center - first_center).max(1.0);
        ((x - first_center) / span).clamp(0.0, 1.0)
    }
}

impl Widget for ProgressionStripWidget {
    type Action = f64;

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        match len_req {
            LenReq::MinContent | LenReq::MaxContent => Length::px(FOOTER_HEIGHT * 2.0),
            LenReq::FitContent(space) => space,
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
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                state,
                ..
            }) => {
                let at = ctx.local_position(state.position);
                if at.y < crate::application::design::SPLITTER_HIT_WIDTH * 0.5 {
                    return;
                }
                self.dragging = true;
                ctx.capture_pointer();
                let next = self.progress_for_x(size, at.x, true);
                ctx.submit_action::<f64>(next);
                ctx.set_handled();
            }
            PointerEvent::Move(PointerUpdate { current, .. }) if self.dragging => {
                let at = ctx.local_position(current.position);
                let next = self.progress_for_x(size, at.x, false);
                ctx.submit_action::<f64>(next);
                ctx.set_handled();
            }
            PointerEvent::Up(_) | PointerEvent::Cancel(_) if self.dragging => {
                self.dragging = false;
                ctx.set_handled();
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
        painter.fill(size.to_rect(), self.model.background).draw();
        if self.model.steps.is_empty() {
            return;
        }
        let margin = Space::Lg.px();
        let label_band = 18.0;
        let label_gap = Space::Xs.px();
        let glyph_top = margin;
        let glyph_h = (size.height - margin * 2.0 - label_band - label_gap).max(20.0);
        let (start_x, slot_w, _) = self.layout_columns(size);
        let bounds = self.model.bounds;
        let slot_gap = Space::Sm.px();
        let by_h = glyph_h / bounds.height().max(1.0);
        let by_w = (slot_w - slot_gap).max(1.0) / bounds.width().max(1.0);
        let scale = by_h.min(by_w);
        let active_idx = self
            .model
            .steps
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.progress - self.model.progress)
                    .abs()
                    .total_cmp(&(b.progress - self.model.progress).abs())
            })
            .map(|(i, _)| i);

        for (index, step) in self.model.steps.iter().enumerate() {
            let cx = start_x + (index as f64 + 0.5) * slot_w;
            let cy = glyph_top + glyph_h * 0.5;
            let transform = Affine::scale_non_uniform(scale, -scale).then_translate(
                (
                    cx - bounds.center().x * scale,
                    cy + bounds.center().y * scale,
                )
                    .into(),
            );
            if self.model.blur > 0.0 {
                let slot_origin_x = start_x + index as f64 * slot_w;
                let local_t = transform.then_translate((-slot_origin_x, 0.0).into());
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "bounded positive progression slot dimensions"
                )]
                let pixels = (
                    slot_w.ceil().clamp(1.0, 1024.0) as u32,
                    glyph_h.ceil().clamp(1.0, 1024.0) as u32,
                );
                if let Some(image) = preview_blur::render(
                    std::slice::from_ref(&*step.outline),
                    local_t,
                    pixels,
                    self.model.blur,
                    self.model.fill,
                ) {
                    painter.draw_image(&image, Affine::translate((slot_origin_x, 0.0)));
                } else {
                    painter
                        .fill(&*step.outline, self.model.fill)
                        .transform(transform)
                        .draw();
                }
            } else {
                painter
                    .fill(&*step.outline, self.model.fill)
                    .transform(transform)
                    .draw();
            }

            let is_active = Some(index) == active_idx;
            let label = format!("{:.0}", step.user_value.round());
            let label_y = size.height - margin - label_band * 0.5;
            text_label::draw(
                painter,
                Point::new(cx, label_y),
                &label,
                self.model.label_size,
                if is_active {
                    self.model.accent
                } else {
                    self.model.muted
                },
                Anchor::Middle,
            );
        }

        // Smooth-gliding active scrub indicator centered beneath the current progress.
        let first_cx = start_x + slot_w * 0.5;
        let last_cx = start_x + (self.model.steps.len().saturating_sub(1) as f64 + 0.5) * slot_w;
        let scrub_x = first_cx + self.model.progress.clamp(0.0, 1.0) * (last_cx - first_cx);
        let bar_w = (slot_w * 0.36).clamp(16.0, 36.0);
        let y = size.height - margin;
        painter
            .stroke(
                Line::new((scrub_x - bar_w * 0.5, y), (scrub_x + bar_w * 0.5, y)),
                &Stroke::new(self.model.stroke_emphasis),
                self.model.accent,
            )
            .draw();
    }

    fn get_cursor(
        &self,
        ctx: &masonry::core::QueryCtx<'_>,
        pos: Point,
    ) -> masonry::core::CursorIcon {
        let local = ctx.to_local(pos);
        if local.y < crate::application::design::SPLITTER_HIT_WIDTH * 0.5 {
            masonry::core::CursorIcon::NsResize
        } else {
            masonry::core::CursorIcon::Default
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::Slider
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_label("Interpolation progression preview");
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

pub(crate) struct ProgressionStripView<State> {
    model: ProgressionStripModel,
    on_scrub: ProgressionScrub<State>,
}

impl<State> ViewMarker for ProgressionStripView<State> {}

impl<State: 'static> View<State, (), ViewCtx> for ProgressionStripView<State> {
    type Element = Pod<ProgressionStripWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _app: &mut State) -> (Self::Element, Self::ViewState) {
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(ProgressionStripWidget {
                model: self.model.clone(),
                dragging: false,
            })
        });
        (pod, ())
    }

    fn rebuild(
        &self,
        _prev: &Self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _app: &mut State,
    ) {
        if element.widget.model != self.model {
            element.widget.model = self.model.clone();
            element.ctx.request_render();
        }
    }

    fn teardown(
        &self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        _element: Mut<'_, Self::Element>,
    ) {
    }

    fn message(
        &self,
        (): &mut Self::ViewState,
        message: &mut MessageCtx,
        _element: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        match message.take_message::<f64>() {
            Some(progress) => {
                (self.on_scrub)(app, *progress);
                MessageResult::Action(())
            }
            None => MessageResult::Stale,
        }
    }
}
