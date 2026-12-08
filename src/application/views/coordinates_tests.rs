// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exercise the real Coordinates inspector through its widget tree and editor intents.

use super::panel_resize_tests_support::{context, workspace_for_layout};
use crate::application::app_action::AppAction;
use crate::application::design::{COORD_PICKER_EDGE, ControlSize, Space};
use crate::application::views::{default_property_set, panels::sections::coordinates_section};
use crate::application::state::workspace::Workspace;
use masonry::accesskit::{Role, Toggled};
use masonry::core::keyboard::{Key, KeyState, KeyboardEvent, Modifiers, NamedKey};
use masonry::core::{PointerButton, TextEvent, Widget, WidgetId};
use masonry::kurbo::Rect;
use masonry::widgets::TextInput;
use masonry_testing::TestHarness;
use xilem::core::{DynMessage, Environment, MessageCtx, MessageResult, View};
use xilem::view::sized_box;
use xilem::{ViewCtx, WidgetView};

const FIELDS: [&str; 4] = ["X position", "Width", "Y position", "Height"];
const REFERENCES: [&str; 9] = [
    "Top left reference",
    "Top reference",
    "Top right reference",
    "Left reference",
    "Center reference",
    "Right reference",
    "Bottom left reference",
    "Bottom reference",
    "Bottom right reference",
];

/// Each pair identifies the painted input's outer box and the inner editable text area.
fn fields(harness: &mut TestHarness<impl Widget>) -> Vec<(WidgetId, WidgetId)> {
    let mut fields = Vec::new();
    harness.inspect_widgets(|widget| {
        if let Some(input) = widget.downcast::<TextInput>() {
            fields.push((widget.id(), input.area_pod().id()));
        }
    });
    assert_eq!(fields.len(), FIELDS.len());
    fields
}

fn references(harness: &mut TestHarness<impl Widget>) -> Vec<WidgetId> {
    let mut ids = Vec::new();
    harness.inspect_widgets(|widget| ids.push(widget.id()));
    let buttons: Vec<_> = ids
        .into_iter()
        .filter(|id| {
            harness.access_node(*id).is_some_and(|node| {
                node.role() == Role::Button
                    && node
                        .label()
                        .is_some_and(|name| name.ends_with(" reference"))
            })
        })
        .collect();
    assert_eq!(buttons.len(), REFERENCES.len());
    for (&id, name) in buttons.iter().zip(REFERENCES) {
        let node = harness.access_node(id).unwrap();
        assert_eq!(node.label().as_deref(), Some(name));
        assert!(
            !node.is_disabled(),
            "{name} remains available without points"
        );
    }
    buttons
}

fn bounds(harness: &TestHarness<impl Widget>, id: WidgetId) -> Rect {
    let widget = harness.get_widget_with_id(id);
    widget
        .ctx()
        .window_transform()
        .transform_rect_bbox(widget.ctx().border_box())
}

#[test]
fn coordinates_refresh_when_menu_commands_clear_or_invert_the_point_selection() {
    let mut app = workspace_for_layout();
    for (action, expected) in [
        (AppAction::SelectAll, ["320", "512", "350", "700"]),
        (AppAction::DeselectAll, ["", "", "", ""]),
        (AppAction::InvertSelection, ["320", "512", "350", "700"]),
        (AppAction::InvertSelection, ["", "", "", ""]),
    ] {
        app.dispatch(action);
        let values = [
            &app.inspector.coord_x_buf,
            &app.inspector.coord_w_buf,
            &app.inspector.coord_y_buf,
            &app.inspector.coord_h_buf,
        ];
        assert_eq!(values.map(String::as_str), expected, "{action:?}");
    }
}

#[test]
fn coordinates_allow_position_edits_and_only_scale_nonzero_dimensions() {
    let mut app = workspace_for_layout();
    app.collapsed.remove("Coordinates");
    let points = app.session.points();
    // A's contour begins at bottom left, then proceeds to top left, top right and bottom right.
    for (indices, values, disabled) in [
        (
            &[0_usize][..],
            ["64", "0", "0", "0"],
            [false, true, false, true],
        ),
        (
            &[0, 1][..],
            ["64", "0", "350", "700"],
            [false, true, false, false],
        ),
        (
            &[0, 3][..],
            ["320", "512", "0", "0"],
            [false, false, false, true],
        ),
    ] {
        std::sync::Arc::make_mut(&mut app.session)
            .replace_point_selection(indices.iter().map(|&index| points[index].id));
        app.refresh_coord_bufs();
        let view = sized_box(coordinates_section(&app));
        let (pod, _) = view.build(&mut context(), &mut app);
        let mut harness =
            TestHarness::create_with_size(default_property_set(), pod.new_widget, (246, 160));
        harness.redraw();
        for (((_, area), name), (value, disabled)) in fields(&mut harness)
            .into_iter()
            .zip(FIELDS)
            .zip(values.into_iter().zip(disabled))
        {
            let node = harness.access_node(area).unwrap();
            assert_eq!(
                node.is_disabled(),
                disabled,
                "{name} for points {indices:?}"
            );
            assert_eq!(
                node.value().as_deref(),
                Some(value),
                "{name} for points {indices:?}"
            );
        }
    }
}

#[test]
fn large_type_keeps_four_digits_visible_in_the_minimum_dock() {
    let mut app = workspace_for_layout();
    app.collapsed.remove("Coordinates");
    app.dispatch(AppAction::SelectAll);
    let palette = std::sync::Arc::make_mut(&mut app.palette);
    palette.typography.body_size = 36.0;
    palette.layout.panel_inset = 48.0;
    palette.layout.control_height = 108.0;
    let digits =
        crate::application::widgets::text_label::width("0000", palette.typography.body_size);
    let properties = crate::application::design::stock::widget_properties(palette);
    let view = sized_box(coordinates_section(&app));
    let (pod, _) = view.build(&mut context(), &mut app);
    let mut harness = TestHarness::create_with_size(properties, pod.new_widget, (246, 800));
    let mut previous_bottom = 0.0;
    for (_, area) in fields(&mut harness) {
        let rect = bounds(&harness, area);
        assert!(
            rect.width() >= digits,
            "field text area {rect:?} cannot fit four digits"
        );
        assert!(
            rect.y0 >= previous_bottom,
            "fields must stack in the narrow dock"
        );
        previous_bottom = rect.y1;
    }
}

#[test]
fn coordinates_fields_and_reference_targets_hold_their_layout_across_selection() {
    for width in [246, 384] {
        let mut app = workspace_for_layout();
        app.collapsed.remove("Coordinates");
        let mut empty = None;
        for selected in [false, true] {
            if selected {
                app.dispatch(AppAction::SelectAll);
            }
            let view = sized_box(coordinates_section(&app));
            let (pod, _) = view.build(&mut context(), &mut app);
            let mut harness =
                TestHarness::create_with_size(default_property_set(), pod.new_widget, (width, 160));
            harness.redraw();
            let buttons = references(&mut harness);
            let mut rectangles: Vec<_> = buttons.iter().map(|&id| bounds(&harness, id)).collect();
            assert_eq!(rectangles[2].x1 - rectangles[0].x0, COORD_PICKER_EDGE);
            assert_eq!(rectangles[6].y1 - rectangles[0].y0, COORD_PICKER_EDGE);
            for tile in &rectangles {
                assert_eq!(tile.width(), COORD_PICKER_EDGE / 3.0);
                assert_eq!(tile.height(), COORD_PICKER_EDGE / 3.0);
            }
            let (rows, _) = rectangles.as_chunks::<3>();
            for (row, buttons) in rows.iter().enumerate() {
                for pair in buttons.windows(2) {
                    assert_eq!(pair[0].y0, pair[1].y0);
                    assert_eq!(pair[0].x1, pair[1].x0, "horizontal targets meet");
                }
                if row > 0 {
                    for (column, button) in buttons.iter().enumerate() {
                        let above = rectangles[(row - 1) * 3 + column];
                        assert_eq!((above.x0, above.x1), (button.x0, button.x1));
                        assert_eq!(above.y1, button.y0, "vertical targets meet");
                    }
                }
            }
            let mut boxes = Vec::new();
            let inputs = fields(&mut harness);
            let values: [String; 4] =
                app.session
                    .selection_bounds()
                    .map_or_else(Default::default, |bounds| {
                        [
                            bounds.center().x,
                            bounds.width(),
                            bounds.center().y,
                            bounds.height(),
                        ]
                        .map(|v| v.to_string())
                    });
            if !selected {
                harness.focus_on(Some(buttons[8]));
                harness.press_tab_key(false);
                assert!(
                    inputs
                        .iter()
                        .all(|(_, area)| harness.focused_widget_id() != Some(*area)),
                    "Tab entered a disabled coordinate field"
                );
            }
            for (((outer, area), name), value) in inputs.into_iter().zip(FIELDS).zip(values) {
                let node = harness
                    .access_node(area)
                    .expect("editable area has an accessible node");
                assert!(node.is_text_input());
                assert_eq!(node.data().placeholder(), Some(name));
                let group = std::iter::successors(node.parent(), |parent| parent.parent())
                    .find(|parent| parent.role() == Role::Group)
                    .expect("the input belongs to a named field group");
                assert_eq!(group.label().as_deref(), Some(name));
                assert_eq!(node.is_disabled(), !selected, "{name}");
                assert_eq!(node.value().unwrap_or_default(), value, "{name}");
                let rect = bounds(&harness, outer);
                assert_eq!(rect.height(), ControlSize::Control.px());
                assert!(
                    rect.width() >= ControlSize::Control.px(),
                    "{name} fits at {width}"
                );
                boxes.push(rect);
            }
            assert!(rectangles[2].x1 < boxes[0].x0);
            assert_eq!(boxes[0].y0, boxes[1].y0);
            assert_eq!(boxes[2].y0, boxes[3].y0);
            assert!(boxes[0].x1 < boxes[1].x0);
            assert_eq!(
                boxes[1].x1,
                f64::from(width) - app.palette.layout.panel_inset
            );
            for (a, b) in boxes[..2].iter().zip(&boxes[2..]) {
                assert_eq!((a.x0, a.x1), (b.x0, b.x1));
                assert_eq!(b.y0 - a.y1, Space::Sm.px());
            }
            rectangles.extend(boxes);
            if let Some(empty) = &empty {
                assert_eq!(&rectangles, empty, "selection moved controls at {width}");
            } else {
                empty = Some(rectangles);
            }
        }
    }
}

/// Deliver the action emitted by a keyboard edit through the same Xilem route as the window.
fn deliver_action<V: WidgetView<Workspace>>(
    harness: &mut TestHarness<V::Widget>,
    view: &V,
    state: &mut V::ViewState,
    ctx: &ViewCtx,
    app: &mut Workspace,
    focused: WidgetId,
) where
    V::Widget: Sized,
{
    let (action, source) = harness
        .pop_action_erased()
        .expect("the focused control emitted an action");
    assert_eq!(source, focused);
    let path = ctx
        .get_id_path(source)
        .expect("the action belongs to the section")
        .clone();
    let mut message = MessageCtx::new(Environment::new(), path, DynMessage(action));
    harness.edit_root_widget(|root| {
        assert!(matches!(
            view.message(state, &mut message, root, app),
            MessageResult::Action(())
        ));
    });
}

#[test]
fn coordinates_picker_accepts_clicks_beside_the_visible_reference_dot() {
    let mut app = workspace_for_layout();
    app.collapsed.remove("Coordinates");
    let mut ctx = context();
    let view = sized_box(coordinates_section(&app));
    let (pod, mut state) = view.build(&mut ctx, &mut app);
    let mut harness =
        TestHarness::create_with_size(default_property_set(), pod.new_widget, (246, 160));
    harness.redraw();
    let target = references(&mut harness)[2];
    let rect = bounds(&harness, target);
    while harness
        .pop_action::<masonry::widgets::CanvasSizeChanged>()
        .is_some()
    {}
    // Just inside the top-right tile where four targets meet, away from its visible dot.
    harness.mouse_move((rect.x0 + 1.0, rect.y1 - 1.0));
    harness.mouse_button_press(Some(PointerButton::Primary));
    harness.mouse_button_release(Some(PointerButton::Primary));
    deliver_action(&mut harness, &view, &mut state, &ctx, &mut app, target);
    assert_eq!(
        app.inspector.coord_quadrant,
        runebender::outline::path::Quadrant::TopRight
    );
}

#[test]
fn coordinates_keyboard_edits_width_at_the_chosen_reference_and_undo_restores_the_outline() {
    let mut app = workspace_for_layout();
    app.collapsed.remove("Coordinates");
    app.dispatch(AppAction::SelectAll);
    let original = app.session.projected_glyph().unwrap();
    let mut ctx = context();
    let view = sized_box(coordinates_section(&app));
    let (pod, mut state) = view.build(&mut ctx, &mut app);
    let mut harness =
        TestHarness::create_with_size(default_property_set(), pod.new_widget, (246, 160));
    harness.redraw();
    let refs = references(&mut harness);
    let fields = fields(&mut harness);
    // Discard the initial size reports from the disclosure and picker artwork.
    while harness
        .pop_action::<masonry::widgets::CanvasSizeChanged>()
        .is_some()
    {}
    harness.focus_on(Some(refs[2]));
    harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter)));
    harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter)));
    deliver_action(&mut harness, &view, &mut state, &ctx, &mut app, refs[2]);
    let next = sized_box(coordinates_section(&app));
    harness.edit_root_widget(|root| next.rebuild(&view, &mut state, &mut ctx, root, &mut app));
    harness.redraw();
    assert_eq!(
        harness.access_node(refs[2]).unwrap().toggled(),
        Some(Toggled::True)
    );
    assert_eq!(
        harness.access_node(refs[4]).unwrap().toggled(),
        Some(Toggled::False)
    );
    let reference = app.coord_point().unwrap();
    harness.focus_on(Some(refs[8]));
    for &(_, area) in &fields {
        harness.press_tab_key(false);
        assert_eq!(harness.focused_widget_id(), Some(area));
    }
    harness.focus_on(Some(fields[1].1));
    harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
        key: Key::Character("a".into()),
        state: KeyState::Down,
        modifiers: if cfg!(target_os = "macos") {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        },
        ..KeyboardEvent::default()
    }));
    harness.keyboard_type_chars("7");
    deliver_action(&mut harness, &next, &mut state, &ctx, &mut app, fields[1].1);
    assert_eq!(app.session.selection_bounds().unwrap().width(), 7.0);
    assert_eq!(app.coord_point(), Some(reference));
    app.dispatch(AppAction::Undo);
    assert_eq!(app.session.projected_glyph().unwrap(), original);
}
