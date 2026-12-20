// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A window-level shortcut host.
//!
//! Masonry routes key events to the focused widget, then bubbles them up
//! the ancestor chain until one calls `set_handled`. This widget wraps the
//! whole app, so it receives any key the focused widget did not consume,
//! matches it against a keymap, and submits an app-level action. That is
//! how Cmd+S and tool shortcuts work regardless of what has focus.
//!
//! Xilem does not yet provide an application-level keymap layer, so this
//! widget keeps the behavior at the root of Runebender's view tree.

use masonry::accesskit::{Node, NodeId, Role};
use masonry::core::keyboard::{Key, KeyState, Modifiers, NamedKey};
use masonry::core::{
    AccessCtx, ActionCtx, ChildrenIds, ErasedAction, EventCtx, LayoutCtx, MeasureCtx, NewWidget,
    PaintCtx, PropertiesMut, PropertiesRef, RegisterCtx, TextEvent, Widget, WidgetId, WidgetMut,
    WidgetPod,
};
use masonry::kurbo::{Axis, Point, Size};
use masonry::layout::{LenDef, LenReq, Length, SizeDef};
use masonry::widgets::{ButtonPress, TextAction};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx, WidgetView};

use crate::application::command::AppAction;
use crate::application::state::workspace::AppState;

#[path = "command_picker.rs"]
mod picker;
use crate::application::command::palette::Context;
use crate::application::command::registry::{self, Entry as Command};
use crate::application::design::theme::Palette;
use crate::application::menus;
use picker::{Choice, Picker};
use std::sync::Arc;

const HOST: masonry::core::WidgetTag<ShortcutHost> =
    masonry::core::WidgetTag::named("runebender-shortcuts");

/// Ensure window-level shortcuts still receive keys when no control has focus.
pub(crate) fn sync_focus_fallback(root: &mut masonry::app::RenderRoot) -> bool {
    root.get_widget_with_tag(HOST)
        .map(|host| host.id())
        .is_some_and(|id| root.set_focus_fallback(Some(id)))
}

/// Keys that the window handles before Masonry delivers them to its focused text area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerKey {
    Open,
    Next,
    Previous,
}

impl PickerKey {
    pub(crate) fn for_key(key: &str, modifiers: Modifiers, primary: Modifiers) -> Option<Self> {
        let modifiers =
            modifiers & (Modifiers::META | Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::ALT);
        match key {
            "ArrowDown" if modifiers.is_empty() => Some(Self::Next),
            "ArrowUp" if modifiers.is_empty() => Some(Self::Previous),
            k if k.eq_ignore_ascii_case(registry::OPEN_KEY) && modifiers == primary => {
                Some(Self::Open)
            }
            p if p.eq_ignore_ascii_case(registry::ALTERNATE_KEY)
                && modifiers == (primary | Modifiers::SHIFT) =>
            {
                Some(Self::Open)
            }
            _ => None,
        }
    }

    pub(crate) fn handle(self, root: &mut masonry::app::RenderRoot) -> bool {
        if root
            .get_widget_with_tag(HOST)
            .is_none_or(|host| self != Self::Open && host.picker.is_none())
        {
            return false;
        }
        let focused = root.focused_widget();
        let target = root.edit_widget_with_tag(HOST, |host| self.focus_target(host, focused));
        target.is_some_and(|id| root.focus_on(Some(id)))
    }

    fn focus_target(
        self,
        mut host: WidgetMut<'_, ShortcutHost>,
        focused: Option<WidgetId>,
    ) -> Option<WidgetId> {
        match self {
            Self::Open => {
                if let Some(picker) = &host.widget.picker {
                    return Some(picker.search);
                }
                let input = host.widget.begin_picker(focused)?;
                host.ctx.children_changed();
                Some(input)
            }
            Self::Next | Self::Previous => {
                let picker = host.widget.picker.as_ref()?;
                let count = picker.buttons.len();
                if count == 0 {
                    return Some(picker.search);
                }
                // Enter in the search field selects the first match.
                // Start there when the user moves to another result with an arrow.
                let current = picker
                    .buttons
                    .iter()
                    .position(|(id, _)| Some(*id) == focused)
                    .unwrap_or(0);
                let next = if self == Self::Previous {
                    (current + count - 1) % count
                } else {
                    (current + 1) % count
                };
                Some(picker.buttons[next].0)
            }
        }
    }
}

pub(crate) struct ShortcutHost {
    picker: Option<Picker>,
    palette: Option<Arc<Palette>>,
    commands: Vec<Command>,
    context: Option<Box<dyn Fn() -> Context>>,
    content_node: NodeId,
    inner: WidgetPod<dyn Widget>,
}

impl ShortcutHost {
    pub(crate) fn new(child: NewWidget<impl Widget + ?Sized>) -> Self {
        Self {
            inner: child.erased().to_pod(),
            content_node: AccessCtx::next_node_id(),
            palette: None,
            picker: None,
            commands: Vec::new(),
            context: None,
        }
    }

    fn begin_picker(&mut self, previous: Option<WidgetId>) -> Option<WidgetId> {
        let picker = Picker::new(
            &self.commands,
            self.palette.as_ref()?,
            previous,
            self.context.as_ref().map(|f| f()).unwrap_or_default(),
        );
        let input = picker.search;
        self.picker = Some(picker);
        Some(input)
    }

    fn sync(&mut self, app: &AppState) {
        self.context = app.palette_context();
        self.palette = Some(app.active_palette().clone());
        self.commands = menus::actions()
            .iter()
            .filter(|entry| entry.action != AppAction::CommandPalette && entry.enabled(app))
            .copied()
            .collect();
    }

    pub(crate) fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, dyn Widget> {
        this.ctx.get_mut(&mut this.widget.inner)
    }
}

impl Widget for ShortcutHost {
    type Action = Choice;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.inner);
        if let Some(picker) = &mut self.picker {
            ctx.register_child(&mut picker.backdrop);
            ctx.register_child(&mut picker.panel);
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        _len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        ctx.redirect_measurement(&mut self.inner, axis, cross_length)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        ctx.run_layout(&mut self.inner, size);
        ctx.place_child(&mut self.inner, Point::ORIGIN);
        ctx.derive_baselines(&self.inner);
        if let Some(picker) = &mut self.picker {
            ctx.run_layout(&mut picker.backdrop, size);
            ctx.place_child(&mut picker.backdrop, Point::ORIGIN);
            let inset = crate::application::design::Space::Md.px();
            let width = (size.width - inset * 2.0).clamp(0.0, 440.0);
            let available = Size::new(width, (size.height - inset * 2.0).max(0.0));
            let fitted = ctx.compute_size(
                &mut picker.panel,
                SizeDef::new(LenDef::Fixed(Length::px(width)), LenDef::MaxContent),
                available.into(),
            );
            ctx.run_layout(
                &mut picker.panel,
                Size::new(width, fitted.height.min(available.height)),
            );
            ctx.place_child(
                &mut picker.panel,
                Point::new((size.width - width) * 0.5, inset),
            );
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        let TextEvent::Keyboard(key) = event else {
            return;
        };
        if let Some(picker) = &self.picker {
            if key.state == KeyState::Down {
                match &key.key {
                    Key::Named(NamedKey::Escape) => {
                        let previous = picker.previous_focus;
                        let picker = self.picker.take().expect("open picker");
                        ctx.remove_child(picker.panel);
                        ctx.remove_child(picker.backdrop);
                        if let Some(id) = previous {
                            ctx.set_focus(id);
                        }
                    }
                    Key::Named(NamedKey::Tab) => {
                        let ids: Vec<_> = std::iter::once(picker.search)
                            .chain(picker.buttons.iter().map(|(id, _)| *id))
                            .collect();
                        let current = ids
                            .iter()
                            .position(|id| Some(*id) == ctx.focus_target_id())
                            .unwrap_or(0);
                        let next = if key.modifiers.shift() {
                            (current + ids.len() - 1) % ids.len()
                        } else {
                            (current + 1) % ids.len()
                        };
                        ctx.set_focus(ids[next]);
                    }
                    _ => {}
                }
            }
            ctx.set_handled();
            return;
        }
        let unmodified_space = matches!(&key.key, Key::Character(value) if value == " ")
            && !key.modifiers.meta()
            && !key.modifiers.ctrl()
            && !key.modifiers.alt();
        if unmodified_space {
            // A held key repeats. One action starts the pan, and a repeat changes nothing, so
            // it must not rebuild the view tree for each one.
            if key.repeat && key.state == KeyState::Down {
                ctx.set_handled();
                return;
            }
            let action = match key.state {
                KeyState::Down => AppAction::BeginSpacePan,
                KeyState::Up => AppAction::EndSpacePan,
            };
            ctx.submit_action::<Choice>(action);
            ctx.set_handled();
            return;
        }
        if key.state != KeyState::Down {
            return;
        }
        if let Some(action) = menus::action_for_key(&key.key, key.modifiers) {
            ctx.submit_action::<Choice>(action);
            ctx.set_handled();
        }
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &masonry::core::PointerEvent,
    ) {
        if matches!(event, masonry::core::PointerEvent::Down(_))
            && self
                .picker
                .as_ref()
                .is_some_and(|picker| ctx.target() == picker.backdrop.id())
        {
            let picker = self.picker.take().expect("open picker");
            if let Some(id) = picker.previous_focus {
                ctx.set_focus(id);
            }
            ctx.remove_child(picker.panel);
            ctx.remove_child(picker.backdrop);
            ctx.set_handled();
        }
    }

    fn on_action(
        &mut self,
        ctx: &mut ActionCtx<'_>,
        _: &mut PropertiesMut<'_>,
        action: &ErasedAction,
        source: WidgetId,
    ) {
        if action.downcast_ref::<AppAction>() == Some(&AppAction::CommandPalette) {
            if self.picker.is_none()
                && let Some(id) = self.begin_picker(ctx.focus_target_id())
            {
                ctx.children_changed();
                ctx.set_focus(id);
            }
            ctx.set_handled();
            return;
        }
        let Some(picker) = &self.picker else {
            return;
        };
        let chosen = if source == picker.search {
            match action.downcast_ref::<TextAction>() {
                Some(TextAction::Changed(query)) => {
                    let query = query.clone();
                    ctx.mutate_self_later(move |mut host| {
                        let mut host = host.downcast::<Self>();
                        if let Some(picker) = &mut host.widget.picker
                            && let Some(pal) = &host.widget.palette
                        {
                            picker.filter(
                                &mut host.ctx,
                                &query,
                                &host.widget.commands,
                                pal.typography.body_size,
                            );
                        }
                    });
                    ctx.set_handled();
                    return;
                }
                Some(TextAction::Entered(query)) => {
                    let Some((_, action)) =
                        picker.buttons.first().filter(|_| !query.trim().is_empty())
                    else {
                        ctx.set_handled();
                        return;
                    };
                    Some(action.clone())
                }
                Some(TextAction::Cancelled) => None,
                _ => return,
            }
        } else if action.is::<ButtonPress>() {
            let Some((_, action)) = picker.buttons.iter().find(|(id, _)| *id == source) else {
                return;
            };
            Some(action.clone())
        } else {
            return;
        };
        let picker = self.picker.take().expect("open picker");
        if let Some(id) = picker.previous_focus {
            ctx.set_focus(id);
        }
        ctx.remove_child(picker.panel);
        ctx.remove_child(picker.backdrop);
        if let Some(action) = chosen {
            ctx.submit_action::<Choice>(action);
        }
        ctx.set_handled();
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut masonry::imaging::Painter<'_>,
    ) {
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        // Keep every mounted widget reachable in incremental AccessKit updates.
        // Hiding the editor's parent removes its controls from navigation while the picker is open.
        let mut content = Node::new(Role::GenericContainer);
        content.set_children(vec![self.inner.id().into()]);
        let mut children = vec![self.content_node];
        if let Some(picker) = &self.picker {
            content.set_hidden();
            children.extend([
                NodeId::from(picker.backdrop.id()),
                NodeId::from(picker.panel.id()),
            ]);
        }
        ctx.tree_update().nodes.push((self.content_node, content));
        node.set_children(children);
    }

    fn children_ids(&self) -> ChildrenIds {
        std::iter::once(self.inner.id())
            .chain(
                self.picker
                    .iter()
                    .flat_map(|p| [p.backdrop.id(), p.panel.id()]),
            )
            .collect()
    }
}

// ---------------------------------------------------------------------------
// View wrapper (single reactive child, following `sized_box`).

pub(crate) struct ShortcutHostView<V> {
    inner: V,
}

pub(crate) fn shortcut_host<V: WidgetView<AppState>>(inner: V) -> ShortcutHostView<V> {
    ShortcutHostView { inner }
}

impl<V> ViewMarker for ShortcutHostView<V> {}
impl<V> View<AppState, (), ViewCtx> for ShortcutHostView<V>
where
    V: WidgetView<AppState>,
{
    type Element = Pod<ShortcutHost>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app: &mut AppState) -> (Self::Element, Self::ViewState) {
        let (child, child_state) = self.inner.build(ctx, app);
        let mut widget = ShortcutHost::new(child.new_widget);
        widget.sync(app);
        let mut pod = ctx.with_action_widget(|ctx| ctx.create_pod(widget));
        pod.new_widget = pod.new_widget.with_tag(HOST);
        (pod, child_state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut AppState,
    ) {
        element.widget.sync(app);
        let mut child = ShortcutHost::child_mut(&mut element);
        self.inner
            .rebuild(&prev.inner, view_state, ctx, child.downcast(), app);
    }

    fn teardown(
        &self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        let mut child = ShortcutHost::child_mut(&mut element);
        self.inner.teardown(view_state, ctx, child.downcast());
    }

    fn message(
        &self,
        view_state: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut AppState,
    ) -> MessageResult<()> {
        if message.remaining_path().is_empty() {
            return match message.take_message::<Choice>() {
                Some(choice) => {
                    match *choice {
                        Choice::Menu(action) if menus::action_enabled(action, app) => {
                            app.dispatch(action);
                        }
                        Choice::Typed(op, target) => {
                            if let Some(workspace) = &mut app.workspace {
                                workspace.run_palette(op, target);
                            }
                        }
                        _ => {}
                    }
                    MessageResult::Action(())
                }
                None => MessageResult::Stale,
            };
        }
        let mut child = ShortcutHost::child_mut(&mut element);
        self.inner
            .message(view_state, message, child.downcast(), app)
    }
}

#[cfg(test)]
pub(crate) fn menu_action(
    harness: &mut masonry_testing::TestHarness<ShortcutHost>,
) -> Option<(AppAction, WidgetId)> {
    harness
        .pop_action::<Choice>()
        .map(|(choice, id)| match choice {
            Choice::Menu(action) => (action, id),
            _ => panic!("expected a menu command"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::state::workspace::Tool;
    use masonry::core::keyboard::{Code, Key, KeyState, KeyboardEvent, Modifiers, NamedKey};
    use masonry::core::{NewWidget, TextEvent};
    use masonry::properties::Dimensions;
    use masonry::theme::default_property_set;
    use masonry::widgets::{Button, Label, TextArea};
    use masonry_testing::TestHarness;

    fn key_with_state(k: Key, cmd: bool, state: KeyState) -> TextEvent {
        let mut modifiers = Modifiers::empty();
        modifiers.set(Modifiers::META, cmd);
        TextEvent::Keyboard(KeyboardEvent {
            state,
            key: k,
            code: Code::Unidentified,
            modifiers,
            ..KeyboardEvent::default()
        })
    }

    fn key(k: Key, cmd: bool) -> TextEvent {
        key_with_state(k, cmd, KeyState::Down)
    }

    fn harness() -> (TestHarness<ShortcutHost>, WidgetId) {
        // A focusable child (Button) so key events route and bubble to the host.
        let button = Button::new(Label::new("x").prepare());
        let button = NewWidget::new(button);
        let button_id = button.id();
        let host = ShortcutHost::new(button)
            .prepare()
            .with_props(Dimensions::MAX);
        let harness = TestHarness::create_with_size(default_property_set(), host, (100, 40));
        (harness, button_id)
    }

    #[test]
    fn command_search_takes_focus_and_runs_the_first_match() {
        use masonry::app::{RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy};
        use std::cell::Cell;
        use std::rc::Rc;
        let field = masonry::widgets::TextInput::new("Do not edit");
        let previous = field.area_pod().id();
        let mut host = ShortcutHost::new(field.prepare());
        host.palette = Some(Arc::new(Palette::load("gray")));
        host.commands = vec![
            Command {
                accelerator: None,
                menu: "File",
                title: "Save",
                action: AppAction::Save,
            },
            Command {
                accelerator: None,
                menu: "View",
                title: "Zoom to Fit",
                action: AppAction::ZoomToFit,
            },
        ];
        let chosen = Rc::new(Cell::new(None));
        let received = chosen.clone();
        let mut root = RenderRoot::new(
            host.prepare().with_tag(HOST),
            move |signal| {
                if let RenderRootSignal::Action(action, _) = signal
                    && let Some(Choice::Menu(action)) = action.downcast_ref::<Choice>()
                {
                    received.set(Some(*action));
                }
            },
            RenderRootOptions {
                default_properties: Arc::new(default_property_set()),
                use_system_fonts: false,
                size_policy: WindowSizePolicy::User,
                size: (480, 360).into(),
                scale_factor: 1.0,
                test_font: None,
            },
        );
        assert!(root.focus_on(Some(previous)));
        assert!(PickerKey::Open.handle(&mut root));
        let input = root
            .get_widget_with_tag(HOST)
            .expect("host")
            .picker
            .as_ref()
            .expect("open palette")
            .search;
        assert_eq!(root.focused_widget(), Some(input));
        for c in ["z", "f", "i", "t"] {
            root.handle_text_event(key(Key::Character(c.into()), false));
        }
        root.handle_text_event(key(Key::Named(NamedKey::Enter), false));
        assert_eq!(chosen.get(), Some(AppAction::ZoomToFit));
        assert_eq!(root.focused_widget(), Some(previous));
    }

    #[test]
    fn picker_shortcuts_require_only_the_platform_primary_modifier() {
        for (primary, other) in [
            (Modifiers::META, Modifiers::CONTROL),
            (Modifiers::CONTROL, Modifiers::META),
        ] {
            for (key, extra) in [("k", Modifiers::empty()), ("P", Modifiers::SHIFT)] {
                assert_eq!(
                    PickerKey::for_key(key, primary | extra, primary),
                    Some(PickerKey::Open)
                );
                assert_eq!(PickerKey::for_key(key, other | extra, primary), None);
                assert_eq!(
                    PickerKey::for_key(key, primary | other | extra, primary),
                    None
                );
                assert_eq!(
                    PickerKey::for_key(key, primary | Modifiers::ALT | extra, primary),
                    None
                );
            }
        }
    }

    #[test]
    fn picker_arrow_down_then_enter_invokes_the_second_filtered_match() {
        let field = masonry::widgets::TextInput::new("untouched");
        let original = field.area_pod().id();
        let mut host = ShortcutHost::new(field.prepare());
        host.palette = Some(Arc::new(Palette::load("gray")));
        host.commands = vec![
            Command {
                accelerator: None,
                menu: "Edit",
                title: "Undo",
                action: AppAction::Undo,
            },
            Command {
                accelerator: None,
                menu: "File",
                title: "Save",
                action: AppAction::Save,
            },
            Command {
                accelerator: None,
                menu: "File",
                title: "Save As",
                action: AppAction::SaveAs,
            },
        ];
        let mut harness =
            TestHarness::create_with_size(default_property_set(), host.prepare(), (480, 360));
        harness.focus_on(Some(original));
        // Use the window's picker dispatch before sending remaining events to the focused widget.
        fn press(harness: &mut TestHarness<ShortcutHost>, key: Key, modifiers: Modifiers) {
            if let Some(command) = PickerKey::for_key(&key.to_string(), modifiers, Modifiers::META)
            {
                let focused = harness.focused_widget_id();
                if let Some(id) =
                    harness.edit_root_widget(|host| command.focus_target(host, focused))
                {
                    harness.focus_on(Some(id));
                    return;
                }
            }
            for state in [KeyState::Down, KeyState::Up] {
                harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
                    key: key.clone(),
                    state,
                    modifiers,
                    ..Default::default()
                }));
            }
        }
        press(&mut harness, Key::Character("k".into()), Modifiers::META);
        harness.keyboard_type_chars("save");
        press(
            &mut harness,
            Key::Named(NamedKey::ArrowDown),
            Modifiers::empty(),
        );
        press(
            &mut harness,
            Key::Named(NamedKey::Enter),
            Modifiers::empty(),
        );
        assert_eq!(
            menu_action(&mut harness).map(|(action, _)| action),
            Some(AppAction::SaveAs)
        );
        assert_eq!(harness.focused_widget_id(), Some(original));
    }

    #[test]
    fn cmd_s_dispatches_save_even_though_button_is_focused() {
        let (mut harness, button_id) = harness();
        harness.focus_on(Some(button_id));
        harness.process_text_event(key(Key::Character("s".into()), true));
        let action = menu_action(&mut harness);
        assert_eq!(action.map(|(a, _)| a), Some(AppAction::Save));
    }

    #[test]
    fn tool_letter_dispatches_tool() {
        let (mut harness, button_id) = harness();
        harness.focus_on(Some(button_id));
        harness.process_text_event(key(Key::Character("p".into()), false));
        let action = menu_action(&mut harness);
        assert_eq!(action.map(|(a, _)| a), Some(AppAction::Tool(Tool::Pen)));
    }

    #[test]
    fn tool_letter_dispatches_tool_when_no_widget_is_focused() {
        use masonry::app::{RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy};
        use std::cell::Cell;
        use std::rc::Rc;

        let button = Button::new(Label::new("ok").prepare()).prepare();
        let host = ShortcutHost::new(button).prepare().with_tag(HOST);
        let received = Rc::new(Cell::new(None));
        let received_cb = received.clone();
        let mut root = RenderRoot::new(
            host,
            move |signal| {
                if let RenderRootSignal::Action(action, _) = signal
                    && let Some(Choice::Menu(action)) = action.downcast_ref::<Choice>()
                {
                    received_cb.set(Some(*action));
                }
            },
            RenderRootOptions {
                default_properties: Arc::new(default_property_set()),
                use_system_fonts: false,
                size_policy: WindowSizePolicy::User,
                size: (240, 120).into(),
                scale_factor: 1.0,
                test_font: None,
            },
        );
        assert!(sync_focus_fallback(&mut root));
        assert_eq!(root.focused_widget(), None);
        root.handle_text_event(key(Key::Character("i".into()), false));
        assert_eq!(received.get(), Some(AppAction::Tool(Tool::Interpolation)));
    }

    #[test]
    fn escape_dispatches_overview() {
        let (mut harness, button_id) = harness();
        harness.focus_on(Some(button_id));
        harness.process_text_event(key(Key::Named(NamedKey::Escape), false));
        let action = menu_action(&mut harness);
        assert_eq!(action.map(|(a, _)| a), Some(AppAction::Overview));
    }

    #[test]
    fn space_press_and_release_dispatch_temporary_pan_actions() {
        let (mut harness, _) = harness();
        harness.focus_on(Some(harness.root_id()));
        harness.process_text_event(key_with_state(
            Key::Character(" ".into()),
            false,
            KeyState::Down,
        ));
        let down = menu_action(&mut harness);
        assert_eq!(
            down.map(|(action, _)| action),
            Some(AppAction::BeginSpacePan)
        );

        harness.process_text_event(key_with_state(
            Key::Character(" ".into()),
            false,
            KeyState::Up,
        ));
        let up = menu_action(&mut harness);
        assert_eq!(up.map(|(action, _)| action), Some(AppAction::EndSpacePan));
    }

    #[test]
    fn focused_text_area_consumes_editing_shortcuts_before_the_host() {
        let area = NewWidget::new(TextArea::new_editable("hello"));
        let area_id = area.id();
        let host = ShortcutHost::new(area)
            .prepare()
            .with_props(Dimensions::MAX);
        let mut harness = TestHarness::create_with_size(default_property_set(), host, (160, 40));
        harness.focus_on(Some(area_id));

        harness.process_text_event(key(Key::Character("a".into()), true));

        while let Some((action, _)) = harness.pop_action_erased() {
            assert!(action.downcast_ref::<Choice>().is_none());
        }
    }
}
