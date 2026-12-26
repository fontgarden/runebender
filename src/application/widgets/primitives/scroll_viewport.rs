// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Scroll without visible scrollbar overlays, retaining Masonry Portal behavior.
//!
//! The pinned Portal has no scrollbar-visibility policy. A zero-size `ScrollBar`
//! still paints an inverted cursor rectangle. Until upstream exposes a hidden
//! policy, move only its overlay widgets beyond Portal's clip after layout.
//! The content, viewport, wheel, focus-pan and accessibility-scroll handlers
//! remain the upstream implementation. This adapter can be deleted when that
//! policy is available; it does not fork Portal or change font/editor state.

use std::marker::PhantomData;

use masonry::widgets;

use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx, WidgetView};

/// A view which puts `child` into a scrollable region.
///
/// This corresponds to the Masonry [`Portal`](masonry::widgets::Portal) widget.
pub(crate) fn portal<Child, State, Action>(child: Child) -> Portal<Child, State, Action>
where
    State: 'static,
    Child: WidgetView<State, Action>,
{
    Portal {
        child,
        constrain_horizontal: false,
        constrain_vertical: false,
        must_fill: false,
        height_fraction: None,
        trailing_rule_clearance: None,
        bottom_rule: None,
        phantom: PhantomData,
    }
}

/// The [`View`] created by [`portal`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub(crate) struct Portal<V, State, Action> {
    child: V,
    constrain_horizontal: bool,
    constrain_vertical: bool,
    must_fill: bool,
    height_fraction: Option<f64>,
    trailing_rule_clearance: Option<f64>,
    bottom_rule: Option<(masonry::peniko::Color, f64)>,
    phantom: PhantomData<fn(State) -> Action>,
}

impl<V, State, Action> Portal<V, State, Action> {
    /// Set horizontal constraining of the child.
    ///
    /// - When it is `false` (the default), the child does not receive any upper
    ///   bound on its width. The child can be as wide as it wants,
    ///   and the viewport gets moved around to see all of it.
    /// - When it is `true`, the [`Portal`]'s width will be passed down as an upper bound
    ///   on the width of the child. There will be no horizontal scrollbar and
    ///   the mouse wheel can't be used to horizontally scroll either.
    pub(crate) fn constrain_horizontal(mut self, constrain_horizontal: bool) -> Self {
        self.constrain_horizontal = constrain_horizontal;
        self
    }

    /// Hide the final one-pixel rule when natural content nearly touches the footer.
    /// Shorter, collapsed content retains its closing rule.
    pub(crate) fn trailing_rule_clearance(mut self, clearance: f64) -> Self {
        self.trailing_rule_clearance = Some(clearance);
        self
    }

    /// When given a height to fit, take only as much as the content needs,
    /// up to this fraction of the available height.
    pub(crate) fn fit_height(mut self, fraction: f64) -> Self {
        self.height_fraction = Some(fraction);
        self
    }

    /// Make content at least as large as its viewport while retaining overflow scrolling.
    pub(crate) fn must_fill(mut self, must_fill: bool) -> Self {
        self.must_fill = must_fill;
        self
    }

    /// Paint a dividing rule along the viewport's bottom edge without wrapping in a `ZStack`.
    pub(crate) fn bottom_rule(mut self, color: masonry::peniko::Color, stroke: f64) -> Self {
        self.bottom_rule = Some((color, stroke));
        self
    }
}

impl<V, State, Action> ViewMarker for Portal<V, State, Action> {}
impl<Child, State, Action> View<State, Action, ViewCtx> for Portal<Child, State, Action>
where
    Child: WidgetView<State, Action>,
    State: 'static,
    Action: 'static,
{
    type Element = Pod<ScrollViewport<Child::Widget>>;
    type ViewState = Child::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        // The Portal `View` doesn't get any messages directly (yet - scroll events?), so doesn't need to
        // use ctx.with_id.
        let (child, child_state) = self.child.build(ctx, app_state);
        let mut viewport = ScrollViewport::new(
            widgets::Portal::new(child.new_widget)
                .constrain_horizontal(self.constrain_horizontal)
                .constrain_vertical(self.constrain_vertical)
                .content_must_fill(self.must_fill),
        );
        viewport.height_fraction = self.height_fraction;
        viewport.trailing_rule_clearance = self.trailing_rule_clearance;
        viewport.bottom_rule = self.bottom_rule;
        let widget_pod = ctx.create_pod(viewport);
        (widget_pod, child_state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) {
        if self.height_fraction != prev.height_fraction {
            element.widget.height_fraction = self.height_fraction;
            element.ctx.request_layout();
        }
        if self.trailing_rule_clearance != prev.trailing_rule_clearance {
            element.widget.trailing_rule_clearance = self.trailing_rule_clearance;
            element.ctx.request_layout();
        }
        if self.bottom_rule != prev.bottom_rule {
            element.widget.bottom_rule = self.bottom_rule;
            element.ctx.request_paint_only();
        }
        let mut element = ScrollViewport::portal_mut(&mut element);
        if self.constrain_horizontal != prev.constrain_horizontal {
            widgets::Portal::set_constrain_horizontal(&mut element, self.constrain_horizontal);
        }
        if self.constrain_vertical != prev.constrain_vertical {
            widgets::Portal::set_constrain_vertical(&mut element, self.constrain_vertical);
        }
        if self.must_fill != prev.must_fill {
            widgets::Portal::set_content_must_fill(&mut element, self.must_fill);
        }

        let child_element = widgets::Portal::child_mut(&mut element);
        self.child
            .rebuild(&prev.child, view_state, ctx, child_element, app_state);
    }

    fn teardown(
        &self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        let mut element = ScrollViewport::portal_mut(&mut element);
        let child_element = widgets::Portal::child_mut(&mut element);
        self.child.teardown(view_state, ctx, child_element);
    }

    fn message(
        &self,
        view_state: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) -> MessageResult<Action> {
        let mut element = ScrollViewport::portal_mut(&mut element);
        let child_element = widgets::Portal::child_mut(&mut element);
        self.child
            .message(view_state, message, child_element, app_state)
    }
}

use masonry::accesskit::{Node, Role};
use masonry::core::{
    AccessCtx, ChildrenIds, LayoutCtx, MeasureCtx, PaintCtx, PropertiesRef, RegisterCtx, Widget,
    WidgetMut, WidgetPod,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Affine, Axis, Point, Rect, Size};
use masonry::layout::{LayoutSize, LenDef, LenReq, Length};

pub(crate) struct ScrollViewport<W: Widget + masonry::core::FromDynWidget + ?Sized> {
    inner: WidgetPod<widgets::Portal<W>>,
    height_fraction: Option<f64>,
    trailing_rule_clearance: Option<f64>,
    bottom_rule: Option<(masonry::peniko::Color, f64)>,
}

impl<W: Widget + masonry::core::FromDynWidget + ?Sized> ScrollViewport<W> {
    pub(crate) fn new(portal: widgets::Portal<W>) -> Self {
        Self {
            inner: WidgetPod::new(portal),
            height_fraction: None,
            trailing_rule_clearance: None,
            bottom_rule: None,
        }
    }

    pub(crate) fn portal_mut<'a>(
        this: &'a mut WidgetMut<'_, Self>,
    ) -> WidgetMut<'a, widgets::Portal<W>> {
        this.ctx.get_mut(&mut this.widget.inner)
    }
}

impl<W: Widget + masonry::core::FromDynWidget + ?Sized> Widget for ScrollViewport<W> {
    type Action = ();

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.inner);
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        request: LenReq,
        cross: Option<Length>,
    ) -> Length {
        if let (Axis::Vertical, LenReq::FitContent(available), Some(fraction)) =
            (axis, request, self.height_fraction)
        {
            let natural = ctx.compute_length(
                &mut self.inner,
                LenDef::MaxContent,
                LayoutSize::maybe(axis.cross(), cross),
                axis,
                cross,
            );
            return natural.min(Length::px(available.get() * fraction));
        }
        ctx.redirect_measurement(&mut self.inner, axis, cross)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        ctx.run_layout(&mut self.inner, size);
        ctx.place_child(&mut self.inner, Point::ORIGIN);
        ctx.derive_baselines(&self.inner);
        if let Some(clearance) = self.trailing_rule_clearance {
            let content_height = ctx
                .compute_length(
                    &mut self.inner,
                    LenDef::MaxContent,
                    size.into(),
                    Axis::Vertical,
                    Some(Length::px(size.width)),
                )
                .get();
            let bottom = trailing_rule_clip(size.height, content_height, clearance);
            ctx.set_clip_path(Rect::new(0.0, 0.0, size.width, bottom));
        } else {
            ctx.clear_clip_path();
        }
        // Even tiny viewports must clear the cursor's minimum length and stroke.
        let clearance = masonry::theme::SCROLLBAR_MIN_SIZE
            + masonry::theme::SCROLLBAR_WIDTH
            + masonry::theme::SCROLLBAR_PAD * 2.0
            + masonry::theme::SCROLLBAR_EDGE_WIDTH;
        let outside = Affine::translate((size.width + clearance, size.height + clearance));
        ctx.mutate_child_later(&mut self.inner, move |mut portal| {
            let mut horizontal = widgets::Portal::horizontal_scrollbar_mut(&mut portal);
            horizontal.set_transform(outside);
            horizontal.ctx.set_disabled(true);
            drop(horizontal);
            let mut vertical = widgets::Portal::vertical_scrollbar_mut(&mut portal);
            vertical.set_transform(outside);
            vertical.ctx.set_disabled(true);
        });
    }

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}

    fn post_paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let Some((color, stroke)) = self.bottom_rule else {
            return;
        };
        let size = ctx.content_box().size();
        let y = (size.height - stroke).max(0.0);
        painter
            .fill(Rect::new(0.0, y, size.width, size.height), color)
            .draw();
    }
    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }
    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}
    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.inner.id()])
    }
}

/// Only the trailing rule is clipped; the group's bottom padding and rows remain intact.
fn trailing_rule_clip(viewport: f64, content: f64, clearance: f64) -> f64 {
    if content > viewport {
        // At the final scroll position the trailing rule lands on the last
        // viewport pixel. Reserve that pixel for the footer's own keyline.
        (viewport - 1.0).max(0.0)
    } else if (0.0..clearance).contains(&(viewport - content)) {
        (content - 1.0).max(0.0)
    } else {
        viewport
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::core::WindowEvent;
    use masonry::dpi::PhysicalSize;
    use masonry::kurbo::Vec2;
    use masonry::layout::AsUnit;
    use masonry::properties::Background;
    use masonry::widgets::SizedBox;
    use masonry_testing::TestHarness;

    #[test]
    fn trailing_rule_disappears_only_within_the_footer_clearance() {
        let ground = masonry::peniko::Color::from_rgb8(160, 160, 160);
        let line = masonry::peniko::Color::from_rgb8(40, 40, 40);
        for (height, hidden) in [(100, true), (104, true), (108, false), (150, false)] {
            let content = widgets::Flex::column()
                .with_fixed(
                    SizedBox::empty()
                        .size(200.px(), 99.px())
                        .prepare()
                        .with_props(Background::Color(ground)),
                )
                .with_fixed(
                    SizedBox::empty()
                        .size(200.px(), 1.px())
                        .prepare()
                        .with_props(Background::Color(line)),
                )
                .prepare()
                .with_props(masonry::properties::Gap::new(0.px()));
            let mut viewport = ScrollViewport::new(widgets::Portal::new(content));
            viewport.trailing_rule_clearance = Some(8.0);
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                SizedBox::new(viewport.prepare())
                    .prepare()
                    .with_props(Background::Color(ground)),
                (200, height),
            );
            let image = harness.render();
            assert_eq!(
                image.get_pixel(50, 99) == image.get_pixel(50, 90),
                hidden,
                "height {height}"
            );
        }
    }

    #[test]
    fn overflowing_sections_do_not_duplicate_the_footer_rule_at_scroll_end() {
        let ground = masonry::peniko::Color::from_rgb8(160, 160, 160);
        let line = masonry::peniko::Color::from_rgb8(40, 40, 40);
        let content = widgets::Flex::column()
            .with_fixed(
                SizedBox::empty()
                    .size(200.px(), 99.px())
                    .prepare()
                    .with_props(Background::Color(ground)),
            )
            .with_fixed(
                SizedBox::empty()
                    .size(200.px(), 1.px())
                    .prepare()
                    .with_props(Background::Color(line)),
            )
            .prepare()
            .with_props(masonry::properties::Gap::new(0.px()));
        let mut viewport = ScrollViewport::new(widgets::Portal::new(content));
        viewport.trailing_rule_clearance = Some(8.0);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            viewport.prepare().with_props(Background::Color(ground)),
            (200, 80),
        );
        harness.edit_root_widget(|mut root| {
            widgets::Portal::set_viewport_pos(
                &mut ScrollViewport::portal_mut(&mut root),
                Point::new(0.0, 20.0),
            );
        });
        let image = harness.render();
        assert_eq!(image.get_pixel(50, 79), image.get_pixel(50, 70));
    }

    #[test]
    fn active_scroll_and_resize_never_paint_bars() {
        let fill = masonry::peniko::Color::from_rgb8(40, 90, 130);
        let content = SizedBox::empty()
            .size(1000.px(), 1000.px())
            .prepare()
            .with_props(Background::Color(fill));
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            ScrollViewport::new(widgets::Portal::new(content)).prepare(),
            (200, 200),
        );
        for size in [200, 80, 180] {
            harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(size, size)));
            // Exercise both overlay edges, where hover would otherwise expose them.
            for point in [
                (20.0, 20.0),
                (f64::from(size) - 1.0, 20.0),
                (20.0, f64::from(size) - 1.0),
            ] {
                harness.mouse_move(point);
                harness.mouse_wheel(Vec2::new(-10.0, -10.0));
                let rendered = harness.render();
                let expected = *rendered.get_pixel(size / 2, size / 2);
                assert!(
                    rendered
                        .enumerate_pixels()
                        .filter(|(x, y, _)| *x < size && *y < size)
                        .all(|(_, _, pixel)| *pixel == expected),
                    "scrollbar or gutter pixels appeared during active scrolling"
                );
            }
        }
        let position = harness.edit_root_widget(|mut viewport| {
            ScrollViewport::portal_mut(&mut viewport)
                .widget
                .get_viewport_pos()
        });
        assert!(
            position.x > 0.0 && position.y > 0.0,
            "the hidden overlays must not prevent two-axis scrolling"
        );
    }

    #[test]
    fn fit_height_with_bottom_rule_keeps_exact_height() {
        let ground = masonry::peniko::Color::from_rgb8(40, 40, 40);
        let rule = masonry::peniko::Color::from_rgb8(200, 200, 200);
        for (content_h, expected_h) in [(96.0, 96.0), (400.0, 300.0)] {
            let mut viewport = ScrollViewport::new(
                widgets::Portal::new(
                    SizedBox::empty()
                        .size(200.px(), content_h.px())
                        .prepare()
                        .with_props(Background::Color(ground)),
                )
                .constrain_horizontal(true),
            );
            viewport.height_fraction = Some(0.5);
            viewport.bottom_rule = Some((rule, 1.0));
            let viewport_widget =
                viewport
                    .prepare()
                    .with_props(masonry::properties::Dimensions::height(
                        masonry::layout::Dim::FitContent,
                    ));
            let viewport_id = viewport_widget.id();
            let root = widgets::Flex::column()
                .with_fixed(viewport_widget)
                .with(SizedBox::empty().prepare(), 1.0)
                .prepare();
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                root,
                (200, 600),
            );
            let _ = harness.render();
            let rect = harness.get_widget_with_id(viewport_id).ctx().border_box();
            assert!(
                (rect.height() - expected_h).abs() < 0.5,
                "content_h={content_h}: expected viewport height {expected_h}, got {}",
                rect.height()
            );
        }
    }
}
