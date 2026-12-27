// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The bars around the canvas: the titlebar, the header tools, the status bar.

use crate::application::controller::features::graph;
use crate::application::design::controls::icon_button::icon_button;
use crate::application::design::recipes;
use crate::application::design::recipes::button;
use crate::application::design::theme::Palette;
use crate::application::design::{ControlKind, ControlStyle, Ground, Region, Space, row as xrow};
use crate::application::design::{
    HEADER_TOOL_ICON_SIZE, HEADER_TOOL_TILE, MARK_SWATCH_GAP, STATUS_ICON_SIZE, TITLEBAR_HEIGHT,
};
use crate::application::state::workspace::{Mode, Tool, Workspace};
use crate::application::views::label;
use crate::application::views::panels::tabs::tab_strip;
use crate::application::widgets::drag_region::drag_region;
use crate::application::widgets::keyed_canvas::keyed_canvas;
use crate::application::widgets::text_label::{self, Anchor};
use crate::application::widgets::tool_group::{ToolGroup, tool_group};
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use masonry::properties::Padding;
use masonry::properties::types::CrossAxisAlignment;
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::flex_row;
use xilem::view::{flex_col, portal, sized_box};

/// The title bar for editor tools and tabs.
///
/// Left to right: window controls, save state, editor tools, and tabs.
/// The document name remains in the footer.
pub(crate) fn titlebar(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let editing = matches!(app.mode, Mode::Editor(_));
    let master = app
        .font
        .short_master_names()
        .get(app.font.active())
        .cloned()
        .unwrap_or_default();
    sized_box(
        flex_row((
            flex_row((
                // Room for the traffic lights, which sit where AppKit puts
                // them: winit has no way to move them, so the header pads
                // for the default place. In full screen AppKit moves them out
                // of the content area, so the document uses the normal inset.
                (cfg!(target_os = "macos") && !app.fullscreen).then(|| {
                    sized_box(label("")).dims(Dimensions::new(
                        Dim::Fixed(Length::px(
                            crate::application::design::WINDOW_CONTROLS_CLEARANCE,
                        )),
                        Dim::Auto,
                    ))
                }),
                recipes::save_indicator(pal, app.modified || app.untitled),
                // The empty middle of the bar moves the window and zooms
                // it on a double click, as the system title bar would.
                drag_region().flex(1.0),
            ))
            .gap(Space::Md)
            .flex(1.0),
            if editing {
                xilem::core::one_of::Either::A(header_tools(app, Ground::Titlebar))
            } else {
                xilem::core::one_of::Either::B(
                    label(if app.on_active_master() {
                        master.clone()
                    } else {
                        format!("{master} · Preview")
                    })
                    .text_size(pal.typography.body_size)
                    .color(pal.header_active_ink()),
                )
            },
            flex_row((drag_region().flex(1.0), tab_strip(app, Ground::Titlebar)))
                .gap(Space::Md)
                .flex(1.0),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Center)
        .gap(Space::Md)
        // AppKit owns the traffic-light position. Keeping the title row free
        // of vertical padding lets its fixed height center those controls;
        // horizontal padding retains the established leading/trailing inset.
        .padding(Padding::horizontal(Space::Md.length()))
        .background_color(pal.titlebar_background()),
    )
    .dims(Dimensions::new(
        Dim::Stretch,
        Dim::Fixed(Length::px(TITLEBAR_HEIGHT)),
    ))
}

/// The document portion of the in-window menu bar.
pub(crate) fn document_header(app: &mut Workspace) -> Box<xilem::AnyWidgetView<Workspace>> {
    flex_row((
        recipes::save_indicator(&app.palette, app.modified || app.untitled),
        xilem::view::FlexSpacer::Flex(1.0),
        matches!(app.mode, Mode::Editor(_)).then(|| header_tools(app, Ground::Header)),
        xilem::view::FlexSpacer::Flex(1.0),
        tab_strip(app, Ground::Header),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Center)
    .gap(Space::Md)
    .boxed()
}

/// The tools as a horizontal row in the header.
pub(crate) fn header_tools(app: &Workspace, ground: Ground) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let editor_focus = app.editor_focus.clone();
    let tile = move |icon: &'static str, title: &'static str, tool: Tool| {
        let style = ControlStyle::new(pal, ControlKind::Tool)
            .on(pal, ground)
            .selected(pal, app.tool == tool);
        let button = icon_button(style, icon, title, move |app: &mut Workspace| {
            app.review.pencil = false;
            app.select_tool(tool);
        })
        .icon_size(HEADER_TOOL_ICON_SIZE)
        .tile_size(HEADER_TOOL_TILE);
        if matches!(tool, Tool::Text | Tool::Interpolation) {
            button.focus_target(editor_focus.clone())
        } else {
            button
        }
    };
    xrow(
        Region::Inline,
        (
            tool_group(ToolGroup::Select, app.tool, app.palette.clone()),
            // The shared icon set calls this asset `preview`; its drawing is
            // the hand used by the viewport-pan tool.
            tile("preview", "Hand", Tool::Hand),
            tile("pen", "Pen", Tool::Pen),
            tile("hyperpen", "Hyper Pen", Tool::HyperPen),
            tile("brush", "Sketch", Tool::Sketch),
            tool_group(ToolGroup::Shapes, app.tool, app.palette.clone()),
            tile("knife", "Knife", Tool::Knife),
            tile("measure", "Measure", Tool::Measure),
            tile(
                "interpolation",
                "Edit Interpolation (I)",
                Tool::Interpolation,
            ),
            tile("label", "Label", Tool::Label),
            tile("text", "Text", Tool::Text),
        ),
    )
}

/// The marks bar at the foot of the sidebar: round swatches, the
/// clear mark last.
pub(crate) fn marks_bar(app: &Workspace) -> impl WidgetView<Workspace, Widget: Sized> + use<> {
    let pal = &app.palette;
    let current = app
        .selected
        .and_then(|i| app.font.glyphs.get(i))
        .and_then(|g| g.mark.clone());
    let mut marks = pal
        .mark_list()
        .into_iter()
        .map(|(name, color)| (Some(name), color))
        .collect::<Vec<_>>();
    marks.push((None, pal.panel));
    let count = marks.len();
    let swatches = marks
        .into_iter()
        .map(|(mark, color)| {
            let selected = mark == current;
            recipes::mark_swatch(
                pal,
                color,
                selected,
                mark.clone(),
                move |app: &mut Workspace| {
                    app.set_mark(mark.clone());
                },
            )
            .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
            .flex(1.0)
        })
        .collect::<Vec<_>>();
    sized_box(
        flex_col((
            recipes::hairline(pal),
            crate::application::widgets::swatch_strip::swatch_strip(
                flex_row(swatches)
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .gap(Length::px(MARK_SWATCH_GAP)),
                count,
            ),
        ))
        .gap(Space::None),
    )
    .dims(Dimensions::new(Dim::Stretch, Dim::Auto))
}

/// The document's name, centred in the footer.
///
/// The path is the part that can shrink: the whole path when the bar
/// has room for it, the file name alone when it does not, and an elided
/// name below that. A transient `note`
/// takes the readout's place while it has something to say.
fn document_readout(app: &Workspace, note: String) -> impl WidgetView<Workspace> + use<> {
    // With `RUNEBENDER_FRAME_TIMES` set, the frame times of the last second take the idle place.
    // The bar holds one line; a message with line breaks is joined with spaces.
    let note = if note.is_empty() {
        crate::application::services::frame_times::readout().unwrap_or_default()
    } else if note.contains('\n') {
        note.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        note
    };
    let source = app
        .font
        .project
        .foreign_source()
        .map_or_else(|| app.font.source(), |foreign| foreign.path.as_path());
    // The path as opened may be relative to wherever the app was started,
    // and may climb through `..`; show it from the root with those folded.
    let path = if app.untitled {
        "Untitled".into()
    } else {
        use std::path::Component;
        let mut folded = std::path::PathBuf::new();
        for part in std::path::absolute(source)
            .unwrap_or_else(|_| source.to_path_buf())
            .components()
        {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    folded.pop();
                }
                other => folded.push(other),
            }
        }
        folded.display().to_string()
    };
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ink = if note.is_empty() {
        app.palette.footer_ink
    } else {
        app.palette.text_muted
    };
    let text_size = app.palette.typography.body_size;
    let description = if note.is_empty() {
        name.clone()
    } else {
        note.clone()
    };
    sized_box(
        portal(
            keyed_canvas(
                (note.clone(), path.clone(), name.clone(), ink, text_size),
                move |_, scene, size| {
                    let mut painter: masonry::imaging::Painter<'_> =
                        masonry::imaging::Painter::new(scene);
                    let middle = kurbo::Point::new(size.width / 2.0, size.height / 2.0);
                    if !note.is_empty() {
                        text_label::draw_elided(
                            &mut painter,
                            middle,
                            &note,
                            text_size,
                            ink,
                            Anchor::Middle,
                            size.width,
                        );
                        return;
                    }
                    let text = if text_label::width(&path, text_size) <= size.width {
                        &path
                    } else {
                        &name
                    };
                    text_label::draw_elided(
                        &mut painter,
                        middle,
                        text,
                        text_size,
                        ink,
                        Anchor::Middle,
                        size.width,
                    );
                },
            )
            .alt_text(description),
        )
        .constrain_horizontal(true)
        .constrain_vertical(true)
        .must_fill(true),
    )
    .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
}

/// The bar under the middle column: add and remove glyph at the
/// left, the document readout centred, the view boxes and the zoom at
/// the right.
pub(crate) fn status(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    let pal = &app.palette;
    let text = match app.mode {
        // The readout shows the document at rest; transient notes still
        // replace this empty string below when an action has something to say.
        Mode::Overview | Mode::FontInfo | Mode::Editor(_) => String::new(),
        Mode::Graph => app
            .graph
            .open
            .as_ref()
            .map(|g| {
                format!(
                    "{} \u{00b7} {} nodes \u{00b7} {} links",
                    graph::file_label(&g.path),
                    g.graph.nodes.len(),
                    g.graph.links.len()
                )
            })
            .unwrap_or_default(),
    };
    let text = if (app.has_text_session || !app.preview.preview_text.is_empty())
        // Text is shaped by layout tables built from live values at the slider location; the
        // complete preview has its own status under the axis sliders.
        && let Some(status) = {
            let live = app.font.live_layout(&app.axis_values);
            match (live.error, live.diagnostics.first()) {
                // One line: the error names the line of the feature text that does not compile.
                (Some(error), _) => Some(format!(
                    "Layout from the last features that compiled: {}",
                    error.lines().next().unwrap_or_default()
                )),
                (None, Some(first)) => Some(match live.diagnostics.len() {
                    1 => format!("Layout from the nearest master for {first}"),
                    more => format!(
                        "Layout from the nearest master for {more} values, first {first}"
                    ),
                }),
                (None, None) => None,
            }
        } {
        format!("{text}   {status}")
    } else if app.note.is_empty() {
        text
    } else {
        format!("{}   {}", text, app.note)
    };
    let editing = matches!(app.mode, Mode::Editor(_));
    if editing {
        return Either::A(editor_status(app, text));
    }
    Either::B(recipes::panel_footer(
        pal,
        (
            sidebar_toggle(app),
            matches!(app.mode, Mode::Overview).then(|| {
                xrow(
                    Region::Inline,
                    (
                        overview_status_button(
                            pal,
                            "Add glyph",
                            "plus",
                            None,
                            |app: &mut Workspace| app.new_glyph(),
                        ),
                        overview_status_button(
                            pal,
                            "Remove glyph",
                            "minus",
                            None,
                            |app: &mut Workspace| {
                                app.note = "Remove glyph: not built in this shell yet".into();
                            },
                        ),
                    ),
                )
            }),
            document_readout(app, text).flex(1.0),
            #[cfg(not(target_arch = "wasm32"))]
            live_ai_footer_control(app),
            #[cfg(unix)]
            live_approval_button(app),
            // The slider sits where the overview's cell-size slider does.
            matches!(app.mode, Mode::Graph).then(|| {
                use crate::application::views::modes::node_graph::{ZOOM_MAX, ZOOM_MIN};
                xrow(
                    Region::Inline,
                    (
                        footer_button(pal, "Center Graph", |app: &mut Workspace| {
                            app.graph.fit_request = app.graph.fit_request.wrapping_add(1);
                        }),
                        // Zoom moves in equal steps per doubling, as the scroll wheel does.
                        recipes::neutral_slider(
                            pal,
                            ZOOM_MIN.log2(),
                            ZOOM_MAX.log2(),
                            app.graph
                                .zoom
                                .unwrap_or(1.0)
                                .clamp(ZOOM_MIN, ZOOM_MAX)
                                .log2(),
                            |app: &mut Workspace, v| app.graph.zoom = Some(v.exp2()),
                        )
                        .width(Length::px(crate::application::design::STATUS_SLIDER_WIDTH)),
                    ),
                )
            }),
            matches!(app.mode, Mode::Overview).then(|| {
                xrow(
                    Region::Inline,
                    (
                        overview_status_button(
                            pal,
                            "Grid view",
                            "grid",
                            Some(!app.list),
                            |app: &mut Workspace| app.list = false,
                        ),
                        overview_status_button(
                            pal,
                            "List view",
                            "list",
                            Some(app.list),
                            |app: &mut Workspace| app.list = true,
                        ),
                        recipes::neutral_slider(
                            &app.palette,
                            48.0,
                            200.0,
                            app.cell_size,
                            |app: &mut Workspace, v| {
                                app.cell_size = v;
                            },
                        )
                        .width(Length::px(crate::application::design::STATUS_SLIDER_WIDTH)),
                    ),
                )
            }),
            inspector_toggle(app),
        ),
    ))
}

/// One compact footer icon: an action when `on` is `None`, otherwise a
/// switch that is on or off.
fn overview_status_button<F>(
    pal: &Palette,
    label: &'static str,
    icon: &'static str,
    on: Option<bool>,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F>
where
    F: Fn(&mut Workspace) + Send + Sync + 'static,
{
    let style = match on {
        None => ControlStyle::new(pal, ControlKind::Bare),
        Some(on) => ControlStyle::new(pal, ControlKind::Tool).selected(pal, on),
    };
    icon_button(style, icon, label, on_click)
        .icon_size(STATUS_ICON_SIZE)
        .tile_size(STATUS_ICON_SIZE)
}

/// Compact editor footer: proof appearance controls surround the live status.
fn editor_status(app: &Workspace, text: String) -> impl WidgetView<Workspace> + use<> {
    use crate::application::design::STATUS_SLIDER_WIDTH;
    let pal = &app.palette;
    recipes::panel_footer(
        pal,
        (
            xrow(
                Region::Inline,
                (
                    sidebar_toggle(app),
                    icon_button(
                        ControlStyle::new(pal, ControlKind::Tool)
                            .selected(pal, app.preview.preview_visible),
                        if app.preview.preview_visible {
                            "eye-open"
                        } else {
                            "eye-closed"
                        },
                        "Show proof",
                        |app: &mut Workspace| {
                            app.preview.preview_visible = !app.preview.preview_visible;
                        },
                    )
                    .icon_size(STATUS_ICON_SIZE)
                    .tile_size(STATUS_ICON_SIZE),
                    icon_button(
                        ControlStyle::new(pal, ControlKind::Tool)
                            .selected(pal, app.preview.preview_invert),
                        "invert",
                        "Invert proof",
                        |app: &mut Workspace| {
                            app.preview.preview_invert = !app.preview.preview_invert;
                        },
                    )
                    .icon_size(STATUS_ICON_SIZE)
                    .tile_size(STATUS_ICON_SIZE),
                    // Every component's points, in place: edit a base glyph without leaving
                    // the composite or the text line.
                    icon_button(
                        ControlStyle::new(pal, ControlKind::Tool)
                            .selected(pal, app.view.components),
                        "components",
                        "Edit components in place",
                        |app: &mut Workspace| app.view.components = !app.view.components,
                    )
                    .icon_size(STATUS_ICON_SIZE)
                    .tile_size(STATUS_ICON_SIZE),
                    // The proof view in place of the canvas: the glyph and its
                    // proposal as drawings and in text.
                    icon_button(
                        ControlStyle::new(pal, ControlKind::Tool)
                            .selected(pal, app.preview.proof_view),
                        "text",
                        "Proof view",
                        |app: &mut Workspace| app.toggle_proof_view(),
                    )
                    .icon_size(STATUS_ICON_SIZE)
                    .tile_size(STATUS_ICON_SIZE),
                    // A neural source can show its text set from the labeled pieces.
                    app.font.project.is_neural().then(|| {
                        use crate::application::state::pieces::PreviewView;
                        icon_button(
                            ControlStyle::new(pal, ControlKind::Tool)
                                .selected(pal, app.preview.preview_view == PreviewView::Pieces),
                            "shapes",
                            "Pieces",
                            |app: &mut Workspace| {
                                app.preview.preview_view = match app.preview.preview_view {
                                    PreviewView::Pieces => PreviewView::Outline,
                                    _ => PreviewView::Pieces,
                                };
                            },
                        )
                        .icon_size(STATUS_ICON_SIZE)
                        .tile_size(STATUS_ICON_SIZE)
                    }),
                    // Or drawn by the latest trained font.
                    app.font.project.is_neural().then(|| {
                        use crate::application::state::pieces::PreviewView;
                        icon_button(
                            ControlStyle::new(pal, ControlKind::Tool)
                                .selected(pal, app.preview.preview_view == PreviewView::Model),
                            "exclude",
                            "Model",
                            |app: &mut Workspace| {
                                app.preview.preview_view = match app.preview.preview_view {
                                    PreviewView::Model => PreviewView::Outline,
                                    _ => PreviewView::Model,
                                };
                            },
                        )
                        .icon_size(STATUS_ICON_SIZE)
                        .tile_size(STATUS_ICON_SIZE)
                    }),
                ),
            )
            .gap(Space::Sm),
            document_readout(app, text).flex(1.0),
            #[cfg(not(target_arch = "wasm32"))]
            live_ai_footer_control(app),
            #[cfg(unix)]
            live_approval_button(app),
            label("Blur")
                .text_size(pal.typography.caption_size)
                .color(pal.text_muted),
            recipes::neutral_slider(
                pal,
                0.0,
                8.0,
                app.preview.preview_blur,
                |app: &mut Workspace, value| app.preview.preview_blur = value,
            )
            .width(Length::px(STATUS_SLIDER_WIDTH)),
            inspector_toggle(app),
        ),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn live_ai_footer_control(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    use xilem::core::one_of::Either;
    if let Some(status) = app.connected_ai_footer_label() {
        return Some(Either::A(footer_button(
            &app.palette,
            status,
            Workspace::open_local_ai_rail,
        )));
    }
    if app.dropped_specimen.is_some() && !app.ai_tools.ai_clients.antigravity_plugin_current {
        return Some(Either::B(footer_button(
            &app.palette,
            "Connect Antigravity",
            Workspace::connect_ai_clients,
        )));
    }
    None
}

#[cfg(unix)]
fn live_approval_button(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    app.can_review_live_approval().then(|| {
        footer_button(
            &app.palette,
            "Review Agent Request",
            Workspace::review_live_approval,
        )
    })
}

/// A footer action named in words: a Secondary control at the footer's height.
fn footer_button<T, F>(
    pal: &Palette,
    text: T,
    on_click: F,
) -> impl WidgetView<Workspace> + use<T, F>
where
    T: Into<masonry::core::ArcStr>,
    F: Fn(&mut Workspace) + Send + Sync + 'static,
{
    use crate::application::design::areas::footer;
    let style = ControlStyle::new(pal, ControlKind::Secondary);
    sized_box(
        button(
            style,
            label(text.into())
                .text_size(pal.typography.body_size)
                .color(style.ink()),
            on_click,
        )
        .padding(Padding::horizontal(Length::px(footer::CONTROL_INSET))),
    )
    .dims(Dimensions::new(
        Dim::Auto,
        Dim::Fixed(Length::px(footer::CONTROL_HEIGHT)),
    ))
}

/// One stable footer control for hiding and restoring the left dock in every mode.
fn sidebar_toggle(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    icon_button(
        ControlStyle::new(pal, ControlKind::Bare),
        if app.left_collapsed {
            "sidebar-closed"
        } else {
            "sidebar-open"
        },
        "Toggle sidebar",
        |app: &mut Workspace| app.left_collapsed = !app.left_collapsed,
    )
    .icon_size(STATUS_ICON_SIZE)
    .tile_size(STATUS_ICON_SIZE)
}

/// The matching control at the footer's far right for hiding and restoring the inspector.
fn inspector_toggle(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    icon_button(
        ControlStyle::new(pal, ControlKind::Bare),
        if app.right_collapsed {
            "sidebar-right-closed"
        } else {
            "sidebar-right-open"
        },
        "Toggle inspector",
        |app: &mut Workspace| app.right_collapsed = !app.right_collapsed,
    )
    .icon_size(STATUS_ICON_SIZE)
    .tile_size(STATUS_ICON_SIZE)
}
