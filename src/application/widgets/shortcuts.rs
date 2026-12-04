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

use masonry::accesskit::{Node, Role};
use masonry::core::keyboard::{Key, KeyState, NamedKey};
use masonry::core::{
    AccessCtx, ActionCtx, ChildrenIds, ErasedAction, EventCtx, LayoutCtx, MeasureCtx, NewWidget,
    PaintCtx, PropertiesMut, PropertiesRef, RegisterCtx, TextEvent, Widget, WidgetId, WidgetMut,
    WidgetPod,
};
use masonry::kurbo::{Axis, Point, Size};
use masonry::layout::{LenReq, Length, SizeDef};
use masonry::widgets::{ButtonPress, TextAction};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Pod, ViewCtx, WidgetView};

use crate::application::app_action::AppAction;
use crate::application::workspace::AppState;

#[path = "command_picker.rs"]
mod picker;
use crate::application::actions;
use crate::application::design::theme::Palette;
use picker::{Command, Picker};
use std::sync::Arc;

const HOST: masonry::core::WidgetTag<ShortcutHost> =
    masonry::core::WidgetTag::named("runebender-shortcuts");

/// Match the window command before an editable text area can consume the character.
pub(crate) fn picker_key(key: &str, command: bool, shift: bool, alt: bool) -> bool {
    command
        && !alt
        && ((shift && key.eq_ignore_ascii_case("p")) || (!shift && key.eq_ignore_ascii_case("k")))
}

/// Open the window's picker even when a stock text input currently owns focus.
pub(crate) fn open_picker(root: &mut masonry::app::RenderRoot) -> bool {
    if root.get_widget_with_tag(HOST).is_none() {
        return false;
    }
    let previous = root.focused_widget();
    let input = root.edit_widget_with_tag(HOST, |mut host| {
        if let Some(picker) = &host.widget.picker {
            return Some(picker.search);
        }
        let input = host.widget.begin_picker(previous)?;
        host.ctx
            .get_mut(&mut host.widget.inner)
            .ctx
            .set_disabled(true);
        host.ctx.children_changed();
        Some(input)
    });
    input.is_some_and(|id| root.focus_on(Some(id)))
}

pub(crate) struct ShortcutHost {
    picker: Option<Picker>,
    palette: Option<Arc<Palette>>,
    commands: Vec<Command>,
    inner: WidgetPod<dyn Widget>,
}

impl ShortcutHost {
    pub(crate) fn new(child: NewWidget<impl Widget + ?Sized>) -> Self {
        Self {
            inner: child.erased().to_pod(),
            palette: None,
            picker: None,
            commands: Vec::new(),
        }
    }

    fn begin_picker(&mut self, previous: Option<WidgetId>) -> Option<WidgetId> {
        let picker = Picker::new(&self.commands, self.palette.as_ref()?, previous);
        let input = picker.search;
        self.picker = Some(picker);
        Some(input)
    }

    fn sync(&mut self, app: &AppState) {
        self.palette = Some(app.active_palette().clone());
        self.commands = actions::actions()
            .iter()
            .filter(|entry| entry.enabled(app))
            .map(|entry| Command {
                menu: entry.menu,
                title: entry.title,
                action: entry.action,
            })
            .collect();
    }

    pub(crate) fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, dyn Widget> {
        this.ctx.get_mut(&mut this.widget.inner)
    }
}

impl Widget for ShortcutHost {
    type Action = AppAction;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.inner);
        if let Some(picker) = &mut self.picker {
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
            let inset = crate::application::design::Space::Md.px();
            let width = (size.width - inset * 2.0).clamp(0.0, 440.0);
            let available = Size::new(width, (size.height - inset * 2.0).max(0.0));
            let fitted =
                ctx.compute_size(&mut picker.panel, SizeDef::fit(available), available.into());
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
        let command = key.modifiers.meta() || key.modifiers.ctrl();
        let opens_picker = matches!(&key.key, Key::Character(value) if picker_key(value, command, key.modifiers.shift(), key.modifiers.alt()));
        if self.picker.is_none()
            && opens_picker
            && key.state == KeyState::Down
            && let Some(input) = self.begin_picker(ctx.focus_target_id())
        {
            ctx.mutate_child_later(&mut self.inner, |mut child| child.ctx.set_disabled(true));
            ctx.set_focus(input);
            ctx.children_changed();
            ctx.set_handled();
            return;
        }
        if let Some(picker) = &self.picker {
            if key.state == KeyState::Down {
                match &key.key {
                    Key::Named(NamedKey::Escape) => {
                        let previous = picker.previous_focus;
                        let picker = self.picker.take().expect("open picker");
                        ctx.remove_child(picker.panel);
                        ctx.mutate_child_later(&mut self.inner, |mut child| {
                            child.ctx.set_disabled(false);
                        });
                        if let Some(id) = previous {
                            ctx.set_focus(id);
                        }
                    }
                    Key::Named(NamedKey::Tab | NamedKey::ArrowDown | NamedKey::ArrowUp) => {
                        let ids: Vec<_> = std::iter::once(picker.search)
                            .chain(picker.buttons.iter().map(|(id, _)| *id))
                            .collect();
                        let current = ids
                            .iter()
                            .position(|id| Some(*id) == ctx.focus_target_id())
                            .unwrap_or(0);
                        let previous =
                            key.key == Key::Named(NamedKey::ArrowUp) || key.modifiers.shift();
                        let next = if previous {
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
            ctx.submit_action::<AppAction>(action);
            ctx.set_handled();
            return;
        }
        if key.state != KeyState::Down {
            return;
        }
        if let Some(action) = actions::action_for_key(&key.key, key.modifiers) {
            ctx.submit_action::<AppAction>(action);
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
                    Some(*action)
                }
                Some(TextAction::Cancelled) => None,
                _ => return,
            }
        } else if action.is::<ButtonPress>() {
            let Some((_, action)) = picker.buttons.iter().find(|(id, _)| *id == source) else {
                return;
            };
            Some(*action)
        } else {
            return;
        };
        let picker = self.picker.take().expect("open picker");
        if let Some(id) = picker.previous_focus {
            ctx.set_focus(id);
        }
        ctx.remove_child(picker.panel);
        ctx.mutate_child_later(&mut self.inner, |mut child| child.ctx.set_disabled(false));
        if let Some(action) = chosen {
            ctx.submit_action::<AppAction>(action);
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
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        std::iter::once(self.inner.id())
            .chain(self.picker.iter().map(|p| p.panel.id()))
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
            return match message.take_message::<AppAction>() {
                Some(action) => {
                    if actions::action_enabled(*action, app) {
                        app.dispatch(*action);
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
mod tests {
    use super::*;
    use crate::application::workspace::Tool;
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
        let (mut harness, button) = harness();
        harness.edit_root_widget(|root| {
            root.widget.palette = Some(Arc::new(Palette::load("gray")));
            root.widget.commands = vec![
                Command {
                    menu: "File",
                    title: "Save",
                    action: AppAction::Save,
                },
                Command {
                    menu: "View",
                    title: "Zoom to Fit",
                    action: AppAction::ZoomToFit,
                },
            ];
        });
        harness.focus_on(Some(button));
        harness.process_text_event(key(Key::Character("k".into()), true));
        let input = harness
            .edit_root_widget(|root| root.widget.picker.as_ref().expect("open palette").search);
        assert_eq!(harness.focused_widget_id(), Some(input));
        for c in ["z", "f", "i", "t"] {
            harness.process_text_event(key(Key::Character(c.into()), false));
        }
        harness.process_text_event(key(Key::Named(NamedKey::Enter), false));
        assert_eq!(
            harness
                .pop_action::<AppAction>()
                .expect("selected command")
                .0,
            AppAction::ZoomToFit
        );
        assert_eq!(harness.focused_widget_id(), Some(button));
    }

    #[test]
    fn cmd_s_dispatches_save_even_though_button_is_focused() {
        let (mut harness, button_id) = harness();
        harness.focus_on(Some(button_id));
        harness.process_text_event(key(Key::Character("s".into()), true));
        let action = harness.pop_action::<AppAction>();
        assert_eq!(action.map(|(a, _)| a), Some(AppAction::Save));
    }

    #[test]
    fn tool_letter_dispatches_tool() {
        let (mut harness, button_id) = harness();
        harness.focus_on(Some(button_id));
        harness.process_text_event(key(Key::Character("p".into()), false));
        let action = harness.pop_action::<AppAction>();
        assert_eq!(action.map(|(a, _)| a), Some(AppAction::Tool(Tool::Pen)));
    }

    #[test]
    fn escape_dispatches_overview() {
        let (mut harness, button_id) = harness();
        harness.focus_on(Some(button_id));
        harness.process_text_event(key(Key::Named(NamedKey::Escape), false));
        let action = harness.pop_action::<AppAction>();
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
        let down = harness.pop_action::<AppAction>();
        assert_eq!(
            down.map(|(action, _)| action),
            Some(AppAction::BeginSpacePan)
        );

        harness.process_text_event(key_with_state(
            Key::Character(" ".into()),
            false,
            KeyState::Up,
        ));
        let up = harness.pop_action::<AppAction>();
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
            assert!(action.downcast_ref::<AppAction>().is_none());
        }
    }
}
