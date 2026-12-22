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
use xilem::view::{flex_col, sized_box, zstack};

use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::theme::Palette;
use crate::application::design::typography::label;
use crate::application::design::{
    ControlKind, ControlStyle, Ground, HEADER_TAB_HEIGHT, HEADER_TAB_ICON_WIDTH,
    HEADER_TAB_TEXT_INSET, RAIL_TAB_BUTTON_HEIGHT, RAIL_TAB_HEIGHT, RAIL_TAB_INSET, Region,
    SEARCH_TOGGLE_WIDTH, SMALL_ICON_SIZE, STATUS_SLIDER_WIDTH, Space, column, row,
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

pub(crate) struct SearchToggle {
    pub(crate) symbol: &'static str,
    pub(crate) hint: &'static str,
    pub(crate) selected: bool,
    pub(crate) on_select: Click,
}

/// Shared glyph search for overview and editing.
pub(crate) fn search_strip(
    pal: &Palette,
    hints: &crate::application::design::controls::icon_button::CommandHintOwner,
    field: TextField,
    toggles: [SearchToggle; 3],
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
            toggles.map(|toggle| {
                let style =
                    ControlStyle::new(pal, ControlKind::FieldToggle).selected(pal, toggle.selected);
                let button = sized_box(
                    icon_button(style, "", toggle.hint, move |app| (toggle.on_select)(app))
                        .command_hint(pal, None, hints),
                )
                .dims(Dimensions::new(Dim::Stretch, Dim::Stretch));
                sized_box(zstack((
                    button,
                    label(toggle.symbol)
                        .text_size(pal.typography.body_size)
                        .color(style.ink()),
                )))
                .dims(Dimensions::new(
                    Dim::Fixed(Length::px(SEARCH_TOGGLE_WIDTH)),
                    Dim::Fixed(Length::px(pal.layout.control_height)),
                ))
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

/// A list above a flexible pane. Short lists hug their content and long lists scroll.
pub(crate) fn fitted_scroll_list<V>(
    body: V,
    height_fraction: f64,
) -> impl WidgetView<Workspace> + use<V>
where
    V: WidgetView<Workspace>,
{
    portal(body)
        .constrain_horizontal(true)
        .fit_height(height_fraction)
        .height(Dim::FitContent)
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
    destinations: Vec<TextTab>,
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
    let destinations: Vec<_> = destinations.into_iter().map(tab_chip).collect();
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
    row(
        Region::Inline,
        (
            row(Region::Inline, destinations),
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

/// One row inside the anchored Missing Glyphs popover.
pub(crate) struct MissingGlyphItem {
    pub(crate) name: String,
    pub(crate) preview: String,
    pub(crate) selected: bool,
}

/// Anchored Missing Glyphs popover modeled on Glyphs: header, scrollable
/// name + character-preview list with multi-select, and Select All / Generate footer.
#[expect(clippy::too_many_arguments, reason = "popover recipe")]
pub(crate) fn missing_glyphs_popover<R, S, G, D>(
    pal: &Palette,
    anchor: kurbo::Point,
    items: Vec<MissingGlyphItem>,
    selected_count: usize,
    all_selected: bool,
    on_row_click: R,
    on_toggle_all: S,
    on_generate: G,
    on_dismiss: D,
) -> impl WidgetView<Workspace> + use<R, S, G, D>
where
    R: Fn(&mut Workspace, usize, crate::application::widgets::popover_overlay::RowClick)
        + Send
        + Sync
        + Clone
        + 'static,
    S: Fn(&mut Workspace) + Send + Sync + 'static,
    G: Fn(&mut Workspace) + Send + Sync + 'static,
    D: Fn(&mut Workspace) + Send + Sync + 'static,
{
    use crate::application::design::areas::missing_popover as pop;
    use crate::application::widgets::popover_overlay::{
        PopoverStyle, SurfaceColors, popover_overlay, select_row,
    };
    use xilem::view::{FlexSpacer, MainAxisAlignment, flex_row};

    let header = sized_box(
        flex_row((
            FlexSpacer::Flex(1.0),
            label("Missing Glyphs")
                .text_size(pal.typography.body_size)
                .color(pal.text),
            FlexSpacer::Flex(1.0),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Center),
    )
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(pop::HEADER_HEIGHT)),
    ));

    let rows: Vec<_> = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let row_style = ControlStyle::new(pal, ControlKind::Row).selected(pal, item.selected);
            let rest = row_style.face(false, false);
            let hover = row_style.face(true, false);
            let colors = SurfaceColors {
                fill: rest.fill,
                hover_fill: hover.fill,
                outline: rest.outline,
                hover_outline: hover.outline,
                radius: pal.control_radius,
                stroke: pal.stroke,
            };
            let on_click = on_row_click.clone();
            sized_box(select_row(
                colors,
                sized_box(row(
                    Region::Inline,
                    (
                        label(item.name)
                            .text_size(pal.typography.body_size)
                            .color(rest.ink)
                            .prop(masonry::properties::LineBreaking::Clip)
                            .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                            .flex(1.0),
                        (!item.preview.is_empty()).then(|| {
                            label(item.preview)
                                .text_size(pop::PREVIEW_TEXT_SIZE)
                                .color(rest.ink)
                        }),
                    ),
                ))
                .padding(Padding::horizontal(Space::Lg.length())),
                move |app, click| on_click(app, index, click),
            ))
            .dims(Dimensions::new(
                Dim::Stretch,
                Dim::Fixed(Length::px(pal.layout.row_height)),
            ))
        })
        .collect();

    let list = portal(
        sized_box(
            flex_col(rows)
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(Space::Xs),
        )
        .padding(Space::Sm),
    )
    .constrain_horizontal(true);

    let select_label = if all_selected {
        "Select None"
    } else {
        "Select All"
    };
    let select_style = ControlStyle::new(pal, ControlKind::Secondary);
    let select_btn = sized_box(
        super::button(
            select_style,
            label(select_label)
                .text_size(pal.typography.body_size)
                .color(select_style.ink()),
            on_toggle_all,
        )
        .padding(Padding::horizontal(Space::Md.length())),
    )
    .dims(Dimensions::new(
        Dim::Auto,
        Dim::Fixed(Length::px(pal.layout.control_height)),
    ));

    let generate_label = if selected_count > 1 {
        format!("Generate ({selected_count})")
    } else {
        "Generate".to_string()
    };
    let generate_style =
        ControlStyle::new(pal, ControlKind::Primary).disabled(pal, selected_count == 0);
    let generate_btn = sized_box(
        super::button(
            generate_style,
            label(generate_label)
                .text_size(pal.typography.body_size)
                .color(generate_style.ink()),
            on_generate,
        )
        .padding(Padding::horizontal(Space::Lg.length())),
    )
    .dims(Dimensions::new(
        Dim::Auto,
        Dim::Fixed(Length::px(pal.layout.control_height)),
    ));

    let footer = sized_box(
        flex_row((select_btn, FlexSpacer::Flex(1.0), generate_btn))
            .main_axis_alignment(MainAxisAlignment::Start)
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .padding(Padding::horizontal(Space::Md.length())),
    )
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(pop::FOOTER_HEIGHT)),
    ));

    let body = flex_col((
        header,
        super::hairline(pal),
        list.flex(1.0),
        super::hairline(pal),
        footer,
    ))
    .cross_axis_alignment(CrossAxisAlignment::Stretch)
    .gap(Space::None);

    let style = PopoverStyle {
        anchor,
        width: pop::WIDTH,
        max_height: pop::MAX_HEIGHT,
        caret_size: pop::CARET_SIZE,
        caret_gap: pop::CARET_GAP,
        edge_margin: pop::EDGE_MARGIN,
        radius: pal.panel_radius,
        stroke: pal.panel_stroke,
        shadow_offset: pal.shadow_offset,
        fill: pal.panel,
        outline: pal.outline,
        shadow: pal.main_panel_shadow(),
    };
    popover_overlay(style, body, on_dismiss)
}
