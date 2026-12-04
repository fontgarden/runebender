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
    Alpha, INPUT_BASELINE_OFFSET, INPUT_HORIZONTAL_INSET, INPUT_INSET, Stroke,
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
    let focus_width = pal.stroke_emphasis.max(pal.stroke);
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

    // A plain button is the Secondary control: the button face in an outline.
    // Keep the stock button's content box fixed when focus widens its border.
    let button_padding =
        |extra: f64| Padding::from_vh(Length::px(6.0 - extra), Length::px(16.0 - extra));
    properties.insert::<Button, _>(button_padding(0.0));
    properties.insert::<Button, _>(Background::Color(pal.button));
    properties.insert::<Button, _>(BorderColor { color: pal.outline });
    properties.insert::<Button, _>(stroke);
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
        let extra = (focus_width - pal.stroke).min(6.0);
        stack.push_layer(
            Selector::new().with_focused(true),
            (
                focus,
                BorderWidth {
                    width: Length::px(pal.stroke + extra),
                },
                button_padding(extra),
            ),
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

    let spare = pal.layout.control_height - pal.typography.body_line_height() - 2.0 * pal.stroke;
    let vertical_inset = (spare * 0.5).clamp(0.0, INPUT_INSET);
    let baseline = (vertical_inset - 1.0).clamp(0.0, INPUT_BASELINE_OFFSET);
    let input_padding = |extra_stroke| Padding {
        left: Length::px(INPUT_HORIZONTAL_INSET - extra_stroke),
        right: Length::px(INPUT_HORIZONTAL_INSET - extra_stroke),
        top: Length::px(vertical_inset + baseline - extra_stroke),
        bottom: Length::px(vertical_inset - baseline - extra_stroke),
    };
    properties.insert::<TextInput, _>(input_padding(0.0));
    properties.insert::<TextInput, _>(Background::Color(pal.field()));
    properties.insert::<TextInput, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<TextInput, _>(stroke);
    properties.insert::<TextInput, _>(control_radius);
    properties.insert::<TextInput, _>(PlaceholderColor::new(pal.placeholder_ink()));
    properties.insert::<TextInput, _>(CaretColor { color: pal.text });
    properties.insert::<TextInput, _>(text_selection);
    {
        let mut stack = PropertyStack::new();
        let focused = Selector::new().with_focused(true);
        stack.push_layer(focused.clone(), focus);
        if pal.field_outline == pal.focus_ring {
            // Themes may reuse one ink for both rings. Spend existing padding on the
            // emphasized stroke so focus is visible without moving the text or caret.
            let extra = (pal.stroke_emphasis - pal.stroke)
                .max(Stroke::Hairline.px())
                .min(INPUT_HORIZONTAL_INSET.min(vertical_inset - baseline));
            stack.push_layer(
                focused,
                (
                    BorderWidth {
                        width: Length::px(pal.stroke + extra),
                    },
                    input_padding(extra),
                ),
            );
        }
        // An empty field has no text to dim. Use the neutral control surface and
        // the same subdued edge as other disabled controls.
        stack.push_layer(
            Selector::new().with_disabled(true),
            (
                Background::Color(pal.control),
                BorderColor {
                    color: pal.field_outline.multiply_alpha(Alpha::Disabled.value()),
                },
            ),
        );
        properties.insert_stack::<TextInput>(stack);
    }
    for_text_areas(&mut properties, pal, text_selection, disabled_ink);

    properties.insert::<Checkbox, _>(Background::Color(pal.field()));
    properties.insert::<Checkbox, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<Checkbox, _>(stroke);
    properties.insert::<Checkbox, _>(control_radius);
    properties.insert::<Checkbox, _>(CheckmarkColor { color: pal.text });
    properties.insert::<RadioButton, _>(Background::Color(pal.field()));
    properties.insert::<RadioButton, _>(BorderColor {
        color: pal.field_outline,
    });
    properties.insert::<RadioButton, _>(stroke);
    properties.insert::<RadioButton, _>(CheckmarkColor { color: pal.text });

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
        stack.push_layer(Selector::new().with_focused(true), focus);
        stack.push_layer(
            Selector::new().with_disabled(true),
            (
                Background::Color(pal.control),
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
    use masonry_testing::TestHarness;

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
            let rest = harness.render();
            harness.focus_on(Some(id));
            assert_eq!(
                harness
                    .get_widget_with_id(id)
                    .get_prop::<BorderColor>()
                    .color,
                palette.focus_ring
            );
            assert_ne!(harness.render(), rest);
            harness.focus_on(None);
            assert_eq!(harness.render(), rest);
        }
        let palette = Palette::load("gray");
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
        for theme in ["gray", "light"] {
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
            assert_ne!(outline(&harness), rest, "{theme} field needs visible focus");
            assert_eq!(geometry(&harness), bounds, "{theme} text moved on focus");
            harness.focus_on(None);
            assert_eq!(outline(&harness), rest, "{theme} field kept its focus ring");
        }
    }

    #[test]
    fn an_empty_field_repaints_when_its_availability_changes() {
        for theme in ["gray", "light"] {
            let pal = Palette::load(theme);
            let mut harness = TestHarness::create_with_size(
                widget_properties(&pal),
                NewWidget::new(TextInput::new("")),
                (120, 28),
            );
            let enabled = harness.render();
            harness.edit_root_widget(|mut input| input.ctx.set_disabled(true));
            assert_ne!(harness.render(), enabled, "{theme} disabled field");
            harness.edit_root_widget(|mut input| input.ctx.set_disabled(false));
            assert_eq!(harness.render(), enabled, "{theme} editable field");
        }
    }
}
