// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The info panel: which sections show for the grid and for a glyph.

use crate::application::design;
use crate::application::design::recipes;
use crate::application::design::{ControlSize, Region, column as xcolumn, row as xrow};
use crate::application::view::panels::editor_info::{
    compare_section, dimensions_section, features_section, groups_section, kerning_section,
    related_section,
};
use crate::application::view::panels::sections::{
    axes_section, background_section, coordinates_section, curves_section, font_advanced_section,
    font_info_section, layers_section, mark_section, measure_section, path_operations_section,
    shaping_section, transformations_section,
};
use crate::application::workspace::{Mode, Tool, Workspace};
use runebender::outline::glyph_paths::round_units;
use xilem::WidgetView;

fn pen_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use recipes::rows::{Group, Row, section_of};

    let mode = Row::Choice {
        options: vec!["Cubic".into(), "Quadratic".into()],
        chosen: usize::from(app.view.quadratic_pen),
        on_pick: std::sync::Arc::new(|app, index| app.view.quadratic_pen = index == 1),
    };
    section_of(app, "Pen", "Pen", vec![Group::new("", vec![mode])]).mount()
}

pub(crate) fn info_panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    if app.interpolation_is_active() && matches!(app.mode, Mode::Editor(_)) {
        return Either::A(super::interpolation::panel(app));
    }
    let pal = &app.palette;
    let row = move |k: String, v: String| recipes::kv(pal, k, v);
    let (_name, _adv, pts, _cp) = match app.mode {
        Mode::Editor(_) => (
            app.session.glyph_name.clone(),
            format!("{}", round_units(app.session.advance())),
            format!("{}", app.session.point_count()),
            String::new(),
        ),
        Mode::Overview | Mode::Graph => {
            let g = app.selected.and_then(|i| app.font.glyphs.get(i));
            (
                g.map(|g| g.name.clone()).unwrap_or_default(),
                g.map(|g| format!("{}", round_units(g.advance)))
                    .unwrap_or_default(),
                String::new(),
                g.and_then(|g| g.codepoint)
                    .map(|c| format!("U+{:04X}", c as u32))
                    .unwrap_or_default(),
            )
        }
    };
    let editing = matches!(app.mode, Mode::Editor(_));
    let nodes = matches!(app.mode, Mode::Graph);
    // Width, LSB, and RSB share one row. Each field commits
    // live; LSB shifts the glyph, RSB changes the advance.
    // A neural item has no advance, code point or kerning group.
    let neural = app.font.project.is_neural();
    let advance_field = (editing && !neural).then(|| {
        xrow(
            Region::Form,
            (
                // Equal columns constrain field contents to the available dock width.
                recipes::field_column(recipes::field(
                    pal,
                    "Width",
                    app.inspector.advance_buf.clone(),
                    |app: &mut Workspace, v| app.set_advance_from_buf(v),
                )),
                recipes::field_column(recipes::field(
                    pal,
                    "LSB",
                    app.inspector.lsb_buf.clone(),
                    |app: &mut Workspace, v| app.set_lsb_from_buf(v),
                )),
                recipes::field_column(recipes::field(
                    pal,
                    "RSB",
                    app.inspector.rsb_buf.clone(),
                    |app: &mut Workspace, v| app.set_rsb_from_buf(v),
                )),
            ),
        )
    });
    let name_field = editing.then(|| {
        xcolumn(
            Region::Form,
            (
                // Renaming waits for Enter: it rewrites every master and
                // every component reference, which is not a per-keystroke
                // operation.
                recipes::field_enter(
                    pal,
                    "Name",
                    app.inspector.name_buf.clone(),
                    |app: &mut Workspace, v| app.inspector.name_buf = v,
                    |app: &mut Workspace, v| {
                        app.inspector.name_buf = v;
                        app.commit_rename();
                    },
                ),
                (!neural).then(|| {
                    recipes::field(
                        pal,
                        "Unicode",
                        app.inspector.unicode_buf.clone(),
                        |app: &mut Workspace, v| app.set_unicode_from_buf(v),
                    )
                }),
                // Kerning groups, left side then right. The Glyph
                // panel has them. Empty takes the glyph out of the group,
                // and the write lands in every master, because a
                // designspace's masters have to agree about groups.
                (!neural).then(|| {
                    recipes::labeled_control(
                        pal,
                        "Kerning Groups (L \u{00b7} R)",
                        // Group names scroll inside equal columns rather than widening the dock.
                        xrow(
                            Region::Form,
                            (
                                recipes::field_column(recipes::field(
                                    pal,
                                    "",
                                    app.inspector.kern1_buf.clone(),
                                    |app: &mut Workspace, v| app.set_kern_group(true, v),
                                )),
                                recipes::field_column(recipes::field(
                                    pal,
                                    "",
                                    app.inspector.kern2_buf.clone(),
                                    |app: &mut Workspace, v| app.set_kern_group(false, v),
                                )),
                            ),
                        ),
                    )
                }),
            ),
        )
    });
    // The overview panel used to be three read-only rows, and the GPUI
    // build lets you rename a glyph, set its codepoint and set its width
    // without opening it. These write to the highlighted cell.
    let overview_fields = (!editing && app.selected.is_some()).then(|| {
        xcolumn(
            Region::Form,
            (
                recipes::field_enter(
                    pal,
                    "Glyph name",
                    app.inspector.name_buf.clone(),
                    |app: &mut Workspace, v| app.inspector.name_buf = v,
                    |app: &mut Workspace, v| app.overview_rename(v),
                ),
                xrow(
                    Region::Form,
                    (
                        recipes::field_column(recipes::field_enter(
                            pal,
                            "Width",
                            app.inspector.advance_buf.clone(),
                            |app: &mut Workspace, v| app.overview_set_advance(v),
                            |_: &mut Workspace, _| {},
                        )),
                        recipes::field_column(recipes::field_enter(
                            pal,
                            "Unicode",
                            app.inspector.unicode_buf.clone(),
                            |app: &mut Workspace, v| app.overview_set_unicode(v),
                            |_: &mut Workspace, _| {},
                        )),
                    ),
                ),
            ),
        )
    });
    let show_multi_mark = !editing && !app.multi_selected.is_empty();
    let glyph_body = xcolumn(
        Region::Form,
        (
            (show_multi_mark || !pts.is_empty() || editing).then(|| {
                xcolumn(
                    Region::List,
                    (
                        show_multi_mark.then(|| {
                            row("Selected".into(), format!("{}", app.multi_selected.len()))
                        }),
                        (!pts.is_empty()).then(|| row("Points".into(), pts)),
                        editing
                            .then(|| row("Selected".into(), format!("{}", app.selected_points()))),
                    ),
                )
            }),
            show_multi_mark.then(|| mark_section(app)),
            name_field,
            advance_field,
            overview_fields,
        ),
    );
    let glyph_section = recipes::section_with_header_height(
        app,
        if editing { "Editor Glyph" } else { "Glyph" },
        "Glyph",
        glyph_body,
        if nodes && app.collapsed.contains("Glyph") {
            design::NODE_VIEW_SECTION_HEADER_HEIGHT
        } else {
            ControlSize::Row.px()
        },
    );
    Either::B(recipes::panel_stack((
        editing.then(|| {
            recipes::panel_stack((
                layers_section(app).map(|body| recipes::panel_group(pal, body)),
                axes_section(app, "Editor Axes").map(|body| recipes::panel_group(pal, body)),
            ))
        }),
        // GPUI leads edit mode with selection geometry and its tools;
        // the overview still begins with glyph identity because these
        // optional edit groups disappear there.
        recipes::panel_stack((
            (editing && app.tool == Tool::Pen).then(|| pen_section(app)),
            editing.then(|| anchor_section(app)).flatten(),
            // The picture's properties belong to the picture: they show while it is selected.
            (editing && app.session.image_selected && app.image_frame().is_some())
                .then(|| recipes::panel_group(pal, super::image::panel(app))),
            (editing && app.tool == Tool::Label).then(|| {
                recipes::panel_group(
                    pal,
                    recipes::section(app, "Samples", "Samples", super::label::panel(app)),
                )
            }),
            (editing && app.font.project.is_neural()).then(|| {
                recipes::panel_group(
                    pal,
                    recipes::section(app, "Neural", "Neural", super::neural::panel(app)),
                )
            }),
            (editing && app.tool == Tool::AiShape).then(|| super::ai_shapes::panel(app)),
            (editing && app.tool == Tool::Metaball)
                .then(|| recipes::panel_group(pal, super::metaballs::panel(app))),
            (editing && app.tool == Tool::Sketch)
                .then(|| recipes::panel_group(pal, super::sketch::panel(app))),
            editing.then(|| coordinates_section(app)),
            editing.then(|| recipes::panel_group(pal, curves_section(app))),
            (editing && !app.font.project.is_neural())
                .then(|| recipes::panel_group(pal, super::live_proof::section(app))),
        )),
        editing.then(|| transformations_section(app)),
        editing.then(|| recipes::panel_group(pal, path_operations_section(app))),
        recipes::panel_group(pal, glyph_section),
        editing.then(|| recipes::panel_group(pal, background_section(app))),
        editing.then(|| {
            recipes::panel_stack((
                recipes::panel_group(pal, mark_section(app)),
                recipes::panel_group(pal, shaping_section(app)),
            ))
        }),
        editing.then(|| recipes::panel_group(pal, related_section(app))),
        // One column for three sections: the panel's tuple is at
        // Xilem's sixteen-child limit, so the overview's first
        // three sections share a slot. Same region as the panel,
        // so the gap between them is the panel's own.
        (!editing).then(|| {
            recipes::panel_stack((
                recipes::panel_group(pal, font_info_section(app)),
                recipes::panel_group(pal, dimensions_section(app)),
                recipes::panel_group(pal, font_advanced_section(app)),
            ))
        }),
        (!editing).then(|| recipes::panel_group(pal, kerning_section(app))),
        (!editing).then(|| recipes::panel_group(pal, groups_section(app))),
        (!editing).then(|| recipes::panel_group(pal, compare_section(app))),
        (!editing).then(|| recipes::panel_group(pal, features_section(app))),
        (!editing).then(|| {
            recipes::panel_stack((
                layers_section(app).map(|body| recipes::panel_group(pal, body)),
                (!nodes && !neural).then(|| super::qa::section(app).mount()),
            ))
        }),
        editing.then(|| recipes::panel_group(pal, measure_section(app))),
    )))
}

fn anchor_section(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    let id = app.session.selected_anchor()?;
    let anchor = app
        .session
        .current_layer()?
        .anchors()
        .find(|anchor| anchor.id() == id)?;
    let name = app
        .inspector
        .anchor_name_draft
        .as_ref()
        .filter(|(draft, _)| *draft == id)
        .map_or_else(|| anchor.name().to_owned(), |(_, text)| text.clone());
    let field = recipes::Row::Field {
        caption: "Name",
        placeholder: "Unnamed",
        value: name,
        on_change: std::sync::Arc::new(move |app, value| {
            app.inspector.anchor_name_draft = Some((id, value));
        }),
        on_enter: std::sync::Arc::new(move |app, value| app.rename_anchor(id, &value)),
    };
    Some(
        recipes::section_of(
            app,
            "Anchor",
            "Anchor",
            vec![recipes::Group::new("", vec![field])],
        )
        .mount(),
    )
}
