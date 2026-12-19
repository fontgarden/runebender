// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A searchable command panel made of stock text input and button widgets.

use crate::application::command::{
    AppAction,
    palette::{Context, Operation, Target},
    registry::{Entry as Command, Kind, SPECS},
};

use crate::application::design::{Space, UI_FONT_FAMILY, theme::Palette};
use masonry::core::{
    CollectionWidget, MutateCtx, NewWidget, StyleProperty, Widget, WidgetId, WidgetPod,
};
use masonry::layout::Length;
use masonry::properties::types::CrossAxisAlignment;
use masonry::properties::{Background, BorderColor, BorderWidth, CornerRadius, Gap, Padding};
use masonry::widgets::{Button, Flex, InsertNewline, Label, SizedBox, TextArea, TextInput};

#[derive(Clone, Debug)]
pub(crate) enum Choice {
    Menu(AppAction),
    Typed(Operation, Target),
}

impl From<AppAction> for Choice {
    fn from(action: AppAction) -> Self {
        Self::Menu(action)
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
    pub buttons: Vec<(WidgetId, Choice)>,
    rows: usize,
    context: Context,
}

impl Picker {
    pub(super) fn new(
        commands: &[Command],
        palette: &Palette,
        previous_focus: Option<WidgetId>,
        context: Context,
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
        let (buttons, children) = results("", &context, commands, palette.typography.body_size);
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
            context,
        }
    }

    pub(super) fn filter(
        &mut self,
        ctx: &mut MutateCtx<'_>,
        query: &str,
        commands: &[Command],
        size: f32,
    ) {
        let (buttons, children) = results(query, &self.context, commands, size);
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

type Results = (Vec<(WidgetId, Choice)>, Vec<NewWidget<dyn Widget>>);

fn examples(kinds: &[Kind]) -> String {
    kinds
        .iter()
        .filter_map(|kind| SPECS.iter().find(|spec| spec.kind == *kind))
        .map(|spec| spec.example)
        .collect::<Vec<_>>()
        .join("    ·    ")
}

fn guide(query: &str, commands: &[Command]) -> Vec<String> {
    let mut groups = Vec::new();
    for cmd in commands {
        let name = cmd.group();
        if !groups.contains(&name) {
            groups.push(name);
        }
    }
    let mut parts = query.split_whitespace();
    let Some(name) = parts.next() else {
        let mut lines = vec!["Browse with ? and a category, e.g. ? File".into()];
        lines.extend(groups.chunks(4).map(|chunk| chunk.join("   ·   ")));
        lines.push("Try ? Examples for syntax or ? Width for details".into());
        lines.push(examples(&[Kind::Open, Kind::Proof]));
        lines.push(examples(&[Kind::Width, Kind::Left]));
        lines.push(examples(&[Kind::Move, Kind::X, Kind::Y]));
        return lines;
    };
    if name.eq_ignore_ascii_case("examples") {
        return SPECS
            .iter()
            .map(|spec| format!("{}    ·    {}", spec.example, spec.syntax))
            .collect();
    }
    let rows: Vec<_> = commands
        .iter()
        .filter(|c| c.group().eq_ignore_ascii_case(name))
        .collect();
    if rows.is_empty() {
        let help: Vec<_> = SPECS
            .iter()
            .filter(|spec| {
                spec.prefixes
                    .iter()
                    .any(|prefix| prefix.eq_ignore_ascii_case(query.trim()))
            })
            .flat_map(|spec| {
                [
                    spec.syntax.to_owned(),
                    spec.help.to_owned(),
                    format!("Example · {}", spec.example),
                ]
            })
            .collect();
        if !help.is_empty() {
            return help;
        }
        return vec!["Unknown category · type ? for the index".into()];
    }
    let pages = rows.len().div_ceil(6);
    let page = parts
        .next()
        .and_then(|p| p.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, pages);
    let title = rows[0].group();
    let mut lines = vec![if page < pages {
        format!(
            "{title} · {page} of {pages}    Next page: ? {title} {}",
            page + 1
        )
    } else {
        format!("{title} · {page} of {pages}    Type ? for the index")
    }];
    lines.extend(
        rows.into_iter()
            .skip((page - 1) * 6)
            .take(6)
            .map(|cmd| match cmd.accelerator {
                Some(key) => format!("{}    {}", cmd.title, key.replace("CmdOrCtrl", "Cmd/Ctrl")),
                None => cmd.title.into(),
            }),
    );
    lines
}

fn results(query: &str, context: &Context, commands: &[Command], size: f32) -> Results {
    let query = query.trim();
    let label = |s: String| {
        Label::new(s)
            .with_style(StyleProperty::FontFamily(UI_FONT_FAMILY.into()))
            .with_style(StyleProperty::FontSize(size))
            .prepare()
    };
    let mut buttons = Vec::new();
    let mut children = Vec::new();
    let mut rows = Vec::new();
    if let Some(category) = query.strip_prefix('?') {
        children.extend(
            guide(category, commands)
                .into_iter()
                .map(|s| label(s).erased()),
        );
    } else if let Some(result) = context.parse(query) {
        match result {
            Ok((op, preview)) => {
                if let Some(target) = &context.target {
                    rows.push((preview, Choice::Typed(op, target.clone())));
                }
            }
            Err(message) => children.push(label(message.into()).erased()),
        }
    } else {
        let lower = query.to_lowercase();
        let mut matches: Vec<_> = commands
            .iter()
            .filter_map(|command| {
                let title = command.title.to_lowercase();
                let score = rank(&lower, &title)
                    .or_else(|| rank(&lower, &command.label().to_lowercase()))?;
                Some((score, command))
            })
            .collect();
        matches.sort_by_key(|(score, _)| *score);
        if query.is_empty() {
            matches.retain(|(_, command)| {
                matches!(
                    command.action,
                    AppAction::NewFont
                        | AppAction::OpenFont
                        | AppAction::SelectAll
                        | AppAction::ZoomToFit
                        | AppAction::Undo
                )
            });
            if !context.summary.is_empty() {
                children.push(label(context.summary.clone()).erased());
            }
            children
                .push(label("Type ? for commands and shortcuts · Esc to close".into()).erased());
            if context.names.is_some() {
                children.push(label(examples(&[Kind::Open, Kind::Proof])).erased());
                if context.editor.is_some() {
                    children.push(label(examples(&[Kind::Width, Kind::Move])).erased());
                }
            }
        } else {
            for example in SPECS
                .iter()
                .map(|spec| spec.example)
                .filter(|ex| ex.to_ascii_lowercase().contains(&lower))
                .take(2)
            {
                children.push(label(format!("Example · {example}")).erased());
            }
        }
        rows.extend(
            matches
                .into_iter()
                .take(7_usize.saturating_sub(children.len()))
                .map(|(_, cmd)| (cmd.label(), Choice::Menu(cmd.action))),
        );
    }
    for (title, choice) in rows {
        let button = Button::new(label(title)).prepare();
        buttons.push((button.id(), choice));
        children.push(button.erased());
    }
    if children.is_empty() {
        children.push(label("No matching commands · type ? for help".into()).erased());
    }
    (buttons, children)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_index_uses_enabled_rows_and_pages_without_actions() {
        let commands: Vec<_> = ["One", "Two", "Three", "Four", "Five", "Six", "Seven"]
            .into_iter()
            .map(|title| Command {
                title,
                menu: "Path",
                accelerator: Some("CmdOrCtrl+Z"),
                action: AppAction::Undo,
            })
            .collect();
        let first = guide("path", &commands);
        assert!(first[0].contains("? Path 2"));
        assert_eq!(first.len(), 7);
        let last = guide("Path 2", &commands);
        assert_eq!(last[1], "Seven    Cmd/Ctrl+Z");
        assert!(guide("", &commands).iter().any(|s| s == "Path"));
        assert_eq!(guide("examples", &commands).len(), SPECS.len());
        for query in ["?", "? Path 2", "Width -1", "Move right 5"] {
            assert!(
                results(query, &Context::default(), &commands, 12.)
                    .0
                    .is_empty()
            );
        }
    }

    #[test]
    fn search_keeps_letter_order_and_prefers_contiguous_matches() {
        assert!(rank("zfit", "zoom to fit").is_some());
        assert!(rank("zift", "zoom to fit").is_none());
        assert!(rank("fit", "zoom to fit") < rank("fit", "font info test"));
    }
}
