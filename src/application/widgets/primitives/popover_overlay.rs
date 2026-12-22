// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Floating anchored popover overlay, anchor-reporting badge, and multi-select list row.

use masonry::accesskit::{Action, Node, Role};
use masonry::core::keyboard::{Key, KeyState, NamedKey};
use masonry::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, FromDynWidget, LayoutCtx, MeasureCtx, PaintCtx,
    PointerButton, PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx,
    TextEvent, Update, UpdateCtx, Widget, WidgetMut, WidgetPod,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Affine, Axis, BezPath, Point, Rect, Size, Stroke};
use masonry::layout::{LayoutSize, LenReq, Length, SizeDef};
use xilem::Color;
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewId, ViewMarker, ViewPathTracker};
use xilem::{Pod, ViewCtx, WidgetView};

const CHILD_ID: ViewId = ViewId::new(0x0070_0001);

/// Geometry and surface styling for an anchored popover.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PopoverStyle {
    /// Window-space point the caret aims at (right edge & vertical center of the trigger).
    pub(crate) anchor: Point,
    pub(crate) width: f64,
    pub(crate) max_height: f64,
    pub(crate) caret_size: f64,
    pub(crate) caret_gap: f64,
    pub(crate) edge_margin: f64,
    pub(crate) radius: f64,
    pub(crate) stroke: f64,
    pub(crate) shadow_offset: f64,
    pub(crate) fill: Color,
    pub(crate) outline: Color,
    pub(crate) shadow: Option<Color>,
}

#[derive(Debug)]
pub(crate) struct PopoverDismiss;

/// Full-window overlay that positions a child popover beside an anchor point
/// and dismisses on any pointer press outside the popover frame.
pub(crate) struct PopoverOverlayWidget<W: Widget + FromDynWidget + ?Sized> {
    child: WidgetPod<W>,
    style: PopoverStyle,
    popover_rect: Rect,
    caret_y: f64,
}

impl<W: Widget + FromDynWidget + ?Sized> PopoverOverlayWidget<W> {
    fn child_mut<'a>(this: &'a mut WidgetMut<'_, Self>) -> WidgetMut<'a, W> {
        this.ctx.get_mut(&mut this.widget.child)
    }

    fn outline_path(&self) -> BezPath {
        let inset = self.style.stroke * 0.5;
        let rect = self.popover_rect.inset(-inset);
        let r = (self.style.radius - inset).clamp(0.0, rect.width().min(rect.height()) * 0.5);
        let c = self.style.caret_size;
        let cy = self
            .caret_y
            .clamp(rect.y0 + r + c, (rect.y1 - r - c).max(rect.y0 + r + c));

        let mut path = BezPath::new();
        path.move_to((rect.x0 + r, rect.y0));
        path.line_to((rect.x1 - r, rect.y0));
        path.quad_to((rect.x1, rect.y0), (rect.x1, rect.y0 + r));
        path.line_to((rect.x1, rect.y1 - r));
        path.quad_to((rect.x1, rect.y1), (rect.x1 - r, rect.y1));
        path.line_to((rect.x0 + r, rect.y1));
        path.quad_to((rect.x0, rect.y1), (rect.x0, rect.y1 - r));
        if c > 0.0 && rect.height() >= 2.0 * (r + c) {
            path.line_to((rect.x0, cy + c));
            path.line_to((rect.x0 - c, cy));
            path.line_to((rect.x0, cy - c));
        }
        path.line_to((rect.x0, rect.y0 + r));
        path.quad_to((rect.x0, rect.y0), (rect.x0 + r, rect.y0));
        path.close_path();
        path
    }
}

impl<W: Widget + FromDynWidget + ?Sized> Widget for PopoverOverlayWidget<W> {
    type Action = PopoverDismiss;

    fn accepts_focus(&self) -> bool {
        true
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        if let TextEvent::Keyboard(key) = event
            && key.state == KeyState::Down
            && key.key == Key::Named(NamedKey::Escape)
        {
            ctx.submit_action::<PopoverDismiss>(PopoverDismiss);
            ctx.set_handled();
        }
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if let PointerEvent::Down(PointerButtonEvent { state, .. }) = event {
            let at = ctx.local_position(state.position);
            if !self.popover_rect.contains(at) {
                ctx.submit_action::<PopoverDismiss>(PopoverDismiss);
                ctx.set_handled();
            }
        }
    }

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        len_req: LenReq,
        _cross: Option<Length>,
    ) -> Length {
        match len_req {
            LenReq::FitContent(space) => space,
            LenReq::MinContent | LenReq::MaxContent => Length::ZERO,
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        let margin = self.style.edge_margin;
        let max_w = (size.width - margin * 2.0).max(0.0);
        let pop_w = self.style.width.min(max_w);
        let max_h = self
            .style
            .max_height
            .min((size.height - margin * 2.0).max(0.0));
        let inset = self.style.stroke;
        let inner_max = Size::new(
            (pop_w - inset * 2.0).max(0.0),
            (max_h - inset * 2.0).max(0.0),
        );
        let measured = ctx.compute_size(&mut self.child, SizeDef::fit(inner_max), inner_max.into());
        let inner_size = Size::new(inner_max.width, measured.height.min(inner_max.height));
        ctx.run_layout(&mut self.child, inner_size);

        let pop_h = inner_size.height + inset * 2.0;
        let preferred_x = self.style.anchor.x + self.style.caret_gap + self.style.caret_size;
        let x = preferred_x.min(size.width - pop_w - margin).max(margin);
        let preferred_y = self.style.anchor.y - pop_h * 0.5;
        let y = preferred_y.min(size.height - pop_h - margin).max(margin);
        self.popover_rect = Rect::from_origin_size(Point::new(x, y), Size::new(pop_w, pop_h));
        self.caret_y = self.style.anchor.y;

        ctx.place_child(&mut self.child, Point::new(x + inset, y + inset));
    }

    fn pre_paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let path = self.outline_path();
        if let Some(shadow) = self.style.shadow
            && self.style.shadow_offset > 0.0
        {
            let shadow_path =
                Affine::translate((-self.style.shadow_offset, self.style.shadow_offset)) * &path;
            painter.fill(&shadow_path, shadow).draw();
        }
        painter.fill(&path, self.style.fill).draw();
        let inner = self.popover_rect.inset(-self.style.stroke);
        let inner_r = (self.style.radius - self.style.stroke).max(0.0);
        painter.push_fill_clip(inner.to_rounded_rect(inner_r));
    }

    fn post_paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        painter.pop_clip();
        let path = self.outline_path();
        painter
            .stroke(&path, &Stroke::new(self.style.stroke), self.style.outline)
            .draw();
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
    }

    fn accessibility_role(&self) -> Role {
        Role::Dialog
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_label("Missing Glyphs");
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

pub(crate) struct PopoverOverlay<V, F> {
    style: PopoverStyle,
    content: V,
    on_dismiss: F,
}

pub(crate) fn popover_overlay<State, V, F>(
    style: PopoverStyle,
    content: V,
    on_dismiss: F,
) -> PopoverOverlay<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State) + Send + Sync + 'static,
{
    PopoverOverlay {
        style,
        content,
        on_dismiss,
    }
}

impl<V, F> ViewMarker for PopoverOverlay<V, F> {}

impl<State, V, F> View<State, (), ViewCtx> for PopoverOverlay<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State) + Send + Sync + 'static,
{
    type Element = Pod<PopoverOverlayWidget<V::Widget>>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app: &mut State) -> (Self::Element, Self::ViewState) {
        let (child, state) = ctx.with_id(CHILD_ID, |ctx| self.content.build(ctx, app));
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(PopoverOverlayWidget {
                child: child.new_widget.to_pod(),
                style: self.style,
                popover_rect: Rect::ZERO,
                caret_y: self.style.anchor.y,
            })
        });
        (pod, state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) {
        if self.style != prev.style {
            element.widget.style = self.style;
            element.ctx.request_layout();
            element.ctx.request_render();
        }
        ctx.with_id(CHILD_ID, |ctx| {
            self.content.rebuild(
                &prev.content,
                state,
                ctx,
                PopoverOverlayWidget::child_mut(&mut element),
                app,
            );
        });
    }

    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        ctx.with_id(CHILD_ID, |ctx| {
            self.content
                .teardown(state, ctx, PopoverOverlayWidget::child_mut(&mut element));
        });
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        match ctx.take_first() {
            None => match ctx.take_message::<PopoverDismiss>() {
                Some(_) => {
                    (self.on_dismiss)(app);
                    MessageResult::Action(())
                }
                None => MessageResult::Stale,
            },
            Some(id) if id == CHILD_ID => self.content.message(
                state,
                ctx,
                PopoverOverlayWidget::child_mut(&mut element),
                app,
            ),
            Some(_) => MessageResult::Stale,
        }
    }
}

/// Visual states for a compact anchor-reporting button (such as a coverage badge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfaceColors {
    pub(crate) fill: Color,
    pub(crate) hover_fill: Color,
    pub(crate) outline: Color,
    pub(crate) hover_outline: Color,
    pub(crate) radius: f64,
    pub(crate) stroke: f64,
}

/// Pressable pill that reports its right-center window anchor on activation.
pub(crate) struct AnchorButtonWidget<W: Widget + FromDynWidget + ?Sized> {
    child: WidgetPod<W>,
    colors: SurfaceColors,
    hovered: bool,
}

impl<W: Widget + FromDynWidget + ?Sized> AnchorButtonWidget<W> {
    fn child_mut<'a>(this: &'a mut WidgetMut<'_, Self>) -> WidgetMut<'a, W> {
        this.ctx.get_mut(&mut this.widget.child)
    }
}

impl<W: Widget + FromDynWidget + ?Sized> Widget for AnchorButtonWidget<W> {
    type Action = Point;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                ..
            }) => {
                ctx.capture_pointer();
                ctx.set_handled();
            }
            PointerEvent::Up(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                ..
            }) => {
                if ctx.is_active() && ctx.is_hovered() {
                    let size = ctx.border_box().size();
                    let anchor = ctx.to_window(Point::new(size.width, size.height * 0.5));
                    ctx.submit_action::<Point>(anchor);
                }
                ctx.set_handled();
            }
            _ => {}
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        if event.action == Action::Click {
            let size = ctx.border_box().size();
            let anchor = ctx.to_window(Point::new(size.width, size.height * 0.5));
            ctx.submit_action::<Point>(anchor);
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(event, Update::HoveredChanged(_) | Update::ActiveChanged(_)) {
            self.hovered = ctx.is_hovered();
            ctx.request_render();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross: Option<Length>,
    ) -> Length {
        let context_size = LayoutSize::maybe(axis.cross(), cross);
        ctx.compute_length(&mut self.child, len_req.into(), context_size, axis, cross)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        let child_size = ctx.compute_size(&mut self.child, SizeDef::fit(size), size.into());
        ctx.run_layout(&mut self.child, child_size);
        let origin = ((size - child_size).to_vec2() * 0.5).to_point();
        ctx.place_child(&mut self.child, origin);
        ctx.derive_baselines(&self.child);
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let rect = ctx.content_box();
        let fill = if self.hovered {
            self.colors.hover_fill
        } else {
            self.colors.fill
        };
        let outline = if self.hovered {
            self.colors.hover_outline
        } else {
            self.colors.outline
        };
        let r = self
            .colors
            .radius
            .min(rect.width().min(rect.height()) * 0.5);
        painter.fill(rect.to_rounded_rect(r), fill).draw();
        if self.colors.stroke > 0.0 && outline != Color::TRANSPARENT {
            let inset = self.colors.stroke * 0.5;
            painter
                .stroke(
                    rect.inset(-inset).to_rounded_rect((r - inset).max(0.0)),
                    &Stroke::new(self.colors.stroke),
                    outline,
                )
                .draw();
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::Button
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.add_action(Action::Click);
        node.set_label("Review missing glyphs");
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

pub(crate) struct AnchorButton<V, F> {
    child: V,
    colors: SurfaceColors,
    on_press: F,
}

pub(crate) fn anchor_button<State, V, F>(
    colors: SurfaceColors,
    child: V,
    on_press: F,
) -> AnchorButton<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State, Point) + Send + Sync + 'static,
{
    AnchorButton {
        child,
        colors,
        on_press,
    }
}

impl<V, F> ViewMarker for AnchorButton<V, F> {}

impl<State, V, F> View<State, (), ViewCtx> for AnchorButton<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State, Point) + Send + Sync + 'static,
{
    type Element = Pod<AnchorButtonWidget<V::Widget>>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app: &mut State) -> (Self::Element, Self::ViewState) {
        let (child, state) = ctx.with_id(CHILD_ID, |ctx| self.child.build(ctx, app));
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(AnchorButtonWidget {
                child: child.new_widget.to_pod(),
                colors: self.colors,
                hovered: false,
            })
        });
        (pod, state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) {
        if self.colors != prev.colors {
            element.widget.colors = self.colors;
            element.ctx.request_render();
        }
        ctx.with_id(CHILD_ID, |ctx| {
            self.child.rebuild(
                &prev.child,
                state,
                ctx,
                AnchorButtonWidget::child_mut(&mut element),
                app,
            );
        });
    }

    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        ctx.with_id(CHILD_ID, |ctx| {
            self.child
                .teardown(state, ctx, AnchorButtonWidget::child_mut(&mut element));
        });
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        match ctx.take_first() {
            None => match ctx.take_message::<Point>() {
                Some(anchor) => {
                    (self.on_press)(app, *anchor);
                    MessageResult::Action(())
                }
                None => MessageResult::Stale,
            },
            Some(id) if id == CHILD_ID => {
                self.child
                    .message(state, ctx, AnchorButtonWidget::child_mut(&mut element), app)
            }
            Some(_) => MessageResult::Stale,
        }
    }
}

/// Click modifiers reported by [`select_row`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowClick {
    pub(crate) cmd: bool,
    pub(crate) shift: bool,
    pub(crate) double: bool,
}

/// Multi-select list row that reports Cmd/Shift modifiers and double-clicks.
pub(crate) struct SelectRowWidget<W: Widget + FromDynWidget + ?Sized> {
    child: WidgetPod<W>,
    colors: SurfaceColors,
    hovered: bool,
}

impl<W: Widget + FromDynWidget + ?Sized> SelectRowWidget<W> {
    fn child_mut<'a>(this: &'a mut WidgetMut<'_, Self>) -> WidgetMut<'a, W> {
        this.ctx.get_mut(&mut this.widget.child)
    }
}

impl<W: Widget + FromDynWidget + ?Sized> Widget for SelectRowWidget<W> {
    type Action = RowClick;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if let PointerEvent::Down(PointerButtonEvent {
            button: Some(PointerButton::Primary),
            state,
            ..
        }) = event
        {
            let cmd = state.modifiers.meta() || state.modifiers.ctrl();
            let shift = state.modifiers.shift();
            let double = state.count >= 2;
            ctx.submit_action::<RowClick>(RowClick { cmd, shift, double });
            ctx.set_handled();
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        if event.action == Action::Click {
            ctx.submit_action::<RowClick>(RowClick {
                cmd: false,
                shift: false,
                double: false,
            });
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(event, Update::HoveredChanged(_)) {
            self.hovered = ctx.is_hovered();
            ctx.request_render();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross: Option<Length>,
    ) -> Length {
        let context_size = LayoutSize::maybe(axis.cross(), cross);
        ctx.compute_length(&mut self.child, len_req.into(), context_size, axis, cross)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        ctx.run_layout(&mut self.child, size);
        ctx.place_child(&mut self.child, Point::ORIGIN);
        ctx.derive_baselines(&self.child);
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let rect = ctx.content_box();
        let fill = if self.hovered {
            self.colors.hover_fill
        } else {
            self.colors.fill
        };
        let outline = if self.hovered {
            self.colors.hover_outline
        } else {
            self.colors.outline
        };
        let r = self
            .colors
            .radius
            .min(rect.width().min(rect.height()) * 0.5);
        if fill != Color::TRANSPARENT {
            painter.fill(rect.to_rounded_rect(r), fill).draw();
        }
        if self.colors.stroke > 0.0 && outline != Color::TRANSPARENT {
            let inset = self.colors.stroke * 0.5;
            painter
                .stroke(
                    rect.inset(-inset).to_rounded_rect((r - inset).max(0.0)),
                    &Stroke::new(self.colors.stroke),
                    outline,
                )
                .draw();
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::ListItem
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.add_action(Action::Click);
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

pub(crate) struct SelectRow<V, F> {
    child: V,
    colors: SurfaceColors,
    on_click: F,
}

pub(crate) fn select_row<State, V, F>(
    colors: SurfaceColors,
    child: V,
    on_click: F,
) -> SelectRow<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State, RowClick) + Send + Sync + 'static,
{
    SelectRow {
        child,
        colors,
        on_click,
    }
}

impl<V, F> ViewMarker for SelectRow<V, F> {}

impl<State, V, F> View<State, (), ViewCtx> for SelectRow<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State, RowClick) + Send + Sync + 'static,
{
    type Element = Pod<SelectRowWidget<V::Widget>>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app: &mut State) -> (Self::Element, Self::ViewState) {
        let (child, state) = ctx.with_id(CHILD_ID, |ctx| self.child.build(ctx, app));
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(SelectRowWidget {
                child: child.new_widget.to_pod(),
                colors: self.colors,
                hovered: false,
            })
        });
        (pod, state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) {
        if self.colors != prev.colors {
            element.widget.colors = self.colors;
            element.ctx.request_render();
        }
        ctx.with_id(CHILD_ID, |ctx| {
            self.child.rebuild(
                &prev.child,
                state,
                ctx,
                SelectRowWidget::child_mut(&mut element),
                app,
            );
        });
    }

    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        ctx.with_id(CHILD_ID, |ctx| {
            self.child
                .teardown(state, ctx, SelectRowWidget::child_mut(&mut element));
        });
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        match ctx.take_first() {
            None => match ctx.take_message::<RowClick>() {
                Some(click) => {
                    (self.on_click)(app, *click);
                    MessageResult::Action(())
                }
                None => MessageResult::Stale,
            },
            Some(id) if id == CHILD_ID => {
                self.child
                    .message(state, ctx, SelectRowWidget::child_mut(&mut element), app)
            }
            Some(_) => MessageResult::Stale,
        }
    }
}

/// Transparent wrapper that intercepts right-click (`PointerButton::Secondary`)
/// anywhere on a row and reports the row's right-center window anchor.
pub(crate) struct SecondaryAnchorWidget<W: Widget + FromDynWidget + ?Sized> {
    child: WidgetPod<W>,
}

impl<W: Widget + FromDynWidget + ?Sized> SecondaryAnchorWidget<W> {
    fn child_mut<'a>(this: &'a mut WidgetMut<'_, Self>) -> WidgetMut<'a, W> {
        this.ctx.get_mut(&mut this.widget.child)
    }
}

impl<W: Widget + FromDynWidget + ?Sized> Widget for SecondaryAnchorWidget<W> {
    type Action = Point;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if let PointerEvent::Down(PointerButtonEvent {
            button: Some(PointerButton::Secondary),
            ..
        }) = event
        {
            let size = ctx.border_box().size();
            let anchor = ctx.to_window(Point::new(size.width, size.height * 0.5));
            ctx.submit_action::<Point>(anchor);
            ctx.set_handled();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross: Option<Length>,
    ) -> Length {
        let context_size = LayoutSize::maybe(axis.cross(), cross);
        ctx.compute_length(&mut self.child, len_req.into(), context_size, axis, cross)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        ctx.run_layout(&mut self.child, size);
        ctx.place_child(&mut self.child, Point::ORIGIN);
        ctx.derive_baselines(&self.child);
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

pub(crate) struct SecondaryAnchor<V, F> {
    child: V,
    on_press: F,
}

pub(crate) fn secondary_click_anchor<State, V, F>(child: V, on_press: F) -> SecondaryAnchor<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State, Point) + Send + Sync + 'static,
{
    SecondaryAnchor { child, on_press }
}

impl<V, F> ViewMarker for SecondaryAnchor<V, F> {}

impl<State, V, F> View<State, (), ViewCtx> for SecondaryAnchor<V, F>
where
    State: 'static,
    V: WidgetView<State>,
    F: Fn(&mut State, Point) + Send + Sync + 'static,
{
    type Element = Pod<SecondaryAnchorWidget<V::Widget>>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app: &mut State) -> (Self::Element, Self::ViewState) {
        let (child, state) = ctx.with_id(CHILD_ID, |ctx| self.child.build(ctx, app));
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(SecondaryAnchorWidget {
                child: child.new_widget.to_pod(),
            })
        });
        (pod, state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) {
        ctx.with_id(CHILD_ID, |ctx| {
            self.child.rebuild(
                &prev.child,
                state,
                ctx,
                SecondaryAnchorWidget::child_mut(&mut element),
                app,
            );
        });
    }

    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        ctx.with_id(CHILD_ID, |ctx| {
            self.child
                .teardown(state, ctx, SecondaryAnchorWidget::child_mut(&mut element));
        });
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        match ctx.take_first() {
            None => match ctx.take_message::<Point>() {
                Some(anchor) => {
                    (self.on_press)(app, *anchor);
                    MessageResult::Action(())
                }
                None => MessageResult::Stale,
            },
            Some(id) if id == CHILD_ID => self.child.message(
                state,
                ctx,
                SecondaryAnchorWidget::child_mut(&mut element),
                app,
            ),
            Some(_) => MessageResult::Stale,
        }
    }
}
