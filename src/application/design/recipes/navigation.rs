// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared document tabs, rail navigation, and filter controls.
//!
//! Callers provide names, selection, and actions.
//! The recipes own control dimensions, panel edges, and scrolling.

use masonry::layout::{Dim, Length};
use masonry::properties::types::CrossAxisAlignment;
use masonry::properties::{Dimensions, Padding};
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::{FlexSpacer, flex_col, sized_box, zstack};

use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::theme::Palette;
use crate::application::design::typography::label;
use crate::application::design::{
    ControlKind, ControlStyle, Ground, HEADER_TAB_HEIGHT, HEADER_TAB_ICON_WIDTH,
    HEADER_TAB_TEXT_INSET, RAIL_TAB_BUTTON_HEIGHT, RAIL_TAB_HEIGHT, RAIL_TAB_INSET, Region,
    SEARCH_TOGGLE_WIDTH, SMALL_ICON_SIZE, STATUS_SLIDER_WIDTH, Space, column, row,
    sidebar_row_inset,
};
use crate::application::widgets::even_row::even_row;
use crate::application::widgets::icon_paint;
use crate::application::widgets::keyed_canvas::keyed_canvas;
use crate::application::widgets::scroll_viewport::portal;

use super::Workspace;
use super::keyline::top_keyline;
use super::rows::{Click, TextField};

/// A compact text control that accompanies a field or selects a document.
pub(crate) struct TextTab {
    pub(crate) name: String,
    pub(crate) selected: bool,
    pub(crate) on_select: Click,
}

fn chip(
    pal: &Palette,
    tab: TextTab,
    style: ControlStyle,
    width: Dim,
    height: f64,
    padding: Padding,
) -> impl WidgetView<Workspace> + use<> {
    let style = style.selected(pal, tab.selected);
    sized_box(
        super::button(
            style,
            label(tab.name)
                .text_size(pal.typography.body_size)
                .color(style.ink()),
            move |app| (tab.on_select)(app),
        )
        .padding(padding),
    )
    .dims(Dimensions::new(width, Dim::Fixed(Length::px(height))))
}

/// A filter field and three same-sized options, for both overview and editing.
pub(crate) fn search_strip(
    pal: &Palette,
    field: TextField,
    toggles: [TextTab; 3],
) -> impl WidgetView<Workspace> + use<> {
    let field = super::field_bare(
        pal,
        field.placeholder,
        field.value,
        move |app, value| (field.on_change)(app, value),
        move |app, value| {
            if let Some(on_enter) = &field.on_enter {
                on_enter(app, value);
            }
        },
    );
    row(
        Region::Inline,
        (
            field.flex(1.0),
            toggles.map(|tab| {
                chip(
                    pal,
                    tab,
                    ControlStyle::new(pal, ControlKind::Toggle),
                    Dim::Fixed(Length::px(SEARCH_TOGGLE_WIDTH)),
                    pal.layout.control_height,
                    Space::None.into(),
                )
            }),
        ),
    )
}

/// A rail destination with an icon and an accessible name.
pub(crate) struct IconTab {
    pub(crate) icon: &'static str,
    pub(crate) name: &'static str,
    pub(crate) selected: bool,
    pub(crate) fills_frame: bool,
    pub(crate) on_select: Click,
}

/// Equal-width rail tabs on a shared background and bottom rule.
/// Each tab shows its name in a hover and focus hint, because the icon is the only visible label.
pub(crate) fn icon_tabs(
    pal: &Palette,
    hints: &crate::application::design::controls::icon_button::CommandHintOwner,
    tabs: Vec<IconTab>,
) -> impl WidgetView<Workspace> + use<> {
    use crate::application::design::{RAIL_TAB_ICON, RAIL_TAB_ICON_FULL_FRAME};
    use masonry::imaging::Painter;
    use masonry::kurbo::Rect;

    let controls = tabs
        .into_iter()
        .map(|tab| {
            let size = if tab.fills_frame {
                RAIL_TAB_ICON_FULL_FRAME
            } else {
                RAIL_TAB_ICON
            };
            sized_box(
                icon_button(
                    ControlStyle::new(pal, ControlKind::Tab).selected(pal, tab.selected),
                    tab.icon,
                    tab.name,
                    move |app| (tab.on_select)(app),
                )
                .icon_size(size)
                .rail_tab()
                .command_hint(pal, None, hints),
            )
            .dims(Dimensions::new(
                Dim::Stretch,
                Dim::Fixed(Length::px(RAIL_TAB_BUTTON_HEIGHT)),
            ))
        })
        .collect();
    let background = pal.tab_rail.with_alpha(pal.side_panel_alpha());
    let divider = pal.divider;
    let stroke = pal.stroke;
    let face = sized_box(keyed_canvas(
        (background, divider, stroke),
        move |_, scene, size| {
            let mut painter = Painter::new(scene);
            painter.fill(size.to_rect(), background).draw();
            // The panel frame owns the side outlines.
            painter
                .fill(
                    Rect::new(0.0, size.height - stroke, size.width, size.height),
                    divider,
                )
                .draw();
        },
    ))
    .dims(Dimensions::new(Dim::Stretch, Dim::Stretch));
    sized_box(zstack((
        face,
        even_row(controls, RAIL_TAB_INSET, RAIL_TAB_INSET),
    )))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(RAIL_TAB_HEIGHT)),
    ))
}

/// Keep chrome fixed and give a pane the remaining rail space.
pub(crate) fn rail_frame<T, V>(tabs: T, body: V) -> impl WidgetView<Workspace> + use<T, V>
where
    T: WidgetView<Workspace>,
    V: WidgetView<Workspace>,
{
    flex_col((tabs, body.flex(1.0)))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(Space::None)
}

/// A filter header, its full-width rule, the content, and its optional fixed footer.
///
/// A single header recipe keeps the glyph rail and the overview's filter rail aligned.
pub(crate) fn filter_rail<S, V, F>(
    pal: &Palette,
    search: S,
    body: V,
    footer: Option<F>,
) -> impl WidgetView<Workspace> + use<S, V, F>
where
    S: WidgetView<Workspace>,
    V: WidgetView<Workspace>,
    F: WidgetView<Workspace>,
{
    flex_col((
        sized_box(search).padding(Space::Md),
        super::hairline(pal),
        body.flex(1.0),
        footer,
    ))
    .cross_axis_alignment(CrossAxisAlignment::Stretch)
    .gap(Space::None)
}

/// A compact list count with its value aligned with the interactive rows.
pub(crate) fn list_total(
    pal: &Palette,
    name: &'static str,
    value: usize,
) -> impl WidgetView<Workspace> + use<> {
    sized_box(row(
        Region::Inline,
        (
            label(name)
                .text_size(pal.typography.body_size)
                .color(pal.text),
            FlexSpacer::Flex(1.0),
            label(value.to_string())
                .text_size(pal.typography.body_size)
                .color(pal.text_muted),
        ),
    ))
    .padding(Padding::horizontal(Length::px(sidebar_row_inset(pal))))
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(pal.layout.row_height)),
    ))
}

/// A scrollable list with the same lower inset as the rail's horizontal edges.
pub(crate) fn scroll_list<V>(
    pal: &Palette,
    body: V,
    has_footer: bool,
) -> impl WidgetView<Workspace> + use<V>
where
    V: WidgetView<Workspace>,
{
    let inset = pal.layout.panel_inset;
    sized_box(
        portal(body)
            .must_fill(true)
            .trailing_rule_clearance(if has_footer { 0.0 } else { inset })
            .constrain_horizontal(true),
    )
    .padding(Padding {
        bottom: Length::px(if has_footer { inset } else { 0.0 }),
        ..Default::default()
    })
}

/// A control-height status and scale adjustment at the foot of a grid.
pub(crate) fn scale_status(
    pal: &Palette,
    status: String,
    range: std::ops::RangeInclusive<f64>,
    value: f64,
    on_change: fn(&mut Workspace, f64),
) -> impl WidgetView<Workspace> + use<> {
    top_keyline(
        sized_box(
            row(
                Region::Inline,
                (
                    label(status)
                        .text_size(pal.typography.micro_size)
                        .color(pal.text_muted)
                        .flex(1.0),
                    super::neutral_slider(pal, *range.start(), *range.end(), value, on_change)
                        .width(Length::px(STATUS_SLIDER_WIDTH)),
                ),
            )
            .padding(Padding::horizontal(Space::Md.length())),
        )
        .dims(Dimensions::new(
            Dim::Stretch,
            Dim::Fixed(Length::px(pal.layout.control_height)),
        )),
        pal.divider,
        pal.stroke,
    )
}

/// A document tab with an optional independent close action.
pub(crate) struct DocumentTab {
    pub(crate) tab: TextTab,
    pub(crate) on_close: Option<Click>,
}

/// A title-bar navigation strip with fixed destinations, documents, and an add control.
pub(crate) fn document_tabs(
    pal: &Palette,
    ground: Ground,
    destinations: [TextTab; 2],
    tabs: Vec<DocumentTab>,
    on_new: Click,
) -> impl WidgetView<Workspace> + use<> {
    let tab_chip = |tab| {
        chip(
            pal,
            tab,
            ControlStyle::new(pal, ControlKind::Toggle)
                .on(pal, ground)
                .with_radius(HEADER_TAB_HEIGHT * 0.5),
            Dim::Auto,
            HEADER_TAB_HEIGHT,
            Padding::horizontal(Length::px(HEADER_TAB_TEXT_INSET)),
        )
    };
    let icon_chip = |icon, name, on_click: Click| {
        let style = ControlStyle::new(pal, ControlKind::Secondary)
            .on(pal, ground)
            .with_radius(HEADER_TAB_HEIGHT * 0.5);
        sized_box(
            super::button(
                style,
                icon_paint::view(icon, name, style.ink(), SMALL_ICON_SIZE),
                move |app| on_click(app),
            )
            .padding(Space::None),
        )
        .dims(Dimensions::new(
            Dim::Fixed(Length::px(HEADER_TAB_ICON_WIDTH)),
            Dim::Fixed(Length::px(HEADER_TAB_HEIGHT)),
        ))
    };
    let tabs: Vec<_> = tabs
        .into_iter()
        .map(|document| {
            row(
                Region::Inline,
                (
                    tab_chip(document.tab),
                    document
                        .on_close
                        .map(|close| icon_chip("close", "Close tab", close)),
                ),
            )
        })
        .collect();
    let [first, second] = destinations.map(tab_chip);
    row(
        Region::Inline,
        (
            first,
            second,
            row(Region::Inline, tabs),
            icon_chip("plus", "New tab", on_new),
        ),
    )
}

/// A search field plus its contextual create action in the filter header.
pub(crate) fn filter_header<S>(
    search: S,
    create: Option<impl WidgetView<Workspace>>,
) -> impl WidgetView<Workspace>
where
    S: WidgetView<Workspace>,
{
    column(Region::List, (search, create))
}
