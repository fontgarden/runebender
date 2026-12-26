// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The panel language: what a section is made of.
//!
//! A panel section is built from [`Group`]s, and a group from [`Row`]s.
//! There is no other way to put content in a section. A panel module
//! never reaches for a bare label, column, or button; it describes its
//! section in this vocabulary and the builder owns every measurement,
//! color, and divider. `tests/checks/panel_vocabulary.rs` fails the build when
//! a panel file reaches past this module.
//!
//! The four rules, which the builder enforces:
//!
//! 1. A section is one question. Its title is a short noun phrase in
//!    title case. It holds groups, and each group answers one part of
//!    the question.
//! 2. A group is a caption and its rows, spaced by the theme’s row gap.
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
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::{canvas, sized_box};
use xilem::{AnyWidgetView, ViewCtx, WidgetView};

use super::{Marker, button, kv, marker, panel_label, panel_value, prose, prose_muted};
use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::theme::Palette;
use crate::application::design::typography::label;
use crate::application::design::{
    ControlKind, ControlStyle, PANEL_SLIDER_MIN_WIDTH, Region, SLIDER_READOUT_EM, Space, column,
    row,
};
use crate::application::state::workspace::Workspace;
use crate::application::widgets::font::designspace_map::{
    DesignspaceMapHandler, DesignspaceMapModel, designspace_map,
};
use crate::application::widgets::gesture_slider::gesture_slider;
pub(crate) use crate::application::widgets::gesture_slider::{AxisPosition, SliderSnap};
use crate::application::widgets::scroll_viewport::portal;
use crate::application::widgets::source_text_area::source_text_area;

/// A click handler a row carries. Boxed so rows of different kinds can
/// share one list.
pub(crate) type Click = Arc<dyn Fn(&mut Workspace) + Send + Sync>;
/// A handler that receives the index the person picked.
pub(crate) type Pick = Arc<dyn Fn(&mut Workspace, usize) + Send + Sync>;
/// A handler that receives a slider's value.
pub(crate) type Slide = Arc<dyn Fn(&mut Workspace, f64) + Send + Sync>;
/// A handler that receives a field's text.
pub(crate) type Typed = Arc<dyn Fn(&mut Workspace, String) + Send + Sync>;

/// A handler that receives a checked state or a slider's cancellation state.
pub(crate) type Switch = Arc<dyn Fn(&mut Workspace, bool) + Send + Sync>;
/// A handler that receives a glyph mark name, or no name to clear it.
pub(crate) type MarkPicked = Arc<dyn Fn(&mut Workspace, Option<String>) + Send + Sync>;

/// A single-line editor for use above, beside, or in a grid of captions.
pub(crate) struct TextField {
    pub(crate) caption: &'static str,
    pub(crate) placeholder: &'static str,
    pub(crate) value: String,
    pub(crate) on_change: Typed,
    pub(crate) on_enter: Option<Typed>,
}

impl TextField {
    /// Build a field that reports changes as the user types.
    pub(crate) fn new(
        caption: &'static str,
        placeholder: &'static str,
        value: String,
        on_change: impl Fn(&mut Workspace, String) + Send + Sync + 'static,
    ) -> Self {
        Self {
            caption,
            placeholder,
            value,
            on_change: Arc::new(on_change),
            on_enter: None,
        }
    }

    /// Commit the field when the user presses Enter.
    pub(crate) fn on_enter(
        mut self,
        handler: impl Fn(&mut Workspace, String) + Send + Sync + 'static,
    ) -> Self {
        self.on_enter = Some(Arc::new(handler));
        self
    }
}

/// One button in an equal-width pair.
pub(crate) struct RowButton {
    pub(crate) text: String,
    pub(crate) on_click: Click,
    pub(crate) enabled: bool,
}

impl RowButton {
    pub(crate) fn new(
        text: impl Into<String>,
        on_click: impl Fn(&mut Workspace) + Send + Sync + 'static,
    ) -> Self {
        Self {
            text: text.into(),
            on_click: click(on_click),
            enabled: true,
        }
    }

    /// Enable or disable this button in a [`Row::ButtonRow`].
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// One named list entry with an optional independent icon action.
pub(crate) struct ActionItem {
    pub(crate) name: String,
    pub(crate) detail: String,
    pub(crate) on_click: Click,
    pub(crate) selected: bool,
    pub(crate) action: Option<ActionIcon>,
}

/// An independent icon button on an action-list entry.
pub(crate) struct ActionIcon {
    pub(crate) icon: &'static str,
    pub(crate) label: String,
    pub(crate) on_click: Click,
}

/// Named sizes for a scrollable text editor.
pub(crate) enum TextAreaSize {
    Compact,
    Editor,
}

/// Pointer updates and the matching release or cancellation for one undo gesture.
pub(crate) struct SliderDrag {
    pub(crate) on_change: Slide,
    pub(crate) on_end: Switch,
}

/// Optional settings for a slider.
#[derive(Default)]
pub(crate) struct SliderOptions {
    pub(crate) step: Option<f64>,
    pub(crate) readout: Option<String>,
    pub(crate) drag: Option<SliderDrag>,
    pub(crate) accessibility_name: Option<String>,
    pub(crate) axis_position: Option<AxisPosition>,
    pub(crate) pointer_snap: Option<SliderSnap>,
    /// Compact columns shared by every slider in a group, in logical pixels.
    pub(crate) columns: Option<(f64, f64)>,
}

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

/// Semantic emphasis for panel text and disclosure markers.
#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Neutral,
    Positive,
    Warning,
    Danger,
}

impl Tone {
    fn ink(self, pal: &Palette, neutral: xilem::Color) -> xilem::Color {
        match self {
            Self::Neutral => neutral,
            Self::Positive => pal.role("accent"),
            Self::Warning => pal.role("warning"),
            Self::Danger => pal.role("danger"),
        }
    }
}

pub(crate) use Tone as DisclosureTone;

/// One line of a group. Each variant is a complete row with its own
/// typography, height, and color; a caller supplies only content.
pub(crate) enum Row {
    /// One muted line that says what the row above is. State, never
    /// instruction.
    Meta { text: String, tone: Tone },
    /// One line in body ink: a note or a result.
    Prose { text: String, tone: Tone },
    /// Read-only, selectable prose whose original text is available to copy.
    SelectableText(String),
    /// A labeled checkbox for a boolean setting.
    Toggle {
        caption: String,
        checked: bool,
        on_toggle: Switch,
    },
    /// A caption and text input on the same line.
    InlineField(TextField),
    /// Two or three equal-width fields with an optional shared caption.
    #[expect(
        clippy::enum_variant_names,
        reason = "distinguishes a row of fields from one Field"
    )]
    FieldRow {
        caption: &'static str,
        fields: [TextField; 2],
        third: Option<TextField>,
    },
    /// Two equal-width secondary buttons.
    #[expect(
        clippy::enum_variant_names,
        reason = "names the layout of two sibling buttons"
    )]
    ButtonRow([RowButton; 2]),
    /// A bounded, scrollable list of selectable rows with separate trailing actions.
    ActionList(Vec<ActionItem>),
    /// The theme's glyph marks and the control to clear a mark.
    MarkSwatches {
        current: Option<String>,
        on_pick: MarkPicked,
    },
    /// A scrollable multiline editor for source or structured parameters.
    TextArea {
        caption: &'static str,
        value: String,
        size: TextAreaSize,
        on_change: Typed,
    },
    /// Keep an interactive row in place while its commands are unavailable.
    Availability { enabled: bool, row: Box<Self> },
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
    /// A continuous scale with an optional separate key for measured spans.
    ColorScale {
        stops: [xilem::Color; 3],
        labels: [String; 3],
        span: Option<(String, xilem::Color)>,
    },
    /// Independent switches using the same equal-width buttons as a choice.
    ToggleButtons(Vec<(String, bool, Click)>),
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
    #[cfg(test)]
    Bounds(super::BoundsEditor),
    /// Shaped font proof lines, sized by their existing spacing or waterfall layout.
    /// This keeps each sidebar proof inside the standard folding section vocabulary.
    Specimen(Box<AnyWidgetView<Workspace>>),
    /// A spatial 1D/2D designspace map of masters, instances, and the live preview probe.
    DesignspaceMap {
        model: DesignspaceMapModel,
        on_event: DesignspaceMapHandler<Workspace>,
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
    #[allow(
        dead_code,
        reason = "the vocabulary is closed: retained while disclosure panels are reorganized"
    )]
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
        options: SliderOptions,
    },
}

impl Row {
    pub(crate) fn meta(text: String) -> Self {
        Self::Meta {
            text,
            tone: Tone::Neutral,
        }
    }

    pub(crate) fn body_text(text: String) -> Self {
        Self::Prose {
            text,
            tone: Tone::Neutral,
        }
    }

    /// Keep the row laid out and disable its controls while unavailable.
    pub(crate) fn enabled(self, enabled: bool) -> Self {
        Self::Availability {
            enabled,
            row: Box::new(self),
        }
    }

    pub(crate) fn field(field: TextField) -> Self {
        let TextField {
            caption,
            placeholder,
            value,
            on_change,
            on_enter,
        } = field;
        Self::Field {
            caption,
            placeholder,
            value,
            on_change,
            on_enter: on_enter.unwrap_or_else(|| Arc::new(|_, _| {})),
        }
    }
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

/// Add a little clearance below a slider group whose last row centers its ink.
pub(crate) fn slider_section(
    app: &Workspace,
    key: &'static str,
    title: &str,
    groups: Vec<Group>,
) -> super::PanelSection<impl WidgetView<Workspace> + use<>> {
    let body = sized_box(body_of(app, groups)).padding(masonry::properties::Padding {
        bottom: Length::px((app.palette.layout.panel_inset / 2.0).min(Space::Xs.px())),
        ..Default::default()
    });
    super::panel_section(app, key, title, body)
}

/// A section with the compact node inspector's header-height exception.
pub(crate) fn section_of_with_header_height(
    app: &Workspace,
    key: &'static str,
    title: &str,
    groups: Vec<Group>,
    height: f64,
) -> super::PanelSection<impl WidgetView<Workspace> + use<>> {
    super::PanelSection(super::folding_panel_group(
        app,
        key,
        super::section_with_header_height(app, key, title, body_of(app, groups), height),
    ))
}

/// A section and, under its full-width rule, a Details strip: the facts
/// nobody needs every day, visibly outside the section they describe.
pub(crate) fn section_with_details(
    app: &Workspace,
    key: &'static str,
    title: &'static str,
    groups: Vec<Group>,
    details: Vec<Row>,
) -> super::PanelSection<impl WidgetView<Workspace> + use<>> {
    let strip = details_view(app, key, details);
    super::PanelSection(super::panel_stack((
        section_of(app, key, title, groups).mount(),
        super::panel_group(&app.palette, strip),
    )))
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
    column(Region::List, children).gap(Length::px(pal.layout.group_gap))
}

fn group_view(app: &Workspace, group: Group) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let mut children: Vec<Box<AnyWidgetView<Workspace>>> = Vec::new();
    if !group.caption.is_empty() {
        children.push(panel_label(pal, group.caption).boxed());
    }
    for row in group.rows {
        children.push(row_view(app, row));
    }
    column(Region::List, children).gap(Length::px(pal.layout.row_gap))
}

fn row_view(app: &Workspace, item: Row) -> Box<AnyWidgetView<Workspace>> {
    let pal = &app.palette;
    match item {
        Row::Specimen(view) => view,
        Row::DesignspaceMap { model, on_event } => {
            designspace_map(pal.clone(), model, on_event).boxed()
        }
        Row::Meta { text, tone } => panel_text(
            text,
            pal.typography.caption_size,
            tone.ink(pal, pal.text_muted),
        )
        .boxed(),
        Row::Prose { text, tone } => {
            panel_text(text, pal.typography.body_size, tone.ink(pal, pal.text)).boxed()
        }
        Row::Toggle {
            caption,
            checked,
            on_toggle,
        } => toggle_row(pal, caption, checked, on_toggle).boxed(),
        Row::InlineField(field) => {
            let caption = field.caption.into();
            row(
                Region::Inline,
                (
                    inline_label(pal, caption),
                    field_view(pal, field, false).flex(1.0),
                ),
            )
            .boxed()
        }
        Row::FieldRow {
            caption,
            fields,
            third,
        } => {
            let fields: Vec<_> = fields
                .into_iter()
                .chain(third)
                .map(|field| field_view(pal, field, true).flex(1.0))
                .collect();
            super::labeled_control(pal, caption, row(Region::Form, fields)).boxed()
        }
        Row::ButtonRow(buttons) => row(
            Region::Inline,
            buttons.map(|button| {
                secondary_with_enabled(pal, button.text, button.enabled, button.on_click).flex(1.0)
            }),
        )
        .boxed(),
        Row::ActionList(items) => action_list(app, items).boxed(),
        Row::MarkSwatches { current, on_pick } => {
            let swatch = |mark: Option<String>, color| {
                let selected = mark == current;
                let on_pick = on_pick.clone();
                sized_box(super::mark_swatch(
                    pal,
                    color,
                    selected,
                    mark.clone(),
                    move |app| {
                        on_pick(app, mark.clone());
                    },
                ))
                .dims(Dimensions::fixed(
                    Length::px(pal.layout.row_height),
                    Length::px(pal.layout.row_height),
                ))
            };
            let marks = pal
                .mark_list()
                .into_iter()
                .map(|(mark, color)| swatch(Some(mark), color))
                .collect::<Vec<_>>();
            column(
                Region::Form,
                (swatch(None, pal.panel), row(Region::List, marks)),
            )
            .boxed()
        }
        Row::TextArea {
            caption,
            value,
            size,
            on_change,
        } => text_area(pal, caption, value, size, on_change).boxed(),
        Row::Availability { enabled, row } => RowAvailability {
            enabled,
            inner: sized_box(row_view(app, *row)),
        }
        .boxed(),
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
        Row::ColorScale {
            stops,
            labels,
            span,
        } => color_scale(pal, stops, labels, span).boxed(),
        Row::Choice {
            options,
            chosen,
            on_pick,
        } => toggle_buttons(
            pal,
            options.into_iter().enumerate().map(|(i, label)| {
                let pick = on_pick.clone();
                (
                    label,
                    i == chosen,
                    Arc::new(move |app: &mut Workspace| pick(app, i)) as Click,
                )
            }),
        )
        .boxed(),
        Row::ToggleButtons(items) => toggle_buttons(pal, items).boxed(),
        Row::Primary { text, on_click } => primary(pal, text, on_click).boxed(),
        Row::Secondary { text, on_click } => secondary(pal, text, on_click).boxed(),
        Row::Quiet { text, on_click } => quiet(pal, text, on_click).boxed(),
        Row::Status { text, fraction } => status(pal, text, fraction).boxed(),
        Row::Tiles(tiles) => tiles_view(pal, tiles).boxed(),
        Row::CommandGrid(commands) => command_grid(app, commands).boxed(),
        #[cfg(test)]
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
            options,
        } => slider(pal, caption, min, max, value, on_change, options).boxed(),
    }
}

fn panel_text(text: String, size: f32, ink: xilem::Color) -> impl WidgetView<Workspace> + use<> {
    label(text)
        .text_size(size)
        .color(ink)
        .line_break_mode(masonry::properties::LineBreaking::WordWrap)
}

fn field_view(
    pal: &Palette,
    field: TextField,
    show_caption: bool,
) -> impl WidgetView<Workspace> + use<> {
    super::labeled_control(
        pal,
        if show_caption { field.caption } else { "" },
        super::field_bare(
            pal,
            field.placeholder,
            field.value,
            move |app, value| (field.on_change)(app, value),
            move |app, value| {
                if let Some(on_enter) = &field.on_enter {
                    on_enter(app, value);
                }
            },
        ),
    )
}

fn text_area(
    pal: &Palette,
    caption: &'static str,
    value: String,
    size: TextAreaSize,
    on_change: Typed,
) -> impl WidgetView<Workspace> + use<> {
    let height = match size {
        TextAreaSize::Compact => 88.0,
        TextAreaSize::Editor => 280.0,
    };
    super::labeled_control(
        pal,
        caption,
        super::field_box(
            pal,
            portal(
                source_text_area(value, pal.typography.body_size, move |app, value| {
                    on_change(app, value);
                })
                .text_color(pal.text)
                .accessibility_name(caption),
            )
            .must_fill(true),
        )
        .dims(Dimensions::new(
            Dim::Stretch,
            Dim::Fixed(Length::px(height)),
        )),
    )
}

fn action_list(app: &Workspace, items: Vec<ActionItem>) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let height = (items.len() as f64 * pal.layout.row_height)
        .min(crate::application::design::KERN_LIST_MAX_HEIGHT);
    let children: Vec<_> = items
        .into_iter()
        .map(|item| {
            let trailing = item.action.map(|action| {
                let style = ControlStyle::new(pal, ControlKind::Quiet);
                icon_button(style, action.icon, action.label, move |app| {
                    (action.on_click)(app);
                })
                .icon_size(crate::application::design::SMALL_ICON_SIZE)
                .tile_size(pal.layout.row_height)
            });
            row(
                Region::Inline,
                (
                    super::list_row(pal, item.name, item.detail, item.selected, move |app| {
                        (item.on_click)(app);
                    })
                    .flex(1.0),
                    trailing,
                ),
            )
            .height(Length::px(pal.layout.row_height))
        })
        .collect();
    sized_box(portal(column(Region::List, children).gap(Space::None)).constrain_horizontal(true))
        .dims(Dimensions::new(
            Dim::Stretch,
            Dim::Fixed(Length::px(height)),
        ))
}

/// Set widget availability on a wrapper so it propagates to all controls in the row.
struct RowAvailability<V> {
    enabled: bool,
    inner: V,
}

impl<V> ViewMarker for RowAvailability<V> {}

impl<V: WidgetView<Workspace>> View<Workspace, (), ViewCtx> for RowAvailability<V> {
    type Element = V::Element;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app: &mut Workspace) -> (Self::Element, Self::ViewState) {
        let (mut pod, state) = self.inner.build(ctx, app);
        pod.new_widget.options.disabled = !self.enabled;
        (pod, state)
    }

    fn rebuild(
        &self,
        previous: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut Workspace,
    ) {
        if self.enabled != previous.enabled {
            element.ctx.set_disabled(!self.enabled);
        }
        self.inner
            .rebuild(&previous.inner, state, ctx, element, app);
    }

    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        self.inner.teardown(state, ctx, element);
    }

    fn message(
        &self,
        state: &mut Self::ViewState,
        message: &mut MessageCtx,
        element: Mut<'_, Self::Element>,
        app: &mut Workspace,
    ) -> MessageResult<()> {
        self.inner.message(state, message, element, app)
    }
}

fn command_grid(app: &Workspace, commands: Vec<IconCommand>) -> impl WidgetView<Workspace> + use<> {
    use crate::application::design::{COMMAND_GRID_ICON_SIZE, COMMAND_GRID_TILE_SIZE, DOCK_WIDTH};
    use xilem::view::{GridTrackSize, grid, repeat_tracks};

    const COLUMNS: usize = 5;
    let pal = &app.palette;
    let n_rows = commands.len().div_ceil(COLUMNS);
    let usable = DOCK_WIDTH - 2.0 * (pal.layout.panel_inset + pal.stroke);
    let max_tile = (usable - (COLUMNS - 1) as f64 * Space::Sm.px()) / COLUMNS as f64;
    let tile = COMMAND_GRID_TILE_SIZE.min(max_tile);
    let controls: Vec<_> = commands
        .into_iter()
        .map(|command| {
            let style = ControlStyle::new(pal, ControlKind::Bare).disabled(pal, !command.enabled);
            icon_button(style, command.icon, command.label, move |app| {
                (command.on_click)(app);
            })
            .icon_size(COMMAND_GRID_ICON_SIZE)
            .tile_size(tile)
            .command_hint(pal, command.shortcut, &app.command_hint_owner)
        })
        .collect();
    grid(controls)
        .columns(repeat_tracks(COLUMNS, GridTrackSize::FRACTION))
        .rows(repeat_tracks(
            n_rows,
            GridTrackSize::Fixed(Length::px(tile)),
        ))
        .gap(Space::Sm)
}

/// The ink and face of a button by its weight in the section.
fn primary(pal: &Palette, text: String, on_click: Click) -> impl WidgetView<Workspace> + use<> {
    let style = ControlStyle::new(pal, ControlKind::Primary);
    sized_box(button(
        style,
        label(text)
            .weight(masonry::parley::style::FontWeight::MEDIUM)
            .text_size(pal.typography.body_size)
            .color(style.ink()),
        move |app: &mut Workspace| on_click(app),
    ))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(pal.layout.control_height)),
    ))
}

fn secondary(pal: &Palette, text: String, on_click: Click) -> impl WidgetView<Workspace> + use<> {
    secondary_with_enabled(pal, text, true, on_click)
}

fn secondary_with_enabled(
    pal: &Palette,
    text: String,
    enabled: bool,
    on_click: Click,
) -> impl WidgetView<Workspace> + use<> {
    let style = ControlStyle::new(pal, ControlKind::Secondary).disabled(pal, !enabled);
    sized_box(button(
        style,
        label(text)
            .text_size(pal.typography.body_size)
            .color(style.ink()),
        move |app: &mut Workspace| on_click(app),
    ))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(pal.layout.control_height)),
    ))
}

fn quiet(pal: &Palette, text: String, on_click: Click) -> impl WidgetView<Workspace> + use<> {
    let style = ControlStyle::new(pal, ControlKind::Quiet);
    sized_box(
        button(
            style,
            label(text)
                .text_size(pal.typography.body_size)
                .color(style.ink()),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(masonry::properties::Padding::horizontal(Space::Sm.length())),
    )
    .dims(Dimensions::new(
        Dim::Auto,
        Dim::Fixed(Length::px(pal.layout.row_height)),
    ))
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
                    .text_size(pal.typography.body_size)
                    .color(style.ink()),
                move |app: &mut Workspace| on_pick(app, i),
            ))
            .dims(Dimensions::new(
                Dim::Stretch,
                Dim::Fixed(Length::px(pal.layout.control_height)),
            ))
        })
        .collect();
    column(Region::List, (empty, rows)).gap(Space::Sm)
}

/// Wrap chip controls using their measured widths.
fn chips(
    pal: &Palette,
    items: Vec<(String, bool)>,
    on_pick: Pick,
) -> impl WidgetView<Workspace> + use<> {
    let controls = items
        .into_iter()
        .enumerate()
        .map(|(index, (text, active))| {
            let on_pick = on_pick.clone();
            chip(pal, text, active, move |app| on_pick(app, index))
        })
        .collect();
    crate::application::widgets::even_row::flex_wrap(controls, Space::Sm.px())
}

/// A pill: a button, so its text is centered by the same code that
/// centers every other button, inverted when chosen.
pub(crate) fn chip<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    active: bool,
    on_click: F,
) -> impl WidgetView<Workspace, Widget: Sized> + use<F> {
    let style = ControlStyle::new(pal, ControlKind::Chip).selected(pal, active);
    sized_box(
        button(
            style,
            label(text)
                .text_size(pal.typography.body_size)
                .color(style.ink()),
            on_click,
        )
        .padding(masonry::properties::Padding::horizontal(Space::Md.length())),
    )
    .dims(Dimensions::new(
        Dim::Auto,
        Dim::Fixed(Length::px(pal.layout.compact_height)),
    ))
}

/// The gap keeps the span from reading as another stop on the scale.
fn color_scale(
    pal: &Palette,
    stops: [xilem::Color; 3],
    labels: [String; 3],
    span: Option<(String, xilem::Color)>,
) -> impl WidgetView<Workspace> + use<> {
    use crate::application::widgets::text_label::{self, Anchor};
    use masonry::imaging::Painter;
    use masonry::kurbo::{Point, Rect};
    use masonry::peniko::Gradient;
    let font = pal.typography.body_size;
    let ink = pal.text;
    let [low, mid, high] = stops;
    let description = format!(
        "Scale from {} through {} to {}.",
        labels[0], labels[1], labels[2]
    );
    let description = match &span {
        Some(_) => format!(
            "{description} Capped lines mark measured spans. Colors beyond the caps are interpolated. Hatching indicates unpaired ink."
        ),
        None => description,
    };
    let stroke = pal.stroke;
    let canvas = keyed_canvas(
        (stops, labels.clone(), span.clone(), ink, font, stroke),
        move |_, scene, size| {
            let mut painter: Painter<'_> = Painter::new(scene);
            let height = Space::Sm.px();
            let y = size.height - f64::from(font) / 2.;
            let mut end = size.width;
            if let Some((caption, line)) = &span {
                let x = end - text_label::width(caption, font).ceil();
                let mid = height / 2.;
                for rect in [
                    Rect::new(x, mid, end, mid + stroke),
                    Rect::new(x, 0., x + stroke, height + stroke),
                    Rect::new(end - stroke, 0., end, height + stroke),
                ] {
                    painter.fill(rect, *line).draw();
                }
                text_label::draw(
                    &mut painter,
                    Point::new(end, y),
                    caption,
                    font,
                    ink,
                    Anchor::End,
                );
                end = x - Space::Lg.px();
            }
            let gradient = Gradient::new_linear((0., 0.), (end, 0.)).with_stops([
                (0., low),
                (0.5, mid),
                (1., high),
            ]);
            painter
                .fill(
                    Rect::new(0., 0., end, height).to_rounded_rect(height / 2.),
                    &gradient,
                )
                .draw();
            for ((x, anchor), label) in [
                (0., Anchor::Start),
                (end / 2., Anchor::Middle),
                (end, Anchor::End),
            ]
            .into_iter()
            .zip(&labels)
            {
                text_label::draw(&mut painter, Point::new(x, y), label, font, ink, anchor);
            }
        },
    );
    super::field_box(
        pal,
        sized_box(
            sized_box(canvas.alt_text(description)).dims(Dimensions::new(
                Dim::Stretch,
                Dim::Fixed(Length::px(f64::from(font) + 2.0 * Space::Sm.px())),
            )),
        )
        .padding(Space::Sm),
    )
}

type ToggleHandler = Arc<dyn Fn(&mut Workspace, bool) + Send + Sync>;

/// A flat, vertically centered checkbox row without Masonry's outer focus box.
fn toggle_row(
    pal: &Palette,
    caption: String,
    checked: bool,
    on_toggle: ToggleHandler,
) -> impl WidgetView<Workspace> + use<> {
    use masonry::imaging::Painter;
    use masonry::kurbo::{BezPath, Cap, Join, RoundedRect, Stroke};
    let box_size = Space::Lg.px();
    let border = if checked {
        pal.text_muted
    } else {
        pal.field_outline
    };
    let ink = pal.text;
    let radius = (pal.control_radius * 0.5).min(Space::Xs.px());
    let stroke_w = pal.stroke;
    let check_w = pal.stroke_emphasis;
    let indicator = sized_box(keyed_canvas(
        (checked, border, ink, radius.to_bits(), stroke_w.to_bits()),
        move |_, scene, size| {
            let mut p = Painter::new(scene);
            let inset = stroke_w * 0.5;
            let rect = RoundedRect::new(
                inset,
                inset,
                (size.width - inset).max(inset),
                (size.height - inset).max(inset),
                radius,
            );
            p.stroke(rect, &Stroke::new(stroke_w), border).draw();
            if checked {
                let mut mark = BezPath::new();
                mark.move_to((size.width * 0.24, size.height * 0.52));
                mark.line_to((size.width * 0.43, size.height * 0.72));
                mark.line_to((size.width * 0.76, size.height * 0.30));
                let check_stroke = Stroke::new(check_w)
                    .with_caps(Cap::Round)
                    .with_join(Join::Round);
                p.stroke(&mark, &check_stroke, ink).draw();
            }
        },
    ))
    .dims(Dimensions::new(
        Dim::Fixed(Length::px(box_size)),
        Dim::Fixed(Length::px(box_size)),
    ));
    let style = ControlStyle::new(pal, ControlKind::Bare);
    button(
        style,
        row(
            Region::Inline,
            (
                indicator,
                label(caption)
                    .text_size(pal.typography.body_size)
                    .color(pal.text),
            ),
        )
        .gap(Space::Sm),
        move |app: &mut Workspace| on_toggle(app, !checked),
    )
    .padding(masonry::properties::Padding::ZERO)
}

/// Equal-width cells for exclusive choices and independent switches.
fn toggle_buttons(
    pal: &Palette,
    options: impl IntoIterator<Item = (String, bool, Click)>,
) -> impl WidgetView<Workspace> {
    let cells: Vec<_> = options
        .into_iter()
        .map(|(text, active, click)| {
            super::toggle(pal, text, active, move |app| click(app)).flex(1.0)
        })
        .collect();
    row(Region::Inline, cells).gap(Length::px(pal.layout.panel_inset))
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
    let radius = pal.corner_radius;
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
                        painter
                            .fill(frame.to_rounded_rect(radius).to_path(0.1), ground)
                            .draw();
                        let border = frame
                            .inset(-line / 2.0)
                            .to_rounded_rect((radius - line / 2.0).max(0.0));
                        painter.stroke(border, &Stroke::new(line), outline).draw();
                        painter.fill(&path, ink).draw();
                    }))
                    .dims(Dimensions::new(
                        Dim::Fixed(Length::px(TILE_PX)),
                        Dim::Fixed(Length::px(TILE_PX)),
                    )),
                    label(tile.caption)
                        .text_size(pal.typography.caption_size)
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

/// The shared leading column for dropdowns, sliders, and inline fields.
fn inline_label(pal: &Palette, caption: String) -> impl WidgetView<Workspace> + use<> {
    inline_label_at_width(pal, caption, pal.layout.label_width)
}

fn inline_label_at_width(
    pal: &Palette,
    caption: String,
    width: f64,
) -> impl WidgetView<Workspace> + use<> {
    sized_box(panel_label(pal, caption).prop(masonry::properties::LineBreaking::WordWrap))
        .dims(Dimensions::new(Dim::Fixed(Length::px(width)), Dim::Auto))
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
                    (!caption_text.is_empty()).then(|| inline_label(pal, caption_text)),
                    sized_box(
                        button(
                            style,
                            row(
                                Region::Inline,
                                (
                                    label(current)
                                        .text_size(pal.typography.body_size)
                                        .color(style.ink())
                                        .line_break_mode(masonry::properties::LineBreaking::Clip)
                                        .flex(1.0),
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
                        .padding(masonry::properties::Padding::horizontal(Space::Md.length())),
                    )
                    .dims(Dimensions::new(
                        Dim::Stretch,
                        Dim::Fixed(Length::px(pal.layout.control_height)),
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
    let marker_color = tone.ink(pal, disclosure.ink());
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
                            panel_label(pal, title.clone()).flex(1.0),
                        ),
                    ),
                    move |app| on_toggle(app),
                )
                .accessibility_summary(title, if open { "Expanded" } else { "Collapsed" }.into())
                .padding(Space::None),
            )
            .dims(Dimensions::new(
                Dim::Stretch,
                Dim::Fixed(Length::px(pal.layout.row_height)),
            )),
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
    options: SliderOptions,
) -> impl WidgetView<Workspace> + use<> {
    let SliderOptions {
        step,
        readout,
        drag,
        accessibility_name,
        axis_position,
        pointer_snap,
        columns,
    } = options;
    let (label_width, readout_width) = columns.unwrap_or((
        pal.layout.label_width,
        f64::from(pal.typography.body_size) * SLIDER_READOUT_EM,
    ));
    let on_drag = drag.as_ref().map(|drag| drag.on_change.clone());
    let slider = gesture_slider(
        pal,
        min,
        max,
        value.clamp(min, max),
        move |app, value, from_pointer| {
            if from_pointer && let Some(on_drag) = &on_drag {
                on_drag(app, value);
            } else {
                on_change(app, value);
            }
        },
        move |app, cancelled| {
            if let Some(drag) = &drag {
                (drag.on_end)(app, cancelled);
            }
        },
    )
    .accessibility_name(accessibility_name.unwrap_or_else(|| caption_text.clone()))
    .axis_position(axis_position)
    .pointer_snap(pointer_snap)
    .step(step.unwrap_or_default());
    row(
        Region::Inline,
        (
            inline_label_at_width(pal, caption_text, label_width),
            slider
                .dims(Dimensions::new(
                    Dim::Fixed(Length::px(PANEL_SLIDER_MIN_WIDTH)),
                    Dim::Auto,
                ))
                .flex(1.0),
            sized_box(
                panel_value(pal, readout.unwrap_or_else(|| format!("{value:.2}")))
                    .prop(masonry::properties::LineBreaking::Clip),
            )
            .dims(Dimensions::new(
                Dim::Fixed(Length::px(readout_width)),
                Dim::Auto,
            )),
        ),
    )
}
