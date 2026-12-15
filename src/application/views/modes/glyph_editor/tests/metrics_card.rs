// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

#![cfg(test)]

//! Tests of the floating metrics card: field positions, focus and commits.

use super::*;

#[test]
fn space_preview_hides_metrics_hit_targets() {
    let mut widget = widget();
    widget.size = Size::new(600.0, 400.0);
    assert!(widget.metric_boxes().is_some());
    widget.preview_mode = true;
    assert!(
        widget.metric_boxes().is_none(),
        "hidden preview chrome cannot intercept a pan gesture"
    );
}

/// Typing in the width box changes the advance, and only on Enter.
#[test]
fn metric_box_commits_on_enter() {
    let mut widget = widget();
    widget.size = Size::new(600.0, 400.0);
    let before = widget.session.advance();
    widget.focus_metric(MetricField::Width);
    widget.field_buf.clear();
    widget.field_buf.push_str("900");
    assert_eq!(widget.session.advance(), before, "not until Enter");
    assert!(widget.commit_metric());
    assert_eq!(widget.session.advance(), 900.0);
}

#[test]
fn empty_glyph_keeps_metrics_inputs_and_can_change_its_advance() {
    let mut widget = widget();
    widget.session = empty_session();
    widget.size = Size::new(600.0, 400.0);

    assert!(widget.session.side_bearings().is_none());
    assert_eq!(widget.metric_boxes().expect("the panel fits").len(), 5);

    widget.focus_metric(MetricField::Width);
    assert_eq!(widget.field_buf, "500");
    widget.field_buf = "720".into();
    assert!(widget.commit_metric());
    assert_eq!(widget.session.advance(), 720.0);

    widget.focus_metric(MetricField::Rsb);
    assert_eq!(widget.field_buf, "720");
}

#[test]
fn spacing_and_selection_keep_their_targets_on_wide_and_narrow_canvases() {
    let wide = 2.0 * PANEL_WIDTH + METRICS_CARD_GAP + 2.0 * PANEL_PAD;
    for width in [400.0, wide - 1.0, wide, 785.0, 786.0] {
        let mut widget = widget();
        widget.size = Size::new(width, 510.0);
        let layout = widget.metrics_layout().unwrap();
        assert_eq!(layout.frame.center().x, width / 2.0);
        assert_eq!(layout.glyph.width(), layout.selection.width());
        assert_eq!(layout.frame.y1, 498.0);
        let gap = if width >= wide {
            assert_eq!(layout.glyph.y0, layout.selection.y0);
            assert_eq!((layout.glyph.x1 + layout.selection.x0) / 2.0, width / 2.0);
            layout.selection.x0 - layout.glyph.x1
        } else {
            assert_eq!(layout.glyph.x0, layout.selection.x0);
            layout.selection.y0 - layout.glyph.y1
        };
        assert_eq!(gap, METRICS_CARD_GAP);
        let between =
            Point::new(layout.glyph.x1, layout.glyph.y1).midpoint(layout.selection.origin());
        assert!(!layout.contains(between));
        assert_eq!(layout.glyph.intersect(layout.selection).area(), 0.0);
        let empty = widget.metric_boxes().unwrap();
        assert_eq!(empty.len(), 5);
        widget.session.select_all();
        let boxes = widget.metric_boxes().unwrap();
        assert_eq!(boxes.len(), 9);
        assert_eq!(widget.metrics_layout().unwrap().frame, layout.frame);
        let rect = |field| boxes.iter().find(|(f, _)| *f == field).unwrap().1;
        for (field, target) in empty {
            assert_eq!(rect(field), target);
        }
        let left = rect(MetricField::GroupLeft);
        let right = rect(MetricField::GroupRight);
        assert_eq!(left.x0, layout.glyph.x0 + PANEL_PAD);
        assert_eq!(right.x1, layout.glyph.x1 - PANEL_PAD);
        assert_eq!(left.width(), right.width());
        assert_eq!(rect(MetricField::Width).center().x, layout.glyph.center().x);
        assert_eq!(rect(MetricField::Lsb).y1 + METRICS_FIELD_GAP, left.y0);
        assert_eq!(
            rect(MetricField::Coord(Coordinate::X)).y0,
            layout.selection.y0 + PANEL_HEADER + PANEL_PAD
        );
        assert_eq!(
            rect(MetricField::Coord(Coordinate::Height)).y1,
            layout.selection.y1 - PANEL_PAD
        );
        for (i, &(field, cell)) in boxes.iter().enumerate() {
            let section = if matches!(field, MetricField::Coord(_)) {
                layout.selection
            } else {
                layout.glyph
            };
            assert_eq!(cell.intersect(section), cell);
            assert_eq!(cell.intersect(layout.picker()).area(), 0.0);
            for &(_, other) in &boxes[..i] {
                assert_eq!(cell.intersect(other).area(), 0.0);
            }
            if let Some(label) = field.label() {
                let typography = &widget.palette.typography;
                let content = text_label::width(label, typography.caption_size)
                    + text_label::width("-1000", typography.body_size);
                assert!(
                    content + 3.0 * METRICS_FIELD_GAP <= cell.width(),
                    "{label} needs {} of {}",
                    content + 3.0 * METRICS_FIELD_GAP,
                    cell.width()
                );
            }
        }
    }
}

#[test]
fn handle_offsets_use_the_attached_node_and_skip_read_only_cells() {
    use norad::PointType::{Curve, Move, OffCurve, QCurve};
    let mut editor = widget();
    editor.size = Size::new(786.0, 510.0);
    editor.session = session_with(&[
        (100., 100., Move),
        (40., 180., OffCurve),
        (40., 180., OffCurve),
        (240., 240., Curve),
    ]);
    let points = editor.session.points();
    for (index, dx, dy) in [(1, -60., 80.), (2, -200., -60.)] {
        editor.session.replace_point_selection([points[index].id]);
        let offset = editor.session.selected_handle_delta().unwrap();
        assert_eq!((offset.x, offset.y), (dx, dy));
        let fields = editor.metric_boxes().unwrap();
        assert_eq!(fields.len(), 7);
        assert!(fields.iter().all(|(field, _)| !matches!(
            field,
            MetricField::Coord(Coordinate::Width | Coordinate::Height)
        )));
    }
    editor.session.replace_point_selection([points[0].id]);
    assert!(editor.session.selected_handle_delta().is_none());
    editor
        .session
        .replace_point_selection([points[1].id, points[2].id]);
    assert!(editor.session.selected_handle_delta().is_none());

    let mut quad = session_with(&[(0., 0., Move), (50., 100., OffCurve), (100., 0., QCurve)]);
    quad.replace_point_selection([quad.points()[1].id]);
    assert!(quad.selected_handle_delta().is_none());
}

#[test]
fn floating_coordinates_move_and_resize_about_the_picked_reference() {
    use masonry::core::keyboard::KeyboardEvent;
    let mut app =
        crate::application::views::render::panel_resize_tests_support::workspace_for_layout();
    let mut editor = widget();
    editor.session = (*app.session).clone();
    editor.session.select_all();
    let mut harness =
        TestHarness::create_with_size(default_property_set(), editor.prepare(), (786, 510));
    let picker = harness.edit_root_widget(|root| root.widget.metrics_layout().unwrap().picker());
    harness.mouse_move(Point::new(picker.x1 - 8.0, picker.y0 + 8.0));
    harness.mouse_button_press(Some(PointerButton::Primary));
    let dispatch = |harness: &mut TestHarness<EditorWidget>, app: &mut Workspace| {
        while let Some((event, _)) = harness.pop_action::<EditorEvent>() {
            harness.edit_root_widget(|root| {
                dispatch_editor_event(app, &mut root.widget.session, event, |app, event| {
                    match event {
                        EditorEvent::CoordReference(reference) => {
                            app.set_coord_reference(reference);
                        }
                        EditorEvent::Edited => app.finish_open_glyph_refresh(),
                        EditorEvent::Selection => {}
                        _ => panic!("unexpected coordinate action"),
                    }
                    app.refresh_coord_bufs();
                });
            });
        }
    };
    dispatch(&mut harness, &mut app);
    assert_eq!(app.inspector.coord_quadrant, Quadrant::TopRight);
    for (axis, text) in [
        (Coordinate::X, "450"),
        (Coordinate::Width, "300"),
        (Coordinate::Height, "600"),
    ] {
        let cell = harness.edit_root_widget(|root| {
            root.widget
                .metric_boxes()
                .unwrap()
                .into_iter()
                .find(|(field, _)| *field == MetricField::Coord(axis))
                .unwrap()
                .1
        });
        harness.mouse_move(cell.center());
        harness.mouse_button_press(Some(PointerButton::Primary));
        for key in [Key::Character(text.into()), Key::Named(NamedKey::Enter)] {
            harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
                state: KeyState::Down,
                key,
                ..Default::default()
            }));
            dispatch(&mut harness, &mut app);
        }
    }
    assert_eq!(
        app.session.selection_bounds(),
        Some(Rect::new(150.0, 100.0, 450.0, 700.0))
    );
    assert_eq!(app.inspector.coord_x_buf, "450");
    assert_eq!(app.inspector.coord_h_buf, "600");
    app.undo_open_glyph(false);
    assert_eq!(
        app.session.selection_bounds(),
        Some(Rect::new(150.0, 0.0, 450.0, 700.0))
    );
}

#[test]
fn a_single_point_allows_position_but_skips_both_size_fields() {
    let mut editor = widget();
    editor.size = Size::new(786.0, 510.0);
    let id = editor.session.points()[0].id;
    editor.session.replace_point_selection([id]);
    let fields = editor.metric_boxes().unwrap();
    assert_eq!(fields.len(), 7);
    assert!(
        fields
            .iter()
            .any(|(field, _)| *field == MetricField::Coord(Coordinate::X))
    );
    assert!(
        fields
            .iter()
            .any(|(field, _)| *field == MetricField::Coord(Coordinate::Y))
    );
    editor.focus_metric(MetricField::Coord(Coordinate::X));
    editor.field_typed = true;
    editor.field_buf = "10".to_string();
    editor.session.clear_selection();
    assert!(!editor.commit_metric());
    assert_eq!(editor.session.points()[0].point, Point::ORIGIN);
}

#[test]
fn moved_metrics_fields_receive_clicks_and_commit_through_keyboard_events() {
    use masonry::core::keyboard::KeyboardEvent;
    let mut harness =
        TestHarness::create_with_size(default_property_set(), widget().prepare(), (786, 510));
    let boxes = harness.edit_root_widget(|root| root.widget.metric_boxes().unwrap());
    for &(field, rect) in &boxes {
        harness.mouse_move(rect.center());
        harness.mouse_button_press(Some(PointerButton::Primary));
        assert!(harness.edit_root_widget(|root| root.widget.field == Some(field)));
    }
    let width = boxes[1].1;
    harness.mouse_move(width.center());
    harness.mouse_button_press(Some(PointerButton::Primary));
    harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
        state: KeyState::Down,
        key: Key::Character("900".into()),
        ..KeyboardEvent::default()
    }));
    harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
        state: KeyState::Down,
        key: Key::Named(NamedKey::Enter),
        ..KeyboardEvent::default()
    }));
    assert_eq!(
        harness.edit_root_widget(|root| root.widget.session.advance()),
        900.0
    );
    assert!(harness.edit_root_widget(|root| root.widget.field.is_none()));
}

#[test]
fn metrics_card_keeps_its_bottom_clearance_and_hides_when_it_cannot_fit() {
    let mut widget = widget();
    let minimum = PANEL_WIDTH + 2.0 * PANEL_PAD;
    widget.size = Size::new(minimum, 510.0);
    assert!(widget.metric_boxes().is_some());
    widget.size.width -= 1.0;
    assert!(widget.metric_boxes().is_none());
    widget.size = Size::new(786.0, 60.0);
    assert!(widget.metric_boxes().is_none());
}

#[test]
fn left_kern_field_submits_the_shaped_arabic_pair_on_enter() {
    use masonry::core::keyboard::KeyboardEvent;
    use runebender::text::buffer::TextBuffer;
    let mut editor = widget();
    let mut state = crate::application::controller::features::text::TextState::test_buffer();
    state.buffer = TextBuffer::new();
    state.buffer.insert_glyph("reh-ar.fina", Some('ر'), 496.0);
    state.buffer.insert_glyph("teh-ar.init", Some('ت'), 260.0);
    state.buffer.activate_sort(0);
    editor.session.glyph_name = "reh-ar.fina".into();
    editor.text = Some(state);
    let mut harness =
        TestHarness::create_with_size(default_property_set(), editor.prepare(), (786, 510));
    let rect = harness.edit_root_widget(|root| {
        root.widget
            .metric_boxes()
            .unwrap()
            .into_iter()
            .find(|(f, _)| *f == MetricField::KernLeft)
            .unwrap()
            .1
    });
    harness.mouse_move(rect.center());
    harness.mouse_button_press(Some(PointerButton::Primary));
    for key in [Key::Character("-32".into()), Key::Named(NamedKey::Enter)] {
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key,
            ..KeyboardEvent::default()
        }));
    }
    let mut pairs = Vec::new();
    while let Some((event, _)) = harness.pop_action::<EditorEvent>() {
        if let EditorEvent::KernPair(a, b, v) = event {
            pairs.push((a, b, v));
        }
    }
    assert_eq!(
        pairs,
        vec![("reh-ar.fina".into(), "teh-ar.init".into(), -32.0)]
    );
}

#[test]
fn rtl_pair_scope_can_remove_an_exception_or_edit_the_group() {
    use masonry::core::keyboard::KeyboardEvent;
    let mut editor = widget();
    let mut state = crate::application::controller::features::text::TextState::test_buffer();
    state.buffer = runebender::text::buffer::TextBuffer::new();
    state.buffer.insert_glyph("reh-ar.fina", Some('ر'), 496.0);
    state.buffer.insert_glyph("teh-ar.init", Some('ت'), 260.0);
    state.buffer.activate_sort(0);
    state.buffer.set_kerning_model(serde_json::from_value(serde_json::json!({
        "rightGroups":{"reh-ar.fina":"public.kern1.reh"},
        "leftGroups":{"teh-ar.init":"public.kern2.teh"},
        "kerning":{"reh-ar.fina":{"public.kern2.teh":0},"public.kern1.reh":{"public.kern2.teh":-20}}
    })).unwrap());
    editor.session.glyph_name = "reh-ar.fina".into();
    editor.text = Some(state);
    editor.focus_metric(MetricField::KernLeft);
    assert_eq!(editor.field_buf, "0");
    assert_eq!(editor.kern_groups, [false, true]);
    assert!(editor.toggle_kern_scope(MetricField::GroupRight));
    assert_eq!(editor.field_buf, "-20");
    assert!(editor.toggle_kern_scope(MetricField::GroupRight));
    let mut harness =
        TestHarness::create_with_size(default_property_set(), editor.prepare(), (786, 510));
    let rect = harness.edit_root_widget(|r| {
        r.widget
            .metric_boxes()
            .unwrap()
            .into_iter()
            .find(|(f, _)| *f == MetricField::KernLeft)
            .unwrap()
            .1
    });
    harness.mouse_move(rect.center());
    harness.mouse_button_press(Some(PointerButton::Primary));
    for key in [NamedKey::Backspace, NamedKey::Enter] {
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(key),
            ..Default::default()
        }));
    }
    let mut removed = Vec::new();
    while let Some((event, _)) = harness.pop_action::<EditorEvent>() {
        if let EditorEvent::RemoveKernPair(a, b) = event {
            removed.push((a, b));
        }
    }
    assert_eq!(
        removed,
        vec![("reh-ar.fina".to_string(), "public.kern2.teh".to_string())]
    );
}

/// A composite glyph has ink where its component draws, so its bearings count that outline.
/// Without it the card showed the glyph as blank, and a typed right bearing became the advance.
#[test]
fn a_composite_glyph_measures_its_bearings_from_the_component_outline() {
    let mut editor = composite_editor();
    let bearings = editor
        .session
        .side_bearings()
        .expect("a glyph with a component has ink");
    assert_eq!((bearings.lsb, bearings.rsb), (0, 100));

    editor.field = Some(MetricField::Rsb);
    editor.field_buf = "50".into();
    assert!(editor.commit_metric());
    assert_eq!(editor.session.advance(), 450.0);
}
