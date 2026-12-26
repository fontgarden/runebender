// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The render tree: how the workspace's state becomes a frame.

use crate::application::design;
use crate::application::design::Space;
use crate::application::design::{DOCK_WIDTH, PROOF_STRIP_HEIGHT};
use crate::application::menus;
use crate::application::state::workspace::{AppState, Mode, Workspace};
use crate::application::views::chrome::{marks_bar, status, titlebar};
use crate::application::views::label;
use crate::application::views::panels::glyph_editor::{editor_pane, overview};
use crate::application::views::panels::graph::graph_pane;
use crate::application::views::panels::info::info_panel;
use crate::application::views::panels::preview::{glyph_preview, preview_strip};
use crate::application::views::panels::tabs::{editor_nav, missing_glyphs_overlay, sidebar};
use crate::application::widgets::ground::ground;
use crate::application::widgets::menu_shell;
use crate::application::widgets::scroll_viewport::portal;
use crate::application::widgets::shortcuts;
use masonry::kurbo::Insets;
use masonry::layout::UnitPoint;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use masonry::properties::types::CrossAxisAlignment;
use xilem::Color;
use xilem::WidgetView;
use xilem::core::lens;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::ZStackExt as _;
use xilem::view::{flex_col, sized_box};

pub(crate) use crate::application::design::px32;

pub(crate) use crate::application::design::recipes::keyline::{bottom_keyline, top_keyline};

/// Frame a workspace panel without letting rectangular child backgrounds erase its corners.
fn floating_panel<State, V>(
    content: V,
    pal: &design::theme::Palette,
    face: Color,
    ground_color: Color,
) -> impl WidgetView<State, Widget: Sized> + use<State, V>
where
    State: 'static,
    V: WidgetView<State>,
{
    let radius = pal.panel_radius;
    // The frame draws its outline inside the panel box. Clip the face to the
    // outline's inner edge with a concentric radius, so antialiased corner pixels
    // never mix the light face into the outline's outer edge.
    let outline = pal.panel_stroke;
    // The lower-left shadow extent is ground: it, and the corners outside the panel's
    // rounded shape, take the window ground; the panel's own face is never tinted beneath.
    let shadow = pal.shadow_offset;
    ground(
        xilem::view::zstack((
            sized_box(crate::application::widgets::rounded_clip::rounded_clip(
                // This portal clips the panel chrome. Its child must stay inside
                // the panel even when a flex column measures taller than its budget.
                clip_split(
                    sized_box(content)
                        .height(Dim::Stretch)
                        .background_color(face),
                ),
                (radius - outline).max(0.0),
            ))
            .padding(Length::px(outline))
            .alignment(UnitPoint::TOP_LEFT),
            crate::application::widgets::panel_frame::panel_frame(
                pal.outline,
                outline,
                radius,
                pal.main_panel_shadow(),
                shadow,
            )
            .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
            .alignment(UnitPoint::TOP_LEFT),
        )),
        ground_color,
        Insets::new(shadow, 0.0, 0.0, shadow),
        Some(radius),
    )
}

/// Native splitters retain dragged sizes across view rebuilds and window resizes.
fn workspace_columns<State, A, B, C>(
    left: A,
    middle: B,
    right: C,
    left_collapsed: bool,
    right_collapsed: bool,
    shadow_extent: f64,
    ground_color: Color,
) -> impl WidgetView<State, Widget: Sized> + use<State, A, B, C>
where
    State: 'static,
    A: WidgetView<State>,
    B: WidgetView<State>,
    C: WidgetView<State>,
{
    use crate::application::design::{
        CENTER_MIN_WIDTH, SIDEBAR_SPLITTER_HIT_WIDTH, SPLITTER_HIT_WIDTH, WORKSPACE_GUTTER,
    };
    let panel_width = DOCK_WIDTH + shadow_extent;
    let panel_gutter = WORKSPACE_GUTTER - shadow_extent;
    let left_gutter = if left_collapsed { 0.0 } else { panel_gutter };
    let left_width = if left_collapsed {
        0.0
    } else {
        panel_width + left_gutter
    };
    // A folded right dock also gives up the gutter the middle column keeps beside it.
    let middle_gutter = if right_collapsed { 0.0 } else { panel_gutter };
    let right_width = if right_collapsed { 0.0 } else { panel_width };
    // The gutters between columns paint the window ground; each panel cuts its own corners.
    let left = ground(
        left,
        ground_color,
        Insets::new(0.0, 0.0, left_gutter, 0.0),
        None,
    );
    let middle = ground(
        middle,
        ground_color,
        Insets::new(0.0, 0.0, middle_gutter, 0.0),
        None,
    );
    let columns = crate::application::widgets::quiet_split::split(left, middle)
        .split_point_from_start(Length::px(left_width))
        .min_lengths(
            Length::px(left_width),
            Length::px(CENTER_MIN_WIDTH + shadow_extent + middle_gutter),
        )
        // Split keeps the generous hit target and all native resize behavior;
        // the visible gutter comes from padding, not its hard-coded bar.
        .bar_thickness(Length::ZERO)
        .min_bar_area(Length::px(SIDEBAR_SPLITTER_HIT_WIDTH))
        .draggable(!left_collapsed);
    let columns = crate::application::widgets::quiet_split::split(columns, right)
        .split_point_from_end(Length::px(right_width))
        .min_lengths(
            Length::px(CENTER_MIN_WIDTH + shadow_extent + middle_gutter + left_width),
            Length::px(right_width),
        )
        .bar_thickness(Length::ZERO)
        .min_bar_area(Length::px(SPLITTER_HIT_WIDTH))
        .draggable(!right_collapsed);
    clip_split(columns)
}

/// The left dock: the rail or sidebar for the mode, with the marks bar under
/// it in both modes rather than in the middle column's bar. The layout test
/// renders this same column at the dock width, so a panel that would push it
/// wider fails there before anyone sees it.
pub(crate) fn left_column(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    let panel = match app.mode {
        Mode::Overview | Mode::FontInfo | Mode::Graph => Either::A(sidebar(app)),
        Mode::Editor(_) => Either::B(editor_nav(app)),
    };
    flex_col((panel.flex(1.0), marks_bar(app)))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .gap(Space::None)
}

/// The narrowest window that keeps both docks and the center at their minimum widths.
///
/// Window resizing stops here, at the same limits that dragging a splitter respects.
/// Below it, the splitters cannot meet their minimums and squeeze the docks.
pub(crate) fn workspace_min_width(
    left_collapsed: bool,
    right_collapsed: bool,
    shadow_extent: f64,
) -> f64 {
    use crate::application::design::{CENTER_MIN_WIDTH, WORKSPACE_GUTTER};
    let panel_width = DOCK_WIDTH + shadow_extent;
    let panel_gutter = WORKSPACE_GUTTER - shadow_extent;
    let left_width = if left_collapsed {
        0.0
    } else {
        panel_width + panel_gutter
    };
    let right_width = if right_collapsed {
        0.0
    } else {
        panel_width + panel_gutter
    };
    let center_width = CENTER_MIN_WIDTH + shadow_extent;
    // The columns' outer padding: the shadow-adjusted left gutter and the full right gutter.
    panel_gutter + left_width + center_width + right_width + WORKSPACE_GUTTER
}

/// Clip the native splitter's expanded focus outline at the panel boundary.
/// Both axes are constrained, so this Portal cannot scroll or show scrollbars.
fn clip_split<State, V>(content: V) -> xilem::view::Portal<V, State, ()>
where
    State: 'static,
    V: WidgetView<State>,
{
    xilem::view::portal(content)
        .constrain_horizontal(true)
        .constrain_vertical(true)
        .must_fill(true)
}

/// Keep proof height in pixels while allowing its top divider to be dragged.
fn proof_split<State, A, B>(
    editor: A,
    proof: B,
    divider: Color,
    hover: Color,
    stroke: f64,
    hover_stroke: f64,
) -> impl WidgetView<State, Widget: Sized> + use<State, A, B>
where
    State: 'static,
    A: WidgetView<State>,
    B: WidgetView<State>,
{
    let split = crate::application::widgets::quiet_split::split(
        editor,
        top_keyline(proof, divider, stroke),
    )
    .split_axis(kurbo::Axis::Vertical)
    .split_point_from_end(Length::px(PROOF_STRIP_HEIGHT))
    .min_lengths(
        Length::px(design::EDITOR_MIN_HEIGHT),
        Length::px(design::PROOF_MIN_HEIGHT),
    )
    .bar_thickness(Length::ZERO)
    .min_bar_area(Length::px(design::SPLITTER_HIT_WIDTH))
    .hover_style(hover, hover_stroke);
    clip_split(split)
}

/// Let inspector sections take their natural height and give the glyph preview
/// every remaining pixel.
///
/// Unlike a stateful splitter, this recomputes the allocation when a section
/// opens or closes. Expanded sections therefore push the preview down and
/// eventually out of view.
fn inspector_stack<State, A, B>(
    sections: A,
    preview: B,
) -> impl WidgetView<State, Widget: Sized> + use<State, A, B>
where
    State: 'static,
    A: WidgetView<State>,
    B: WidgetView<State>,
{
    flex_col((sections, preview.flex(1.0)))
        .main_axis_alignment(xilem::view::MainAxisAlignment::Start)
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .gap(Space::None)
}

pub(crate) fn app_logic(app: &mut Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::{Either, OneOf4};
    crate::application::services::frame_times::context(|| match app.mode {
        Mode::Overview => "overview".into(),
        Mode::FontInfo => "font-info".into(),
        Mode::Editor(_) => format!("editor {} {:?}", app.session.glyph_name, app.tool),
        Mode::Graph => "graph".into(),
    });
    // The piece view cuts its pieces, and the model view asks its worker, before any view
    // borrows the workspace.
    if matches!(app.mode, Mode::Editor(_))
        && app.preview.preview_visible
        && app.font.project.is_neural()
    {
        match app.preview.preview_view {
            crate::application::state::pieces::PreviewView::Pieces => app.refresh_pieces(),
            crate::application::state::pieces::PreviewView::Model => app.refresh_model(),
            crate::application::state::pieces::PreviewView::Outline => {}
        }
    }
    let pal = &app.palette;

    // The header shares the window ground. Each workspace column is an inset
    // panel with its own content and footer.
    let body = match app.mode {
        Mode::Overview => OneOf4::A(overview(app)),
        Mode::FontInfo => OneOf4::B(super::modes::font_info::font_info_view(app)),
        // The proof view takes the canvas's place, and brings its own text,
        // so the strip under it is not shown.
        Mode::Editor(_) if app.preview.proof_view => {
            OneOf4::C(Either::A(super::modes::proof::proof_view(app)))
        }
        Mode::Editor(_) => OneOf4::C(Either::B(editor_pane(app))),
        Mode::Graph => OneOf4::D(graph_pane(app)),
    };
    let body = if matches!(app.mode, Mode::Editor(_))
        && app.preview.preview_visible
        && !app.preview.proof_view
    {
        Either::A(proof_split(
            body,
            preview_strip(app),
            pal.divider,
            pal.role("selection"),
            pal.stroke,
            pal.stroke_emphasis,
        ))
    } else {
        Either::B(body)
    };
    // The bottom bar belongs to the middle column, so the sidebar
    // keeps the window's full height and its own marks bar.
    let middle = flex_col((body.flex(1.0), status(app)))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .gap(Space::None)
        .background_color(pal.app);

    let left = left_column(app);
    let inspector_sections = || {
        // The portal can clip the final section rule at its measured boundary.
        // Paint the same keyline inside the viewport so the preview separator
        // stays as solid as every other section divider.
        portal(sized_box(info_panel(app)).dims(Dimensions::new(Dim::Stretch, Dim::Auto)))
            .constrain_horizontal(true)
            .fit_height(1.0)
            .bottom_rule(pal.divider, pal.stroke)
            .height(Dim::FitContent)
            .boxed()
    };
    // Every mode lets its sections take their natural height. The preview
    // fills only the space left below them and moves out of view as they grow.
    let inspector = || {
        inspector_stack(inspector_sections(), glyph_preview(app))
            // Erase the inspector tree before adding the two horizontal dock splits;
            // the section tree is already near rustc's recursive trait limit.
            .boxed()
    };
    #[cfg(not(target_arch = "wasm32"))]
    let inspector = if app.export.open.is_some() {
        portal(
            sized_box(super::panels::export::panel(app))
                .dims(Dimensions::new(Dim::Stretch, Dim::Auto)),
        )
        .constrain_horizontal(true)
        .boxed()
    } else {
        inspector()
    };
    #[cfg(target_arch = "wasm32")]
    let inspector = inspector();
    let columns = workspace_columns(
        floating_panel(
            left.boxed(),
            pal,
            pal.side_panel_face(),
            pal.app_background(),
        ),
        floating_panel(middle.boxed(), pal, pal.panel, pal.app_background()),
        floating_panel(inspector, pal, pal.side_panel_face(), pal.app_background()),
        app.left_collapsed,
        app.right_collapsed,
        pal.shadow_offset,
        pal.app_background(),
    );
    // The native header already centers its controls between the window edge
    // and this panel edge. A second top gutter makes the space below them
    // larger than the space above, especially beside the macOS traffic lights.
    let gutter = design::WORKSPACE_GUTTER;
    // Each panel reserves its own shadow extent inside the clipped columns.
    let inner_gutter = design::WORKSPACE_GUTTER - pal.shadow_offset;
    let top = if menu_shell::in_window() { gutter } else { 0.0 };
    let columns = ground(
        columns,
        pal.app_background(),
        Insets::new(inner_gutter, top, gutter, inner_gutter),
        None,
    );

    let base = flex_col((
        (!menu_shell::in_window()).then(|| titlebar(app)),
        columns.flex(1.0),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .gap(Space::None)
    // The ground is painted in the gutters and title bar, never beneath the panels.
    .background_color(pal.window_root_background());

    xilem::view::zstack((
        base,
        missing_glyphs_overlay(app).map(|overlay| {
            sized_box(overlay)
                .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
                .alignment(UnitPoint::TOP_LEFT)
        }),
    ))
}

fn boxed_app_logic(app: &mut Workspace) -> Box<xilem::AnyWidgetView<Workspace>> {
    app_logic(app).boxed()
}

/// Builds either the document editor or the no-document welcome state.
///
/// `lens` is the pinned Xilem state adapter: the established editor view
/// continues to receive a `Workspace`, while the application root owns the
/// optional document boundary.
pub(crate) fn root_logic(app: &mut AppState) -> impl WidgetView<AppState> + use<> {
    use xilem::core::one_of::OneOf2;

    let content = match app.workspace.is_some() {
        true => OneOf2::A(lens(boxed_app_logic, |app: &mut AppState| {
            app.workspace
                .as_mut()
                .expect("the document branch has a workspace")
        })),
        false => OneOf2::B(welcome(app)),
    };

    // Native menu installation and the in-window fallback belong to the
    // application boundary so they remain present without an open document.
    menus::install(app);
    #[cfg(target_os = "macos")]
    let root = if crate::application::env::LaunchOptions::current().in_window_menu {
        OneOf2::A(menu_shell::menu_shell(
            content,
            app.active_palette().clone(),
            app,
        ))
    } else {
        OneOf2::B(content)
    }
    .boxed();
    #[cfg(not(target_os = "macos"))]
    let root = menu_shell::menu_shell(content, app.active_palette().clone(), app).boxed();
    let root = menus::with_menu_events(shortcuts::shortcut_host(root));
    #[cfg(not(target_arch = "wasm32"))]
    let root = super::background::with_events(root, app);
    root
}

/// The first frame while a document loads, or the welcome state when no load is pending.
fn welcome(app: &mut AppState) -> impl WidgetView<AppState, Widget: Sized> + use<> {
    use xilem::view::MainAxisAlignment;

    let palette = app.active_palette();
    #[cfg(not(target_arch = "wasm32"))]
    let loading = app.opening.is_some();
    #[cfg(target_arch = "wasm32")]
    let loading = false;
    let logo = loading.then(|| {
        let size = Dim::Fixed(Length::px(design::areas::LOADING_LOGO_SIZE));
        xilem::view::image(loading_logo())
            .decorative(true)
            .dims(Dimensions::new(size, size))
    });
    let detail = (!loading).then(|| {
        label(
            app.notice
                .clone()
                .unwrap_or_else(|| "Open a font to begin.".into()),
        )
        .text_size(palette.typography.body_size)
        .color(palette.app_ink)
    });
    sized_box(
        flex_col((
            logo,
            label(if loading { "Loading" } else { "No font open" })
                .text_size(if loading {
                    palette.typography.body_size
                } else {
                    palette.typography.heading_size
                })
                .color(palette.app_ink),
            detail,
        ))
        .main_axis_alignment(MainAxisAlignment::Center)
        .cross_axis_alignment(CrossAxisAlignment::Center)
        .gap(Space::Md),
    )
    .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
    .background_color(palette.app_background())
}

fn loading_logo() -> masonry::peniko::ImageData {
    use masonry::peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};
    use std::sync::{Arc, OnceLock};

    static LOGO: OnceLock<ImageData> = OnceLock::new();
    LOGO.get_or_init(|| {
        let rgba = image::load_from_memory_with_format(
            include_bytes!("../../../assets/icons/runebender-192.png"),
            image::ImageFormat::Png,
        )
        .expect("the bundled Runebender icon is a PNG")
        .into_rgba8();
        let (width, height) = rgba.dimensions();
        ImageData {
            data: Blob::new(Arc::new(rgba.into_raw())),
            format: ImageFormat::Rgba8,
            alpha_type: ImageAlphaType::Alpha,
            width,
            height,
        }
    })
    .clone()
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    use crate::application::state::workspace::Tool;
    use std::sync::Arc;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pending_open_shows_a_logo_and_loading_message() {
        use masonry::widgets::{Image, Label};
        use masonry_testing::TestHarness;
        use xilem::core::View;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Missing.ufo");
        let mut app = AppState::open(Some(&path));
        let make_harness = |app: &mut AppState| {
            let (pod, _) = welcome(app).build(&mut panel_resize_tests_support::context(), app);
            TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (900, 540),
            )
        };
        let failed = make_harness(&mut app);
        let failed_column = failed.root_widget().children()[0];
        let failed_labels = failed_column.children();
        let heading = failed_labels[0].downcast::<Label>().unwrap();
        let detail = failed_labels[1].downcast::<Label>().unwrap();
        assert_eq!(&**heading.inner().text(), "No font open");
        assert!(detail.inner().text().contains("Missing.ufo"));

        assert!(app.begin_open(&path, true));
        let pending = make_harness(&mut app);
        let pending_column = pending.root_widget().children()[0];
        let loading_children = pending_column.children();
        assert_eq!(loading_children.len(), 2);
        assert!(loading_children[0].downcast::<Image>().is_some());
        let label = loading_children[1].downcast::<Label>().unwrap();
        assert_eq!(&**label.inner().text(), "Loading");
    }

    /// A two-glyph UFO on disk, because `Workspace::open` takes a path. Each
    /// test gets its own directory so they can run in parallel.
    pub(super) fn app() -> Workspace {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);

        let mut font = norad::Font::new();
        for name in ["A", "B"] {
            let mut glyph = norad::Glyph::new(name);
            glyph.width = 500.0;
            let mut contour = norad::Contour::default();
            for (x, y) in [(0.0, 0.0), (400.0, 0.0), (400.0, 700.0), (0.0, 700.0)] {
                contour.points.push(norad::ContourPoint::new(
                    x,
                    y,
                    norad::PointType::Line,
                    false,
                    None,
                    None,
                ));
            }
            glyph.contours.push(contour);
            font.default_layer_mut().insert_glyph(glyph);
        }
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("runebender-tabs-{n}.ufo"));
        let _ = std::fs::remove_dir_all(&path);
        font.save(&path).expect("save the test font");
        Workspace::open(&path).expect("open the test font")
    }

    #[test]
    fn opening_a_glyph_twice_reuses_its_tab() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        let b = app.font.index_of("B").expect("B");
        app.open_glyph(a);
        app.new_tab();
        app.open_glyph(b);
        let tabs = app.tabs.len();
        app.open_glyph(a);
        assert_eq!(app.tabs.len(), tabs, "no tab was added");
        assert_eq!(app.session.glyph_name, "A");
    }

    #[test]
    fn space_pan_restores_the_persistent_tool() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        app.open_glyph(a);
        app.select_tool(Tool::Pen);

        app.begin_space_pan();
        assert_eq!(app.tool, Tool::Hand);
        assert_eq!(app.tool_before_space_pan, Some(Tool::Pen));
        app.begin_space_pan();
        assert_eq!(
            app.tool_before_space_pan,
            Some(Tool::Pen),
            "repeat is harmless"
        );
        app.end_space_pan();
        assert_eq!(app.tool, Tool::Pen);
        assert_eq!(app.tool_before_space_pan, None);

        app.begin_space_pan();
        app.new_tab();
        assert_eq!(
            app.tool,
            Tool::Pen,
            "a tab switch restores the persistent tool"
        );
        assert_eq!(app.tabs[0].tool, Tool::Pen);
        assert_eq!(app.tabs[1].tool, Tool::Pen);

        app.select_tool(Tool::Hand);
        app.begin_space_pan();
        assert_eq!(app.tool_before_space_pan, Some(Tool::Hand));
        app.end_space_pan();
        assert_eq!(
            app.tool,
            Tool::Hand,
            "a selected Hand tool remains selected"
        );
    }

    #[test]
    fn a_tab_keeps_its_own_selection() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        app.open_glyph(a);
        let mut session = (*app.session).clone();
        session.select_all();
        app.session = Arc::new(session);
        let selected = app.session.selection.len();
        assert!(selected > 0, "the test glyph has points");

        app.new_tab();
        assert_eq!(app.session.selection.len(), 0, "the new tab starts clean");

        app.activate_tab(0);
        assert_eq!(
            app.session.selection.len(),
            selected,
            "the first tab kept it"
        );
    }

    #[test]
    fn tabs_keep_independent_text_and_preview_contexts() {
        use runebender::text::buffer::TextDirection;

        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        app.open_glyph(a);
        app.set_editor_text("first editor".into());
        app.preview.preview_text = "first preview".into();
        app.text_dir = Some(TextDirection::RightToLeft);
        app.text_feature_overrides.insert("rlig".into(), false);
        app.text_script = Some("arab".into());
        app.text_language = Some("ur".into());

        app.new_tab();
        assert_ne!(app.tabs[0].text_context_id, app.tabs[1].text_context_id);
        app.set_editor_text("second editor".into());
        app.preview.preview_text = "second preview".into();
        app.text_dir = Some(TextDirection::LeftToRight);
        app.text_feature_overrides.clear();
        app.text_script = None;
        app.text_language = None;

        app.activate_tab(0);
        assert_eq!(app.initial_text, "first editor");
        assert!(app.has_text_session);
        assert_eq!(app.preview.preview_text, "first preview");
        assert_eq!(app.text_dir, Some(TextDirection::RightToLeft));
        assert_eq!(app.text_feature_overrides.get("rlig"), Some(&false));
        assert_eq!(app.text_script.as_deref(), Some("arab"));
        assert_eq!(app.text_language.as_deref(), Some("ur"));

        app.activate_tab(1);
        assert_eq!(app.initial_text, "second editor");
        assert!(app.has_text_session);
        assert_eq!(app.preview.preview_text, "second preview");
        assert_eq!(app.text_dir, Some(TextDirection::LeftToRight));
        assert!(app.text_feature_overrides.is_empty());
        assert_eq!(app.text_script, None);
        assert_eq!(app.text_language, None);
    }

    #[test]
    fn activating_a_text_sort_keeps_the_word_in_its_current_tab() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        let b = app.font.index_of("B").expect("B");

        app.open_glyph(a);
        app.tool = Tool::Text;
        app.set_editor_text("AB".into());
        app.park();

        // Give B another existing tab. The ordinary open-glyph path would
        // follow this tab and replace the word with its parked context.
        app.new_tab();
        app.open_glyph(b);
        app.set_editor_text("B".into());
        app.park();

        app.activate_tab(0);
        let text_tab = app.active_tab;
        let context = app.text_context_id();
        app.edit_text_sort_glyph(b, Tool::Text);

        assert_eq!(
            app.active_tab, text_tab,
            "sort activation does not switch tabs"
        );
        assert_eq!(
            app.text_context_id(),
            context,
            "the buffer identity is stable"
        );
        assert_eq!(
            app.initial_text, "AB",
            "the surrounding word remains parked"
        );
        assert_eq!(app.tabs[text_tab].text_context.editor_text, "AB");
        assert_eq!(app.session.glyph_name, "B");
        assert!(matches!(app.mode, Mode::Editor(index) if index == b));
        assert_eq!(app.tool, Tool::Text);

        app.select_tool(Tool::Select);
        assert_eq!(app.initial_text, "AB");
        assert!(app.has_text_session, "Select keeps the composition open");
        assert_eq!(app.tabs[text_tab].text_context.editor_text, "AB");
        app.select_tool(Tool::Text);
        assert_eq!(
            app.initial_text, "AB",
            "returning to Text restores the word"
        );

        app.edit_text_sort_glyph(a, Tool::Select);
        assert_eq!(app.tool, Tool::Select);
        assert_eq!(app.initial_text, "AB");
        assert_eq!(app.tabs[text_tab].text_context.editor_text, "AB");
        assert_eq!(app.session.glyph_name, "A");
    }

    /// Renaming used to rebuild the model from the active master, which
    /// dropped the other masters, the axes and their locations. In a
    /// designspace that meant losing interpolation and saving one UFO.
    #[test]
    fn renaming_keeps_the_other_masters() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        app.open_glyph(a);
        let masters = app.font.master_names().len();
        app.inspector.name_buf = "Alpha".into();
        app.commit_rename();
        assert_eq!(app.font.master_names().len(), masters);
        assert!(app.font.index_of("Alpha").is_some());
        assert!(app.font.index_of("A").is_none());
    }

    /// A tab addresses its glyph by name, so a rename has to reach it.
    #[test]
    fn renaming_follows_the_open_tab() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        app.open_glyph(a);
        app.inspector.name_buf = "Alpha".into();
        app.commit_rename();
        assert_eq!(app.session.glyph_name, "Alpha");
        assert!(
            app.tabs.iter().all(|tab| tab.session.glyph_name != "A"),
            "no tab still points at the old name"
        );
        // And the tab still resolves: activating it finds the glyph.
        app.activate_tab(0);
        assert_eq!(app.session.glyph_name, "Alpha");
    }

    #[test]
    fn closing_the_last_tab_leaves_the_editor() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        app.open_glyph(a);
        app.close_tab(0);
        assert!(matches!(app.mode, Mode::Overview));
    }

    #[test]
    fn closing_a_tab_before_the_active_one_keeps_the_right_glyph() {
        let mut app = app();
        let a = app.font.index_of("A").expect("A");
        let b = app.font.index_of("B").expect("B");
        app.open_glyph(a);
        app.new_tab();
        app.open_glyph(b);
        assert_eq!(app.tabs.len(), 2);
        app.activate_tab(1);
        let active = app.session.glyph_name.clone();
        app.close_tab(0);
        assert_eq!(app.session.glyph_name, active);
    }
}

#[cfg(test)]
mod panel_resize_tests {
    use super::{floating_panel, inspector_stack, proof_split, workspace_columns};
    use masonry::core::keyboard::{Key, NamedKey};
    use masonry::core::{TextEvent, WindowEvent};
    use masonry::dpi::PhysicalSize;
    use masonry::kurbo::Point;
    use masonry_testing::TestHarness;
    use std::sync::Arc;
    use xilem::ViewCtx;
    use xilem::core::{ProxyError, RawProxy, SendMessage, ViewId};

    #[derive(Debug)]
    struct NoProxy;
    impl RawProxy for NoProxy {
        fn send_message(&self, _: Arc<[ViewId]>, _: SendMessage) -> Result<(), ProxyError> {
            Ok(())
        }
        fn dyn_debug(&self) -> &dyn std::fmt::Debug {
            self
        }
    }
    fn context() -> ViewCtx {
        ViewCtx::new(
            Arc::new(NoProxy),
            Arc::new(
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap(),
            ),
        )
    }

    #[test]
    fn editor_repaints_every_theme_without_reopening_the_glyph() {
        use xilem::core::View;
        use xilem::view::sized_box;

        let mut app = super::tab_tests::app();
        app.open_glyph(app.font.index_of("A").expect("A"));
        app.set_theme("gray");
        let session = app.session.clone();
        let revision = app.font.project.document_revision();
        let mut ctx = context();
        let mut view = sized_box(super::editor_pane(&app));
        let (pod, mut state) = view.build(&mut ctx, &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (786, 510),
        );
        let initial = harness.render();

        let themes = runebender::ui::theme::BUILTIN_THEME_IDS;
        for theme in themes
            .iter()
            .copied()
            .chain(std::iter::once("gray"))
            .chain(themes.iter().rev().copied())
            .chain(std::iter::once("gray"))
        {
            app.set_theme(theme);
            let next = sized_box(super::editor_pane(&app));
            harness.edit_root_widget(|root| {
                next.rebuild(&view, &mut state, &mut ctx, root, &mut app);
            });
            view = next;
            let actual = harness.render();

            // Compare the retained canvas, including its metrics card and outline,
            // against a newly opened canvas in the requested theme.
            let fresh = sized_box(super::editor_pane(&app));
            let mut fresh_ctx = context();
            let (fresh_pod, _) = fresh.build(&mut fresh_ctx, &mut app);
            let mut fresh_harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                fresh_pod.new_widget,
                (786, 510),
            );
            assert!(
                actual == fresh_harness.render(),
                "stale editor colors in {theme}"
            );
            if theme == "gray" {
                assert!(
                    actual == initial,
                    "Gray must return to its original appearance"
                );
            }
            assert!(Arc::ptr_eq(&session, &app.session));
            assert_eq!(app.font.project.document_revision(), revision);
        }
    }

    #[test]
    fn center_footer_icons_and_slider_share_edge_clearance_in_both_modes() {
        use crate::application::design::controls::icon_button::IconWidget;
        use crate::application::design::{FOOTER_HEIGHT, FOOTER_INSET, STATUS_ICON_SIZE};
        use crate::application::widgets::gesture_slider::GestureSliderWidget;
        use masonry::core::{Widget, WidgetRef};
        use masonry::kurbo::Rect;
        use xilem::core::View;
        use xilem::style::Style;
        fn controls(
            widget: WidgetRef<'_, dyn Widget>,
            icons: &mut Vec<Rect>,
            sliders: &mut Vec<Rect>,
        ) {
            let rect = widget
                .ctx()
                .window_transform()
                .transform_rect_bbox(widget.ctx().border_box());
            if widget.downcast::<IconWidget>().is_some() {
                icons.push(rect);
            }
            if widget.downcast::<GestureSliderWidget>().is_some() {
                sliders.push(rect);
            }
            for child in widget.children() {
                controls(child, icons, sliders);
            }
        }
        for mode in [super::Mode::Overview, super::Mode::Editor(0)] {
            let mut app = super::tab_tests::app();
            app.mode = mode;
            app.note = "A long status message that should yield its width to the controls".into();
            let view =
                xilem::view::flex_col((super::status(&app), xilem::view::FlexSpacer::Flex(1.0)))
                    .gap(super::Space::None);
            let mut ctx = context();
            let (pod, _) = view.build(&mut ctx, &mut app);
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (320, 100),
            );
            for width in [320, 997] {
                harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(width, 100)));
                let footer = harness.root_widget().children()[0];
                assert_eq!(footer.ctx().border_box().height(), FOOTER_HEIGHT);
                let mut icons = Vec::new();
                let mut sliders = Vec::new();
                controls(footer, &mut icons, &mut sliders);
                assert!(!icons.is_empty());
                assert_eq!(icons[0].x0, FOOTER_INSET);
                // The dock toggles bracket the footer: one at each inset edge.
                let last = icons[icons.len() - 1];
                assert_eq!(f64::from(width) - last.x1, FOOTER_INSET);
                for icon in icons {
                    assert_eq!(icon.height(), STATUS_ICON_SIZE);
                    assert_eq!(icon.y0, (FOOTER_HEIGHT - STATUS_ICON_SIZE) / 2.0);
                    assert_eq!(
                        FOOTER_HEIGHT - icon.y1,
                        (FOOTER_HEIGHT - STATUS_ICON_SIZE) / 2.0
                    );
                }
                assert_eq!(sliders.len(), 1);
                assert!(sliders[0].x1 < last.x0);
                assert_eq!((sliders[0].y0 + sliders[0].y1) / 2.0, FOOTER_HEIGHT / 2.0);
            }
        }
    }

    #[test]
    fn palette_circles_keep_their_size_and_left_alignment_when_the_dock_grows() {
        use xilem::core::View;
        use xilem::style::Style;
        let mut app = super::tab_tests::app();
        let view =
            xilem::view::flex_col((super::marks_bar(&app), xilem::view::FlexSpacer::Flex(1.0)))
                .gap(super::Space::None);
        let mut ctx = context();
        let (pod, _) = view.build(&mut ctx, &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (246, 100),
        );
        for width in [246, 384, 800, 246] {
            harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(width, 100)));
            let root = harness.root_widget();
            let strip = root.children()[0].children()[0].children()[1];
            let row = strip.children()[0];
            let buttons = row.children();
            let gap = super::design::MARK_SWATCH_GAP;
            let pad = super::design::MARK_SWATCH_PAD;
            let diameter = crate::application::widgets::swatch_strip::swatch_diameter(
                super::design::DOCK_WIDTH,
                8,
            );
            let row_w = 8.0 * diameter + 7.0 * gap;
            let start_x = ((super::design::DOCK_WIDTH - row_w) * 0.5).max(0.0).round();
            assert_eq!(strip.ctx().border_box().height(), diameter + 2.0 * pad);
            assert_eq!(buttons.len(), 8);
            for (i, button) in buttons.iter().enumerate() {
                let rect = button.ctx().border_box();
                assert_eq!(
                    rect.width(),
                    diameter,
                    "width {width}: {rect:?}, expected exact {diameter}"
                );
                assert_eq!(rect.height(), diameter);
                let origin = button.ctx().window_transform() * rect.origin();
                assert!((origin.x - (start_x + i as f64 * (diameter + gap))).abs() <= 0.5);
                assert!((origin.y - (1.0 + pad)).abs() <= 0.5);
            }
        }
    }

    #[test]
    fn panel_groups_keep_equal_side_and_bottom_insets_at_the_divider() {
        use crate::application::design::recipes;
        use crate::application::design::theme::Palette;
        use masonry::layout::{Dim, Length};
        use masonry::properties::Dimensions;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{label, sized_box};

        let mut palette = Palette::load("gray");
        palette.divider = xilem::Color::from_rgb8(255, 0, 0);
        let group = || {
            recipes::panel_group(
                &palette,
                sized_box(label(""))
                    .dims(Dimensions::new(Dim::Stretch, Dim::Fixed(Length::px(20.0))))
                    .background_color(palette.field()),
            )
        };
        let view =
            sized_box(recipes::panel_stack((group(), group()))).background_color(palette.panel);
        let mut ctx = context();
        let (pod, _) = view.build(&mut ctx, &mut ());
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (100, 74),
        );
        let image = harness.render();
        let ground = image.get_pixel(0, 0);
        let face = image.get_pixel(8, 8);
        assert_ne!(face, ground);
        for section_y in [0, 37] {
            assert_eq!(image.get_pixel(8, section_y + 8), face);
            assert_eq!(image.get_pixel(91, section_y + 27), face);
            for inset in 0..8 {
                assert_eq!(image.get_pixel(inset, section_y + 18), ground, "left inset");
                assert_eq!(
                    image.get_pixel(99 - inset, section_y + 18),
                    ground,
                    "right inset"
                );
                assert_eq!(image.get_pixel(50, section_y + inset), ground, "top inset");
                assert_eq!(
                    image.get_pixel(50, section_y + 28 + inset),
                    ground,
                    "bottom inset"
                );
            }
            assert_eq!(
                image.get_pixel(50, section_y + 36).0,
                [255, 0, 0, 255],
                "the divider follows the bottom inset"
            );
        }
    }

    #[test]
    fn inline_fields_and_dropdowns_align_at_both_dock_widths() {
        use crate::application::design::recipes::{Group, Row, body_of, rows::TextField};
        use masonry::core::{Widget, WidgetRef};
        use xilem::core::View;

        fn has_caption(widget: WidgetRef<'_, dyn Widget>, caption: &str) -> bool {
            widget
                .downcast::<masonry::widgets::Label>()
                .is_some_and(|label| label.text().as_ref() == caption)
                || widget
                    .children()
                    .into_iter()
                    .any(|child| has_caption(child, caption))
        }
        fn control_left(widget: WidgetRef<'_, dyn Widget>, caption: &str) -> Option<f64> {
            let children = widget.children();
            if let [label, control] = children.as_slice()
                && has_caption(*label, caption)
                && widget.downcast::<masonry::widgets::Flex>().is_some()
            {
                let label_x = label
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(label.ctx().border_box())
                    .x0;
                let bounds = control
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(control.ctx().border_box());
                if bounds.x0 > label_x {
                    return Some(bounds.x0);
                }
            }
            children
                .into_iter()
                .find_map(|child| control_left(child, caption))
        }

        let mut app = super::tab_tests::app();
        let rows = vec![
            Row::InlineField(TextField::new("Abscissa", "", "12".into(), |_, _| {})),
            Row::Dropdown {
                key: "layout-test-format",
                caption: "File format".into(),
                choices: vec!["TTF".into()],
                chosen: Some(0),
                on_pick: Arc::new(|_, _| {}),
            },
        ];
        let view = xilem::view::sized_box(body_of(&app, vec![Group::new("", rows)]));
        let (pod, _) = view.build(&mut context(), &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (246, 140),
        );
        for width in [246, 384] {
            harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(width, 140)));
            let root = harness.root_widget().as_dyn();
            let field = control_left(root, "Abscissa").expect("inline field");
            let dropdown = control_left(root, "File format").expect("dropdown");
            assert!(
                (field - dropdown).abs() <= 0.5,
                "width {width}: {field} vs {dropdown}"
            );
        }
    }

    #[test]
    fn large_theme_keeps_export_labels_and_values_inside_the_minimum_dock() {
        use crate::application::design::stock;
        use crate::application::widgets::text_label;
        use masonry::widgets::Label;
        use xilem::core::View;

        let source = include_str!("../../../assets/themes/default/dark.theme.toml");
        let custom = runebender::ui::theme::parse_theme(&format!(
            "{source}\n[layout]\ndensity = 1.5\npanelInset = 12\nlabelWidth = 80\ncontrolHeight = 36\n[typography]\nbodySize = 15\ntitleSize = 16\n"
        ))
        .unwrap();
        let mut app = super::panel_resize_tests_support::workspace_for_layout();
        let palette = Arc::make_mut(&mut app.palette);
        palette.layout = custom.layout;
        palette.typography = custom.typography;
        let props = stock::widget_properties(palette);
        let view = xilem::view::sized_box(crate::application::views::panels::export::panel(&app));
        let (pod, _) = view.build(&mut context(), &mut app);
        let mut harness = TestHarness::create_with_size(props, pod.new_widget, (246, 640));
        let mut found = std::collections::BTreeMap::new();
        harness.inspect_widgets(|widget| {
            if let Some(label) = widget.downcast::<Label>() {
                let text = label.text().to_string();
                let rect = widget
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(widget.ctx().border_box());
                found.insert(text, rect);
            }
        });
        for (caption, value) in [("Format", "TrueType (.ttf)"), ("Instance", "Variable Font")] {
            let caption_box = found[caption];
            let value_box = found[value];
            let size = app.palette.typography.body_size;
            assert!(caption_box.x0 + text_label::width(caption, size) <= value_box.x0);
            assert!(
                value_box.width() + 0.5 >= text_label::width(value, size),
                "{value}: {value_box:?}"
            );
            assert!(value_box.x1 <= 246.0 - app.palette.layout.panel_inset);
        }
    }

    #[test]
    fn mounted_inspector_groups_share_the_full_dock_and_one_inset() {
        use crate::application::views::panels::{export, info};
        use masonry::core::{Widget, WidgetRef};
        use xilem::WidgetView;
        use xilem::core::View;

        fn inspect(widget: WidgetRef<'_, dyn Widget>, width: f64, inset: f64, count: &mut usize) {
            let children = widget.children();
            if let [padding, divider] = children.as_slice()
                && padding.short_type_name() == "SizedBox"
                && divider.short_type_name() == "SizedBox"
                && divider.ctx().border_box().height() == 1.0
                && let [body] = padding.children().as_slice()
            {
                let bounds = body
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(body.ctx().border_box());
                assert!((bounds.x0 - inset).abs() <= 0.5, "left inset: {bounds:?}");
                assert!(
                    (width - bounds.x1 - inset).abs() <= 0.5,
                    "right inset: {bounds:?}"
                );
                *count += 1;
            }
            for child in children {
                inspect(child, width, inset, count);
            }
        }

        let mut app = super::tab_tests::app();
        for pane in ["overview", "editor", "export"] {
            if pane == "editor" {
                app.open_glyph(app.font.index_of("A").expect("A"));
            }
            let view = if pane == "export" {
                export::panel(&app).boxed()
            } else {
                info::info_panel(&app).boxed()
            };
            let mut ctx = context();
            let (pod, _) = view.build(&mut ctx, &mut app);
            let harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (246, 2400),
            );
            let mut count = 0;
            inspect(harness.root_widget().as_dyn(), 246.0, 8.0, &mut count);
            assert!(count > 0, "{pane} must exercise mounted groups");
        }
    }

    #[test]
    fn panel_field_columns_fit_the_minimum_dock_and_grow_evenly() {
        use crate::application::design;
        use crate::application::design::recipes::{self, Group, Row, rows::TextField};
        use masonry::core::{Widget, WidgetRef};
        use xilem::core::View;
        use xilem::view::sized_box;

        fn field_row<'a>(
            widget: WidgetRef<'a, dyn Widget>,
            count: usize,
        ) -> Option<WidgetRef<'a, dyn Widget>> {
            let children = widget.children();
            if widget.short_type_name() == "Flex"
                && children.len() == count
                && children.iter().all(|child| {
                    child.short_type_name() == "Flex"
                        && child
                            .children()
                            .iter()
                            .any(|leaf| leaf.short_type_name() == "Label")
                })
            {
                Some(widget)
            } else {
                children
                    .into_iter()
                    .find_map(|child| field_row(child, count))
            }
        }

        for count in [2, 3] {
            let mut app = super::tab_tests::app();
            let field = || {
                TextField::new(
                    "Width",
                    "Width",
                    "A value longer than the available column".into(),
                    |_, _| {},
                )
            };
            let body = recipes::body_of(
                &app,
                vec![Group::new(
                    "",
                    vec![Row::FieldRow {
                        caption: "",
                        fields: [field(), field()],
                        third: (count == 3).then(field),
                    }],
                )],
            );
            let view = sized_box(recipes::panel_group(&app.palette, body));
            let mut ctx = context();
            let (pod, _) = view.build(&mut ctx, &mut app);
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (246, 100),
            );
            for width in [246, 384] {
                harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(width, 100)));
                let row = field_row(
                    harness.root_widget().as_dyn(),
                    usize::try_from(count).unwrap(),
                )
                .expect("panel field row");
                let content_width = f64::from(width) - 2.0 * app.palette.layout.panel_inset;
                let expected = (content_width
                    - f64::from(count - 1) * design::Region::Form.gap().get())
                    / f64::from(count);
                assert_eq!(row.ctx().border_box().width(), content_width);
                assert_eq!(row.children().len(), usize::try_from(count).unwrap());
                let mut used_width = f64::from(count - 1) * design::Region::Form.gap().get();
                for column in row.children() {
                    let actual = column.ctx().border_box().width();
                    assert!(
                        (actual - expected).abs() <= 1.0,
                        "column width {actual} should equal {expected} within pixel rounding"
                    );
                    used_width += actual;
                }
                assert!((used_width - content_width).abs() < 0.01);
            }
        }
    }

    #[test]
    fn view_menu_opens_and_focuses_the_command_palette() {
        use crate::application::state::workspace::AppState;
        use crate::application::widgets::{menu_shell, shortcuts::shortcut_host};
        use masonry::core::{
            TextEvent,
            keyboard::{Key, NamedKey},
        };
        use xilem::core::View;

        let mut app = AppState::open(None);
        let shell =
            menu_shell::menu_shell(xilem::view::label(""), app.active_palette().clone(), &app);
        let (pod, _) = shortcut_host(shell).build(&mut context(), &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (1200, 800),
        );
        let mut menu = None;
        harness.inspect_widgets(|w| {
            if w.downcast::<menu_shell::MenuShell>().is_some() {
                menu = Some(w.id());
            }
        });
        let menu = menu.unwrap();
        harness.focus_on(Some(menu));
        for key in [NamedKey::F10, NamedKey::ArrowLeft, NamedKey::Enter] {
            harness.process_text_event(TextEvent::key_down(Key::Named(key)));
        }
        let search = harness.focused_widget_id().expect("search has focus");
        assert_ne!(search, menu);
        harness.keyboard_type_chars("? Width");
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Escape)));
        assert_eq!(harness.focused_widget_id(), Some(menu));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn fullscreen_header_removes_and_restores_window_controls_inset() {
        use crate::application::views::chrome::titlebar;
        use xilem::core::View;

        let mut app = super::tab_tests::app();
        let mut ctx = context();
        let normal = xilem::view::sized_box(titlebar(&app));
        let (pod, mut state) = normal.build(&mut ctx, &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (1336, 30),
        );
        let controls_count = |harness: &TestHarness<masonry::widgets::SizedBox>| {
            harness.root_widget().children()[0].children()[0].children()[0]
                .children()
                .len()
        };
        let normal_count = controls_count(&harness);

        app.fullscreen = true;
        let fullscreen = xilem::view::sized_box(titlebar(&app));
        harness.edit_root_widget(|root| {
            fullscreen.rebuild(&normal, &mut state, &mut ctx, root, &mut app);
        });
        assert_eq!(
            controls_count(&harness),
            normal_count - 1,
            "full screen must remove the window-controls spacer"
        );

        app.fullscreen = false;
        let restored = xilem::view::sized_box(titlebar(&app));
        harness.edit_root_widget(|root| {
            restored.rebuild(&fullscreen, &mut state, &mut ctx, root, &mut app);
        });
        assert_eq!(controls_count(&harness), normal_count);
    }

    #[test]
    fn floating_panel_rounds_children_without_blocking_clicks() {
        use crate::application::design::theme::Palette;
        use masonry::layout::{Dim, Length};
        use masonry::properties::Dimensions;
        use masonry::widgets::ButtonPress;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{button, label, sized_box};

        for radius in [0.0, 8.0] {
            let mut palette = Palette::load("gray");
            palette.panel_radius = radius;
            let content = button(label(""), |_: &mut ()| {})
                .background_color(palette.panel)
                .border_width(Length::ZERO)
                .dims(Dimensions::new(Dim::Stretch, Dim::Stretch));
            let view = sized_box(floating_panel(
                content,
                &palette,
                palette.panel,
                xilem::Color::TRANSPARENT,
            ))
            .padding(Length::px(8.0))
            .background_color(palette.app);
            let mut ctx = context();
            let (pod, _) = view.build(&mut ctx, &mut ());
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (96, 96),
            );
            let image = harness.render();
            let ground = image.get_pixel(0, 0);
            let face = image.get_pixel(20, 20);
            assert_ne!(ground, face);
            assert_eq!(
                image.get_pixel(11, 9),
                if radius == 0.0 { face } else { ground },
                "the panel must retain square and rounded theme geometry"
            );
            harness.mouse_move(Point::new(48.0, 48.0));
            harness.mouse_button_press(None);
            harness.mouse_button_release(None);
            assert!(
                harness.pop_action::<ButtonPress>().is_some(),
                "the frame must pass pointer input through to its content"
            );
        }
    }

    #[test]
    fn rounded_panel_face_stays_inside_its_outline() {
        use crate::application::design::theme::Palette;
        use masonry::layout::{Dim, Length};
        use masonry::properties::Dimensions;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{label, sized_box};

        let mut palette = Palette::load("gray");
        palette.panel_radius = 8.0;
        let view = sized_box(floating_panel(
            sized_box(label("")).dims(Dimensions::new(Dim::Stretch, Dim::Stretch)),
            &palette,
            palette.panel,
            xilem::Color::TRANSPARENT,
        ))
        .padding(Length::px(8.0))
        .background_color(palette.app);
        let mut ctx = context();
        let (pod, _) = view.build(&mut ctx, &mut ());
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (96, 96),
        );
        let image = harness.render();
        let brightest = |x: u32, y: u32| image.get_pixel(x, y).0[..3].iter().copied().max();
        let ground = brightest(0, 0).expect("pixel has color channels");
        assert!(
            brightest(48, 8).expect("pixel has color channels") < ground,
            "the top edge must show the outline"
        );

        // The panel box spans x 10..88 and y 8..86, and the shadow falls down and left.
        // Scanning each top-right corner row inward, nothing may be brighter than the
        // ground until the outline first darkens a pixel; a brighter pixel is face leaking out.
        for y in 8..16 {
            for x in (78..96).rev() {
                let value = brightest(x, y).expect("pixel has color channels");
                if value + 3 < ground {
                    break;
                }
                assert!(
                    value <= ground + 2,
                    "the panel face showed outside its outline at ({x}, {y}): {value}"
                );
            }
        }
    }

    #[test]
    fn panel_shadows_toggle_without_moving_content_and_survive_resizing() {
        use crate::application::design::theme::Palette;
        use image::Rgba;
        use masonry::layout::Length;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{label, sized_box};

        let mut palette = Palette::load("gray");
        let shadow = palette.panel_shadow;
        palette.panel_shadow = None;
        let logic = |pal: &Palette| {
            sized_box(floating_panel(
                label(""),
                pal,
                pal.panel,
                xilem::Color::TRANSPARENT,
            ))
            .padding(Length::px(8.0))
            .background_color(pal.app)
        };
        let mut ctx = context();
        let off = logic(&palette);
        let (pod, mut state) = off.build(&mut ctx, &mut ());
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (96, 96),
        );
        let baseline = harness.render();
        let ground = *baseline.get_pixel(0, 0);
        assert_eq!(*baseline.get_pixel(48, 87), ground);

        palette.panel_shadow = shadow;
        let on = logic(&palette);
        harness.edit_root_widget(|root| on.rebuild(&off, &mut state, &mut ctx, root, &mut ()));
        let rendered = harness.render();
        let color = runebender::ui::theme::load_theme("gray")
            .expect("Gray")
            .surface("panelShadow");
        let midpoint = Rgba([
            color.r.midpoint(ground[0]),
            color.g.midpoint(ground[1]),
            color.b.midpoint(ground[2]),
            255,
        ]);
        let expected = *rendered.get_pixel(48, 86);
        for channel in 0..4 {
            assert!(
                expected[channel].abs_diff(midpoint[channel]) <= 1,
                "the shadow must blend halfway into the ground"
            );
        }
        for y in 86..88 {
            assert_eq!(
                *rendered.get_pixel(48, y),
                expected,
                "the full shadow must be visible"
            );
        }
        assert_eq!(*rendered.get_pixel(48, 88), ground);
        for x in 8..10 {
            assert_eq!(
                *rendered.get_pixel(x, 48),
                expected,
                "the left shadow must be visible"
            );
        }
        assert_eq!(*rendered.get_pixel(7, 48), ground);
        assert_eq!(rendered.get_pixel(10, 48), baseline.get_pixel(10, 48));
        assert_eq!(
            rendered.get_pixel(48, 85),
            baseline.get_pixel(48, 85),
            "the panel edge must stay put"
        );
        assert_eq!(rendered.get_pixel(48, 48), baseline.get_pixel(48, 48));

        // The harness keeps its initial raster dimensions, so resize within that image.
        harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(80, 80)));
        let resized = harness.render();
        assert_eq!(*resized.get_pixel(40, 71), expected);
        assert_eq!(*resized.get_pixel(40, 72), ground);

        palette.panel_shadow = None;
        let off_again = logic(&palette);
        harness
            .edit_root_widget(|root| off_again.rebuild(&on, &mut state, &mut ctx, root, &mut ()));
        assert_eq!(*harness.render().get_pixel(40, 71), ground);
    }

    #[test]
    fn rounded_panel_corners_reveal_the_actual_background() {
        use masonry::imaging::Painter;
        use masonry::kurbo::Rect;
        use masonry::layout::Length;
        use xilem::Color;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{canvas, label, sized_box};

        let mut palette = crate::application::design::theme::Palette::load("gray");
        palette.panel_shadow = None;
        palette.panel_radius = 16.0;
        let logic = |pal: &crate::application::design::theme::Palette| {
            xilem::view::zstack((
                canvas(|_: &mut (), _, scene, size| {
                    let mut painter = Painter::new(scene);
                    painter
                        .fill(size.to_rect(), Color::from_rgb8(220, 0, 180))
                        .draw();
                    painter
                        .fill(
                            Rect::new(size.width / 2.0, 0.0, size.width, size.height),
                            Color::from_rgb8(0, 180, 220),
                        )
                        .draw();
                }),
                sized_box(floating_panel(
                    label(""),
                    pal,
                    pal.panel,
                    Color::TRANSPARENT,
                ))
                .padding(Length::px(8.0)),
            ))
        };
        let mut ctx = context();
        let rounded = logic(&palette);
        let (pod, mut state) = rounded.build(&mut ctx, &mut ());
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (96, 96),
        );
        let image = harness.render();
        for (corner_x, background_x) in [(10, 0), (87, 95)] {
            for y in [8, 85] {
                assert_eq!(
                    image.get_pixel(corner_x, y),
                    image.get_pixel(background_x, y),
                    "rounded corners must reveal either backdrop color without a flat mask"
                );
            }
        }
        assert_ne!(image.get_pixel(48, 48), image.get_pixel(95, 48));

        palette.panel_radius = 0.0;
        let square = logic(&palette);
        harness.edit_root_widget(|root| {
            square.rebuild(&rounded, &mut state, &mut ctx, root, &mut ());
        });
        let image = harness.render();
        assert_ne!(
            image.get_pixel(11, 9),
            image.get_pixel(0, 9),
            "changing the theme radius must update the panel clip"
        );
    }

    #[test]
    fn both_docks_drag_and_retain_widths_after_rebuild_and_window_resize() {
        use xilem::core::View;
        use xilem::view::label;
        let logic = || {
            workspace_columns(
                label("Left"),
                label("Canvas"),
                label("Right"),
                false,
                false,
                super::design::PANEL_SHADOW_OFFSET,
                xilem::Color::TRANSPARENT,
            )
        };
        let mut ctx = context();
        let view = logic();
        let (pod, mut state) = view.build(&mut ctx, &mut ());
        let mut h = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (1280, 650),
        );
        fn widths<W: masonry::core::Widget>(h: &TestHarness<W>) -> (f64, f64, f64) {
            let root = h.root_widget();
            let clip_children = root.children();
            let children = clip_children[0].children();
            let nested = children[0].children();
            (
                nested[0].children()[0].ctx().border_box().width(),
                nested[1].children()[0].ctx().border_box().width(),
                children[1].ctx().border_box().width(),
            )
        }
        assert_eq!(widths(&h), (248.0, 772.0, 248.0));
        // Six pixels beside the visible line, outside the old hit target.
        h.mouse_move(Point::new(247.5, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(327.5, 100.0));
        h.mouse_button_release(None);
        assert_eq!(widths(&h), (328.0, 692.0, 248.0));
        h.mouse_move(Point::new(1033.5, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(953.5, 100.0));
        h.mouse_button_release(None);
        assert_eq!(widths(&h), (328.0, 612.0, 328.0));
        let again = logic();
        h.edit_root_widget(|root| again.rebuild(&view, &mut state, &mut ctx, root, &mut ()));
        assert_eq!(widths(&h), (328.0, 612.0, 328.0));
        h.process_window_event(WindowEvent::Resize(PhysicalSize::new(1100, 650)));
        assert_eq!(widths(&h), (328.0, 432.0, 328.0));
        h.mouse_move(Point::new(334.5, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(20.0, 100.0));
        h.mouse_button_release(None);
        assert_eq!(
            widths(&h).0,
            crate::application::design::DOCK_WIDTH + super::design::PANEL_SHADOW_OFFSET
        );
        let right_divider = 1100.0 - widths(&h).2;
        h.mouse_move(Point::new(right_divider, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(1090.0, 100.0));
        h.mouse_button_release(None);
        assert_eq!(
            widths(&h).2,
            crate::application::design::DOCK_WIDTH + super::design::PANEL_SHADOW_OFFSET
        );
    }

    #[test]
    fn a_translucent_ground_is_painted_exactly_once_in_every_gutter() {
        use masonry_testing::TestHarnessParams;
        use xilem::core::View;
        use xilem::view::label;
        let mut palette = crate::application::design::theme::Palette::load("gray");
        // Over the native backdrop, Gray draws no panel shadow; it would darken the gutter.
        palette.panel_shadow = None;
        let ground = xilem::Color::from_rgba8(255, 0, 0, 128);
        let panel = || floating_panel(label(""), &palette, palette.panel, ground);
        let view = workspace_columns(
            panel(),
            panel(),
            panel(),
            false,
            false,
            super::design::PANEL_SHADOW_OFFSET,
            ground,
        );
        let mut ctx = context();
        let (pod, _) = view.build(&mut ctx, &mut ());
        // An odd width splits the center into a fractional width, as dragging does.
        let mut h = TestHarness::create_with(
            crate::application::views::default_property_set(),
            pod.new_widget,
            TestHarnessParams::default()
                .with_size((1281, 400))
                .with_background(xilem::Color::TRANSPARENT),
        );
        let image = h.render();
        // Rows away from the rounded corners cross every vertical gutter; columns through
        // each panel cross the horizontal edges. Outline antialiasing only occurs at corners.
        let rows = [100, 200, 300]
            .into_iter()
            .flat_map(|y| (0..image.width()).map(move |x| (x, y)));
        let columns = [100, 640, 1200]
            .into_iter()
            .flat_map(|x| (0..image.height()).map(move |y| (x, y)));
        for (x, y) in rows.chain(columns) {
            let alpha = image.get_pixel(x, y).0[3];
            assert!(
                alpha == 128 || alpha == 255,
                "pixel ({x}, {y}) has alpha {alpha}: the ground overlaps itself or a panel"
            );
        }
    }

    #[test]
    fn minimum_window_width_keeps_dragged_docks_at_their_minimums() {
        use crate::application::design::{
            CENTER_MIN_WIDTH, DOCK_WIDTH, PANEL_SHADOW_OFFSET, WORKSPACE_GUTTER,
        };
        use xilem::core::View;
        use xilem::view::label;
        let view = workspace_columns(
            label("Left"),
            label("Canvas"),
            label("Right"),
            false,
            false,
            PANEL_SHADOW_OFFSET,
            xilem::Color::TRANSPARENT,
        );
        let mut ctx = context();
        let (pod, _) = view.build(&mut ctx, &mut ());
        let mut h = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (1280, 650),
        );
        fn widths<W: masonry::core::Widget>(h: &TestHarness<W>) -> (f64, f64, f64) {
            let root = h.root_widget();
            let clip_children = root.children();
            let children = clip_children[0].children();
            let nested = children[0].children();
            (
                nested[0].children()[0].ctx().border_box().width(),
                nested[1].children()[0].ctx().border_box().width(),
                children[1].ctx().border_box().width(),
            )
        }
        // Widen both docks, then shrink to the window minimum less the outer padding.
        h.mouse_move(Point::new(247.5, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(327.5, 100.0));
        h.mouse_button_release(None);
        h.mouse_move(Point::new(1033.5, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(953.5, 100.0));
        h.mouse_button_release(None);
        let padding = (WORKSPACE_GUTTER - PANEL_SHADOW_OFFSET) + WORKSPACE_GUTTER;
        assert_eq!(
            super::workspace_min_width(false, false, PANEL_SHADOW_OFFSET) - padding,
            790.0
        );
        h.process_window_event(WindowEvent::Resize(PhysicalSize::new(790, 650)));
        let dock = DOCK_WIDTH + PANEL_SHADOW_OFFSET;
        assert_eq!(
            widths(&h),
            (dock, CENTER_MIN_WIDTH + PANEL_SHADOW_OFFSET, dock)
        );
    }

    #[test]
    fn collapsed_left_panel_reopens_without_disabling_the_inspector_splitter() {
        use xilem::core::View;
        use xilem::view::label;
        let logic = |collapsed| {
            workspace_columns(
                label("Left"),
                label("Canvas"),
                label("Right"),
                collapsed,
                false,
                super::design::PANEL_SHADOW_OFFSET,
                xilem::Color::TRANSPARENT,
            )
        };
        let mut ctx = context();
        let view = logic(true);
        let (pod, mut state) = view.build(&mut ctx, &mut ());
        let mut h = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (1280, 650),
        );
        assert_eq!(
            h.root_widget().children()[0].children()[0].children()[0]
                .ctx()
                .border_box()
                .width(),
            0.0
        );
        h.mouse_move(Point::new(1033.5, 100.0));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(953.5, 100.0));
        h.mouse_button_release(None);
        assert_eq!(
            h.root_widget().children()[0].children()[1]
                .ctx()
                .border_box()
                .width(),
            328.0
        );
        let again = logic(false);
        h.edit_root_widget(|root| again.rebuild(&view, &mut state, &mut ctx, root, &mut ()));
        assert_eq!(
            h.root_widget().children()[0].children()[0].children()[0]
                .ctx()
                .border_box()
                .width(),
            254.0
        );
        assert_eq!(
            h.root_widget().children()[0].children()[1]
                .ctx()
                .border_box()
                .width(),
            328.0
        );
    }

    #[test]
    fn proof_divider_drags_and_supports_keyboard_resizing() {
        use xilem::core::View;
        use xilem::view::label;
        let outline = masonry::peniko::Color::from_rgb8(29, 29, 29);
        let logic = || proof_split(label("Editor"), label("Proof"), outline, outline, 1.0, 2.0);
        let mut ctx = context();
        let view = logic();
        let (pod, mut state) = view.build(&mut ctx, &mut ());
        let mut h = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (800, 651),
        );
        fn heights<W: masonry::core::Widget>(h: &TestHarness<W>) -> (f64, f64) {
            let root = h.root_widget();
            let clip_children = root.children();
            let children = clip_children[0].children();
            (
                children[0].ctx().border_box().height(),
                children[1].ctx().border_box().height(),
            )
        }
        assert_eq!(heights(&h), (511.0, 140.0));
        h.mouse_move(Point::new(400.0, 510.5));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(400.0, 450.5));
        h.mouse_button_release(None);
        assert_eq!(heights(&h), (451.0, 200.0));
        let again = logic();
        h.edit_root_widget(|root| again.rebuild(&view, &mut state, &mut ctx, root, &mut ()));
        assert_eq!(heights(&h), (451.0, 200.0));
        h.process_window_event(WindowEvent::Resize(PhysicalSize::new(800, 751)));
        assert_eq!(heights(&h), (551.0, 200.0));
        let split_id = h.root_widget().children()[0].id();
        h.focus_on(Some(split_id));
        h.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
        assert!(heights(&h).1 < 200.0);
        h.mouse_move(Point::new(400.0, heights(&h).0 + 0.5));
        h.mouse_button_press(None);
        h.mouse_move(Point::new(400.0, 748.0));
        h.mouse_button_release(None);
        assert_eq!(heights(&h).1, crate::application::design::PROOF_MIN_HEIGHT);
    }

    #[test]
    fn inspector_sections_take_their_height_and_preview_takes_the_remainder() {
        use crate::application::widgets::scroll_viewport::portal;
        use masonry::layout::{Dim, Length};
        use masonry::properties::Dimensions;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{label, sized_box};
        let logic = |sections_height| {
            inspector_stack(
                portal(sized_box(label("Sections")).dims(Dimensions::new(
                    Dim::Stretch,
                    Dim::Fixed(Length::px(sections_height)),
                )))
                .constrain_horizontal(true),
                label("Preview"),
            )
        };
        let mut ctx = context();
        let view = logic(320.0);
        let (pod, mut state) = view.build(&mut ctx, &mut ());
        let mut h = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (246, 682),
        );
        fn heights<W: masonry::core::Widget>(h: &TestHarness<W>) -> (f64, f64) {
            let root = h.root_widget();
            let children = root.children();
            (
                children[0].ctx().border_box().height(),
                children[1].ctx().border_box().height(),
            )
        }
        assert_eq!(heights(&h), (320.0, 362.0));

        let again = logic(440.0);
        h.edit_root_widget(|root| again.rebuild(&view, &mut state, &mut ctx, root, &mut ()));
        assert_eq!(heights(&h), (440.0, 242.0));

        let expanded = logic(760.0);
        h.edit_root_widget(|root| expanded.rebuild(&again, &mut state, &mut ctx, root, &mut ()));
        assert_eq!(heights(&h), (760.0, 0.0));
    }

    #[test]
    fn splitter_hover_drag_and_focus_never_paint_visual_indicators() {
        use masonry::layout::{Dim, Length};
        use masonry::properties::Dimensions;
        use xilem::core::View;
        use xilem::style::Style;
        use xilem::view::{label, sized_box};
        let fill = masonry::peniko::Color::from_rgb8(177, 177, 177);
        let pane = || {
            sized_box(label(""))
                .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
                .background_color(fill)
        };
        fn check<V: xilem::WidgetView<()>>(
            view: V,
            size: (u32, u32),
            start: Point,
            end: Point,
            name: &str,
        ) {
            let mut ctx = context();
            let view = sized_box(view)
                .padding(Length::px(8.0))
                .background_color(masonry::peniko::Color::from_rgb8(177, 177, 177));
            let (pod, _) = view.build(&mut ctx, &mut ());
            let mut h = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                size,
            );
            let baseline = h.render();
            h.mouse_move(start);
            assert_eq!(h.render(), baseline, "{name} changed its paint on hover");
            let resize_cursor = if name == "dock" {
                masonry::core::CursorIcon::EwResize
            } else {
                masonry::core::CursorIcon::NsResize
            };
            h.mouse_button_press(None);
            h.mouse_move(end);
            assert_eq!(h.cursor_icon(), resize_cursor);
            for phase in ["dragging", "released", "pointer-away", "blurred"] {
                match phase {
                    "released" => h.mouse_button_release(None),
                    "pointer-away" => h.mouse_move(Point::new(40.0, 40.0)),
                    "blurred" => h.focus_on(None),
                    _ => {}
                }
                assert_eq!(
                    h.focused_widget_id().is_some(),
                    phase != "blurred",
                    "the paint fix must preserve native splitter focus"
                );
                let rendered = h.render();
                if let Ok(dir) = std::env::var("RUNEBENDER_RESIZE_EVIDENCE") {
                    let dir = std::path::PathBuf::from(dir);
                    std::fs::create_dir_all(&dir).unwrap();
                    rendered
                        .save(dir.join(format!("{name}-{phase}.png")))
                        .unwrap();
                }
                assert_eq!(rendered, baseline, "{name} changed its paint while {phase}");
            }
        }
        check(
            workspace_columns(
                pane(),
                pane(),
                pane(),
                false,
                false,
                super::design::PANEL_SHADOW_OFFSET,
                xilem::Color::TRANSPARENT,
            ),
            (1296, 666),
            Point::new(1041.5, 108.0),
            Point::new(961.5, 108.0),
            "dock",
        );
        check(
            proof_split(pane(), pane(), fill, fill, 1.0, 2.0),
            (816, 667),
            Point::new(408.0, 518.5),
            Point::new(408.0, 458.5),
            "proof",
        );
    }
}

#[cfg(test)]
mod rail_width_tests {
    //! Every rail panel fits the dock. A row that does not wrap, or a
    //! control wider than the column, pushes the whole left column past
    //! its width, and the marks bar under it stretches with it. This
    //! renders each rail at the dock width on a two-master font and fails
    //! on the first widget whose right edge leaves the column.
    use super::panel_resize_tests_support::{context, workspace_for_layout};
    use crate::application::design::DOCK_WIDTH;
    use crate::application::state::workspace::Mode;
    use crate::application::views::panels::tabs::Rail;
    use masonry::core::{Widget, WidgetRef};
    use masonry_testing::TestHarness;
    use xilem::core::View;
    use xilem::view::sized_box;

    /// The dock width in whole window pixels.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the dock width is a small whole number of pixels"
    )]
    fn dock_pixels(width: f64) -> u32 {
        width.round() as u32
    }

    fn widest(widget: WidgetRef<'_, dyn Widget>, out: &mut Vec<(String, f64)>) {
        // A stashed widget, such as a portal's hidden scrollbar, keeps no layout.
        if widget.ctx().is_stashed() {
            return;
        }
        let rect = widget
            .ctx()
            .window_transform()
            .transform_rect_bbox(widget.ctx().border_box());
        out.push((widget.short_type_name().to_owned(), rect.x1));
        for child in widget.children() {
            widest(child, out);
        }
    }

    fn overflow(name: &str, harness: &TestHarness<impl Widget>, width: f64) -> Option<String> {
        let mut edges = Vec::new();
        widest(harness.root_widget().as_dyn(), &mut edges);
        let over: Vec<_> = edges
            .iter()
            .filter(|(_, right)| *right > width + 0.5)
            .collect();
        let mut kinds: Vec<String> = over
            .iter()
            .map(|(kind, right)| format!("{kind}@{right}"))
            .collect();
        kinds.sort();
        kinds.dedup();
        (!over.is_empty()).then(|| {
            format!(
                "{name}: {} widgets reach past the dock width {width}: {}",
                over.len(),
                kinds.join(", ")
            )
        })
    }

    #[test]
    fn every_rail_panel_stays_inside_the_dock() {
        let mut app = workspace_for_layout();
        // Exercise wrapping even on machines where font-ml is installed.
        app.graph.tasks_error = Some(
            "Could not load available tasks. Check that font-ml is installed and on PATH.".into(),
        );
        let width = DOCK_WIDTH;
        let mut failures = Vec::new();
        for rail in [
            Rail::Glyphs,
            Rail::Shapes,
            Rail::Proof,
            Rail::LocalAi,
            Rail::Chat,
            Rail::Scripts,
        ] {
            app.rail = rail;
            let mut ctx = context();
            let view = sized_box(super::left_column(&app));
            let (pod, _) = view.build(&mut ctx, &mut app);
            let harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (dock_pixels(width), 1200),
            );
            failures.extend(overflow(
                crate::application::views::panels::tabs::rail_name(rail, true),
                &harness,
                width,
            ));
        }
        app.mode = Mode::Overview;
        // Every script and category open at once: the rows under them
        // have the longest names in the sidebar.
        for (index, _) in runebender::ui::sidebar::language_groups()
            .iter()
            .enumerate()
        {
            app.filters.expanded_scripts.insert(index);
        }
        for category in runebender::GlyphCategory::all_categories() {
            app.filters
                .expanded_categories
                .insert(category.display_name());
        }
        let mut ctx = context();
        let view = sized_box(super::left_column(&app));
        let (pod, _) = view.build(&mut ctx, &mut app);
        let harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (dock_pixels(width), 1200),
        );
        failures.extend(overflow("sidebar", &harness, width));
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn editor_glyph_grid_follows_filters_and_can_collapse() {
        fn height_of(widget: WidgetRef<'_, dyn Widget>, name: &str) -> Option<kurbo::Rect> {
            if widget.short_type_name() == name {
                return Some(
                    widget
                        .ctx()
                        .window_transform()
                        .transform_rect_bbox(widget.ctx().border_box()),
                );
            }
            widget
                .children()
                .into_iter()
                .find_map(|child| height_of(child, name))
        }

        let mut app = workspace_for_layout();
        app.collapsed.insert("Categories".into());
        app.collapsed.remove("Filters");
        let measure = |app: &mut crate::application::state::workspace::Workspace, height| {
            let mut ctx = context();
            let pal = &app.palette;
            let view = super::floating_panel(
                super::left_column(app),
                pal,
                pal.side_panel_face(),
                pal.app_background(),
            );
            let (pod, _) = view.build(&mut ctx, app);
            let harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (dock_pixels(DOCK_WIDTH), height),
            );
            let root = harness.root_widget();
            (
                height_of(root.as_dyn(), "ScrollViewport").unwrap(),
                height_of(root.as_dyn(), "GridWidget"),
            )
        };

        let (filters, grid) = measure(&mut app, 1000);
        let (short_filters, short_grid) = measure(&mut app, 440);
        assert!(
            short_filters.height() < filters.height(),
            "filters scroll in a short rail"
        );
        let short_grid = short_grid.unwrap();
        assert!(short_grid.height() > 0.0, "the grid retains space");
        assert!(
            short_grid.y1 < 440.0,
            "the grid leaves room for the footer: {short_grid:?}"
        );
        assert!(
            grid.unwrap().height() > filters.height(),
            "filters use only their content height"
        );

        app.collapsed.insert("Glyph Grid".into());
        assert_eq!(measure(&mut app, 440).1, None);
    }

    #[test]
    fn masters_lead_the_editor_dock_while_axes_lead_the_overview() {
        use masonry::widgets::Label;

        let mut app = workspace_for_layout();
        let glyph = app.font.index_of("A").unwrap();
        for (mode, expected) in [
            (Mode::Overview, &["Axes", "Masters"][..]),
            (Mode::Editor(glyph), &["Masters", "Axes"][..]),
        ] {
            app.mode = mode;
            let view = sized_box(super::app_logic(&mut app));
            let (pod, _) = view.build(&mut context(), &mut app);
            let mut harness = TestHarness::create_with_size(
                crate::application::views::default_property_set(),
                pod.new_widget,
                (1280, 1000),
            );
            let mut titles = Vec::new();
            harness.inspect_widgets(|widget| {
                if let Some(label) = widget.downcast::<Label>()
                    && matches!(label.text().as_ref(), "Coordinates" | "Axes" | "Masters")
                {
                    let ctx = widget.ctx();
                    let bounds = ctx.window_transform().transform_rect_bbox(ctx.border_box());
                    titles.push((label.text().to_string(), bounds));
                }
            });
            titles.sort_by(|a, b| a.1.y0.total_cmp(&b.1.y0));
            assert_eq!(
                titles
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(titles.iter().all(|(_, rect)| rect.x0 > 1280.0 - DOCK_WIDTH));
            assert!(titles.windows(2).all(|pair| pair[0].1.y1 < pair[1].1.y0));
        }
    }

    #[test]
    fn inspector_scrolls_when_expanded_sections_exceed_dock_height() {
        fn find_right_scroll_viewport(
            widget: WidgetRef<'_, dyn Widget>,
            min_x: f64,
        ) -> Option<kurbo::Rect> {
            if widget.short_type_name() == "ScrollViewport" {
                let bounds = widget
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(widget.ctx().border_box());
                if bounds.x0 >= min_x {
                    return Some(bounds);
                }
            }
            widget
                .children()
                .into_iter()
                .find_map(|child| find_right_scroll_viewport(child, min_x))
        }

        fn find_portal_content_top(widget: WidgetRef<'_, dyn Widget>, min_x: f64) -> Option<f64> {
            if widget.short_type_name() == "ScrollViewport" {
                let bounds = widget
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(widget.ctx().border_box());
                if bounds.x0 >= min_x {
                    let portal = widget.children().into_iter().next()?;
                    let content = portal.children().into_iter().next()?;
                    return Some(
                        content
                            .ctx()
                            .window_transform()
                            .transform_rect_bbox(content.ctx().border_box())
                            .y0,
                    );
                }
            }
            widget
                .children()
                .into_iter()
                .find_map(|child| find_portal_content_top(child, min_x))
        }

        let mut app = workspace_for_layout();
        app.mode = Mode::Overview;
        for key in ["Glyph", "Kerning", "Groups", "Compare"] {
            app.collapsed.remove(key);
        }
        let view = sized_box(super::app_logic(&mut app));
        let (pod, _) = view.build(&mut context(), &mut app);
        let dock_height = 460;
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (1280, dock_height),
        );
        let min_x = 1280.0 - DOCK_WIDTH - 20.0;
        let viewport = find_right_scroll_viewport(harness.root_widget().as_dyn(), min_x)
            .expect("right dock has a ScrollViewport");
        assert!(
            viewport.height() <= f64::from(dock_height),
            "right dock viewport must stay clamped within the dock height, got {viewport:?}"
        );
        let before_y0 = find_portal_content_top(harness.root_widget().as_dyn(), min_x)
            .expect("portal content exists");
        let center = viewport.center();
        harness.mouse_move(center);
        harness.mouse_wheel(kurbo::Vec2::new(0.0, -240.0));
        let after_y0 = find_portal_content_top(harness.root_widget().as_dyn(), min_x)
            .expect("portal content exists after scroll");
        assert!(
            after_y0 < before_y0 - 20.0,
            "right dock portal must scroll downward when sections overflow: {before_y0} -> {after_y0}"
        );
    }

    fn text_inputs(widget: WidgetRef<'_, dyn Widget>, out: &mut Vec<masonry::core::WidgetId>) {
        if widget.short_type_name() == "TextArea" {
            out.push(widget.id());
        }
        for child in widget.children() {
            text_inputs(child, out);
        }
    }

    /// Typing a long line into the chat field must not widen the column:
    /// not for the frame after the key, and not after the view rebuild
    /// that follows it, which is when the text reaches the state.
    #[test]
    fn typing_in_the_chat_field_stays_inside_the_dock() {
        let mut app = workspace_for_layout();
        app.rail = Rail::Chat;
        let width = DOCK_WIDTH;
        let mut ctx = context();
        let mut view = sized_box(super::left_column(&app));
        let (pod, mut state) = view.build(&mut ctx, &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            pod.new_widget,
            (dock_pixels(width), 1200),
        );
        let mut inputs = Vec::new();
        text_inputs(harness.root_widget().as_dyn(), &mut inputs);
        let field = *inputs.first().expect("the chat panel has a text field");
        harness.focus_on(Some(field));
        let mut failures = Vec::new();
        let mut typed = String::new();
        for chunk in [
            "How does the stem of H ",
            "compare with the other capitals, ",
            "and which ones are off?",
        ] {
            harness.keyboard_type_chars(chunk);
            typed.push_str(chunk);
            failures.extend(overflow("chat field after the key", &harness, width));
            // The key's text reaches the state, and the view rebuilds.
            app.ai_tools.chat.prompt.clone_from(&typed);
            let next = sized_box(super::left_column(&app));
            harness.edit_root_widget(|root| {
                next.rebuild(&view, &mut state, &mut ctx, root, &mut app);
            });
            view = next;
            failures.extend(overflow("chat field after the rebuild", &harness, width));
        }
        let area = harness.get_widget_with_id(field);
        let area = area
            .downcast::<masonry::widgets::TextArea<true>>()
            .expect("the focused widget is the text area");
        assert_eq!(area.text().to_string(), typed, "the keys reached the field");
        // While the model works, the panel reports what it is doing, and the
        // longest of those reports must fit beside the controls.
        app.ai_tools.chat.busy = Some("Running glyph_inventory…".into());
        let next = sized_box(super::left_column(&app));
        harness.edit_root_widget(|root| {
            next.rebuild(&view, &mut state, &mut ctx, root, &mut app);
        });
        failures.extend(overflow("chat panel while working", &harness, width));
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}

#[cfg(test)]
pub(crate) mod panel_resize_tests_support {
    //! Shared pieces for the view layout tests.
    use crate::application::state::font_model::FontModel;
    use crate::application::state::workspace::Workspace;
    use runebender::font::project::Project;
    use std::sync::Arc;
    use xilem::ViewCtx;
    use xilem::core::{ProxyError, RawProxy, SendMessage, ViewId};

    #[derive(Debug)]
    struct NoProxy;
    impl RawProxy for NoProxy {
        fn send_message(&self, _: Arc<[ViewId]>, _: SendMessage) -> Result<(), ProxyError> {
            Ok(())
        }
        fn dyn_debug(&self) -> &dyn std::fmt::Debug {
            self
        }
    }

    pub(crate) fn context() -> ViewCtx {
        ViewCtx::new(
            Arc::new(NoProxy),
            Arc::new(
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .unwrap(),
            ),
        )
    }

    /// A workspace on the repository-owned two-master fixture with A open.
    /// Missing or invalid fixtures fail the layout tests instead of skipping them.
    pub(crate) fn workspace_for_layout() -> Workspace {
        let designspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let project = Project::load(&designspace).expect("core designspace loads");
        let mut app = Workspace::from_model(FontModel::from_project(project))
            .expect("core fixture opens in the workspace");
        app.set_theme("gray");
        let index = app.font.index_of("A").expect("core fixture contains A");
        app.open_glyph(index);
        app
    }
}

#[cfg(test)]
#[path = "transformations_tests.rs"]
mod transformations_tests;

#[cfg(test)]
#[path = "coordinates_tests.rs"]
mod coordinates_tests;

#[cfg(test)]
mod idle_tests {
    //! Count-based checks of wasted work: what a rebuild invalidates when nothing changed.

    use super::app_logic;
    use super::panel_resize_tests_support::workspace_for_layout;
    use crate::application::services::screenshot::Headless;
    use std::time::Duration;
    use xilem::view::sized_box;

    /// A rebuild of the editor with no change in state must not make the window render.
    ///
    /// Each widget that records its scene or requests layout during such a rebuild costs a
    /// paint pass, a GPU render and a presentation of the whole window, and background
    /// polls rebuild several times a second.
    #[test]
    fn an_idle_editor_rebuild_requests_no_frame() {
        settles(workspace_for_layout());
    }

    /// The same rule for the overview, where the glyph grid takes the canvas's place.
    #[test]
    fn an_idle_overview_rebuild_requests_no_frame() {
        let mut app = workspace_for_layout();
        app.back_to_overview();
        settles(app);
    }

    /// A category selection filters the cells on each rebuild. The grid compares its cells by
    /// pointer, so the filter must return the same list while its inputs are the same.
    #[test]
    fn an_idle_overview_with_a_category_selected_requests_no_frame() {
        use crate::application::state::workspace::Sel;
        let mut app = workspace_for_layout();
        app.back_to_overview();
        app.filters.sel = Sel::Category(runebender::GlyphCategory::Letter);
        settles(app);
    }

    /// Away from a master the editor shows an interpolated outline. The canvas compares it
    /// by pointer, so the same axis values must give the same outline on each rebuild.
    #[test]
    fn an_idle_editor_between_masters_requests_no_frame() {
        let mut app = workspace_for_layout();
        let axis = app.font.axes.first().expect("the fixture has an axis");
        let middle = (axis.min + axis.max) / 2.0 + 1.0;
        app.set_axis(0, middle);
        assert!(!app.on_active_master());
        assert!(app.interp_preview().is_some(), "the glyph interpolates");
        settles(app);
    }

    #[test]
    fn designspace_map_release_restores_point_editing_on_the_landed_master() {
        use crate::application::command::AppAction;

        let mut app = workspace_for_layout();
        let glyph = app.font.index_of("zero").unwrap();
        app.open_glyph(glyph);
        let active = app.font.active();
        let next = if active == 0 { 1 } else { 0 };
        let target = app.font.master_axis_values(next)[0];
        let middle = (app.axis_values[0] + target) / 2.0;
        app.set_axis_pair(0, middle, None, true);
        let preview = app.interp_preview().expect("interpolated glyph geometry");
        assert!(
            preview
                .contours
                .iter()
                .flatten()
                .any(|point| point.point_type == runebender::font::LayerPointType::OffCurve)
        );
        app.apply_op(|_| panic!("interpolated points cannot be edited"));
        app.dispatch(AppAction::SelectAll);
        assert!(app.session.selection.is_empty());

        app.set_axis_pair(0, target, None, true);
        assert_eq!(app.font.active(), next);
        assert!(app.interp_preview().is_none());
        app.dispatch(AppAction::SelectAll);
        assert!(!app.session.selection.is_empty());
    }

    /// The text line compares its inputs on every rebuild, live layout source included, so an
    /// editor with a line and no change in state must not render again.
    #[test]
    fn an_idle_editor_with_a_text_line_requests_no_frame() {
        let mut app = workspace_for_layout();
        app.set_editor_text("AAA".into());
        assert!(app.has_text_session);
        settles(app);
    }

    fn settles(app: crate::application::state::workspace::Workspace) {
        let logic =
            |app: &mut crate::application::state::workspace::Workspace| sized_box(app_logic(app));
        let mut headless = Headless::new(app, logic, (1400, 900), 1.0);
        // Settle: the first rebuilds record the canvases and lay the tree out.
        for _ in 0..3 {
            headless.rebuild(logic);
            headless.anim_frame(Duration::from_millis(500));
            headless.redraw();
        }
        assert!(
            !headless.rebuild(logic),
            "a rebuild with no state change invalidated a widget"
        );
    }
}
