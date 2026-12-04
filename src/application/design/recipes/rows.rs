// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The panel language: what a section is made of.
//!
//! A panel section is built from [`Group`]s, and a group from [`Row`]s.
//! There is no other way to put content in a section. A panel module
//! never reaches for a bare label, column, or button; it describes its
//! section in this vocabulary and the builder owns every measurement,
//! color, and divider. `tests/panel_vocabulary.rs` fails the build when
//! a panel file reaches past this module.
//!
//! The four rules, which the builder enforces:
//!
//! 1. A section is one question. Its title is a short noun phrase in
//!    title case. It holds groups, and each group answers one part of
//!    the question.
//! 2. A group is a caption and its rows, spaced by [`crate::application::design::PANEL_GROUP_ROW_GAP`].
//!    Groups are separated by a hairline that stops at the section
//!    margin, with [`Space::Lg`] above and below. Sections are
//!    separated by the full-width rule that `panel_group` owns. Three
//!    spacings, two dividers, no others.
//! 3. Prose is state, not instruction. A section never explains itself
//!    at the top. [`Row::Meta`] is one muted line under the thing it
//!    describes. Instructions live where the action is.
//! 4. One [`Row::Primary`] per section. Everything else is
//!    [`Row::Secondary`] or [`Row::Quiet`]. Facts go behind
//!    [`Row::Details`].
//!
//! Captions and titles are title case. Nothing here uppercases text,
//! and nothing here may start.
//!
//! If a feature needs a row that is not here, add it to [`Row`] once,
//! with a reason in its doc comment. Every panel then has it.

use std::sync::Arc;

use crate::application::widgets::keyed_canvas::keyed_canvas;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::{FlexSpacer, canvas, sized_box};
use xilem::{AnyWidgetView, WidgetView};

use super::{Marker, button, kv, marker, prose, prose_muted};
use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::theme::Palette;
use crate::application::design::{
    ControlKind, ControlSize, ControlStyle, DOCK_WIDTH, Region, Space, TextSize, column, row,
};
use crate::application::view::label;
use crate::application::workspace::Workspace;

/// A click handler a row carries. Boxed so rows of different kinds can
/// share one list.
pub(crate) type Click = Arc<dyn Fn(&mut Workspace) + Send + Sync>;
/// A handler that receives the index the person picked.
pub(crate) type Pick = Arc<dyn Fn(&mut Workspace, usize) + Send + Sync>;
/// A handler that receives a slider's value.
pub(crate) type Slide = Arc<dyn Fn(&mut Workspace, f64) + Send + Sync>;
/// A handler that receives a field's text.
pub(crate) type Typed = Arc<dyn Fn(&mut Workspace, String) + Send + Sync>;

/// One icon command in reading order. Its caller supplies the existing command's intent and state.
pub(crate) struct IconCommand {
    pub(crate) icon: &'static str,
    pub(crate) label: &'static str,
    pub(crate) shortcut: Option<String>,
    pub(crate) enabled: bool,
    pub(crate) on_click: Click,
}

/// Wrap a closure as a [`Click`].
pub(crate) fn click(f: impl Fn(&mut Workspace) + Send + Sync + 'static) -> Click {
    Arc::new(f)
}

/// A square preview with a caption, for [`Row::Tiles`].
pub(crate) struct Tile {
    /// The word under the square.
    pub(crate) caption: String,
    /// The drawing, already fitted to [`TILE_PX`].
    pub(crate) path: kurbo::BezPath,
}

/// The side of a tile, in logical pixels.
pub(crate) const TILE_PX: f64 = 56.0;

/// The semantic emphasis of a disclosure marker.
#[derive(Clone, Copy)]
pub(crate) enum DisclosureTone {
    Neutral,
    Positive,
    Warning,
    Danger,
}

/// One line of a group. Each variant is a complete row with its own
/// typography, height, and color; a caller supplies only content.
pub(crate) enum Row {
    /// One muted line that says what the row above is. State, never
    /// instruction.
    Meta(String),
    /// One line in body ink: a note or a result.
    Prose(String),
    /// Read-only, selectable prose whose original text is available to copy.
    #[cfg(not(target_arch = "wasm32"))]
    SelectableText(String),
    /// A text field: a caption over a control-height input. Enter
    /// commits.
    Field {
        caption: &'static str,
        placeholder: &'static str,
        value: String,
        on_change: Typed,
        on_enter: Typed,
    },
    /// One of several, as a list of rows with the chosen one inverted.
    /// A list, not a popup or a field, so what is available and what
    /// is chosen are both visible at once.
    Picker {
        choices: Vec<String>,
        chosen: Option<usize>,
        on_pick: Pick,
    },
    /// A set of words or tags as pills, in as many lines as the dock
    /// needs. Each pill is a control: clicking picks it, and the chosen
    /// one is inverted.
    Chips {
        items: Vec<String>,
        chosen: Option<usize>,
        on_pick: Pick,
    },
    /// Independently selectable pills with their current pressed states.
    ToggleChips {
        items: Vec<(String, bool)>,
        on_toggle: Pick,
    },
    /// Two or three exclusive options as one segmented control.
    Choice {
        options: Vec<String>,
        chosen: usize,
        on_pick: Pick,
    },
    /// The one thing the section is for. Filled, full width. One per
    /// section.
    Primary { text: String, on_click: Click },
    /// The other way to do it. Outlined, full width.
    Secondary { text: String, on_click: Click },
    /// Rare or reversible: Stop, Cancel, Undo. Text only, muted.
    Quiet { text: String, on_click: Click },
    /// Something in progress: one sentence and, when known, how far.
    Status { text: String, fraction: Option<f64> },
    /// Square previews with a caption each.
    Tiles(Vec<Tile>),
    /// Related icon commands in equal-width slots, each with a discoverable name and shortcut.
    CommandGrid(Vec<IconCommand>),
    /// X, Y, width and height edit the selection about the picked reference point.
    Bounds(super::BoundsEditor),
    /// Shaped font proof lines, sized by their existing spacing or waterfall layout.
    /// This keeps each sidebar proof inside the standard folding section vocabulary.
    Specimen {
        block: crate::application::view::canvas::specimen::Block,
        ascender: f64,
        descender: f64,
    },
    /// Facts: name left, value right, one row each.
    KeyValue(Vec<(String, String)>),
    /// Rows nobody needs every day, behind a disclosure. The key is the
    /// collapse key; details start closed.
    #[expect(
        dead_code,
        reason = "the vocabulary is closed: a row nothing uses yet is still part of it"
    )]
    Details { key: &'static str, rows: Vec<Self> },
    /// An expandable result whose label and state belong to the caller.
    Disclosure {
        label: String,
        tone: DisclosureTone,
        open: bool,
        on_toggle: Click,
        rows: Vec<Self>,
    },
    /// One of many, in one row: the caption and the chosen name. Clicking the row opens the
    /// list under it, and picking closes it again. For a choice too long to keep on screen.
    Dropdown {
        /// The collapse key that holds whether the list is open.
        key: &'static str,
        caption: String,
        choices: Vec<String>,
        chosen: Option<usize>,
        on_pick: Pick,
    },
    /// A value on a range, with its caption and current reading.
    Slider {
        caption: String,
        min: f64,
        max: f64,
        value: f64,
        on_change: Slide,
    },
}

/// A caption and its rows.
pub(crate) struct Group {
    /// The name of the group, in title case. Empty when the section
    /// has one group: the section title is then the caption, and a
    /// second line saying the same thing is noise.
    pub(crate) caption: &'static str,
    pub(crate) rows: Vec<Row>,
}

impl Group {
    pub(crate) fn new(caption: &'static str, rows: Vec<Row>) -> Self {
        Self { caption, rows }
    }
}

/// A complete folding section built from groups: the shared header,
/// collapse state, inset, group dividers, and the full-width rule.
pub(crate) fn section_of(
    app: &Workspace,
    key: &'static str,
    title: &str,
    groups: Vec<Group>,
) -> super::PanelSection<impl WidgetView<Workspace> + use<>> {
    super::panel_section(app, key, title, body_of(app, groups))
}

/// A section and, under its full-width rule, a Details strip: the facts
/// nobody needs every day, visibly outside the section they describe.
pub(crate) fn section_with_details(
    app: &Workspace,
    key: &'static str,
    title: &'static str,
    groups: Vec<Group>,
    details: Vec<Row>,
) -> impl WidgetView<Workspace> + use<> {
    let strip = details_view(app, key, details);
    super::panel_stack((
        section_of(app, key, title, groups).mount(),
        super::panel_group(&app.palette, strip),
    ))
}

/// The groups of a section without the header, for a caller that owns
/// its own frame.
pub(crate) fn body_of(app: &Workspace, groups: Vec<Group>) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let mut children: Vec<Box<AnyWidgetView<Workspace>>> = Vec::new();
    for (index, group) in groups.into_iter().enumerate() {
        if index > 0 {
            children.push(super::section_rule(pal).boxed());
        }
        children.push(group_view(app, group).boxed());
    }
    column(Region::List, children).gap(Space::Lg)
}

fn group_view(app: &Workspace, group: Group) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let mut children: Vec<Box<AnyWidgetView<Workspace>>> = Vec::new();
    if !group.caption.is_empty() {
        children.push(caption(pal, group.caption).boxed());
    }
    for row in group.rows {
        children.push(row_view(app, row));
    }
    column(Region::List, children).gap(crate::application::design::PANEL_GROUP_ROW_GAP)
}

/// The name of a group: caption size, muted, title case as written.
fn caption(pal: &Palette, text: &'static str) -> impl WidgetView<Workspace> + use<> {
    label(text)
        .text_size(TextSize::Caption.px())
        .color(pal.text_muted)
}

fn row_view(app: &Workspace, row: Row) -> Box<AnyWidgetView<Workspace>> {
    let pal = &app.palette;
    match row {
        Row::Specimen {
            block,
            ascender,
            descender,
        } => {
            crate::application::view::canvas::specimen::block_view(app, block, ascender, descender)
                .boxed()
        }
        Row::Meta(text) => prose_muted(pal, text).boxed(),
        Row::Prose(text) => prose(pal, text).boxed(),
        #[cfg(not(target_arch = "wasm32"))]
        Row::SelectableText(text) => {
            crate::application::widgets::selectable_text::selectable_text::<Workspace, ()>(text)
                .color(pal.text)
                .boxed()
        }
        Row::Field {
            caption,
            placeholder,
            value,
            on_change,
            on_enter,
        } => super::labeled_control(
            pal,
            caption,
            super::field_bare(
                pal,
                placeholder,
                value,
                move |app, v| on_change(app, v),
                move |app, v| on_enter(app, v),
            ),
        )
        .boxed(),
        Row::Picker {
            choices,
            chosen,
            on_pick,
        } => picker(pal, choices, chosen, on_pick).boxed(),
        Row::Chips {
            items,
            chosen,
            on_pick,
        } => chips(
            pal,
            items
                .into_iter()
                .enumerate()
                .map(|(index, item)| (item, chosen == Some(index)))
                .collect(),
            on_pick,
        )
        .boxed(),
        Row::ToggleChips { items, on_toggle } => chips(pal, items, on_toggle).boxed(),
        Row::Choice {
            options,
            chosen,
            on_pick,
        } => choice(pal, options, chosen, on_pick).boxed(),
        Row::Primary { text, on_click } => primary(pal, text, on_click).boxed(),
        Row::Secondary { text, on_click } => secondary(pal, text, on_click).boxed(),
        Row::Quiet { text, on_click } => quiet(pal, text, on_click).boxed(),
        Row::Status { text, fraction } => status(pal, text, fraction).boxed(),
        Row::Tiles(tiles) => tiles_view(pal, tiles).boxed(),
        Row::CommandGrid(commands) => command_grid(app, commands).boxed(),
        Row::Bounds(bounds) => bounds.view(pal).boxed(),
        Row::KeyValue(pairs) => column(
            Region::List,
            pairs
                .into_iter()
                .map(|(k, v)| kv(pal, k, v))
                .collect::<Vec<_>>(),
        )
        .gap(Space::None)
        .boxed(),
        Row::Details { key, rows } => details(app, key, rows).boxed(),
        Row::Disclosure {
            label,
            tone,
            open,
            on_toggle,
            rows,
        } => disclosure_view(app, label, tone, open, on_toggle, rows).boxed(),
        Row::Dropdown {
            key,
            caption,
            choices,
            chosen,
            on_pick,
        } => dropdown(app, key, caption, choices, chosen, on_pick).boxed(),
        Row::Slider {
            caption,
            min,
            max,
            value,
            on_change,
        } => slider(pal, caption, min, max, value, on_change).boxed(),
    }
}

fn command_grid(app: &Workspace, commands: Vec<IconCommand>) -> impl WidgetView<Workspace> + use<> {
    use crate::application::design::COMMAND_GRID_ICON_SIZE;
    use xilem::view::{GridTrackSize, grid, repeat_tracks};

    const COLUMNS: usize = 5;
    let pal = &app.palette;
    let n_rows = commands.len().div_ceil(COLUMNS);
    let controls: Vec<_> = commands
        .into_iter()
        .map(|command| {
            let style = ControlStyle::new(pal, ControlKind::Bare).disabled(pal, !command.enabled);
            icon_button(style, command.icon, command.label, move |app| {
                (command.on_click)(app);
            })
            .icon_size(COMMAND_GRID_ICON_SIZE)
            .tile_size(ControlSize::Control.px())
            .command_hint(pal, command.shortcut, &app.command_hint_owner)
        })
        .collect();
    grid(controls)
        .columns(repeat_tracks(COLUMNS, GridTrackSize::FRACTION))
        .rows(repeat_tracks(
            n_rows,
            GridTrackSize::Fixed(ControlSize::Control.length()),
        ))
        .gap(Space::Sm)
}

/// The ink and face of a button by its weight in the section.
fn primary(pal: &Palette, text: String, on_click: Click) -> impl WidgetView<Workspace> + use<> {
    let style = ControlStyle::new(pal, ControlKind::Primary);
    sized_box(button(
        style,
        label(text)
            .text_size(TextSize::Body.px())
            .color(style.ink()),
        move |app: &mut Workspace| on_click(app),
    ))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::from(ControlSize::Control),
    ))
}

fn secondary(pal: &Palette, text: String, on_click: Click) -> impl WidgetView<Workspace> + use<> {
    let style = ControlStyle::new(pal, ControlKind::Secondary);
    sized_box(button(
        style,
        label(text)
            .text_size(TextSize::Body.px())
            .color(style.ink()),
        move |app: &mut Workspace| on_click(app),
    ))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::from(ControlSize::Control),
    ))
}

fn quiet(pal: &Palette, text: String, on_click: Click) -> impl WidgetView<Workspace> + use<> {
    let style = ControlStyle::new(pal, ControlKind::Quiet);
    sized_box(
        button(
            style,
            label(text)
                .text_size(TextSize::Body.px())
                .color(style.ink()),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(masonry::properties::Padding::horizontal(Space::Sm.length())),
    )
    .dims(Dimensions::new(Dim::Auto, Dim::from(ControlSize::Row)))
}

/// The choices as rows at control height, the chosen one inverted,
/// the same silhouette as every other control in the section. With
/// nothing to choose from, one muted line says so.
pub(crate) fn picker(
    pal: &Palette,
    choices: Vec<String>,
    chosen: Option<usize>,
    on_pick: Pick,
) -> impl WidgetView<Workspace> + use<> {
    let empty = choices
        .is_empty()
        .then(|| prose_muted(pal, "None installed".to_owned()));
    let rows: Vec<_> = choices
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let on_pick = on_pick.clone();
            let style =
                ControlStyle::new(pal, ControlKind::Toggle).selected(pal, chosen == Some(i));
            sized_box(button(
                style,
                label(text)
                    .text_size(TextSize::Body.px())
                    .color(style.ink()),
                move |app: &mut Workspace| on_pick(app, i),
            ))
            .dims(Dimensions::new(
                Dim::Stretch,
                Dim::from(ControlSize::Control),
            ))
        })
        .collect();
    column(Region::List, (empty, rows)).gap(Space::Sm)
}

/// Words as pills. Masonry's flex does not wrap, so the lines are cut
/// here from the dock width and an average glyph width.
fn chips(
    pal: &Palette,
    items: Vec<(String, bool)>,
    on_pick: Pick,
) -> impl WidgetView<Workspace> + use<> {
    const GLYPH_PX: f64 = 6.5;
    let budget = DOCK_WIDTH - 2.0 * Space::Lg.px() - 2.0 * Space::Md.px();
    let width = |w: &str| w.chars().count() as f64 * GLYPH_PX + 2.0 * Space::Md.px();
    let mut lines: Vec<Vec<(usize, String, bool)>> = Vec::new();
    let mut used = 0.0;
    for (i, (word, active)) in items.into_iter().enumerate() {
        let w = width(&word);
        if lines.is_empty() || used + w + Space::Sm.px() > budget {
            lines.push(vec![(i, word, active)]);
            used = w;
        } else {
            used += w + Space::Sm.px();
            lines
                .last_mut()
                .expect("a line was just pushed")
                .push((i, word, active));
        }
    }
    let rows: Vec<_> = lines
        .into_iter()
        .map(|line| {
            let chips: Vec<_> = line
                .into_iter()
                .map(|(i, w, active)| {
                    let on_pick = on_pick.clone();
                    chip(pal, w, active, move |app| on_pick(app, i))
                })
                .collect();
            row(Region::Inline, chips)
        })
        .collect();
    column(Region::List, rows).gap(Space::Sm)
}

/// A pill: a button, so its text is centered by the same code that
/// centers every other button, inverted when chosen.
pub(crate) fn chip<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    active: bool,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    let style = ControlStyle::new(pal, ControlKind::Chip).selected(pal, active);
    sized_box(
        button(
            style,
            label(text)
                .text_size(TextSize::Body.px())
                .color(style.ink()),
            on_click,
        )
        .padding(masonry::properties::Padding::horizontal(Space::Md.length())),
    )
    .dims(Dimensions::new(Dim::Auto, Dim::from(ControlSize::Swatch)))
}

/// A segmented control: equal cells, the chosen one inverted.
fn choice(
    pal: &Palette,
    options: Vec<String>,
    chosen: usize,
    on_pick: Pick,
) -> impl WidgetView<Workspace> + use<> {
    let cells: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let on_pick = on_pick.clone();
            super::toggle(pal, text, i == chosen, move |app| on_pick(app, i)).flex(1.0)
        })
        .collect();
    row(Region::Inline, cells)
}

/// A sentence and, when the fraction is known, a thin bar under it.
fn status(
    pal: &Palette,
    text: String,
    fraction: Option<f64>,
) -> impl WidgetView<Workspace> + use<> {
    let track = pal.slider_track();
    let fill = pal.text;
    column(
        Region::List,
        (
            prose(pal, text),
            fraction.map(|f| {
                let f = f.clamp(0.0, 1.0);
                sized_box(keyed_canvas((f, track, fill), move |_, scene, size| {
                    use masonry::imaging::Painter;
                    use masonry::kurbo::{Rect, Shape as _};
                    let mut painter = Painter::new(scene);
                    let all = Rect::new(0.0, 0.0, size.width, size.height);
                    painter.fill(all.to_path(0.1), track).draw();
                    let done = Rect::new(0.0, 0.0, size.width * f, size.height);
                    painter.fill(done.to_path(0.1), fill).draw();
                }))
                .dims(Dimensions::new(
                    Dim::Stretch,
                    Dim::Fixed(Space::Sm.length()),
                ))
            }),
        ),
    )
    .gap(Space::Sm)
}

fn tiles_view(pal: &Palette, tiles: Vec<Tile>) -> impl WidgetView<Workspace> + use<> {
    let (ink, ground, outline, line) = (pal.text, pal.field(), pal.outline, pal.stroke);
    let views: Vec<_> = tiles
        .into_iter()
        .map(|tile| {
            let path = tile.path;
            column(
                Region::List,
                (
                    sized_box(canvas(move |_: &mut Workspace, _, scene, size| {
                        use masonry::imaging::Painter;
                        use masonry::kurbo::{Rect, Shape as _, Stroke};
                        let mut painter = Painter::new(scene);
                        let frame = Rect::new(0.0, 0.0, size.width, size.height);
                        painter.fill(frame.to_path(0.1), ground).draw();
                        painter
                            .stroke(frame.inset(-line / 2.0), &Stroke::new(line), outline)
                            .draw();
                        painter.fill(&path, ink).draw();
                    }))
                    .dims(Dimensions::new(
                        Dim::Fixed(Length::px(TILE_PX)),
                        Dim::Fixed(Length::px(TILE_PX)),
                    )),
                    label(tile.caption)
                        .text_size(TextSize::Caption.px())
                        .color(pal.text_muted),
                ),
            )
            .gap(Space::Xs)
        })
        .collect();
    row(Region::Inline, views)
}

fn details(
    app: &Workspace,
    key: &'static str,
    rows: Vec<Row>,
) -> impl WidgetView<Workspace> + use<> {
    details_view(app, key, rows)
}

/// The closed row of a [`Row::Dropdown`] and, while it is open, its list of choices.
fn dropdown(
    app: &Workspace,
    key: &'static str,
    caption_text: String,
    choices: Vec<String>,
    chosen: Option<usize>,
    on_pick: Pick,
) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    // Like details, a dropdown starts closed, so the key's presence means open.
    let open = app.collapsed.contains(key);
    let style = ControlStyle::new(pal, ControlKind::Secondary);
    let current = chosen
        .and_then(|index| choices.get(index).cloned())
        .unwrap_or_default();
    let list = open.then(|| {
        picker(
            pal,
            choices,
            chosen,
            Arc::new(move |app: &mut Workspace, index| {
                app.collapsed.remove(key);
                on_pick(app, index);
            }),
        )
    });
    column(
        Region::List,
        (
            row(
                Region::Inline,
                (
                    label(caption_text)
                        .text_size(TextSize::Body.px())
                        .color(pal.text_muted),
                    sized_box(
                        button(
                            style,
                            row(
                                Region::Inline,
                                (
                                    label(current)
                                        .text_size(TextSize::Body.px())
                                        .color(style.ink()),
                                    FlexSpacer::Flex(1.0),
                                    marker(
                                        if open { Marker::Open } else { Marker::Closed },
                                        style.ink(),
                                    ),
                                ),
                            ),
                            move |app: &mut Workspace| {
                                if !app.collapsed.remove(key) {
                                    app.collapsed.insert(key.into());
                                }
                            },
                        )
                        .padding(Space::Md),
                    )
                    .dims(Dimensions::new(
                        Dim::Stretch,
                        Dim::from(ControlSize::Control),
                    ))
                    .flex(1.0),
                ),
            ),
            list,
        ),
    )
    .gap(Space::Sm)
}

/// The collapse key of a section's details: one leaked string per distinct
/// section key, interned so a rebuild does not allocate it again.
fn details_key(section: &'static str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};
    static KEYS: Mutex<Option<HashMap<&'static str, &'static str>>> = Mutex::new(None);
    let mut keys = KEYS.lock().unwrap_or_else(PoisonError::into_inner);
    keys.get_or_insert_with(HashMap::new)
        .entry(section)
        .or_insert_with(|| Box::leak(format!("{section} details").into_boxed_str()))
}

/// The disclosure and its rows. The collapse key is the section's with
/// a suffix, so a section and its details fold independently.
fn details_view(
    app: &Workspace,
    key: &'static str,
    rows: Vec<Row>,
) -> impl WidgetView<Workspace> + use<> {
    // Details start closed, so the key's presence means open.
    let key = details_key(key);
    disclosure_view(
        app,
        String::from("Details"),
        DisclosureTone::Neutral,
        app.collapsed.contains(key),
        click(move |app| {
            if !app.collapsed.remove(key) {
                app.collapsed.insert(key.into());
            }
        }),
        rows,
    )
}

fn disclosure_view(
    app: &Workspace,
    title: String,
    tone: DisclosureTone,
    open: bool,
    on_toggle: Click,
    rows: Vec<Row>,
) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let disclosure = ControlStyle::new(pal, ControlKind::Disclosure);
    let marker_color = match tone {
        DisclosureTone::Neutral => disclosure.ink(),
        DisclosureTone::Positive => pal.role("accent"),
        DisclosureTone::Warning => pal.role("warning"),
        DisclosureTone::Danger => pal.role("danger"),
    };
    let inner: Vec<_> = if open {
        rows.into_iter().map(|row| row_view(app, row)).collect()
    } else {
        Vec::new()
    };
    column(
        Region::List,
        (
            sized_box(
                super::control(
                    disclosure,
                    row(
                        Region::Inline,
                        (
                            marker(
                                if open { Marker::Open } else { Marker::Closed },
                                marker_color,
                            ),
                            label(title.clone())
                                .text_size(TextSize::Caption.px())
                                .color(disclosure.ink())
                                .flex(1.0),
                        ),
                    ),
                    move |app| on_toggle(app),
                )
                .accessibility_summary(title, if open { "Expanded" } else { "Collapsed" }.into())
                .padding(Space::None),
            )
            .dims(Dimensions::new(Dim::Stretch, Dim::from(ControlSize::Row))),
            open.then(|| column(Region::List, inner).gap(Space::Sm)),
        ),
    )
    .gap(Space::Sm)
}

fn slider(
    pal: &Palette,
    caption_text: String,
    min: f64,
    max: f64,
    value: f64,
    on_change: Slide,
) -> impl WidgetView<Workspace> + use<> {
    row(
        Region::Inline,
        (
            label(caption_text)
                .text_size(TextSize::Body.px())
                .color(pal.text_muted),
            super::neutral_slider(pal, min, max, value, move |app, v| on_change(app, v)).flex(1.0),
        ),
    )
}
