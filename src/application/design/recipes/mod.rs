// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The recipes this application repeats.
//!
//! Measurements come from `design`; colors and corner radii come from `design::theme`.
//! [`panel_section`] is the default for a new folding panel section: it owns the
//! header, collapse state, symmetric inset, body gap, and full-width divider.
//! [`panel_stack`] composes sections without duplicating their spacing.
//! Body layouts use `Region::Form`, `Region::Inline`, or `Region::List` without
//! adding another outer inset. See `docs/UI-DESIGN.md` for a complete contributor example.

mod bounds;
pub(crate) mod proof;
pub(crate) use bounds::{BoundsEditor, BoundsField};

use crate::application::design::controls::control::{ControlWidget, control};
use crate::application::widgets::icon_paint;
use crate::application::widgets::input_typography;

use crate::application::design::{
    ControlKind, ControlSize, ControlStyle, ROW_MARKER_SIZE, Region, Space, Stroke, TextSize,
};
use crate::application::design::{column, row};
use crate::application::view::{label, text_input};
use crate::application::widgets::keyed_canvas::keyed_canvas;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::{FlexSpacer, sized_box};

use crate::application::design::theme::Palette;
use crate::application::workspace::Workspace;

/// The application's base button: a [`control`] in the given style.
///
/// Pick the look with a [`ControlKind`] through [`ControlStyle`]; set only
/// size and padding at the call site. The style owns every state.
pub(crate) fn button<V, F>(
    style: ControlStyle,
    child: V,
    on_click: F,
) -> impl WidgetView<Workspace, Widget = ControlWidget> + use<V, F>
where
    V: WidgetView<Workspace>,
    F: Fn(&mut Workspace) + Send + Sync + 'static,
{
    control(style, child, on_click)
}

/// A section header with an explicit tokenized content height.
pub(crate) fn section_toggle_height<F>(
    pal: &Palette,
    text: &str,
    open: bool,
    height: f64,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F>
where
    F: Fn(&mut Workspace) + Send + Sync + 'static,
{
    let style = ControlStyle::new(pal, ControlKind::Disclosure);
    let muted = style.ink();
    // A stretched row inside the button, because the control centres its
    // child and a section header has to sit at the left edge with the rows
    // it heads.
    sized_box(
        button(
            style,
            row(
                Region::Inline,
                (
                    marker(if open { Marker::Open } else { Marker::Closed }, muted),
                    label(text.to_owned())
                        .weight(masonry::parley::style::FontWeight::MEDIUM)
                        .text_size(TextSize::SectionTitle.px())
                        .color(muted),
                    FlexSpacer::Flex(1.0),
                ),
            ),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(Space::None),
    )
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(height)),
    ))
}

/// A center-panel footer with a shared height, balanced edge clearance and upper divider.
/// Supply compact controls and inline groups without their own outer padding.
/// The centered control row and its side inset use the same geometry in every mode.
pub(crate) fn panel_footer<State, Seq>(
    pal: &Palette,
    controls: Seq,
) -> impl WidgetView<State, Widget: Sized> + use<State, Seq>
where
    State: 'static,
    Seq: xilem::view::FlexSequence<State, ()> + Send + Sync,
{
    use crate::application::design::{FOOTER_HEIGHT, FOOTER_INSET};
    crate::application::view::render::top_keyline(
        sized_box(
            row(Region::Inline, controls).padding(masonry::properties::Padding::horizontal(
                Length::px(FOOTER_INSET),
            )),
        )
        .dims(Dimensions::new(
            Dim::Stretch,
            Dim::Fixed(Length::px(FOOTER_HEIGHT)),
        ))
        // The center column paints the window ground, so its footer needs its own face.
        .background_color(pal.panel),
        pal.divider,
    )
}

/// A panel group with equal padding on every edge and a full-width dividing rule.
pub(crate) fn panel_group<State, V>(
    pal: &Palette,
    body: V,
) -> impl WidgetView<State> + use<State, V>
where
    State: 'static,
    V: WidgetView<State> + 'static,
{
    column(
        Region::List,
        (
            sized_box(body).padding(crate::application::design::PANEL_SECTION_INSET),
            section_rule(pal),
        ),
    )
    .gap(Space::None)
}

/// Stack complete panel sections without adding another inset or gap beside their dividers.
pub(crate) fn panel_stack<State, Seq>(
    sections: Seq,
) -> impl WidgetView<State, Widget = masonry::widgets::Flex> + use<State, Seq>
where
    State: 'static,
    Seq: xilem::view::FlexSequence<State, ()> + Send + Sync,
{
    column(Region::List, sections).gap(Space::None)
}

/// Folding section contents; the surrounding [`panel_group`] owns the outer inset and divider.
/// Use [`panel_section`] when the caller does not already provide that surrounding group.
pub(crate) fn section<V>(
    app: &Workspace,
    key: &'static str,
    title: &str,
    body: V,
) -> impl WidgetView<Workspace, Widget = masonry::widgets::Flex> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    section_with_header_height(app, key, title, body, ControlSize::Row.px())
}

/// Folding contents with a tokenized header-height exception for compact node inspectors.
pub(crate) fn section_with_header_height<V>(
    app: &Workspace,
    key: &'static str,
    title: &str,
    body: V,
    height: f64,
) -> impl WidgetView<Workspace, Widget = masonry::widgets::Flex> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    let open = !app.collapsed.contains(key);
    column(
        Region::Section,
        (
            section_toggle_height(
                &app.palette,
                title,
                open,
                height,
                move |app: &mut Workspace| {
                    if !app.collapsed.remove(key) {
                        app.collapsed.insert(key.into());
                    }
                },
            ),
            open.then_some(body),
        ),
    )
    .gap(crate::application::design::PANEL_SECTION_BODY_GAP)
}

/// A section whose outer inset and divider are already present.
pub(crate) struct PanelSection<V>(V);

impl<V> PanelSection<V> {
    /// Mount the complete section directly in a panel stack.
    pub(crate) fn mount(self) -> V {
        self.0
    }
}

/// A complete folding section with the shared padding, header, body spacing, and divider.
/// Supply only unpadded content; wrapping this in [`panel_group`] would double its inset.
pub(crate) fn panel_section<V>(
    app: &Workspace,
    key: &'static str,
    title: &str,
    body: V,
) -> PanelSection<impl WidgetView<Workspace> + use<V>>
where
    V: WidgetView<Workspace> + 'static,
{
    PanelSection(panel_group(&app.palette, section(app, key, title, body)))
}

/// A folding section of list rows, for the left panel's categories, scripts and filters.
///
/// The row faces reach [`SIDEBAR_ROW_INSET`](crate::application::design::SIDEBAR_ROW_INSET)
/// past the panel's content column on both sides.
/// The header's marker and title, and every row's marker, name and count, stay on that column,
/// so no row is indented under its header.
pub(crate) fn list_section<V>(
    app: &Workspace,
    key: &'static str,
    title: &str,
    rows: Vec<V>,
) -> impl WidgetView<Workspace> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    use crate::application::design::{PANEL_SECTION_INSET, SIDEBAR_ROW_INSET};
    let pal = &app.palette;
    let open = !app.collapsed.contains(key);
    let header = sized_box(section_toggle_height(
        pal,
        title,
        open,
        ControlSize::Row.px(),
        move |app: &mut Workspace| {
            if !app.collapsed.remove(key) {
                app.collapsed.insert(key.into());
            }
        },
    ))
    .padding(masonry::properties::Padding::horizontal(Length::px(
        SIDEBAR_ROW_INSET,
    )));
    column(
        Region::List,
        (
            sized_box(
                column(
                    Region::Section,
                    (header, open.then(|| column(Region::List, rows))),
                )
                .gap(crate::application::design::PANEL_SECTION_BODY_GAP),
            )
            .padding(masonry::properties::Padding::from_vh(
                PANEL_SECTION_INSET.length(),
                Length::px(PANEL_SECTION_INSET.px() - SIDEBAR_ROW_INSET),
            )),
            hairline(pal),
        ),
    )
    .gap(Space::None)
}

/// A read-only label/value row: name left, value right, one row tall.
pub(crate) fn kv(pal: &Palette, name: String, value: String) -> impl WidgetView<Workspace> + use<> {
    let (muted, text) = (pal.text_muted, pal.text);
    sized_box(row(
        Region::Inline,
        (
            label(name).text_size(TextSize::Body.px()).color(muted),
            FlexSpacer::Flex(1.0),
            label(value).text_size(TextSize::Body.px()).color(text),
        ),
    ))
    .dims(Dimensions::new(Dim::Stretch, Dim::from(ControlSize::Row)))
}

/// A bare text field: no caption, a placeholder inside, control
/// height. Used by compact rows such as the kerning controls.
pub(crate) fn field_bare<F, G>(
    pal: &Palette,
    placeholder: &'static str,
    value: String,
    on_change: F,
    on_enter: G,
) -> impl WidgetView<Workspace> + use<F, G>
where
    F: Fn(&mut Workspace, String) + Send + Sync + 'static,
    G: Fn(&mut Workspace, String) + Send + Sync + 'static,
{
    sized_box(input_typography::input_typography(
        text_input(value, move |app: &mut Workspace, v| on_change(app, v))
            .on_enter(move |app: &mut Workspace, v| on_enter(app, v))
            .placeholder(placeholder)
            .text_color(pal.text)
            .placeholder_color(pal.placeholder_ink()),
        pal.text,
    ))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::from(ControlSize::Control),
    ))
}

/// A caption and its control or control row, using the standard field typography and gap.
/// An empty caption adds no label or extra space.
pub(crate) fn labeled_control<V>(
    pal: &Palette,
    name: &'static str,
    control: V,
) -> impl WidgetView<Workspace> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    column(
        Region::List,
        (
            (!name.is_empty()).then(|| {
                label(name)
                    .text_size(TextSize::Caption.px())
                    .color(pal.text_muted)
            }),
            control,
        ),
    )
    .gap(crate::application::design::PANEL_SECTION_INSET)
}

/// A labeled text field: caption over a control-height input.
pub(crate) fn field<F>(
    pal: &Palette,
    name: &'static str,
    value: String,
    on_change: F,
) -> impl WidgetView<Workspace> + use<F>
where
    F: Fn(&mut Workspace, String) + Send + Sync + 'static,
{
    labeled_control(
        pal,
        name,
        sized_box(input_typography::input_typography(
            text_input(value, move |app: &mut Workspace, v| on_change(app, v))
                .placeholder(name)
                .text_color(pal.text)
                .placeholder_color(pal.placeholder_ink()),
            pal.text,
        ))
        .dims(Dimensions::new(
            Dim::Stretch,
            Dim::from(ControlSize::Control),
        )),
    )
}

/// A box with a text field's face around content that is not a stock
/// text field, such as a code editor in a scroll area. Set its size at
/// the call site.
pub(crate) fn field_box<V>(
    pal: &Palette,
    body: V,
) -> impl WidgetView<Workspace, Widget: Sized> + use<V>
where
    V: WidgetView<Workspace>,
{
    sized_box(body)
        .padding(Space::Sm)
        .background_color(pal.field())
        .border_color(pal.field_outline)
        .border_width(Length::px(pal.stroke))
        .corner_radius(Length::px(pal.control_radius))
}

/// The four kinds of entry in a conversation. Each is a card with the
/// field's keyline, so the transcript and the field it grows from read as
/// one family; only the surface tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Message {
    /// What the person asked: one Base UI step below the panel.
    Question,
    /// What the model answered: the panel's own face.
    Answer,
    /// Something that went wrong: the danger wash, in the normal ink.
    Problem,
    /// The editor's own statement of fact, on the panel's face.
    Note,
}

impl Message {
    /// The ink for text on this card.
    pub(crate) fn ink(self, pal: &Palette) -> xilem::Color {
        match self {
            Self::Question | Self::Answer | Self::Problem | Self::Note => pal.text,
        }
    }
}

/// One entry of a conversation as a card. The text inset matches the
/// field's, so the text in every card and in the field starts on one edge.
pub(crate) fn message_card<V>(
    pal: &Palette,
    kind: Message,
    body: V,
) -> impl WidgetView<Workspace, Widget: Sized> + use<V>
where
    V: WidgetView<Workspace>,
{
    let fill = match kind {
        Message::Question => pal.mark("yellow").unwrap_or(pal.question),
        Message::Answer => pal.mark("green").unwrap_or(Palette::FLAT),
        Message::Problem => pal.mark("red").unwrap_or_else(|| pal.danger_wash()),
        Message::Note => Palette::FLAT,
    };
    sized_box(body)
        .padding(masonry::properties::Padding::from_vh(
            Space::Md.length(),
            Length::px(crate::application::design::INPUT_HORIZONTAL_INSET),
        ))
        .background_color(fill)
        .border_color(pal.field_outline)
        .border_width(Length::px(pal.stroke))
        .corner_radius(Length::px(pal.control_radius))
        .dims(Dimensions::new(Dim::Stretch, Dim::Auto))
}

/// What the model is doing right now, as a card in the conversation: the
/// cards' keyline and text inset around a slowly drifting wash. Shown only
/// while work is under way, so the motion itself says something is happening.
pub(crate) fn working_card(pal: &Palette, text: String) -> impl WidgetView<Workspace> + use<> {
    use crate::application::widgets::working_wash::{WashStyle, working_wash};
    // The motion says "in progress", so the text needs no trailing ellipsis,
    // whose glyph in the UI font is small enough to read as a smudge.
    let text = text.trim_end_matches(['…', '.']).to_string();
    sized_box(working_wash(
        sized_box(
            label(text)
                .text_size(TextSize::Body.px())
                .color(pal.text)
                .line_break_mode(masonry::properties::LineBreaking::WordWrap),
        )
        .padding(masonry::properties::Padding::from_vh(
            Space::Md.length(),
            Length::px(crate::application::design::INPUT_HORIZONTAL_INSET),
        ))
        .dims(Dimensions::new(Dim::Stretch, Dim::Auto)),
        WashStyle {
            // Pink resting, drifting to purple: the two marks the
            // conversation itself does not use.
            tones: match (pal.mark("purple"), pal.mark("pink")) {
                (Some(purple), Some(pink)) => [pink, purple],
                _ => pal.working_tones(),
            },
            outline: pal.field_outline,
            stroke: pal.stroke,
            radius: pal.control_radius,
        },
    ))
    .dims(Dimensions::new(Dim::Stretch, Dim::Auto))
}

/// A text field that grows a line at a time as its text wraps. Return
/// submits, Shift+Return starts a new line, and Escape cancels, as in every
/// chat composer.
pub(crate) fn field_growing<F, G, H>(
    pal: &Palette,
    placeholder: &'static str,
    value: String,
    on_change: F,
    on_enter: G,
    on_escape: H,
) -> impl WidgetView<Workspace> + use<F, G, H>
where
    F: Fn(&mut Workspace, String) + Send + Sync + 'static,
    G: Fn(&mut Workspace, String) + Send + Sync + 'static,
    H: Fn(&mut Workspace) + Send + Sync + 'static,
{
    sized_box(input_typography::input_typography(
        text_input(value, move |app: &mut Workspace, v| on_change(app, v))
            .on_enter(move |app: &mut Workspace, v| on_enter(app, v))
            .on_cancel(move |app: &mut Workspace, _| on_escape(app))
            .insert_newline(masonry::widgets::InsertNewline::OnShiftEnter)
            .placeholder(placeholder)
            .text_color(pal.text)
            .placeholder_color(pal.placeholder_ink()),
        pal.text,
    ))
    .dims(Dimensions::new(Dim::Stretch, Dim::Auto))
}

/// A divider at the theme's normal stroke width for rails and list sections.
pub(crate) fn hairline(pal: &Palette) -> impl WidgetView<Workspace, Widget: Sized> + use<> {
    divider(pal, Length::px(pal.stroke))
}

/// A fixed hairline spanning the content width of a panel, group, or proof section.
pub(crate) fn section_rule<State: 'static>(
    pal: &Palette,
) -> impl WidgetView<State, Widget: Sized> + use<State> {
    divider(pal, Stroke::Hairline.length())
}

fn divider<State: 'static>(
    pal: &Palette,
    thickness: Length,
) -> impl WidgetView<State, Widget: Sized> + use<State> {
    sized_box(label(""))
        .dims(Dimensions::new(Dim::Stretch, Dim::Fixed(thickness)))
        .background_color(pal.divider)
}

/// A glyph's mark as a small tile, painted the way the grid paints it:
/// the mark's fill in its keyline, or nothing for an unmarked glyph.
pub(crate) fn mark_dot(
    pal: &Palette,
    mark: Option<xilem::Color>,
) -> impl WidgetView<Workspace, Widget: Sized> + use<> {
    let (fill, keyline) = match mark {
        Some(color) => (color, pal.mark_outline.unwrap_or(pal.outline)),
        None => (pal.panel, xilem::Color::TRANSPARENT),
    };
    sized_box(label(""))
        .dims(Dimensions::fixed(
            Length::px(crate::application::design::MARK_DOT_SIZE),
            Length::px(crate::application::design::MARK_DOT_SIZE),
        ))
        .background_color(fill)
        .border_color(keyline)
        .border_width(Length::px(pal.stroke))
        .corner_radius(Length::px(pal.corner_radius))
}

/// An equal-width field column that fits its row and grows with the dock.
/// Pair with `row(Region::Form, ...)`; the row divides the available width after its gaps.
pub(crate) fn field_column<V>(body: V) -> impl xilem::view::FlexSequence<Workspace, ()> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    sized_box(body)
        .dims(Dimensions::new(Dim::Stretch, Dim::Auto))
        .flex(1.0)
}

/// A field that commits on Enter as well as reporting every keystroke.
///
/// Some edits cannot run per keystroke. Renaming a glyph rewrites every
/// master and every component reference, so it has to wait for the whole
/// name. Xilem's `text_input` has `on_enter` for exactly this, and the
/// plain [`field`] above does not use it, which is how the editor ended
/// up with a Name box that could be typed in but never applied.
pub(crate) fn field_enter<F, G>(
    pal: &Palette,
    name: &'static str,
    value: String,
    on_change: F,
    on_enter: G,
) -> impl WidgetView<Workspace> + use<F, G>
where
    F: Fn(&mut Workspace, String) + Send + Sync + 'static,
    G: Fn(&mut Workspace, String) + Send + Sync + 'static,
{
    labeled_control(pal, name, field_bare(pal, name, value, on_change, on_enter))
}

/// A plain filter row: label left, trailing text right, keylined when active.
pub(crate) fn list_row<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    trailing: String,
    active: bool,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    list_row_marked(pal, Marker::None, text, trailing, active, on_click)
}

/// What a sidebar row shows before its label: a chevron on a row that
/// expands, a bullet on a leaf, as the GPUI sidebar has them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marker {
    /// A plain filter row, without a disclosure or bullet.
    None,
    Bullet,
    Closed,
    Open,
}

/// A row marker painted from the editable icon UFO.
pub(crate) fn marker(marker: Marker, color: xilem::Color) -> impl WidgetView<Workspace> + use<> {
    sized_box(keyed_canvas((marker, color), move |_, scene, size| {
        use masonry::imaging::Painter;
        let name = match marker {
            Marker::None => return,
            Marker::Bullet => "disclosure-bullet",
            Marker::Closed => "disclosure-closed",
            Marker::Open => "disclosure-open",
        };
        icon_paint::paint(
            &mut Painter::new(scene).as_dyn(),
            name,
            size.to_rect(),
            color,
        );
    }))
    .dims(Dimensions::fixed(
        Length::px(ROW_MARKER_SIZE),
        Length::px(ROW_MARKER_SIZE),
    ))
}

/// A list row with a chosen marker. A row under another row is not
/// indented: the marker already says which rows are leaves, and the
/// dock has no width to spare (Eli, 2026-10-20). The name yields to
/// the count, which stays at the edge, so a long name clips instead of
/// pushing the row past the dock.
pub(crate) fn list_row_marked<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    row_marker: Marker,
    text: String,
    trailing: String,
    active: bool,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    let style = ControlStyle::new(pal, ControlKind::Row).selected(pal, active);
    let fg = style.ink();
    let trailing_color = style.secondary_ink(pal);
    sized_box(
        button(
            style,
            row(
                Region::Inline,
                (
                    (row_marker != Marker::None)
                        .then(|| marker(row_marker, if active { fg } else { pal.text_muted })),
                    label(text)
                        .text_size(TextSize::Body.px())
                        .color(fg)
                        .prop(masonry::properties::LineBreaking::Clip)
                        .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                        .flex(1.0),
                    label(trailing)
                        .text_size(TextSize::Body.px())
                        .color(trailing_color),
                ),
            ),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(masonry::properties::Padding::horizontal(Length::px(
            crate::application::design::SIDEBAR_ROW_INSET,
        ))),
    )
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::from(ControlSize::SidebarRow),
    ))
}

/// A toggle at control height that takes the width of its label and inverts
/// when active.
pub(crate) fn toggle<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    active: bool,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    let style = ControlStyle::new(pal, ControlKind::Toggle).selected(pal, active);
    sized_box(
        button(
            style,
            label(text)
                .text_size(TextSize::Body.px())
                .color(style.ink()),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(Space::Md),
    )
    .dims(Dimensions::new(Dim::Auto, Dim::from(ControlSize::Control)))
}

/// A sentence in a panel: body text that wraps at the panel's width.
/// Every multi-word line of prose in a rail or inspector goes through
/// this, never through a bare `label`, which does not wrap and spills
/// past the panel edge.
pub(crate) fn prose(pal: &Palette, text: String) -> impl WidgetView<Workspace> + use<> {
    label(text)
        .text_size(TextSize::Body.px())
        .color(pal.text)
        .line_break_mode(masonry::properties::LineBreaking::WordWrap)
}

/// A stable-width save indicator for the title bar, beside the window controls.
pub(crate) fn save_indicator(pal: &Palette, unsaved: bool) -> impl WidgetView<Workspace> + use<> {
    let width = crate::application::widgets::text_label::width("Not saved", TextSize::Body.px());
    sized_box(
        label(if unsaved { "Not saved" } else { "Saved" })
            .text_size(TextSize::Body.px())
            .color(pal.tool_active_ink()),
    )
    .dims(Dimensions::new(Dim::Fixed(Length::px(width)), Dim::Auto))
}

/// [`prose`] in the muted colour, for notes and hints.
pub(crate) fn prose_muted(pal: &Palette, text: String) -> impl WidgetView<Workspace> + use<> {
    label(text)
        .text_size(TextSize::Body.px())
        .color(pal.text_muted)
        .line_break_mode(masonry::properties::LineBreaking::WordWrap)
}

/// The one main command of a bar, such as Run: a [`ControlKind::Primary`] button at control
/// height that takes the width of its label.
pub(crate) fn primary_action<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    let style = ControlStyle::new(pal, ControlKind::Primary);
    sized_box(
        button(
            style,
            label(text)
                .text_size(TextSize::Body.px())
                .color(style.ink()),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(Space::Md),
    )
    .dims(Dimensions::new(Dim::Auto, Dim::from(ControlSize::Control)))
}

/// A labeled push button at control height.
pub(crate) fn action<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    let action_name = text.clone();
    let style = ControlStyle::new(pal, ControlKind::Secondary);
    sized_box(
        button(
            style,
            label(text)
                .text_size(TextSize::Body.px())
                .color(style.ink()),
            move |app: &mut Workspace| {
                let previous_message = app.note.clone();
                let revision = app.font.project.document_revision();
                on_click(app);
                app.record_ui_action(
                    "panel_button",
                    action_name.clone(),
                    &previous_message,
                    revision,
                );
            },
        )
        .padding(Space::Md),
    )
    .dims(Dimensions::new(Dim::Auto, Dim::from(ControlSize::Control)))
}

/// A glyph mark color as a round swatch: the color in its keyline, a
/// ring inside when it is the selected glyph's mark, and a cross on the
/// swatch that clears the mark. Hover and press show on its edge.
pub(crate) fn mark_swatch<F>(
    pal: &Palette,
    color: xilem::Color,
    selected: bool,
    mark: Option<String>,
    on_click: F,
) -> impl WidgetView<Workspace, Widget = ControlWidget> + use<F>
where
    F: Fn(&mut Workspace) + Send + Sync + 'static,
{
    use crate::application::design::MARK_SELECTED_RING_INSET;
    let clear = mark.is_none();
    let label = mark.map_or_else(
        || "Clear glyph mark".to_owned(),
        |name| format!("Mark {name}"),
    );
    let outline = pal.mark_outline.unwrap_or(pal.outline);
    let selected_ring = pal.outline;
    let clear_ink = pal.editor_control_ink();
    let line = pal.stroke;
    let key = (
        color,
        selected,
        clear,
        outline,
        selected_ring,
        clear_ink,
        line,
    );
    let face = sized_box(
        keyed_canvas(key, move |_, scene, size| {
            use masonry::imaging::Painter;
            use masonry::kurbo::{Circle, Rect, Stroke as Pen};
            let mut painter = Painter::new(scene);
            let half = size.width.min(size.height) / 2.0;
            let center = (half, half);
            painter.fill(Circle::new(center, half), color).draw();
            painter
                .stroke(
                    Circle::new(center, half - line / 2.0),
                    &Pen::new(line),
                    outline,
                )
                .draw();
            if selected {
                painter
                    .stroke(
                        Circle::new(center, half - MARK_SELECTED_RING_INSET - line / 2.0),
                        &Pen::new(line),
                        selected_ring,
                    )
                    .draw();
            }
            if clear {
                let r = ControlSize::Dot.px() / 2.0;
                icon_paint::paint(
                    &mut painter.as_dyn(),
                    "close",
                    Rect::new(half - r, half - r, half + r, half + r),
                    clear_ink,
                );
            }
        })
        .alt_text(label),
    )
    .dims(Dimensions::new(Dim::Stretch, Dim::Stretch));
    button(
        ControlStyle::new(pal, ControlKind::Swatch),
        crate::application::widgets::swatch_strip::swatch_face(face),
        on_click,
    )
    .padding(Space::None)
}

/// The editor's neutral slider, retaining Masonry keyboard and pointer behavior.
pub(crate) fn neutral_slider<F>(
    pal: &Palette,
    min: f64,
    max: f64,
    value: f64,
    on_change: F,
) -> impl WidgetView<Workspace, Widget: Sized> + use<F>
where
    F: Fn(&mut Workspace, f64) + Send + Sync + 'static,
{
    crate::application::widgets::gesture_slider::gesture_slider(
        pal,
        min,
        max,
        value,
        move |app, value, _from_pointer| on_change(app, value),
        |_app, _cancelled| {},
    )
}

pub(crate) mod rows;
pub(crate) use rows::{
    DisclosureTone, Group, Row, Tile, body_of, chip, click, picker, section_of,
    section_with_details,
};
