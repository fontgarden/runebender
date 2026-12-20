// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An icon tile that paints a glyph from the bundled icon UFO and reports clicks.
//!
//! Its look comes from a [`ControlStyle`], like every other pressable
//! control: the face and ink for rest, hover, pressed, and selected, and a
//! keyboard focus ring. A click lands on release inside the tile.

use std::sync::{Arc, Mutex};

use masonry::accesskit::{Action, Node, Role, Toggled};
use masonry::core::keyboard::{Key, NamedKey};
use masonry::core::{
    AccessCtx, AccessEvent, ChildrenIds, ComposeCtx, EventCtx, LayoutCtx, MeasureCtx, PaintCtx,
    PointerButton, PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx,
    TextEvent, Update, UpdateCtx, Widget, WidgetId,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Axis, Insets, Rect, Size, Stroke};
use masonry::layout::{LenReq, Length};
use runebender::ui::icons::icons;
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx};

use crate::application::design::{ControlStyle, RAIL_TAB_ICON, Space};
use crate::application::widgets::icon_paint;

#[path = "command_hint.rs"]
mod command_hint;
pub(crate) use command_hint::CommandHintOwner;
use command_hint::{CommandHint, HintLayer};

const TILE: f64 = 24.0;

#[derive(Debug)]
pub(crate) struct IconClicked;

pub(crate) struct IconWidget {
    icon: &'static str,
    label: std::borrow::Cow<'static, str>,
    style: ControlStyle,
    /// Whether this is a rail tab: announced as a tab, with a fixed icon size.
    tab: bool,
    icon_size: Option<f64>,
    mark_frame: Option<Rect>,
    tile_size: f64,
    hint: Option<CommandHint>,
    hover_wait_ns: Option<u64>,
    hint_bounds: Option<Rect>,
    /// A command can activate only on release of the key pressed while it had focus.
    activation_key: Option<Key>,
    focus_target: Option<Arc<Mutex<Option<WidgetId>>>>,
    hovered: bool,
    pressed: bool,
}

impl IconWidget {
    /// The accessible title of an icon that presents a named editor command.
    pub(crate) fn command_title(&self) -> Option<&str> {
        self.hint.as_ref().map(|_| self.label.as_ref())
    }

    fn dismiss_hint(&mut self, ctx: &mut EventCtx<'_>) -> bool {
        self.hover_wait_ns = None;
        self.hint_bounds = None;
        if let Some(id) = ctx.get_attached_layer::<HintLayer>() {
            ctx.remove_layer(id);
            return true;
        }
        false
    }
}

impl Widget for IconWidget {
    type Action = IconClicked;

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        _len_req: LenReq,
        _cross: Option<Length>,
    ) -> Length {
        Length::px(self.tile_size)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, _size: Size) {
        ctx.set_paint_insets(Insets::ZERO);
    }

    fn compose(&mut self, ctx: &mut ComposeCtx<'_>) {
        if let Some(bounds) = self.hint_bounds
            && ctx.window_transform().transform_rect_bbox(ctx.border_box()) != bounds
        {
            self.hint_bounds = None;
            if let Some(id) = ctx.get_attached_layer::<HintLayer>() {
                ctx.remove_layer(id);
            }
        }
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        // Paint in the pixel-aligned box, not the unrounded layout size, so neighboring
        // tabs keep whole-pixel edges and equal gaps.
        let target = ctx.border_box();
        let rect = self
            .mark_frame
            .map_or(target, |frame| frame + target.origin().to_vec2());
        let size = rect.size();
        let face = self.style.face(self.hovered, self.pressed);
        let line = self.style.stroke();
        if self.mark_frame.is_some() {
            super::map_point(
                painter,
                rect.center(),
                face.fill,
                if face.outline.components[3] > 0.0 {
                    face.outline
                } else {
                    face.ink
                },
                self.style.is_selected(),
                true,
            );
        } else {
            let shape = rect.to_rounded_rect(self.style.radius());
            painter.fill(shape, face.fill).draw();
            if face.outline.components[3] > 0.0 {
                painter
                    .stroke(
                        rect.inset(-line / 2.0).to_rounded_rect(self.style.radius()),
                        &Stroke::new(line),
                        face.outline,
                    )
                    .draw();
            }
        }
        if ctx.is_focus_target() {
            let (ring, width) = if self.mark_frame.is_some() {
                // Reserve a narrow halo around the visible mark, including its stroke.
                let halo = Space::Sm.px();
                let width = line.clamp(1.0, halo);
                (
                    rect.inset(halo - width / 2.0)
                        .to_rounded_rect(self.style.radius()),
                    width,
                )
            } else {
                (
                    target
                        .inset(-line * 1.5)
                        .to_rounded_rect((self.style.radius() - line).max(0.0)),
                    line.max(1.0),
                )
            };
            painter
                .stroke(ring, &Stroke::new(width), self.style.focus_ring())
                .draw();
        }
        if self.mark_frame.is_some() {
            return;
        }
        let Some(icon) = icons().get(self.icon) else {
            return;
        };
        let pad = size.width.min(size.height) * 0.10;
        let vb = icon.view_box;
        let scale = if self.tab {
            self.icon_size.unwrap_or(RAIL_TAB_ICON) / vb.width().max(vb.height())
        } else if let Some(side) = self.icon_size {
            side.min(size.width).min(size.height) / vb.width().max(vb.height())
        } else {
            ((size.width - pad * 2.0) / vb.width()).min((size.height - pad * 2.0) / vb.height())
        };
        let dx = rect.x0 + (size.width - vb.width() * scale) / 2.0;
        let dy = rect.y0 + (size.height - vb.height() * scale) / 2.0;
        icon_paint::paint(
            painter,
            self.icon,
            Rect::new(dx, dy, dx + vb.width() * scale, dy + vb.height() * scale),
            face.ink,
        );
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
                    if let Some(target) = self.focus_target.as_ref().and_then(|target| {
                        *target.lock().unwrap_or_else(|error| error.into_inner())
                    }) {
                        ctx.set_focus(target);
                    }
                    ctx.submit_action::<IconClicked>(IconClicked);
                }
                ctx.set_handled();
            }
            _ => {}
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        let TextEvent::Keyboard(event) = event else {
            if matches!(event, TextEvent::WindowFocusChange(false)) {
                self.activation_key = None;
            }
            return;
        };
        if event.modifiers.shift()
            || event.modifiers.ctrl()
            || event.modifiers.alt()
            || event.modifiers.meta()
        {
            self.activation_key = None;
            return;
        }
        if event.key == Key::Named(NamedKey::Escape) && event.state.is_down() {
            if self.dismiss_hint(ctx) {
                ctx.set_handled();
            }
        } else if matches!(&event.key, Key::Character(c) if c == " ")
            || event.key == Key::Named(NamedKey::Enter)
        {
            if event.state.is_down() && !event.repeat {
                self.activation_key = Some(event.key.clone());
                self.dismiss_hint(ctx);
            } else if self.activation_key.as_ref() != Some(&event.key) {
                // The press belonged to the canvas or another control.
                return;
            } else if event.state.is_up() {
                self.activation_key = None;
                ctx.submit_action::<IconClicked>(IconClicked);
            }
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
            self.dismiss_hint(ctx);
            ctx.submit_action::<IconClicked>(IconClicked);
            ctx.set_handled();
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::HoveredChanged(_) | Update::ActiveChanged(_) => {
                self.hovered = ctx.is_hovered();
                self.pressed = ctx.is_active();
                ctx.request_render();
            }
            Update::FocusChanged(focused) => {
                if !focused {
                    self.activation_key = None;
                }
                ctx.request_render();
            }
            _ => {}
        }
        if let Some(hint) = &self.hint {
            match event {
                Update::RequestPanToChild(_) if self.hint_bounds.is_some() => {
                    // The portal applies its scroll before compose compares the anchor bounds.
                    // Direct viewport resets in ancestors do not deliver this update.
                    ctx.request_compose();
                }
                Update::HoveredChanged(true) if !ctx.is_active() => {
                    self.hover_wait_ns = Some(0);
                    ctx.request_anim_frame();
                }
                Update::FocusChanged(true) if !ctx.is_hovered() => {
                    self.hint_bounds = Some(hint.show(ctx));
                }
                Update::HoveredChanged(false)
                | Update::FocusChanged(false)
                | Update::ActiveChanged(true) => {
                    self.hover_wait_ns = None;
                    self.hint_bounds = None;
                    if let Some(id) = ctx.get_attached_layer::<HintLayer>() {
                        ctx.remove_layer(id);
                    }
                }
                _ => {}
            }
        }
    }

    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        elapsed_ns: u64,
    ) {
        if let Some(wait) = &mut self.hover_wait_ns {
            *wait = wait.saturating_add(elapsed_ns);
            if *wait >= 450_000_000 {
                self.hover_wait_ns = None;
                if let Some(hint) = &self.hint {
                    self.hint_bounds = Some(hint.show(ctx));
                }
            } else {
                ctx.request_anim_frame();
            }
        }
    }

    fn accepts_focus(&self) -> bool {
        true
    }

    fn accessibility_role(&self) -> Role {
        if self.tab { Role::Tab } else { Role::Button }
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_label(self.label.as_ref());
        if !ctx.is_disabled() {
            node.add_action(Action::Click);
        }
        if let Some(shortcut) = self.hint.as_ref().and_then(|hint| hint.shortcut.as_ref()) {
            node.set_keyboard_shortcut(shortcut.as_str());
        }
        if self.tab {
            node.set_selected(self.style.is_selected());
        } else if self.style.is_selectable() {
            node.set_toggled(if self.style.is_selected() {
                Toggled::True
            } else {
                Toggled::False
            });
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

pub(crate) struct IconView<State> {
    icon: &'static str,
    label: std::borrow::Cow<'static, str>,
    style: ControlStyle,
    tab: bool,
    icon_size: Option<f64>,
    mark_frame: Option<Rect>,
    tile_size: f64,
    hint: Option<CommandHint>,
    focus_target: Option<Arc<Mutex<Option<WidgetId>>>>,
    // Boxed so every icon button is one view type, whatever its callback.
    on_click: Box<dyn Fn(&mut State) + Send + Sync + 'static>,
}

/// An icon control drawn in `style`, announced to assistive technology as `label`.
pub(crate) fn icon_button<State: 'static, F: Fn(&mut State) + Send + Sync + 'static>(
    style: ControlStyle,
    icon: &'static str,
    label: impl Into<std::borrow::Cow<'static, str>>,
    on_click: F,
) -> IconView<State> {
    IconView {
        icon,
        label: label.into(),
        style,
        tab: false,
        icon_size: None,
        mark_frame: None,
        tile_size: TILE,
        hint: None,
        focus_target: None,
        on_click: Box::new(on_click),
    }
}

impl<State> IconView<State> {
    /// Show the human command title and its optional accelerator on hover or keyboard focus.
    pub(crate) fn command_hint(
        mut self,
        pal: &crate::application::design::theme::Palette,
        shortcut: Option<String>,
        active: &CommandHintOwner,
    ) -> Self {
        self.hint = Some(CommandHint::new(pal, &self.label, shortcut, active));
        self
    }

    /// Set the icon's maximum ink extent in logical pixels, clamped to its tile.
    /// Rail tabs default to the rail's own icon-size token.
    pub(crate) fn icon_size(mut self, size: f64) -> Self {
        self.icon_size = Some(size.max(0.0));
        self
    }

    /// Center the face, glyph and focus halo on this mark inside the full-size hit target.
    #[cfg(test)]
    pub(crate) fn mark_frame(mut self, frame: Rect) -> Self {
        self.icon_size = Some(frame.width().min(frame.height()));
        self.mark_frame = Some(frame);
        self
    }

    /// Set the square pointer target for a compact icon control.
    pub(crate) fn tile_size(mut self, size: f64) -> Self {
        self.tile_size = size.max(0.0);
        self
    }

    /// Transfer focus to another widget as part of this control's click.
    pub(crate) fn focus_target(mut self, target: Arc<Mutex<Option<WidgetId>>>) -> Self {
        self.focus_target = Some(target);
        self
    }

    /// Announce the control as a rail tab, drawn at the rail's icon size.
    pub(crate) fn rail_tab(mut self) -> Self {
        self.tab = true;
        self
    }
}

impl<State> ViewMarker for IconView<State> {}
impl<State: 'static> View<State, (), ViewCtx> for IconView<State> {
    type Element = Pod<IconWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        let w = IconWidget {
            icon: self.icon,
            label: self.label.clone(),
            style: self.style,
            tab: self.tab,
            icon_size: self.icon_size,
            mark_frame: self.mark_frame,
            tile_size: self.tile_size,
            hint: self.hint.clone(),
            hover_wait_ns: None,
            hint_bounds: None,
            activation_key: None,
            focus_target: self.focus_target.clone(),
            hovered: false,
            pressed: false,
        };
        let mut pod = ctx.with_action_widget(|ctx| ctx.create_pod(w));
        pod.new_widget.options.disabled = self.style.is_disabled();
        (pod, ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut el: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
        if self.icon != prev.icon
            || self.style != prev.style
            || self.tab != prev.tab
            || self.icon_size != prev.icon_size
            || self.mark_frame != prev.mark_frame
            || self.tile_size != prev.tile_size
        {
            el.widget.icon = self.icon;
            el.widget.style = self.style;
            el.ctx.set_disabled(self.style.is_disabled());
            el.widget.tab = self.tab;
            el.widget.icon_size = self.icon_size;
            el.widget.mark_frame = self.mark_frame;
            el.widget.tile_size = self.tile_size;
            el.ctx.request_layout();
            el.ctx.request_render();
        }
        if self.label != prev.label || self.hint != prev.hint {
            el.widget.label.clone_from(&self.label);
            el.widget.hint.clone_from(&self.hint);
            el.ctx.request_accessibility_update();
        }
        el.widget.focus_target = self.focus_target.clone();
    }

    fn teardown(&self, (): &mut Self::ViewState, _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

    fn message(
        &self,
        (): &mut Self::ViewState,
        message: &mut MessageCtx,
        _el: Mut<'_, Self::Element>,
        state: &mut State,
    ) -> MessageResult<()> {
        match message.take_message::<IconClicked>() {
            Some(_) => {
                (self.on_click)(state);
                MessageResult::Action(())
            }
            None => MessageResult::Stale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::design::ControlKind;
    use crate::application::design::theme::Palette;
    use crate::application::views::default_property_set;
    use masonry::core::NewWidget;
    use masonry::widgets::{Button, Flex, Label};
    use masonry_testing::TestHarness;

    fn tool(focus_target: Option<Arc<Mutex<Option<WidgetId>>>>) -> IconWidget {
        IconWidget {
            icon: "text",
            label: "Text tool".into(),
            style: ControlStyle::new(&Palette::load("gray"), ControlKind::Tool),
            tab: false,
            icon_size: None,
            mark_frame: None,
            tile_size: TILE,
            hint: None,
            hover_wait_ns: None,
            hint_bounds: None,
            activation_key: None,
            focus_target,
            hovered: false,
            pressed: false,
        }
    }

    #[test]
    fn a_tool_control_can_focus_the_editor_on_click() {
        let editor = NewWidget::new(Button::new(Label::new("editor").prepare()));
        let editor_id = editor.id();
        let target = Arc::new(Mutex::new(Some(editor_id)));
        let tool = NewWidget::new(tool(Some(target)));
        let tool_id = tool.id();
        let row = Flex::row().with_fixed(tool).with_fixed(editor).prepare();
        let mut harness = TestHarness::create_with_size(default_property_set(), row, (160, 40));

        harness.mouse_click_on(tool_id, Some(PointerButton::Primary));

        assert_eq!(harness.focused_widget_id(), Some(editor_id));
    }

    #[test]
    fn reference_focus_is_centered_on_the_mark_and_clear_of_the_target_edges() {
        use crate::application::design::{COORD_PICKER_TARGET, ControlSize};

        let pixels = 20_u32;
        let size = f64::from(pixels);
        assert_eq!(size, COORD_PICKER_TARGET);
        let mark = ControlSize::Dot.px();
        let center = (size / 2.0, size / 2.0);
        let palette = Palette::load("gray");
        {
            let widget = NewWidget::new(IconWidget {
                icon: "coordinate-dot-selected",
                icon_size: Some(mark),
                label: "Reference point".into(),
                mark_frame: Some(Rect::from_center_size(center, (mark, mark))),
                tile_size: size,
                style: ControlStyle::new(&palette, ControlKind::ReferencePoint)
                    .selected(&palette, true),
                ..tool(None)
            });
            let id = widget.id();
            let mut harness =
                TestHarness::create_with_size(default_property_set(), widget, (pixels, pixels));
            let rest = harness.render();
            harness.focus_on(Some(id));
            let focused = harness.render();
            let halo = focused
                .enumerate_pixels()
                .filter(|(x, y, pixel)| *pixel != rest.get_pixel(*x, *y))
                .map(|(x, y, _)| Rect::from_origin_size((f64::from(x), f64::from(y)), (1., 1.)))
                .reduce(|bounds, pixel| bounds.union(pixel))
                .expect("the focused reference dot paints a halo");
            assert_eq!(halo.center(), center.into());
            assert!(halo.x0 > 0.0 && halo.y0 > 0.0 && halo.x1 < size && halo.y1 < size);
        }
    }

    #[test]
    fn command_hints_center_below_tabs_and_buttons_on_hover_and_focus() {
        for (title, is_tab) in [
            ("Proof", true),
            ("Search names and Unicode · click for names only", false),
        ] {
            for hover in [true, false] {
                let palette = Palette::load("gray");
                let owner = CommandHintOwner::default();
                let tab = NewWidget::new(IconWidget {
                    label: title.into(),
                    tab: is_tab,
                    hint: Some(CommandHint::new(&palette, title, None, &owner)),
                    ..tool(None)
                });
                let id = tab.id();
                let root = Flex::column()
                    .with_fixed_spacer(Length::px(48.0))
                    .with_fixed(tab)
                    .prepare();
                let mut harness =
                    TestHarness::create_with_size(default_property_set(), root, (720, 144));
                if hover {
                    harness.mouse_move_to(id);
                    harness.animate_ms(450);
                } else {
                    harness.focus_on(Some(id));
                }
                let hint = harness
                    .edit_widget_with_id(id, |tab| tab.ctx.get_attached_layer::<HintLayer>())
                    .expect("the rail tab shows a hint");
                let bounds = |id| {
                    let widget = harness.get_widget_with_id(id);
                    let ctx = widget.ctx();
                    ctx.window_transform().transform_rect_bbox(ctx.border_box())
                };
                let popup = harness.get_widget_with_id(hint).children()[0].id();
                assert_eq!(bounds(popup).y0, bounds(id).y1 + Space::Sm.px());
                assert!((bounds(popup).center().x - bounds(id).center().x).abs() <= 0.5);
            }
        }
    }

    #[test]
    fn an_icon_control_shows_hover_and_press() {
        let widget = NewWidget::new(tool(None));
        let id = widget.id();
        let mut harness = TestHarness::create_with_size(default_property_set(), widget, (24, 24));
        let rest = harness.render();
        harness.mouse_move_to(id);
        let hover = harness.render();
        harness.mouse_button_press(Some(PointerButton::Primary));
        let pressed = harness.render();
        assert!(
            harness.pop_action::<IconClicked>().is_none(),
            "fires on release"
        );
        assert_ne!(rest, hover);
        assert_ne!(hover, pressed);
        harness.mouse_button_release(Some(PointerButton::Primary));
        assert!(harness.pop_action::<IconClicked>().is_some());
    }
}
