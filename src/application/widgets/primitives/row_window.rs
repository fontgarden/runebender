// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A fixed-height row window with Masonry’s native portal, scrollbar and focus scrolling.
//! The spacer supplies the full extent. Only visible row pods and their immediate neighbors
//! participate in layout, painting, accessibility and Xilem message routing.

use std::any::TypeId;
use std::collections::BTreeMap;
use std::ops::Range;

use masonry::accesskit::{Node, Role};
use masonry::core::keyboard::{Key, NamedKey};
use masonry::core::{
    AccessCtx, AccessEvent, ChildrenIds, ComposeCtx, EventCtx, LayoutCtx, MeasureCtx, PaintCtx,
    PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx, TextEvent, Update, UpdateCtx, Widget,
    WidgetPod,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Axis, Point, Rect, Size, Vec2};
use masonry::layout::{LenReq, Length};
use masonry::widgets::{Portal, SizedBox};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewId, ViewMarker, ViewPathTracker};
use xilem::{Pod, ViewCtx, WidgetView};

use std::marker::PhantomData;

pub(crate) struct RowWindow {
    portal: Portal<SizedBox>,
    rows: BTreeMap<usize, WidgetPod<dyn Widget>>,
    extent: f64,
    height: f64,
    len: usize,
    requested: Range<usize>,
}

impl Widget for RowWindow {
    type Action = Range<usize>;

    fn accepts_focus(&self) -> bool {
        true
    }
    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        self.portal.register_children(ctx);
        for row in self.rows.values_mut() {
            ctx.register_child(row);
        }
    }
    fn children_ids(&self) -> ChildrenIds {
        let portal = self.portal.children_ids();
        let mut ids = ChildrenIds::from_slice(&portal[..1]);
        ids.extend(self.rows.values().map(WidgetPod::id));
        // Scrollbars must paint and hit-test above the rows.
        ids.extend_from_slice(&portal[1..]);
        ids
    }
    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        req: LenReq,
        cross: Option<Length>,
    ) -> Length {
        self.portal.measure(ctx, props, axis, req, cross)
    }
    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        self.portal.layout(ctx, props, size);
        for (&index, row) in &mut self.rows {
            ctx.run_layout(row, Size::new(size.width, self.height));
            ctx.place_child(row, Point::new(0., index as f64 * self.extent));
        }
    }
    fn compose(&mut self, ctx: &mut ComposeCtx<'_>) {
        self.portal.compose(ctx);
        let y = self.portal.get_viewport_pos().y;
        let bottom = y + ctx.content_box().height();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "bounded logical row positions"
        )]
        let range = ((y / self.extent).floor() as usize)
            .saturating_sub(2)
            .min(self.len)
            ..((bottom / self.extent).ceil() as usize + 2).min(self.len);
        if self.requested != range {
            self.requested = range.clone();
            ctx.submit_action::<Range<usize>>(range);
        }
        for row in self.rows.values_mut() {
            ctx.set_child_scroll_translation(row, Vec2::new(0., -y));
        }
    }
    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}
    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        self.portal.on_pointer_event(ctx, props, event);
    }
    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        // Masonry moves native Tab focus after bubbling the key. Reveal the neighboring
        // row so the next window is mounted before focus reaches the end of the buffer.
        if let TextEvent::Keyboard(key) = event
            && key.state.is_down()
            && key.key == Key::Named(NamedKey::Tab)
            && let Some((&current, _)) = self.rows.iter().find(|(_, row)| row.id() == ctx.target())
            && let Some(next) =
                current.checked_add_signed(if key.modifiers.shift() { -1 } else { 1 })
            && self.rows.contains_key(&next)
        {
            let y = next as f64 * self.extent;
            ctx.request_scroll_to(Rect::new(
                0.0,
                y,
                ctx.content_box().width(),
                y + self.height,
            ));
        }
        self.portal.on_text_event(ctx, props, event);
        // A keyboard scroll can unmount the originating row. Keep the keyboard inside the list.
        if ctx.is_handled() && self.rows.values().any(|row| row.id() == ctx.target()) {
            ctx.request_focus();
        }
    }
    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        self.portal.on_access_event(ctx, props, event);
    }
    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        props: &mut PropertiesMut<'_>,
        interval: u64,
    ) {
        self.portal.on_anim_frame(ctx, props, interval);
    }
    fn update(&mut self, ctx: &mut UpdateCtx<'_>, props: &mut PropertiesMut<'_>, event: &Update) {
        // Focusing the viewport itself requests its own bounds at logical y=0. Only a
        // descendant needs to be scrolled into view inside this portal.
        if let Update::RequestPanToChild(rect) = event
            && ctx.is_focus_target()
            && rect.size() == ctx.content_box().size()
        {
            return;
        }
        self.portal.update(ctx, props, event);
    }
    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, ty: TypeId) {
        self.portal.property_changed(ctx, ty);
    }
    fn accessibility_role(&self) -> Role {
        Role::Group
    }
    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        self.portal.accessibility(ctx, props, node);
        node.set_label("Glyph list");
        node.set_description(format!(
            "Glyph count {}. Use Home, End, Page Up or Page Down to scroll. \
             Tab to a glyph and press Enter or Space to select it.",
            self.len
        ));
    }
}

pub(crate) struct Rows<F, State> {
    len: usize,
    height: f64,
    extent: f64,
    row: F,
    state: PhantomData<fn() -> State>,
}

pub(crate) fn rows<State, F, V>(len: usize, height: f64, gap: f64, row: F) -> Rows<F, State>
where
    State: 'static,
    F: Fn(&State, usize) -> V + 'static,
    V: WidgetView<State>,
{
    Rows {
        len,
        height,
        extent: height + gap,
        row,
        state: PhantomData,
    }
}

impl<F, State> Rows<F, State> {
    fn content_height(&self) -> Length {
        let gap = self.extent - self.height;
        Length::px((self.len as f64 * self.extent - gap).max(0.0))
    }
}

impl<F, State> ViewMarker for Rows<F, State> {}
impl<State, F, V> View<State, (), ViewCtx> for Rows<F, State>
where
    State: 'static,
    F: Fn(&State, usize) -> V + 'static,
    V: WidgetView<State>,
{
    type Element = Pod<RowWindow>;
    type ViewState = BTreeMap<usize, (V, V::ViewState)>;
    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        let spacer = SizedBox::empty().height(self.content_height());
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(RowWindow {
                portal: Portal::new(spacer.prepare()).constrain_horizontal(true),
                rows: BTreeMap::new(),
                extent: self.extent,
                height: self.height,
                len: self.len,
                requested: 0..0,
            })
        });
        (pod, BTreeMap::new())
    }
    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut el: Mut<'_, Self::Element>,
        app: &mut State,
    ) {
        if self.len != prev.len {
            el.widget.len = self.len;
            let height = self.content_height();
            let spacer = el.widget.portal.children_ids()[0];
            el.ctx.mutate_later(spacer, move |mut w| {
                SizedBox::set_height(&mut w.downcast(), height);
            });
            el.ctx.request_layout();
        }
        let range = el.widget.requested.clone();
        state.retain(|idx, (view, vs)| {
            if range.contains(idx) && *idx < self.len {
                return true;
            }
            let mut pod = el.widget.rows.remove(idx).expect("mounted row");
            ctx.with_id(ViewId::new(*idx as u64), |ctx| {
                view.teardown(vs, ctx, el.ctx.get_mut(&mut pod).downcast());
            });
            el.ctx.remove_child(pod);
            false
        });
        for idx in range.start..range.end.min(self.len) {
            let view = (self.row)(app, idx);
            ctx.with_id(ViewId::new(idx as u64), |ctx| {
                if let Some((old, vs)) = state.get_mut(&idx) {
                    let pod = el.widget.rows.get_mut(&idx).expect("mounted row");
                    view.rebuild(old, vs, ctx, el.ctx.get_mut(pod).downcast(), app);
                    *old = view;
                } else {
                    let (pod, vs) = view.build(ctx, app);
                    el.widget.rows.insert(idx, pod.new_widget.erased().to_pod());
                    state.insert(idx, (view, vs));
                    el.ctx.children_changed();
                }
            });
        }
    }
    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut el: Mut<'_, Self::Element>,
    ) {
        for (idx, (view, mut vs)) in std::mem::take(state) {
            let pod = el.widget.rows.get_mut(&idx).expect("mounted row");
            ctx.with_id(ViewId::new(idx as u64), |ctx| {
                view.teardown(&mut vs, ctx, el.ctx.get_mut(pod).downcast());
            });
        }
    }
    fn message(
        &self,
        state: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut el: Mut<'_, Self::Element>,
        app: &mut State,
    ) -> MessageResult<()> {
        if let Some(id) = message.take_first() {
            let Ok(idx) = usize::try_from(id.routing_id()) else {
                return MessageResult::Stale;
            };
            if let Some((view, vs)) = state.get_mut(&idx) {
                let pod = el.widget.rows.get_mut(&idx).expect("mounted row");
                return view.message(vs, message, el.ctx.get_mut(pod).downcast(), app);
            }
        } else if message.take_message::<Range<usize>>().is_some() {
            return MessageResult::RequestRebuild;
        }
        MessageResult::Stale
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::widgets::Button;
    use masonry_testing::TestHarness;

    #[test]
    fn native_tab_scrolls_the_next_buffered_glyph_into_view() {
        let mut rows = BTreeMap::new();
        for i in 0..5 {
            rows.insert(
                i,
                Button::with_text(format!("glyph{i}"))
                    .prepare()
                    .erased()
                    .to_pod(),
            );
        }
        let from = rows[&2].id();
        let to = rows[&3].id();
        let viewport = RowWindow {
            portal: Portal::new(SizedBox::empty().height(Length::px(2600.0)).prepare())
                .constrain_horizontal(true),
            rows,
            height: 24.0,
            extent: 26.0,
            len: 100,
            requested: 0..5,
        }
        .prepare();
        let id = viewport.id();
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            viewport,
            (200, 78),
        );
        harness.focus_on(Some(from));
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Tab)));
        assert_eq!(harness.focused_widget_id(), Some(to));
        harness.render();
        let node = harness
            .access_node(id)
            .expect("the viewport has scroll semantics");
        assert_eq!(node.data().scroll_y(), Some(24.0));
    }
}
