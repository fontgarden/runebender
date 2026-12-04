// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A searchable command panel made of stock text input and button widgets.

use crate::application::app_action::AppAction;
use crate::application::design::{Space, UI_FONT_FAMILY, theme::Palette};
use masonry::core::{
    CollectionWidget, MutateCtx, NewWidget, StyleProperty, Widget, WidgetId, WidgetPod,
};
use masonry::layout::Length;
use masonry::properties::types::CrossAxisAlignment;
use masonry::properties::{Background, BorderColor, BorderWidth, CornerRadius, Gap, Padding};
use masonry::widgets::{Button, Flex, InsertNewline, Label, SizedBox, TextArea, TextInput};

/// A currently available command from the menu and shortcut table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Command {
    pub title: &'static str,
    pub menu: &'static str,
    pub action: AppAction,
}

impl Command {
    fn label(self) -> String {
        if self.menu.is_empty() {
            self.title.to_owned()
        } else {
            format!("{} · {}", self.menu, self.title)
        }
    }
}

fn rank(query: &str, label: &str) -> Option<(bool, usize)> {
    if let Some(offset) = label.find(query) {
        return Some((false, offset));
    }
    let mut chars = label.char_indices();
    let mut first = None;
    let mut last = 0;
    for wanted in query.chars().filter(|c| !c.is_whitespace()) {
        let (index, _) = chars.find(|(_, c)| *c == wanted)?;
        first.get_or_insert(index);
        last = index;
    }
    Some((true, last - first.unwrap_or(0)))
}

pub(super) struct Picker {
    pub panel: WidgetPod<Flex>,
    pub backdrop: WidgetPod<SizedBox>,
    pub search: WidgetId,
    pub previous_focus: Option<WidgetId>,
    pub buttons: Vec<(WidgetId, AppAction)>,
    rows: usize,
}

impl Picker {
    pub(super) fn new(
        commands: &[Command],
        palette: &Palette,
        previous_focus: Option<WidgetId>,
    ) -> Self {
        let input = TextInput::from_text_area(
            TextArea::new_editable("")
                .with_style(StyleProperty::FontFamily(UI_FONT_FAMILY.into()))
                .with_style(StyleProperty::FontSize(palette.typography.body_size))
                .with_insert_newline(InsertNewline::Never)
                .prepare(),
        )
        .with_placeholder("Search commands");
        let search = input.area_pod().id();
        let (buttons, children) = results("", commands, palette.typography.body_size);
        let rows = children.len();
        let panel = children
            .into_iter()
            .fold(
                Flex::column()
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .with_fixed(input.prepare()),
                Flex::with_fixed,
            )
            .prepare()
            .with_props((
                Background::Color(palette.panel),
                BorderColor {
                    color: palette.outline,
                },
                BorderWidth {
                    width: Length::px(palette.stroke),
                },
                CornerRadius {
                    radius: Length::px(palette.control_radius),
                },
                Padding::all(Space::Md.length()),
                Gap::new(Space::Sm.length()),
            ))
            .to_pod();
        Self {
            panel,
            backdrop: SizedBox::empty().prepare().to_pod(),
            search,
            previous_focus,
            buttons,
            rows,
        }
    }

    pub(super) fn filter(
        &mut self,
        ctx: &mut MutateCtx<'_>,
        query: &str,
        commands: &[Command],
        size: f32,
    ) {
        let (buttons, children) = results(query, commands, size);
        self.buttons = buttons;
        let previous = std::mem::replace(&mut self.rows, children.len());
        let mut panel = ctx.get_mut(&mut self.panel);
        for _ in 0..previous {
            Flex::remove(&mut panel, 1);
        }
        for child in children {
            Flex::add_fixed(&mut panel, child);
        }
    }
}

type Results = (Vec<(WidgetId, AppAction)>, Vec<NewWidget<dyn Widget>>);

fn results(query: &str, commands: &[Command], size: f32) -> Results {
    let query = query.trim().to_lowercase();
    let mut matches: Vec<_> = commands
        .iter()
        .filter_map(|command| {
            let title = command.title.to_lowercase();
            let score =
                rank(&query, &title).or_else(|| rank(&query, &command.label().to_lowercase()))?;
            Some((score, command))
        })
        .collect();
    matches.sort_by_key(|(score, _)| *score);
    let label = |s: String| {
        Label::new(s)
            .with_style(StyleProperty::FontFamily(UI_FONT_FAMILY.into()))
            .with_style(StyleProperty::FontSize(size))
            .prepare()
    };
    let mut buttons = Vec::new();
    let mut children = Vec::new();
    for (_, command) in matches.into_iter().take(7) {
        let button = Button::new(label(command.label())).prepare();
        buttons.push((button.id(), command.action));
        children.push(button.erased());
    }
    if children.is_empty() {
        children.push(label("No matching commands".into()).erased());
    }
    (buttons, children)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_keeps_letter_order_and_prefers_contiguous_matches() {
        assert!(rank("zfit", "zoom to fit").is_some());
        assert!(rank("zift", "zoom to fit").is_none());
        assert!(rank("fit", "zoom to fit") < rank("fit", "font info test"));
    }
}
