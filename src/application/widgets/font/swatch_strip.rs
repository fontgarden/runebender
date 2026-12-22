// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A left-aligned strip of square swatches, capped at the normal dock width.

use masonry::accesskit::{Node, Role};
use masonry::core::{
    AccessCtx, ChildrenIds, LayoutCtx, MeasureCtx, PaintCtx, PropertiesRef, RegisterCtx, Widget,
    WidgetMut, WidgetPod,
};
use masonry::kurbo::{Axis, Point, Size};
use masonry::layout::{LenReq, Length};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx, WidgetView};

pub(crate) struct SwatchStrip<W: Widget> {
    child: WidgetPod<W>,
    count: usize,
}
impl<W: Widget> SwatchStrip<W> {
    fn child_mut<'a>(this: &'a mut WidgetMut<'_, Self>) -> WidgetMut<'a, W> {
        this.ctx.get_mut(&mut this.widget.child)
    }
}
impl<W: Widget> Widget for SwatchStrip<W> {
    type Action = ();
    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }
    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        request: LenReq,
        cross: Option<Length>,
    ) -> Length {
        if self.count == 0 {
            return match request {
                LenReq::FitContent(space) => space,
                LenReq::MinContent => Length::ZERO,
                LenReq::MaxContent => crate::application::design::ControlSize::Swatch.length(),
            };
        }
        if axis == Axis::Vertical {
            let width = cross.map_or(crate::application::design::DOCK_WIDTH, Length::get);
            Length::px(strip_height(width, self.count))
        } else {
            ctx.redirect_measurement(&mut self.child, axis, cross)
        }
    }
    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        if self.count == 0 {
            ctx.run_layout(&mut self.child, size);
            ctx.place_child(&mut self.child, Point::ORIGIN);
            ctx.derive_baselines(&self.child);
            return;
        }
        let width = size.width.min(crate::application::design::DOCK_WIDTH);
        let diameter = swatch_diameter(width, self.count);
        let gap = crate::application::design::MARK_SWATCH_GAP;
        let pad = crate::application::design::MARK_SWATCH_PAD;
        let row_w = diameter * self.count as f64 + gap * self.count.saturating_sub(1) as f64;
        let origin_x = ((width - row_w) * 0.5).max(0.0).round();
        ctx.run_layout(&mut self.child, Size::new(row_w, diameter));
        ctx.place_child(&mut self.child, Point::new(origin_x, pad));
        ctx.derive_baselines(&self.child);
    }
    fn paint(
        &mut self,
        _: &mut PaintCtx<'_>,
        _: &PropertiesRef<'_>,
        _: &mut masonry::imaging::Painter<'_>,
    ) {
    }
    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }
    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}
    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

/// Exact even integer diameter for every swatch in a strip so circles center cleanly.
pub(crate) fn swatch_diameter(width: f64, count: usize) -> f64 {
    let width = width.min(crate::application::design::DOCK_WIDTH);
    let gap = crate::application::design::MARK_SWATCH_GAP;
    let pad = crate::application::design::MARK_SWATCH_PAD;
    let available = width - 2.0 * pad - gap * count.saturating_sub(1) as f64;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "bounded positive swatch diameter in logical pixels"
    )]
    let raw = (available / count.max(1) as f64).floor().max(16.0) as i64;
    // Snap down to an even integer so the circle center lands on whole logical pixels.
    let even = (raw & !1).max(16);
    even as f64
}

fn strip_height(width: f64, count: usize) -> f64 {
    swatch_diameter(width, count) + 2.0 * crate::application::design::MARK_SWATCH_PAD
}

pub(crate) struct SwatchStripView<V>(V, usize);
pub(crate) fn swatch_strip<V>(input: V, count: usize) -> SwatchStripView<V> {
    SwatchStripView(input, count)
}
/// A swatch drawing whose intrinsic minimum does not force Canvas's 100px fallback.
pub(crate) fn swatch_face<V>(face: V) -> SwatchStripView<V> {
    SwatchStripView(face, 0)
}

impl<V> ViewMarker for SwatchStripView<V> {}
impl<V> View<crate::application::state::workspace::Workspace, (), ViewCtx> for SwatchStripView<V>
where
    V: WidgetView<crate::application::state::workspace::Workspace, Widget: Sized>,
{
    type Element = Pod<SwatchStrip<V::Widget>>;
    type ViewState = V::ViewState;
    fn build(
        &self,
        ctx: &mut ViewCtx,
        state: &mut crate::application::state::workspace::Workspace,
    ) -> (Self::Element, Self::ViewState) {
        let (child, state) = self.0.build(ctx, state);
        (
            ctx.create_pod(SwatchStrip {
                child: child.new_widget.to_pod(),
                count: self.1,
            }),
            state,
        )
    }
    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut crate::application::state::workspace::Workspace,
    ) {
        let mut child = SwatchStrip::child_mut(&mut element);
        self.0
            .rebuild(&prev.0, state, ctx, child.reborrow_mut(), app);
        drop(child);
        if self.1 != prev.1 {
            element.widget.count = self.1;
            element.ctx.request_layout();
        }
    }
    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        self.0
            .teardown(state, ctx, SwatchStrip::child_mut(&mut element));
    }
    fn message(
        &self,
        state: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut crate::application::state::workspace::Workspace,
    ) -> MessageResult<()> {
        self.0
            .message(state, message, SwatchStrip::child_mut(&mut element), app)
    }
}
