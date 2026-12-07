// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Masonry's stock widgets, dressed in the active theme.
//!
//! This is the floor of the design system. Every stock widget a view
//! creates, from a plain `label` to a `text_input` or a `slider`, takes
//! its colors, outline, radius, and its hover, pressed, focus, and
//! disabled looks from here, without the view naming any of them. A
//! feature written against plain Xilem views therefore matches the
//! theme the day it lands.
//!
//! The set is rebuilt when the theme changes and handed to the window,
//! which swaps it in place. Views must not set these properties
//! themselves: a locally set property overrides the state layers below,
//! which is how controls lost their hover states before.

use masonry::core::{DefaultProperties, PropertyStack, Selector};
use masonry::layout::Length;
use masonry::properties::{
    Background, BarColor, BorderColor, BorderWidth, CaretColor, CheckmarkColor, ContentColor,
    CornerRadius, Padding, PlaceholderColor, SelectionColor, ThumbColor, TrackColor,
};
use masonry::widgets::{
    Button, Checkbox, Divider, Label, ProgressBar, RadioButton, Slider, TextArea, TextInput,
};

use crate::application::design::theme::Palette;
use crate::application::design::{
    Alpha, INPUT_BASELINE_OFFSET, INPUT_HORIZONTAL_INSET, INPUT_INSET,
};

/// The stock widget properties for `pal`.
pub(crate) fn widget_properties(pal: &Palette) -> DefaultProperties {
    let mut properties = masonry::theme::default_property_set();
    let stroke = BorderWidth {
        width: Length::px(pal.stroke),
    };
    let control_radius = CornerRadius {
        radius: Length::px(pal.control_radius),
    };
    let focus = BorderColor {
        color: pal.focus_ring,
    };
    let focus_stroke = BorderWidth {
        width: Length::px(pal.stroke_emphasis),
    };
    let extra_stroke = pal.stroke_emphasis - pal.stroke;
    let focus_reserve = extra_stroke.max(0.0);
    let disabled_ink = ContentColor::new(pal.text.with_alpha(Alpha::Disabled.value()));
    let text_selection = SelectionColor {
        color: pal
            .role("selection")
            .with_alpha(Alpha::TextSelection.value()),
    };

    properties.insert::<Label, _>(ContentColor::new(pal.text));
    {
        let mut stack = PropertyStack::new();
        stack.push_layer(Selector::new().with_disabled(true), disabled_ink);
        properties.insert_stack::<Label>(stack);
    }

    // A plain button is the Secondary control: the button face in an outline (or flat when button_stroke == 0).
    // Keep the stock button's content box fixed when focus widens its border.
    let button_stroke = BorderWidth {
        width: Length::px(pal.button_stroke),
    };
    let button_extra_stroke = pal.stroke_emphasis - pal.button_stroke;
    let button_focus_reserve = button_extra_stroke.max(0.0);
    let button_padding = |extra: f64| {
        Padding::from_vh(
            Length::px(6.0_f64.max(button_focus_reserve) - extra),
            Length::px(16.0_f64.max(button_focus_reserve) - extra),
        )
    };
    properties.insert::<Button, _>(button_padding(0.0));
    properties.insert::<Button, _>(Background::Color(pal.button));
    properties.insert::<Button, _>(BorderColor { color: pal.outline });
    properties.insert::<Button, _>(button_stroke);
    properties.insert::<Button, _>(control_radius);
    {
        let mut stack = PropertyStack::new();
        stack.push_layer(
            Selector::new().with_hovered(true),
            Background::Color(pal.button_hover),
        );
        stack.push_layer(
            Selector::new().with_active(true),
            Background::Color(pal.button_pressed),
        );
        stack.push_layer(
            Selector::new().with_focused(true),
            (focus, focus_stroke, button_padding(button_extra_stroke)),
        );
        stack.push_layer(
            Selector::new().with_disabled(true),
            (
                Background::Color(pal.button),
                BorderColor {
                    color: pal.outline.with_alpha(Alpha::Disabled.value()),
                },
            ),
        );
        properties.insert_stack::<Button>(stack);
    }

    let field_stroke = BorderWidth {
        width: Length::px(pal.field_stroke),
    };
    let field_extra_stroke = pal.stroke_emphasis - pal.field_stroke;
    let field_focus_reserve = field_extra_stroke.max(0.0);
    let spare =
        pal.layout.control_height - pal.typography.body_line_height() - 2.0 * pal.field_stroke;
    let vertical_inset = (spare * 0.5).min(INPUT_INSET).max(field_focus_reserve);
    let horizontal_inset = INPUT_HORIZONTAL_INSET.max(field_focus_reserve);
    let baseline = (vertical_inset - field_focus_reserve).clamp(0.0, INPUT_BASELINE_OFFSET);
    let input_padding = |extra_stroke| Padding {
        left: Length::px(horizontal_inset - extra_stroke),
        right: Length::px(horizontal_inset - extra_stroke),
        top: Length::px(vertical_inset + baseline - extra_stroke),
        bottom: Length::px(vertical_inset - baseline - extra_stroke),
    };
    properties.insert::<TextInput, _>(input_padding(0.0));
    properties.insert::<TextInput, _>(Background::Color(pal.field()));
    properties.insert::<TextInput, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<TextInput, _>(field_stroke);
    properties.insert::<TextInput, _>(control_radius);
    properties.insert::<TextInput, _>(PlaceholderColor::new(pal.placeholder_ink()));
    properties.insert::<TextInput, _>(CaretColor { color: pal.text });
    properties.insert::<TextInput, _>(text_selection);
    {
        let mut stack = PropertyStack::new();
        stack.push_layer(
            Selector::new().with_focused(true),
            (focus, focus_stroke, input_padding(field_extra_stroke)),
        );
        // A recessed field keeps its dark face when the neutral control fill would brighten it.
        let field = pal.field();
        let disabled_field = if pal.control.discard_alpha().relative_luminance()
            > field.discard_alpha().relative_luminance()
        {
            field
        } else {
            pal.control
        };
        stack.push_layer(
            Selector::new().with_disabled(true),
            (
                Background::Color(disabled_field),
                BorderColor {
                    color: pal.field_outline.multiply_alpha(Alpha::Disabled.value()),
                },
                PlaceholderColor::new(
                    pal.placeholder_ink()
                        .multiply_alpha(Alpha::Disabled.value()),
                ),
            ),
        );
        properties.insert_stack::<TextInput>(stack);
    }
    for_text_areas(&mut properties, pal, text_selection, disabled_ink);

    // Masonry paints the background across the label as well as the indicator.
    // Keep the entire row flat and reserve room for the indicator's focus stroke.
    let choice_padding = Padding::all(Length::px(focus_reserve));
    let focused_choice_padding = Padding::all(Length::px(focus_reserve - extra_stroke));
    properties.insert::<Checkbox, _>(Background::default());
    properties.insert::<Checkbox, _>(choice_padding);
    properties.insert::<Checkbox, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<Checkbox, _>(stroke);
    properties.insert::<Checkbox, _>(control_radius);
    properties.insert::<Checkbox, _>(CheckmarkColor { color: pal.text });
    properties.insert::<RadioButton, _>(Background::default());
    properties.insert::<RadioButton, _>(choice_padding);
    properties.insert::<RadioButton, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<RadioButton, _>(stroke);
    properties.insert::<RadioButton, _>(CheckmarkColor { color: pal.text });

    {
        let mut stack = PropertyStack::new();
        stack.push_layer(
            Selector::new().with_hovered(true),
            BorderColor {
                color: pal.text_muted,
            },
        );
        stack.push_layer(
            Selector::new().with_active(true),
            BorderColor { color: pal.text },
        );
        stack.push_layer(
            Selector::new().with_focused(true),
            (focus, focus_stroke, focused_choice_padding),
        );
        stack.push_layer(
            Selector::new().with_disabled(true),
            (
                BorderColor {
                    color: pal.field_outline.multiply_alpha(Alpha::Disabled.value()),
                },
                CheckmarkColor {
                    color: pal.text.multiply_alpha(Alpha::Disabled.value()),
                },
            ),
        );
        properties.insert_stack::<Checkbox>(stack.clone());
        properties.insert_stack::<RadioButton>(stack);
    }

    properties.insert::<Slider, _>(TrackColor {
        active: pal.slider_track(),
        inactive: pal.slider_track(),
    });
    properties.insert::<Slider, _>(ThumbColor(pal.slider_thumb));
    {
        let mut stack = PropertyStack::new();
        stack.push_layer(
            Selector::new().with_hovered(true),
            ThumbColor(pal.slider_thumb_active),
        );
        stack.push_layer(Selector::new().with_focused(true), focus);
        properties.insert_stack::<Slider>(stack);
    }

    properties.insert::<ProgressBar, _>(Background::Color(pal.field()));
    properties.insert::<ProgressBar, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<ProgressBar, _>(stroke);
    properties.insert::<ProgressBar, _>(BarColor(pal.role("accent")));
    properties.insert::<Divider, _>(ContentColor::new(pal.divider));

    properties
}

fn for_text_areas(
    properties: &mut DefaultProperties,
    pal: &Palette,
    selection: SelectionColor,
    disabled_ink: ContentColor,
) {
    properties.insert::<TextArea<false>, _>(ContentColor::new(pal.text));
    properties.insert::<TextArea<false>, _>(CaretColor { color: pal.text });
    properties.insert::<TextArea<false>, _>(selection);
    properties.insert::<TextArea<true>, _>(ContentColor::new(pal.text));
    properties.insert::<TextArea<true>, _>(CaretColor { color: pal.text });
    properties.insert::<TextArea<true>, _>(selection);
    for editable in [false, true] {
        let mut stack = PropertyStack::new();
        stack.push_layer(Selector::new().with_disabled(true), disabled_ink);
        if editable {
            properties.insert_stack::<TextArea<true>>(stack);
        } else {
            properties.insert_stack::<TextArea<false>>(stack);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::core::{NewWidget, PointerButton, Widget as _};
    use masonry_testing::{TestHarness, TestHarnessParams};

    fn button_harness() -> (TestHarness<Button>, masonry::core::WidgetId) {
        let pal = Palette::load("gray");
        let widget = NewWidget::new(Button::new(Label::new("Plain").prepare()));
        let id = widget.id();
        let harness = TestHarness::create_with_size(widget_properties(&pal), widget, (120, 40));
        (harness, id)
    }

    #[test]
    fn a_plain_stock_button_gets_the_themed_states() {
        let (mut harness, id) = button_harness();
        let rest = harness.render();
        harness.mouse_move_to(id);
        let hover = harness.render();
        harness.mouse_button_press(Some(PointerButton::Primary));
        let pressed = harness.render();
        assert_ne!(rest, hover, "hover");
        assert_ne!(hover, pressed, "pressed");
        let _ = Button::new(Label::new("").prepare()).accepts_focus();
    }

    #[test]
    fn buttons_and_choices_show_keyboard_focus() {
        fn check<W: masonry::core::Widget>(
            root: NewWidget<W>,
            id: masonry::core::WidgetId,
            palette: &Palette,
        ) {
            let mut harness =
                TestHarness::create_with_size(widget_properties(palette), root, (120, 40));
            let bounds = |harness: &TestHarness<W>| {
                let widget = harness.get_widget_with_id(id);
                let label = widget.children()[0];
                label
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(label.ctx().border_box())
            };
            let rest = harness.render();
            let rest_bounds = bounds(&harness);
            harness.focus_on(Some(id));
            let widget = harness.get_widget_with_id(id);
            assert_eq!(widget.get_prop::<BorderColor>().color, palette.focus_ring);
            assert_eq!(
                widget.get_prop::<BorderWidth>().width.get(),
                palette.stroke_emphasis
            );
            assert_eq!(bounds(&harness), rest_bounds);
            if widget.downcast::<Button>().is_none() {
                assert!(!widget.get_prop::<Background>().is_visible());
            }
            assert_ne!(harness.render(), rest);
            harness.focus_on(None);
            assert_eq!(harness.render(), rest);
        }
        let mut palette = Palette::load("gray");
        palette.stroke_emphasis = 3.0;
        let button = Button::new(Label::new("Save").prepare()).prepare();
        let id = button.id();
        check(button, id, &palette);
        let checkbox = Checkbox::new(true, "Hinting").prepare();
        let id = checkbox.id();
        check(checkbox, id, &palette);
        let radio = RadioButton::new(true, "Outline").prepare();
        let id = radio.id();
        check(
            masonry::widgets::RadioGroup::new(radio).prepare(),
            id,
            &palette,
        );
    }

    #[test]
    fn a_stock_divider_uses_the_same_surface_as_section_rules() {
        let palette = Palette::load("light");
        let harness = TestHarness::create_with_size(
            widget_properties(&palette),
            NewWidget::new(Divider::horizontal()),
            (120, 8),
        );
        assert_eq!(
            harness.root_widget().get_prop::<ContentColor>().color,
            palette.divider
        );
    }

    #[test]
    fn field_focus_is_visible_and_preserves_the_editable_bounds() {
        for &theme in runebender::ui::theme::BUILTIN_THEME_IDS {
            let pal = Palette::load(theme);
            let input = TextInput::new("320");
            let text_id = input.area_pod().id();
            let mut harness = TestHarness::create_with_size(
                widget_properties(&pal),
                NewWidget::new(input),
                (120, 28),
            );
            let geometry = |harness: &TestHarness<TextInput>| {
                let text = harness.get_widget_with_id(text_id);
                text.ctx()
                    .window_transform()
                    .transform_rect_bbox(text.ctx().border_box())
            };
            let outline = |harness: &TestHarness<TextInput>| {
                let field = harness.root_widget();
                (
                    field.get_prop::<BorderColor>().color,
                    field.get_prop::<BorderWidth>().width,
                )
            };
            let rest = outline(&harness);
            let bounds = geometry(&harness);
            harness.focus_on(Some(text_id));
            assert_eq!(
                outline(&harness),
                (pal.focus_ring, Length::px(pal.stroke_emphasis)),
                "{theme} field focus",
            );
            assert_eq!(geometry(&harness), bounds, "{theme} text moved on focus");
            harness.focus_on(None);
            assert_eq!(outline(&harness), rest, "{theme} field kept its focus ring");
        }
    }

    #[test]
    fn disabled_empty_fields_keep_a_quieter_outline_without_brightening() {
        for theme in ["dark", "gray", "light"] {
            let pal = Palette::load(theme);
            let mut harness = TestHarness::create_with(
                widget_properties(&pal),
                NewWidget::new(TextInput::new("")),
                TestHarnessParams::default()
                    .with_size((120, 28))
                    .with_background(pal.panel),
            );
            let enabled = harness.render();
            harness.edit_root_widget(|mut input| input.ctx.set_disabled(true));
            let disabled = harness.render();
            // These three palettes use neutral grays for the panel, field face and outline.
            let panel = pal.panel.to_rgba8().r;
            assert!(
                disabled.get_pixel(60, 14).0[0] <= enabled.get_pixel(60, 14).0[0],
                "{theme} disabled field fill"
            );
            let enabled_edge = enabled.get_pixel(60, 0).0[0];
            let disabled_edge = disabled.get_pixel(60, 0).0[0];
            assert!(
                disabled_edge.abs_diff(panel) < enabled_edge.abs_diff(panel),
                "{theme} disabled field outline"
            );
            harness.edit_root_widget(|mut input| input.ctx.set_disabled(false));
            assert_eq!(harness.render(), enabled, "{theme} editable field");
        }
    }
}
