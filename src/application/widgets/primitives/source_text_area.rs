// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A multiline source editor with bounded local text history.
//!
//! The pinned Masonry text area treats modified `z` and `y` keys as ordinary text.
//! This leaf owns the upstream text area value directly, handles those two shortcuts first, and
//! delegates all other editing, IME, selection, accessibility, layout, and painting behavior.

use std::any::TypeId;
use std::collections::VecDeque;
use std::marker::PhantomData;

use masonry::accesskit::{Node, Role};
use masonry::core::keyboard::{Key, KeyState, Modifiers};
use masonry::core::{
    AccessCtx, AccessEvent, ChildrenIds, CursorIcon, EventCtx, LayoutCtx, MeasureCtx, PaintCtx,
    PointerEvent, PropertiesMut, PropertiesRef, QueryCtx, RegisterCtx, StyleProperty, TextEvent,
    Update, UpdateCtx, Widget, WidgetMut,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Axis, Point, Size};
use masonry::layout::{LenReq, Length};
use masonry::parley::{FontFamily, FontFamilyName, GenericFamily};
use masonry::properties::ContentColor;
use masonry::widgets::{InsertNewline, TextAction, TextArea};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Color, Pod, ViewCtx};

type Callback<State, Action> = Box<dyn Fn(&mut State, String) -> Action + Send + Sync + 'static>;

const MAX_HISTORY_STEPS: usize = 64;
const MAX_HISTORY_BYTES: usize = 1024 * 1024;

/// Build a multiline, monospace editor for code or structured parameters.
pub(crate) fn source_text_area<F, State, Action>(
    contents: String,
    size: f32,
    on_changed: F,
) -> SourceTextAreaView<State, Action>
where
    F: Fn(&mut State, String) -> Action + Send + Sync + 'static,
    State: 'static,
{
    SourceTextAreaView {
        contents,
        size,
        on_changed: Box::new(on_changed),
        text_color: None,
        accessibility_name: None,
        phantom: PhantomData,
    }
}

/// Reactive view for [`SourceTextArea`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub(crate) struct SourceTextAreaView<State: 'static, Action> {
    contents: String,
    size: f32,
    on_changed: Callback<State, Action>,
    text_color: Option<Color>,
    accessibility_name: Option<&'static str>,
    phantom: PhantomData<fn(State) -> Action>,
}

impl<State: 'static, Action: 'static> SourceTextAreaView<State, Action> {
    /// Set the editable text color.
    pub(crate) fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Give the focused editor the same accessible name as its visible caption.
    pub(crate) fn accessibility_name(mut self, name: &'static str) -> Self {
        self.accessibility_name = (!name.is_empty()).then_some(name);
        self
    }
}

impl<State: 'static, Action> ViewMarker for SourceTextAreaView<State, Action> {}

impl<State: 'static, Action: 'static> View<State, Action, ViewCtx>
    for SourceTextAreaView<State, Action>
{
    type Element = Pod<SourceTextArea>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        let mut props = masonry::core::PropertySet::new();
        if let Some(color) = self.text_color {
            props.insert(ContentColor { color });
        }
        let mut editor = SourceTextArea::new(&self.contents, self.size);
        editor.accessibility_name = self.accessibility_name;
        let pod = Pod::new_with_props(editor, props);
        ctx.record_action_source(pod.new_widget.id());
        (pod, ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        _: &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
        if self.text_color != prev.text_color {
            if let Some(color) = self.text_color {
                element.insert_prop(ContentColor { color });
            } else {
                element.remove_prop::<ContentColor>();
            }
        }
        if self.accessibility_name != prev.accessibility_name {
            element.widget.accessibility_name = self.accessibility_name;
            element.ctx.request_accessibility_update();
        }
        if self.size != prev.size {
            // The upstream builder owns its editor; move it through the style change to retain the caret, selection, and undo history.
            let editor = std::mem::replace(&mut element.widget.inner, TextArea::new_editable(""));
            element.widget.inner = editor.with_style(StyleProperty::FontSize(self.size));
            element.widget.text_size = self.size;
            element.ctx.request_layout();
        }
        SourceTextArea::replace_external_content(&mut element, &self.contents);
    }

    fn teardown(
        &self,
        _: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        _: &mut Self::ViewState,
        message: &mut MessageCtx,
        _: Mut<'_, Self::Element>,
        state: &mut State,
    ) -> MessageResult<Action> {
        debug_assert!(
            message.remaining_path().is_empty(),
            "source editor is a leaf view"
        );
        match message.take_message::<TextAction>() {
            Some(action) => match *action {
                TextAction::Changed(text) => MessageResult::Action((self.on_changed)(state, text)),
                TextAction::Entered(_) | TextAction::Cancelled => MessageResult::Stale,
            },
            None => MessageResult::Stale,
        }
    }
}

/// An upstream text area with source-editor shortcut filtering at the focused leaf.
pub(crate) struct SourceTextArea {
    inner: TextArea<true>,
    text_size: f32,
    history: TextHistory,
    accessibility_name: Option<&'static str>,
}

impl SourceTextArea {
    /// Create a no-wrap multiline editor at the theme’s body size.
    pub(crate) fn new(contents: &str, text_size: f32) -> Self {
        Self {
            inner: Self::text_area(contents, text_size),
            text_size,
            history: TextHistory::default(),
            accessibility_name: None,
        }
    }

    fn text_area(contents: &str, text_size: f32) -> TextArea<true> {
        TextArea::new_editable(contents)
            .with_insert_newline(InsertNewline::OnEnter)
            .with_word_wrap(false)
            .with_style(StyleProperty::FontSize(text_size))
            .with_style(StyleProperty::FontFamily(FontFamily::Single(
                FontFamilyName::Generic(GenericFamily::Monospace),
            )))
    }

    /// Replace a genuinely external value while leaving matching reactive rebuilds untouched.
    ///
    /// Matching text retains the upstream editor, including its cursor, selection, and styles.
    /// A different external value intentionally resets those transient editing details.
    pub(crate) fn replace_external_content(this: &mut WidgetMut<'_, Self>, contents: &str) {
        if this.widget.inner.text() != contents {
            this.widget.inner = Self::text_area(contents, this.widget.text_size);
            this.widget.history.clear();
            this.ctx.request_layout();
            this.ctx.request_render();
        }
    }

    fn contents(&self) -> String {
        self.inner.text().into_iter().collect()
    }

    fn restore_history(&mut self, ctx: &mut EventCtx<'_>, action: TextHistoryAction) {
        let current = self.contents();
        let replacement = match action {
            TextHistoryAction::Undo => self.history.undo(current),
            TextHistoryAction::Redo => self.history.redo(current),
        };
        let Some(replacement) = replacement else {
            return;
        };
        self.inner = Self::text_area(&replacement, self.text_size);
        ctx.submit_action::<TextAction>(TextAction::Changed(replacement));
        ctx.request_layout();
        ctx.request_render();
    }
}

#[derive(Clone, Copy)]
enum TextHistoryAction {
    Undo,
    Redo,
}

#[derive(Default)]
struct TextHistory {
    undo: VecDeque<String>,
    redo: VecDeque<String>,
    bytes: usize,
}

impl TextHistory {
    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.bytes = 0;
    }

    fn record_edit(&mut self, previous: String) {
        self.clear_redo();
        self.push_undo(previous);
    }

    fn undo(&mut self, current: String) -> Option<String> {
        let replacement = self.undo.pop_back()?;
        self.bytes = self.bytes.saturating_sub(replacement.len());
        self.push_redo(current);
        Some(replacement)
    }

    fn redo(&mut self, current: String) -> Option<String> {
        let replacement = self.redo.pop_back()?;
        self.bytes = self.bytes.saturating_sub(replacement.len());
        self.push_undo(current);
        Some(replacement)
    }

    fn clear_redo(&mut self) {
        self.bytes = self
            .bytes
            .saturating_sub(self.redo.iter().map(String::len).sum::<usize>());
        self.redo.clear();
    }

    fn push_undo(&mut self, value: String) {
        Self::push(&mut self.undo, &mut self.bytes, value);
        self.trim();
    }

    fn push_redo(&mut self, value: String) {
        Self::push(&mut self.redo, &mut self.bytes, value);
        self.trim();
    }

    fn push(stack: &mut VecDeque<String>, bytes: &mut usize, value: String) {
        if value.len() <= MAX_HISTORY_BYTES {
            *bytes = bytes.saturating_add(value.len());
            stack.push_back(value);
        }
    }

    fn trim(&mut self) {
        while self.undo.len() + self.redo.len() > MAX_HISTORY_STEPS
            || self.bytes > MAX_HISTORY_BYTES
        {
            let dropped = self.undo.pop_front().or_else(|| self.redo.pop_front());
            let Some(dropped) = dropped else {
                self.bytes = 0;
                return;
            };
            self.bytes = self.bytes.saturating_sub(dropped.len());
        }
    }
}

impl Widget for SourceTextArea {
    type Action = TextAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        self.inner.on_pointer_event(ctx, props, event);
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        if let TextEvent::Keyboard(key) = event
            && key.state == KeyState::Down
            && let Some(action) = text_history_action(&key.key, key.modifiers)
        {
            self.restore_history(ctx, action);
            ctx.set_handled();
            return;
        }
        let before = self.contents();
        self.inner.on_text_event(ctx, props, event);
        if self.inner.text() != &before {
            self.history.record_edit(before);
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        self.inner.on_access_event(ctx, props, event);
    }

    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        props: &mut PropertiesMut<'_>,
        interval: u64,
    ) {
        self.inner.on_anim_frame(ctx, props, interval);
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        self.inner.register_children(ctx);
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, props: &mut PropertiesMut<'_>, event: &Update) {
        self.inner.update(ctx, props, event);
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        self.inner.property_changed(ctx, property_type);
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross: Option<Length>,
    ) -> Length {
        self.inner.measure(ctx, props, axis, len_req, cross)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        self.inner.layout(ctx, props, size);
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        self.inner.paint(ctx, props, painter);
    }

    fn accessibility_role(&self) -> Role {
        self.inner.accessibility_role()
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        self.inner.accessibility(ctx, props, node);
        if let Some(name) = self.accessibility_name {
            node.set_label(name);
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        self.inner.children_ids()
    }

    fn accepts_focus(&self) -> bool {
        self.inner.accepts_focus()
    }

    fn accepts_text_input(&self) -> bool {
        self.inner.accepts_text_input()
    }

    fn get_cursor(&self, ctx: &QueryCtx<'_>, point: Point) -> CursorIcon {
        self.inner.get_cursor(ctx, point)
    }

    fn get_debug_text(&self) -> Option<String> {
        self.inner.get_debug_text()
    }
}

fn text_history_action(key: &Key, modifiers: Modifiers) -> Option<TextHistoryAction> {
    let action_mod = if cfg!(target_os = "macos") {
        modifiers.meta()
    } else {
        modifiers.ctrl()
    };
    if !action_mod {
        return None;
    }
    match key {
        Key::Character(character) if character.as_str().eq_ignore_ascii_case("y") => {
            Some(TextHistoryAction::Redo)
        }
        Key::Character(character) if character.as_str().eq_ignore_ascii_case("z") => {
            Some(if modifiers.shift() {
                TextHistoryAction::Redo
            } else {
                TextHistoryAction::Undo
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::app_action::AppAction;
    use crate::application::widgets::shortcuts::ShortcutHost;
    use masonry::core::keyboard::{Code, KeyboardEvent};
    use masonry::properties::Dimensions;
    use masonry::theme::default_property_set;
    use masonry_testing::TestHarness;

    fn key(key: Key, modifiers: Modifiers) -> TextEvent {
        TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key,
            code: Code::Unidentified,
            modifiers,
            ..KeyboardEvent::default()
        })
    }

    #[test]
    fn focused_source_area_has_local_bounded_history_without_font_actions() {
        let area = SourceTextArea {
            accessibility_name: Some("OpenType Feature Code"),
            ..SourceTextArea::new("", runebender::ui::theme::Typography::default().body_size)
        }
        .prepare();
        let area_id = area.id();
        let host = ShortcutHost::new(area)
            .prepare()
            .with_props(Dimensions::MAX);
        let mut harness = TestHarness::create_with_size(default_property_set(), host, (160, 40));
        harness.focus_on(Some(area_id));
        harness.redraw();
        assert_eq!(
            harness
                .access_node(area_id)
                .and_then(|node| node.label())
                .as_deref(),
            Some("OpenType Feature Code")
        );

        let mut modifiers = Modifiers::empty();
        modifiers.set(
            if cfg!(target_os = "macos") {
                Modifiers::META
            } else {
                Modifiers::CONTROL
            },
            true,
        );
        for character in ["a", "b"] {
            harness.process_text_event(key(Key::Character(character.into()), Modifiers::empty()));
            let _ = harness
                .pop_action::<TextAction>()
                .expect("typing changed text");
        }

        harness.process_text_event(key(Key::Character("z".into()), modifiers));
        assert_eq!(
            harness.pop_action::<TextAction>().map(|(action, _)| action),
            Some(TextAction::Changed("a".into()))
        );
        harness.process_text_event(key(Key::Character("y".into()), modifiers));
        assert_eq!(
            harness.pop_action::<TextAction>().map(|(action, _)| action),
            Some(TextAction::Changed("ab".into()))
        );

        harness.process_text_event(key(Key::Character("z".into()), modifiers));
        let _ = harness
            .pop_action::<TextAction>()
            .expect("undo changed text");
        harness.process_text_event(key(Key::Character("c".into()), Modifiers::empty()));
        let _ = harness
            .pop_action::<TextAction>()
            .expect("branch changed text");
        harness.process_text_event(key(Key::Character("y".into()), modifiers));
        assert!(harness.pop_action_erased().is_none(), "branch cleared redo");

        harness.edit_root_widget(|mut root| {
            let mut child = ShortcutHost::child_mut(&mut root);
            let mut area = child.downcast::<SourceTextArea>();
            SourceTextArea::replace_external_content(&mut area, "external");
        });
        harness.process_text_event(key(Key::Character("z".into()), modifiers));
        assert!(
            harness.pop_action_erased().is_none(),
            "external replacement cleared local history"
        );
        assert!(harness.pop_action::<AppAction>().is_none());
    }

    #[test]
    fn history_never_exceeds_step_or_byte_limits() {
        let mut history = TextHistory::default();
        for index in 0..(MAX_HISTORY_STEPS * 2) {
            history.record_edit(format!("{index}:{}", "x".repeat(20_000)));
        }
        assert!(history.undo.len() + history.redo.len() <= MAX_HISTORY_STEPS);
        assert!(history.bytes <= MAX_HISTORY_BYTES);
    }
}
