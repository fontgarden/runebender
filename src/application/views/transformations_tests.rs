// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exercise the Transformations panel as a keyboard user at a resizable dock.

use super::panel_resize_tests_support::{context, workspace_for_layout};
use crate::application::command::AppAction as A;
use crate::application::design::controls::icon_button::{IconClicked, IconWidget};
use crate::application::design::{ControlSize, Space};
use crate::application::menus::actions;
use crate::application::views::{default_property_set, panels::sections::transformations_section};
use crate::application::widgets::shortcuts::{ShortcutHost, menu_action};
use masonry::accesskit::Role;
use masonry::core::keyboard::{Key, KeyState, KeyboardEvent, Modifiers, NamedKey};
use masonry::core::{TextEvent, Widget, WidgetId, WindowEvent};
use masonry::dpi::PhysicalSize;
use masonry_testing::TestHarness;
use xilem::core::{DynMessage, Environment, MessageCtx, MessageResult, View};
use xilem::view::sized_box;

fn buttons(harness: &mut TestHarness<impl Widget>) -> Vec<WidgetId> {
    let mut buttons = Vec::new();
    harness.inspect_widgets(|widget| {
        if widget.downcast::<IconWidget>().is_some() {
            buttons.push(widget.id());
        }
    });
    buttons
}

#[test]
fn transformations_command_names_and_columns_survive_dock_resizes() {
    let commands = [
        A::FlipHorizontal,
        A::FlipVertical,
        A::Rotate90,
        A::RotateRight,
        A::Duplicate,
        A::DuplicateRepeat,
        A::RemoveOverlap,
        A::BooleanSubtract,
        A::BooleanIntersect,
        A::BooleanExclude,
    ];
    let mut app = workspace_for_layout();
    app.collapsed.remove("Transformations");
    let view = sized_box(transformations_section(&app));
    let (pod, _) = view.build(&mut context(), &mut app);
    let mut harness =
        TestHarness::create_with_size(default_property_set(), pod.new_widget, (246, 160));
    let buttons = buttons(&mut harness);
    assert_eq!(buttons.len(), commands.len());
    for width in [246, 384] {
        harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(width, 160)));
        harness.redraw();
        let mut bounds = Vec::new();
        for (&id, action) in buttons.iter().zip(commands) {
            let entry = actions()
                .iter()
                .find(|e| e.action == action && e.menu == "Path")
                .unwrap();
            let node = harness
                .access_node(id)
                .expect("command has an accessibility node");
            assert_eq!(node.role(), Role::Button);
            assert_eq!(node.label().as_deref(), Some(entry.title));
            assert_eq!(
                node.data().keyboard_shortcut(),
                entry.keyboard_shortcut().as_deref()
            );
            let widget = harness.get_widget_with_id(id);
            bounds.push(
                widget
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(widget.ctx().border_box()),
            );
        }
        let inset = app.palette.layout.panel_inset;
        let (top, bottom) = bounds.split_at(5);
        for row in [top, bottom] {
            assert_eq!(row[0].x0, inset);
            assert_eq!(row[4].x1, f64::from(width) - inset);
            for cell in row {
                assert_eq!(cell.height(), ControlSize::Control.px());
                assert!(cell.width() >= ControlSize::Control.px());
            }
            for pair in row.windows(2) {
                assert!((pair[1].x0 - pair[0].x1 - Space::Sm.px()).abs() <= 1.0);
                assert!((pair[0].width() - pair[1].width()).abs() <= 1.0);
                assert_eq!(pair[0].y0, pair[1].y0);
            }
        }
        for (upper, lower) in top.iter().zip(bottom) {
            assert_eq!((upper.x0, upper.x1), (lower.x0, lower.x1));
            assert_eq!(lower.y0 - upper.y1, Space::Sm.px());
        }
    }
}

#[test]
fn transformations_keyboard_skips_unavailable_commands_and_duplicates_with_one_undo() {
    let mut app = workspace_for_layout();
    app.collapsed.remove("Transformations");
    let original = app.session.projected_glyph().unwrap();
    assert_eq!(original.contours.len(), 1);
    let mut ctx = context();
    let view = sized_box(transformations_section(&app));
    let (pod, mut state) = view.build(&mut ctx, &mut app);
    let mut harness =
        TestHarness::create_with_size(default_property_set(), pod.new_widget, (246, 160));
    let ids = buttons(&mut harness);
    harness.redraw();
    let find = |name: &str| {
        ids.iter()
            .copied()
            .find(|id| harness.access_node(*id).unwrap().label().as_deref() == Some(name))
            .unwrap()
    };
    let rotate = find("Rotate 90° Right");
    let duplicate = find("Duplicate Selection");
    let repeat = find("Duplicate + Repeat");
    let overlap = find("Remove Overlap");
    let subtract = find("Subtract");
    for id in [duplicate, repeat, subtract] {
        assert!(harness.access_node(id).unwrap().is_disabled());
    }
    harness.focus_on(Some(rotate));
    harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Tab)));
    assert_eq!(harness.focused_widget_id(), Some(overlap));

    app.dispatch(A::SelectAll);
    let selected_view = sized_box(transformations_section(&app));
    harness.edit_root_widget(|root| {
        selected_view.rebuild(&view, &mut state, &mut ctx, root, &mut app);
    });
    harness.redraw();
    for id in [duplicate, repeat] {
        assert!(!harness.access_node(id).unwrap().is_disabled());
    }
    harness.focus_on(Some(rotate));
    harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Tab)));
    assert_eq!(harness.focused_widget_id(), Some(duplicate));
    // The disclosure marker reports its canvas size during the preceding layout.
    while harness
        .pop_action::<masonry::widgets::CanvasSizeChanged>()
        .is_some()
    {}
    let enter = Key::Named(NamedKey::Enter);
    harness.process_text_event(TextEvent::key_down(enter.clone()));
    harness.process_text_event(TextEvent::key_up(enter));
    let (action, source) = harness
        .pop_action::<IconClicked>()
        .expect("Enter activates Duplicate");
    assert_eq!(source, duplicate);
    assert!(
        harness.pop_action_erased().is_none(),
        "one activation per Enter"
    );
    let path = ctx.get_id_path(source).unwrap().clone();
    let mut message = MessageCtx::new(Environment::new(), path, DynMessage::new(action));
    harness.edit_root_widget(|root| {
        assert!(matches!(
            selected_view.message(&mut state, &mut message, root, &mut app),
            MessageResult::Action(())
        ));
    });
    assert_eq!(app.session.projected_glyph().unwrap().contours.len(), 2);
    app.dispatch(A::DeselectAll);
    let two_contours = sized_box(transformations_section(&app));
    harness.edit_root_widget(|root| {
        two_contours.rebuild(&selected_view, &mut state, &mut ctx, root, &mut app);
    });
    harness.redraw();
    assert!(!harness.access_node(subtract).unwrap().is_disabled());
    app.dispatch(A::Undo);
    assert_eq!(app.session.projected_glyph().unwrap(), original);
}

fn keyboard_panel() -> (TestHarness<ShortcutHost>, WidgetId) {
    let mut app = workspace_for_layout();
    app.collapsed.remove("Transformations");
    let view = sized_box(transformations_section(&app));
    let (pod, _) = view.build(&mut context(), &mut app);
    let host = ShortcutHost::new(pod.new_widget).prepare();
    let mut harness = TestHarness::create_with_size(default_property_set(), host, (246, 160));
    let flip = buttons(&mut harness)[0];
    while harness
        .pop_action::<masonry::widgets::CanvasSizeChanged>()
        .is_some()
    {}
    (harness, flip)
}

#[test]
fn transformations_space_activates_once_without_starting_canvas_pan() {
    let (mut harness, flip) = keyboard_panel();
    harness.focus_on(Some(flip));
    let space = Key::Character(" ".into());
    harness.process_text_event(TextEvent::key_down(space.clone()));
    assert!(
        harness.pop_action_erased().is_none(),
        "Space started a command on press"
    );
    harness.process_text_event(TextEvent::key_up(space));
    assert_eq!(
        harness.pop_action::<IconClicked>().map(|(_, id)| id),
        Some(flip)
    );
    assert!(
        harness.pop_action_erased().is_none(),
        "Space fired a second command"
    );
}

#[test]
fn a_command_only_activates_on_release_of_its_own_unmodified_press() {
    let (mut harness, flip) = keyboard_panel();
    let host = harness.root_id();
    let space = Key::Character(" ".into());
    harness.focus_on(Some(host));
    harness.process_text_event(TextEvent::key_down(space.clone()));
    assert_eq!(
        menu_action(&mut harness).map(|(action, _)| action),
        Some(A::BeginSpacePan)
    );

    harness.focus_on(Some(flip));
    harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
        key: space.clone(),
        state: KeyState::Down,
        repeat: true,
        ..KeyboardEvent::default()
    }));
    harness.process_text_event(TextEvent::key_up(space));
    assert_eq!(
        menu_action(&mut harness).map(|(action, _)| action),
        Some(A::EndSpacePan)
    );
    assert!(harness.pop_action_erased().is_none());

    let enter = Key::Named(NamedKey::Enter);
    harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
        key: enter.clone(),
        state: KeyState::Down,
        modifiers: Modifiers::META,
        ..KeyboardEvent::default()
    }));
    assert_eq!(
        menu_action(&mut harness).map(|(action, _)| action),
        crate::application::controller::features::graph::VIEW_ENABLED.then_some(A::GraphRun)
    );
    harness.process_text_event(TextEvent::key_up(enter.clone()));
    assert!(harness.pop_action_erased().is_none());

    harness.process_text_event(TextEvent::key_down(enter.clone()));
    harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
        key: enter.clone(),
        state: KeyState::Up,
        modifiers: Modifiers::META,
        ..KeyboardEvent::default()
    }));
    assert!(harness.pop_action_erased().is_none());

    harness.process_text_event(TextEvent::key_down(enter.clone()));
    harness.focus_on(Some(host));
    harness.focus_on(Some(flip));
    harness.process_text_event(TextEvent::key_up(enter));
    assert!(
        harness.pop_action_erased().is_none(),
        "blur cancels a pending press"
    );
}
