// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The left edge: the tab strip, the editor's rail, the sidebar of
//! categories, languages, and filters, and the Proof tab.

use crate::application::design::recipes::{self, click, navigation, rows::TextField};
use crate::application::design::{Ground, RAIL_CELL_MAX, RAIL_CELL_MIN};
use crate::application::state::workspace::{Mode, Sel, Workspace};
use crate::application::views::modes::glyph_grid::{GridEvent, grid};
use crate::application::views::panels::chat::chat_panel;
use crate::application::views::panels::local_ai::local_ai_panel;
use crate::application::views::panels::scripts::scripts_panel;
use crate::application::widgets::scroll_viewport::portal;
use runebender::GlyphCategory;
use std::sync::Arc;
use xilem::WidgetView;
use xilem::view::FlexExt as _;

pub(crate) use crate::application::command::choices::Rail;

/// Shared search controls keep filtering identical in overview and the editor rail.
fn glyph_search(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use navigation::SearchToggle;
    let filters = &app.filters;
    navigation::search_strip(
        &app.palette,
        &app.command_hint_owner,
        TextField::new("", "Search glyphs", filters.filter.clone(), |app, value| {
            app.filters.filter = value;
            app.rebuild_search_regex();
        }),
        [
            SearchToggle {
                symbol: match filters.search_mode {
                    1 => "N",
                    2 => "U",
                    _ => "A",
                },
                hint: match filters.search_mode {
                    1 => "Search glyph names · click for Unicode",
                    2 => "Search Unicode · click for names and Unicode",
                    _ => "Search names and Unicode · click for names only",
                },
                selected: filters.search_mode != 0,
                on_select: click(|app| app.filters.search_mode = (app.filters.search_mode + 1) % 3),
            },
            SearchToggle {
                symbol: ".*",
                hint: if filters.search_regex
                    && !filters.filter.is_empty()
                    && filters.search_re.is_none()
                {
                    "Invalid regular expression · click to turn off"
                } else {
                    "Use regular expressions"
                },
                selected: filters.search_regex,
                on_select: click(|app| {
                    app.filters.search_regex = !app.filters.search_regex;
                    app.rebuild_search_regex();
                }),
            },
            SearchToggle {
                symbol: "Aa",
                hint: "Match case in glyph names",
                selected: filters.search_case,
                on_select: click(|app| {
                    app.filters.search_case = !app.filters.search_case;
                    app.rebuild_search_regex();
                }),
            },
        ],
    )
}

/// Contour and component selection for the editor canvas.
fn shapes_panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use recipes::rows::{ActionItem, RowButton};
    use recipes::{Group, Row};

    let mut items: Vec<_> = app
        .session
        .contour_point_counts()
        .into_iter()
        .enumerate()
        .map(|(index, points)| ActionItem {
            name: format!("Contour {}", index + 1),
            detail: format!("{points} nodes"),
            selected: app.session.contour_selected(index),
            action: None,
            on_click: click(move |app| {
                Arc::make_mut(&mut app.session).select_contour(index);
                app.refresh_coord_bufs();
            }),
        })
        .collect();
    items.extend(
        app.session
            .component_references()
            .into_iter()
            .enumerate()
            .map(|(index, name)| ActionItem {
                name,
                detail: "Component".into(),
                selected: app.session.component_selected(index),
                action: None,
                on_click: click(move |app| {
                    Arc::make_mut(&mut app.session).select_component(index);
                    app.refresh_coord_bufs();
                }),
            }),
    );
    let mut rows = vec![];
    if !items.is_empty() {
        rows.push(Row::ActionList(items));
    }
    rows.push(Row::InlineField(TextField::new(
        "Base glyph",
        "Glyph name",
        app.inspector.component_base_buf.clone(),
        |app, value| app.inspector.component_base_buf = value,
    )));
    rows.push(Row::Secondary {
        text: "Add".into(),
        on_click: click(|app| {
            app.command_add_component();
        }),
    });
    if let Some(aligned) = app.session.selected_component_aligned() {
        rows.push(Row::Secondary {
            text: if aligned { "Unlock" } else { "Lock" }.into(),
            on_click: click(|app| {
                app.command_toggle_component_alignment();
            }),
        });
        rows.push(Row::ButtonRow([
            RowButton::new("Duplicate", |app| {
                app.apply_op(|session| session.duplicate());
            }),
            RowButton::new("Delete", |app| {
                app.apply_op(|session| session.delete_selected());
            }),
        ]));
    }
    if app.session.outline_is_empty() {
        rows.push(Row::meta("No contours or components".into()));
    }
    portal(recipes::section_of(app, "Shapes", "Shapes", vec![Group::new("", rows)]).mount())
}

/// One navigation strip for the font, node, and glyph workspaces: a row of equal icon
/// buttons, where the open one takes the panel's face and the others stay dimmer.
fn rail_tabs(app: &Workspace, editing: bool) -> impl WidgetView<Workspace> + use<> {
    let tabs = [
        Some(("hyperpen", Rail::Glyphs, false)),
        editing.then_some(("shapes", Rail::Shapes, true)),
        Some(("glyph-grid", Rail::Proof, false)),
        Some(("invert", Rail::LocalAi, false)),
        Some(("text", Rail::Chat, true)),
        Some(("save", Rail::Scripts, true)),
    ]
    .into_iter()
    .flatten()
    .map(|(icon, rail, fills_frame)| navigation::IconTab {
        icon,
        name: rail_name(rail, editing),
        fills_frame,
        selected: app.rail == rail
            || (!editing && app.rail == Rail::Shapes && rail == Rail::Glyphs),
        on_select: click(move |app| app.rail = rail),
    })
    .collect();
    navigation::icon_tabs(&app.palette, &app.command_hint_owner, tabs)
}

/// The glyph grid owns its cell inset.
fn editor_glyph_rail(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let cells = app.filtered_cells();
    let count = cells.len();
    let current = match app.mode {
        Mode::Editor(index) => Some(index),
        _ => None,
    };
    let view = grid(
        cells,
        app.rail_cell_metrics(),
        app.palette.clone(),
        current,
        app.multi_selected.clone(),
        |app: &mut Workspace, event| match event {
            GridEvent::Selected { index, cmd, shift } => app.grid_pick(index, cmd, shift),
            GridEvent::Open(index) => app.open_glyph(index),
        },
    )
    .axis_preview(&app.axis_preview, app.font.project.document_revision());
    let status = navigation::scale_status(
        &app.palette,
        format!("{count} glyphs"),
        RAIL_CELL_MIN..=RAIL_CELL_MAX,
        app.rail_cell_size,
        |app, value| app.rail_cell_size = value,
    );

    const GLYPH_GRID: &str = "Glyph Grid";
    let open = !app.collapsed.contains(GLYPH_GRID);
    let filters = glyph_filter_sections(app);
    let heading = recipes::pane_heading(app, GLYPH_GRID, GLYPH_GRID);
    let body = if open {
        xilem::core::one_of::Either::A(recipes::panel_stack((
            navigation::fitted_scroll_list(
                filters,
                crate::application::design::areas::EDIT_RAIL_FILTER_HEIGHT_FRACTION,
            ),
            heading,
            view.flex(1.0),
        )))
    } else {
        xilem::core::one_of::Either::B(navigation::scroll_list(
            &app.palette,
            recipes::panel_stack((filters, heading)),
            false,
        ))
    };
    navigation::filter_rail(
        &app.palette,
        glyph_search(app),
        body,
        open.then_some(status),
    )
}

/// What a rail panel is called: the accessible name of its tab, and its name in tests and docs.
/// The name is not drawn; the tab icon is the visible label.
pub(crate) fn rail_name(rail: Rail, editing: bool) -> &'static str {
    match rail {
        Rail::Glyphs if editing => "Glyph grid",
        Rail::Glyphs => "Glyphs",
        Rail::Shapes => "Shapes",
        Rail::Proof => "Proof",
        Rail::LocalAi => "Local AI",
        Rail::Chat => "Chat",
        Rail::Scripts => "Scripts",
    }
}

/// Proofs follow the location set in the glyph rail.
fn proof_rail(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use crate::application::views::modes::specimen::{glyph_specimen, spacing_canvas};
    let continuation = spacing_canvas(app);
    let has_continuation = continuation.is_some();
    let content =
        recipes::panel_stack((glyph_specimen(app), continuation.map(|view| view.flex(1.0))));
    navigation::scroll_list(&app.palette, content, has_continuation)
}

pub(crate) fn editor_nav(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    // Each pane owns its inset.
    let content = match app.rail {
        Rail::Glyphs => editor_glyph_rail(app).boxed(),
        Rail::Proof => proof_rail(app).boxed(),
        Rail::LocalAi => local_ai_panel(app).boxed(),
        Rail::Shapes => shapes_panel(app).boxed(),
        Rail::Chat => chat_panel(app).boxed(),
        Rail::Scripts => scripts_panel(app).boxed(),
    };
    navigation::rail_frame(rail_tabs(app, true), content)
}

/// The longest tab label in characters, before the ellipsis.
const TAB_LABEL_CHARS: usize = 24;

/// A one-line tab label: the first line of the text, or the glyph name when there is no text.
/// A label with a line break would make the chip two rows high in the title bar.
fn tab_label(text: &str, glyph_name: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(first) = lines.next() else {
        return glyph_name.to_string();
    };
    let more = lines.next().is_some();
    let mut label: String = first.chars().take(TAB_LABEL_CHARS).collect();
    if more || first.chars().count() > TAB_LABEL_CHARS {
        label.push('…');
    }
    label
}

pub(crate) fn tab_strip(app: &Workspace, ground: Ground) -> impl WidgetView<Workspace> + use<> {
    use navigation::{DocumentTab, TextTab};
    let editing = matches!(app.mode, Mode::Editor(_));
    let closable = app.tabs.len() > 1;
    let tabs = app
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| DocumentTab {
            tab: TextTab {
                name: tab_label(&tab.text_context.editor_text, &tab.session.glyph_name),
                selected: editing && index == app.active_tab,
                on_select: click(move |app| app.activate_tab(index)),
            },
            on_close: closable.then(|| click(move |app| app.close_tab(index))),
        })
        .collect();
    let mut destinations = vec![
        TextTab {
            name: "Font".into(),
            selected: matches!(app.mode, Mode::Overview),
            on_select: click(Workspace::back_to_overview),
        },
        TextTab {
            name: "Info".into(),
            selected: matches!(app.mode, Mode::FontInfo),
            on_select: click(Workspace::open_font_info),
        },
    ];
    if crate::application::controller::features::graph::VIEW_ENABLED {
        destinations.push(TextTab {
            name: "Graph".into(),
            selected: matches!(app.mode, Mode::Graph),
            on_select: click(Workspace::enter_graph_mode),
        });
    }
    navigation::document_tabs(
        &app.palette,
        ground,
        destinations,
        tabs,
        click(Workspace::new_tab),
    )
}

/// One folding sidebar group: a header that toggles, and its rows.
///
/// This cannot be a closure inside `sidebar`, because the three groups
/// hold three different row types and a closure cannot be generic. It is
/// a small thing, and it is the shape of most of the scaffolding in this
/// build: anything that takes children has to be a named generic
/// function with a `Send + Sync` bound on the sequence.
pub(crate) fn sidebar_group<V>(
    app: &Workspace,
    title: &'static str,
    rows: Vec<V>,
) -> impl WidgetView<Workspace> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    recipes::list_section(app, title, title, rows)
}

pub(crate) fn sidebar(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let content = match app.rail {
        Rail::Proof => proof_rail(app).boxed(),
        Rail::LocalAi => local_ai_panel(app).boxed(),
        Rail::Chat => chat_panel(app).boxed(),
        Rail::Scripts => scripts_panel(app).boxed(),
        _ => category_sidebar(app).boxed(),
    };
    navigation::rail_frame(rail_tabs(app, false), content)
}

/// Anchored Missing Glyphs popover rendered above the workspace while the sidebar stays visible.
pub(crate) fn missing_glyphs_overlay(
    app: &Workspace,
) -> Option<impl WidgetView<Workspace> + use<>> {
    let popover = app.filters.missing_review.as_ref()?;
    let set = Workspace::coverage_filter_for(popover.selection)?;
    let missing = app.missing_filter_targets(set);
    if missing.is_empty() {
        return None;
    }
    let selected_count = missing
        .iter()
        .filter(|(name, _)| popover.selected.contains(name))
        .count();
    let all_selected = selected_count == missing.len();
    let items: Vec<_> = missing
        .into_iter()
        .map(|(name, unicode)| {
            let preview = runebender::ui::sidebar::glyph_preview_text(&name, unicode);
            let selected = popover.selected.contains(&name);
            navigation::MissingGlyphItem {
                name,
                preview,
                selected,
            }
        })
        .collect();
    Some(navigation::missing_glyphs_popover(
        &app.palette,
        popover.anchor,
        items,
        selected_count,
        all_selected,
        |app, index, click| app.click_missing_popover_row(index, click),
        |app| app.toggle_select_all_missing(),
        |app| app.generate_missing_popover(),
        |app| app.filters.missing_review = None,
    ))
}

fn glyph_filter_sections(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    let pal = &app.palette;

    let cats = if app.collapsed.contains("Categories") {
        &[]
    } else {
        GlyphCategory::all_categories()
    };
    // Selecting a category reveals its subfilters. Selecting it again folds them.
    let mut cat_rows: Vec<_> = Vec::new();
    for c in cats.iter().copied().filter(|c| app.category_count(*c) > 0) {
        let subs = runebender::ui::sidebar::category_subfilters(c.display_name());
        let key = c.display_name();
        let open = app.filters.expanded_categories.contains(key);
        let selected = app.filters.sel == Sel::Category(c)
            || matches!(app.filters.sel, Sel::Subfilter(cat, _) if cat == c);
        let marker = if subs.is_empty() {
            recipes::Marker::Bullet
        } else if open {
            recipes::Marker::Open
        } else {
            recipes::Marker::Closed
        };
        cat_rows.push(Either::A(recipes::list_row_marked(
            pal,
            marker,
            c.display_name().to_string(),
            format!("{}", app.category_count(c)),
            app.filters.sel == Sel::Category(c),
            move |app: &mut Workspace| {
                if !subs.is_empty() {
                    if selected && open {
                        app.filters.expanded_categories.remove(key);
                    } else {
                        app.filters.expanded_categories.insert(key);
                    }
                }
                app.filters.sel = Sel::Category(c);
                app.filters.missing_review = None;
            },
        )));
        if open {
            for (sub, sub_label) in subs {
                cat_rows.push(Either::B(recipes::list_row_marked(
                    pal,
                    recipes::Marker::Bullet,
                    (*sub_label).to_string(),
                    format!("{}", app.subfilter_count(c, sub)),
                    app.filters.sel == Sel::Subfilter(c, sub),
                    move |app: &mut Workspace| {
                        app.filters.sel = Sel::Subfilter(c, sub);
                        app.filters.missing_review = None;
                    },
                )));
            }
        }
    }

    // Languages: script groups with their coverage sets under them.
    let mut lang_rows: Vec<_> = Vec::new();
    let languages = runebender::ui::sidebar::language_groups();
    let visible_languages = if app.collapsed.contains("Global Scripts") {
        &[]
    } else {
        languages
    };
    for (i, g) in visible_languages.iter().enumerate() {
        let open = app.filters.expanded_scripts.contains(&i);
        let selected = app.filters.sel == Sel::Language(i)
            || matches!(app.filters.sel, Sel::LanguageFilter(gi, _) if gi == i);
        let marker = if g.filters.is_empty() {
            recipes::Marker::Bullet
        } else if open {
            recipes::Marker::Open
        } else {
            recipes::Marker::Closed
        };
        let expandable = !g.filters.is_empty();
        lang_rows.push(Either::A(recipes::list_row_marked(
            pal,
            marker,
            g.label.clone(),
            format!("{}", app.language_count(i)),
            app.filters.sel == Sel::Language(i),
            move |app: &mut Workspace| {
                if expandable {
                    if selected {
                        if !app.filters.expanded_scripts.remove(&i) {
                            app.filters.expanded_scripts.insert(i);
                        }
                    } else {
                        app.filters.expanded_scripts.insert(i);
                    }
                }
                app.filters.sel = Sel::Language(i);
                app.filters.missing_review = None;
            },
        )));
        if open {
            for (fi, f) in g.filters.iter().enumerate() {
                let (present, expected) = app.language_filter_count(i, fi);
                let count = match expected {
                    Some(e) => format!("{present}/{e}"),
                    None => format!("{present}"),
                };
                let sel = Sel::LanguageFilter(i, fi);
                let has_missing = expected.is_some_and(|n| present < n);
                let badge_open = app
                    .filters
                    .missing_review
                    .as_ref()
                    .is_some_and(|p| p.selection == sel);
                let on_badge = has_missing.then_some(move |app: &mut Workspace, anchor| {
                    app.open_missing_popover(sel, anchor);
                });
                lang_rows.push(Either::B(recipes::list_row_coverage(
                    pal,
                    recipes::Marker::Bullet,
                    f.label.clone(),
                    count,
                    app.filters.sel == sel,
                    badge_open,
                    move |app: &mut Workspace| {
                        app.filters.sel = sel;
                        app.filters.missing_review = None;
                    },
                    on_badge,
                )));
            }
        }
    }

    let filters = if app.collapsed.contains("Filters") {
        &[]
    } else {
        runebender::ui::sidebar::builtin_filters()
    };
    let filter_rows: Vec<_> = filters
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let present = app.filter_present(i);
            let expected = b.glyphset.as_ref().and_then(|set| set.expected_count);
            let count = match expected {
                Some(expected) => format!("{present}/{expected}"),
                None => present.to_string(),
            };
            let sel = Sel::Filter(i);
            let has_missing = expected.is_some_and(|n| present < n);
            let badge_open = app
                .filters
                .missing_review
                .as_ref()
                .is_some_and(|p| p.selection == sel);
            let on_badge = has_missing.then_some(move |app: &mut Workspace, anchor| {
                app.open_missing_popover(sel, anchor);
            });
            recipes::list_row_coverage(
                pal,
                recipes::Marker::Bullet,
                b.label.clone(),
                count,
                app.filters.sel == sel,
                badge_open,
                move |app: &mut Workspace| {
                    app.filters.sel = sel;
                    app.filters.missing_review = None;
                },
                on_badge,
            )
        })
        .collect();

    recipes::panel_stack((
        sidebar_group(app, "Categories", cat_rows),
        sidebar_group(app, "Filters", filter_rows),
        (!languages.is_empty()).then(|| sidebar_group(app, "Global Scripts", lang_rows)),
    ))
}

fn category_sidebar(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let content = recipes::panel_stack((
        glyph_filter_sections(app),
        crate::application::views::modes::specimen::sidebar_basic_proof(app).flex(1.0),
    ));
    let query = app.filters.filter.trim();
    let create = (!query.is_empty() && app.font.index_of(query).is_none())
        .then(|| recipes::action(pal, format!("+ New {query}"), Workspace::new_glyph));
    let search = navigation::filter_header(glyph_search(app), create);
    let body = navigation::scroll_list(pal, content, false);
    navigation::filter_rail(pal, search, body, None::<xilem::view::Label>)
}

#[cfg(test)]
mod tests {
    use super::tab_label;

    #[test]
    fn a_tab_label_is_one_line() {
        assert_eq!(tab_label("", "reh-ar.fina"), "reh-ar.fina");
        assert_eq!(tab_label("Hamburg", "a"), "Hamburg");
        assert_eq!(tab_label("וירטואה\nفيرتوا", "a"), "וירטואה…");
        assert_eq!(tab_label("\n  \nHamburg", "a"), "Hamburg");
        let long = "a".repeat(30);
        assert_eq!(tab_label(&long, "a"), format!("{}…", "a".repeat(24)));
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use crate::application::design::controls::icon_button::{IconClicked, IconWidget};
    use crate::application::views::render::panel_resize_tests_support::{
        context, workspace_for_layout,
    };
    use masonry::core::{Widget, WidgetId, WidgetRef};
    use masonry::kurbo::Point;
    use masonry_testing::TestHarness;
    use xilem::core::{DynMessage, Environment, MessageCtx, MessageResult, View};
    use xilem::view::sized_box;

    fn command_buttons(widget: WidgetRef<'_, dyn Widget>) -> Vec<WidgetId> {
        if widget.downcast::<IconWidget>().is_some() {
            return vec![widget.id()];
        }
        widget
            .children()
            .into_iter()
            .flat_map(command_buttons)
            .collect()
    }

    #[test]
    fn glyph_search_toggles_are_clickable_and_update_the_search() {
        let mut app = workspace_for_layout();
        app.set_theme("dark-gray");
        let mut ctx = context();
        let mut view = sized_box(glyph_search(&app));
        let (pod, mut state) = view.build(&mut ctx, &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::design::stock::widget_properties(&app.palette),
            pod.new_widget,
            (228, 28),
        );
        let buttons: Vec<_> = harness
            .root_widget()
            .children()
            .into_iter()
            .flat_map(command_buttons)
            .collect();
        assert_eq!(buttons.len(), 3);
        let mut click = |id| {
            harness.mouse_click_on(id, Some(masonry::core::PointerButton::Primary));
            let (action, source) = harness
                .pop_action::<IconClicked>()
                .expect("click hits toggle");
            assert_eq!(source, id);
            let path = ctx.get_id_path(source).unwrap().clone();
            let mut message = MessageCtx::new(Environment::new(), path, DynMessage::new(action));
            harness.edit_root_widget(|root| {
                assert!(matches!(
                    view.message(&mut state, &mut message, root, &mut app),
                    MessageResult::Action(())
                ));
            });
            let next = sized_box(glyph_search(&app));
            harness.edit_root_widget(|root| {
                next.rebuild(&view, &mut state, &mut ctx, root, &mut app);
            });
            view = next;
            (
                app.filters.search_mode,
                app.filters.search_regex,
                app.filters.search_case,
            )
        };
        assert_eq!(click(buttons[0]), (1, false, false));
        assert_eq!(click(buttons[0]), (2, false, false));
        assert_eq!(click(buttons[0]), (0, false, false));
        assert_eq!(click(buttons[1]), (0, true, false));
        assert_eq!(click(buttons[2]), (0, true, true));

        if let Ok(path) = std::env::var("RUNEBENDER_SEARCH_PROOF") {
            harness.mouse_move(Point::new(20.0, 14.0));
            harness.mouse_button_press(Some(masonry::core::PointerButton::Primary));
            harness.mouse_button_release(Some(masonry::core::PointerButton::Primary));
            harness.render().save(path).expect("save search proof");
        }
    }

    #[test]
    fn coverage_filter_row_left_click_selects_filter_and_filters_grid() {
        use crate::application::design::controls::control::ControlPress;

        fn find_label_center(widget: WidgetRef<'_, dyn Widget>, target: &str) -> Option<Point> {
            if let Some(label) = widget.downcast::<masonry::widgets::Label>()
                && label.text().as_ref() == target
            {
                let bounds = widget
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(widget.ctx().border_box());
                return Some(bounds.center());
            }
            widget
                .children()
                .into_iter()
                .find_map(|child| find_label_center(child, target))
        }

        let mut app = workspace_for_layout();
        app.mode = Mode::Overview;
        app.set_theme("gray");
        let mut ctx = context();
        let view = sized_box(sidebar(&app));
        let (pod, mut state) = view.build(&mut ctx, &mut app);
        let mut harness = TestHarness::create_with_size(
            crate::application::design::stock::widget_properties(&app.palette),
            pod.new_widget,
            (246, 900),
        );
        let center = find_label_center(harness.root_widget().as_dyn(), "GF Latin Core")
            .expect("GF Latin Core row is visible");
        while harness.pop_action_erased().is_some() {}
        harness.mouse_move(center);
        harness.mouse_button_press(Some(masonry::core::PointerButton::Primary));
        harness.mouse_button_release(Some(masonry::core::PointerButton::Primary));
        let (action, source) = harness
            .pop_action::<ControlPress>()
            .expect("left click on GF Latin Core emits ControlPress");
        let path = ctx.get_id_path(source).unwrap().clone();
        let mut message = MessageCtx::new(Environment::new(), path, DynMessage::new(action));
        harness.edit_root_widget(|root| {
            assert!(matches!(
                view.message(&mut state, &mut message, root, &mut app),
                MessageResult::Action(())
            ));
        });
        let expected_idx = runebender::ui::sidebar::builtin_filters()
            .iter()
            .position(|filter| filter.id == "GF_Latin_Core")
            .expect("GF_Latin_Core exists");
        assert!(
            app.filters.sel == Sel::Filter(expected_idx),
            "left clicking GF Latin Core must select that filter"
        );
        assert!(app.filters.missing_review.is_none());
        let cells = app.filtered_cells();
        assert!(!cells.is_empty(), "Core fixture contains Latin Core glyphs");
        assert!(
            cells.iter().any(|cell| cell.name.as_ref() == "A"),
            "filtered Latin Core cells include A"
        );
    }
}
