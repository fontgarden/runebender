// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The info panel: which sections show for the grid and for a glyph.

use crate::application::design;
use crate::application::design::recipes::{
    self, Group, Row, click,
    rows::{
        AxisPosition, RowButton, SliderOptions, TextField, Tone, section_of_with_header_height,
    },
};
use crate::application::state::workspace::{Mode, Sort, Tool, Workspace};
use crate::application::views::panels::glyph_editor_info::{
    compare_section, dimensions_section, features_section, groups_section, kerning_section,
    related_section,
};
use crate::application::views::panels::sections::{
    axes_section, background_section, curves_section, font_advanced_section, font_info_section,
    layers_section, mark_row, mark_section, masters_section, measure_section,
    path_operations_section, shaping_section, transformations_section,
};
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

/// Controls for the selected component: base glyph, auto-alignment, and smart/variable axes.
fn component_group(app: &Workspace) -> Option<Group> {
    let component_id = app.session.selected_component?;
    let address = app.session.canonical_address()?;
    let layer = app
        .font
        .project
        .document_layer(&address.glyph, &address.layer)?;
    let component = layer.components().find(|item| item.id() == component_id)?;
    let base_glyph = component.reference().to_owned();
    let auto_aligned = !component.alignment_disabled();
    let coeffs = component.transform().as_coeffs();
    let clean = |value: f64| if value.abs() < 1e-6 { 0.0 } else { value };
    let fmt_scale = |value: f64| {
        let value = clean(value);
        if (value - value.round()).abs() < 1e-3 {
            format!("{:.0}", value.round())
        } else {
            format!("{value:.2}")
        }
    };
    let transform_readout = format!(
        "{:.0}, {:.0} · {}×{}",
        clean(coeffs[4]),
        clean(coeffs[5]),
        fmt_scale(coeffs[0]),
        fmt_scale(coeffs[3]),
    );
    let is_identity = (coeffs[0] - 1.0).abs() < 1e-6
        && coeffs[1].abs() < 1e-6
        && coeffs[2].abs() < 1e-6
        && (coeffs[3] - 1.0).abs() < 1e-6
        && coeffs[4].abs() < 1e-6
        && coeffs[5].abs() < 1e-6;
    let mut rows = vec![
        Row::meta(format!("Base · {base_glyph}")),
        Row::meta(transform_readout),
        Row::Toggle {
            caption: "Auto-Align".into(),
            checked: auto_aligned,
            on_toggle: std::sync::Arc::new(move |app, checked| {
                if checked != auto_aligned {
                    app.command_toggle_component_alignment();
                }
            }),
        },
        Row::ButtonRow([
            RowButton::new("Flip H", |app| {
                app.nudge_selected_component_scale(-1.0, 1.0);
            }),
            RowButton::new("Flip V", |app| {
                app.nudge_selected_component_scale(1.0, -1.0);
            }),
        ]),
        Row::Secondary {
            text: "Reset Transform".into(),
            on_click: click(Workspace::reset_selected_component_transform),
        }
        .enabled(!is_identity),
        Row::ButtonRow([
            RowButton::new("Open Base", Workspace::open_selected_component_base),
            RowButton::new("Realign All", Workspace::command_realign_all_components),
        ]),
    ];
    let axes = app
        .font
        .project
        .document_smart_component_axes(&base_glyph, &address.layer);
    if let Some(axes) = axes
        && !axes.axes().is_empty()
    {
        let mut any_overridden = false;
        for axis in axes.axes() {
            let axis_name = axis.name().to_owned();
            let default = axis.default_value();
            let stored =
                app.font
                    .project
                    .document_smart_component_value(address, component_id, &axis_name);
            let value = stored.unwrap_or(default);
            if stored.is_some_and(|v| (v - default).abs() >= 1e-6) {
                any_overridden = true;
            }
            let min = axis.bottom_value().min(axis.top_value());
            let max = axis.bottom_value().max(axis.top_value());
            let axis_position = if (value - default).abs() < 1e-6 {
                AxisPosition::Master
            } else {
                AxisPosition::BetweenMasters
            };
            let axis_for_cb = axis_name.clone();
            rows.push(Row::Slider {
                caption: axis_name,
                min,
                max,
                value: value.clamp(min, max),
                on_change: std::sync::Arc::new(move |app, next| {
                    app.set_selected_smart_component_value(axis_for_cb.clone(), next);
                }),
                options: SliderOptions {
                    step: Some(1.0),
                    readout: Some(format!("{:.0}", value.round())),
                    axis_position: Some(axis_position),
                    ..Default::default()
                },
            });
        }
        rows.push(
            Row::Secondary {
                text: "Reset Smart Axes".into(),
                on_click: click(Workspace::reset_selected_smart_component_values),
            }
            .enabled(any_overridden),
        );
    }
    Some(Group::new("", rows))
}

/// Paired family switcher and shared `STAT` checker for `gftools` `config.yaml` families.
fn family_section(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    use runebender::analysis::family_check::FamilyIssueSeverity;

    let build = app.font.family_build.as_ref()?;
    if build.sources.len() < 2 {
        return None;
    }
    let labels: Vec<String> = build
        .sources
        .iter()
        .map(|path| {
            path.file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("Source")
                .to_owned()
        })
        .collect();
    let active_index = app.font.family_source_index();
    let mut rows = Vec::new();
    if labels.len() <= 3 {
        rows.push(Row::Choice {
            options: labels,
            chosen: active_index.unwrap_or(0),
            on_pick: std::sync::Arc::new(|app, index| {
                app.switch_family_source(index);
            }),
        });
    } else {
        rows.push(Row::Dropdown {
            key: "Family Source Top",
            caption: "Source".into(),
            choices: labels,
            chosen: active_index,
            on_pick: std::sync::Arc::new(|app, index| {
                app.switch_family_source(index);
            }),
        });
    }
    rows.push(Row::Secondary {
        text: "Check Family & STAT".into(),
        on_click: click(Workspace::check_family_consistency),
    });
    if let Some(error) = &app.inspector.family_check_error {
        rows.push(Row::Meta {
            text: error.clone(),
            tone: Tone::Danger,
        });
    } else if let Some(report) = &app.inspector.family_check {
        let tone = if report.error_count() > 0 {
            Tone::Danger
        } else if report.warning_count() > 0 {
            Tone::Warning
        } else {
            Tone::Positive
        };
        rows.push(Row::Meta {
            text: report.summary_line(),
            tone,
        });
        const MAX_SHOWN: usize = 8;
        for issue in report.issues.iter().take(MAX_SHOWN) {
            let issue_tone = match issue.severity {
                FamilyIssueSeverity::Error => Tone::Danger,
                FamilyIssueSeverity::Warning => Tone::Warning,
                FamilyIssueSeverity::Info => Tone::Neutral,
            };
            rows.push(Row::Meta {
                text: issue.summary_line(),
                tone: issue_tone,
            });
        }
        if report.issues.len() > MAX_SHOWN {
            rows.push(Row::meta(format!(
                "+{} more findings",
                report.issues.len() - MAX_SHOWN
            )));
        }
        if report
            .issues
            .iter()
            .any(|issue| issue.code.contains("stat"))
        {
            rows.push(Row::Secondary {
                text: "Generate Paired STAT in config.yaml".into(),
                on_click: click(Workspace::write_paired_family_stat),
            });
        }
    }
    Some(recipes::section_of(app, "Family", "Family", vec![Group::new("", rows)]).mount())
}

fn project_bookmarks(
    project: &runebender::font::project::Project,
) -> Vec<runebender::formats::lilufo::BridgedBookmark> {
    if let Some(lib) = project.document_designspace_lib() {
        let bookmarks = runebender::formats::lilufo::read_bookmarks_from_lib(&lib);
        if !bookmarks.is_empty() {
            return bookmarks;
        }
    }
    project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        .and_then(|source| project.document_source_lib(source))
        .map(|lib| runebender::formats::lilufo::read_bookmarks_from_lib(&lib))
        .unwrap_or_default()
}

fn bookmark_axis_values(
    axes: &[crate::application::state::font_model::Axis],
    bookmark: &runebender::formats::lilufo::BridgedBookmark,
) -> Vec<f64> {
    axes.iter()
        .map(|axis| {
            bookmark
                .location
                .get(&axis.tag)
                .copied()
                .filter(|value| value.is_finite())
                .unwrap_or(axis.default)
                .clamp(axis.min, axis.max)
        })
        .collect()
}

fn active_bookmark_index(
    axes: &[crate::application::state::font_model::Axis],
    current: &[f64],
    bookmarks: &[runebender::formats::lilufo::BridgedBookmark],
) -> Option<usize> {
    if axes.is_empty() || current.len() != axes.len() {
        return None;
    }
    bookmarks.iter().position(|bookmark| {
        bookmark_axis_values(axes, bookmark)
            .iter()
            .zip(current)
            .all(|(target, actual)| (target - actual).abs() <= 1e-3)
    })
}

fn project_glyph_status(
    project: &runebender::font::project::Project,
    glyph_name: &str,
) -> Option<String> {
    if let Some(source) = project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        && let Some(lib) = project.document_source_lib(source)
        && let Some(status) =
            runebender::formats::lilufo::read_glyph_statuses_from_lib(&lib).remove(glyph_name)
    {
        return Some(status);
    }
    project.document_designspace_lib().and_then(|lib| {
        runebender::formats::lilufo::read_glyph_statuses_from_lib(&lib).remove(glyph_name)
    })
}

/// Named designspace pole jump chips read from `com.runebender.bookmarks`.
fn bookmarks_section(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    if app.font.axes.is_empty() {
        return None;
    }
    let bookmarks = project_bookmarks(&app.font.project);
    if bookmarks.is_empty() {
        return None;
    }
    let chosen = active_bookmark_index(&app.font.axes, &app.axis_values, &bookmarks);
    let items: Vec<String> = bookmarks.iter().map(|bm| bm.name.clone()).collect();
    let jump_targets: Vec<Vec<f64>> = bookmarks
        .iter()
        .map(|bm| bookmark_axis_values(&app.font.axes, bm))
        .collect();
    let chips = Row::Chips {
        items,
        chosen,
        on_pick: std::sync::Arc::new(move |app, index| {
            if let Some(coords) = jump_targets.get(index) {
                app.axis_values = coords.clone();
                app.apply_axis_values(true, true);
            }
        }),
    };
    Some(
        recipes::section_of(
            app,
            "Bookmarks",
            "Bookmarks",
            vec![Group::new("", vec![chips])],
        )
        .mount(),
    )
}

pub(crate) fn info_panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let editing = matches!(app.mode, Mode::Editor(_));
    recipes::panel_stack((
        family_section(app),
        (!editing).then(|| axes_section(app)).flatten(),
        masters_section(app),
        bookmarks_section(app),
        editing.then(|| axes_section(app)).flatten(),
        inspector_sections(app),
    ))
}

fn inspector_sections(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    if app.interpolation_is_active() && matches!(app.mode, Mode::Editor(_)) {
        return Either::A(super::super::interpolation::panel(app));
    }
    let pal = &app.palette;
    let editing = matches!(app.mode, Mode::Editor(_));
    // Review and launch commands can request a contextual section explicitly.
    let requested = |key: &str| editing && !app.collapsed.contains(key);
    let nodes = matches!(app.mode, Mode::Graph);
    let neural = app.font.project.is_neural();
    let show_multi_mark = !editing && !app.multi_selected.is_empty();
    let glyph_section = (!editing || requested("Editor Glyph")).then(|| {
        let mut facts = Vec::new();
        if editing {
            facts.push(("Points".into(), app.session.point_count().to_string()));
            facts.push(("Selected".into(), app.selected_points().to_string()));
        } else if show_multi_mark {
            facts.push(("Selected".into(), app.multi_selected.len().to_string()));
        }
        let mut groups = Vec::new();
        let mut fields = Vec::new();
        if !facts.is_empty() {
            fields.push(Row::KeyValue(facts));
        }
        if editing {
            fields.push(Row::field(
                TextField::new(
                    "Name",
                    "Name",
                    app.inspector.name_buf.clone(),
                    |app, value| app.inspector.name_buf = value,
                )
                .on_enter(|app, value| {
                    app.inspector.name_buf = value;
                    app.commit_rename();
                }),
            ));
            if !neural {
                fields.extend([
                    Row::field(
                        TextField::new(
                            "Unicode",
                            "Unicode",
                            app.inspector.unicode_buf.clone(),
                            |app, value| app.inspector.unicode_buf = value,
                        )
                        .on_enter(Workspace::set_unicode_from_buf),
                    ),
                    Row::FieldRow {
                        caption: "Kerning Groups (L · R)",
                        fields: [
                            TextField::new(
                                "",
                                "",
                                app.inspector.kern1_buf.clone(),
                                |app, value| {
                                    app.inspector.kern1_buf = value;
                                },
                            )
                            .on_enter(|app, value| app.set_kern_group(true, value)),
                            TextField::new(
                                "",
                                "",
                                app.inspector.kern2_buf.clone(),
                                |app, value| {
                                    app.inspector.kern2_buf = value;
                                },
                            )
                            .on_enter(|app, value| app.set_kern_group(false, value)),
                        ],
                        third: None,
                    },
                    Row::FieldRow {
                        caption: "",
                        fields: [
                            TextField::new(
                                "Width",
                                "Width",
                                app.inspector.advance_buf.clone(),
                                |app, value| app.inspector.advance_buf = value,
                            )
                            .on_enter(Workspace::set_advance_from_buf),
                            TextField::new(
                                "LSB",
                                "LSB",
                                app.inspector.lsb_buf.clone(),
                                |app, value| app.inspector.lsb_buf = value,
                            )
                            .on_enter(Workspace::set_lsb_from_buf),
                        ],
                        third: Some(
                            TextField::new(
                                "RSB",
                                "RSB",
                                app.inspector.rsb_buf.clone(),
                                |app, value| app.inspector.rsb_buf = value,
                            )
                            .on_enter(Workspace::set_rsb_from_buf),
                        ),
                    },
                    Row::FieldRow {
                        caption: "Vertical (V-Adv · V-Org)",
                        fields: [
                            TextField::new(
                                "V-Adv",
                                "—",
                                app.inspector.v_advance_buf.clone(),
                                |app, value| app.inspector.v_advance_buf = value,
                            )
                            .on_enter(Workspace::set_v_advance_from_buf),
                            TextField::new(
                                "V-Org",
                                "—",
                                app.inspector.v_origin_buf.clone(),
                                |app, value| app.inspector.v_origin_buf = value,
                            )
                            .on_enter(Workspace::set_v_origin_from_buf),
                        ],
                        third: None,
                    },
                ]);
            }
        } else if app.selected.is_some() {
            fields.extend([
                Row::field(
                    TextField::new(
                        "Glyph name",
                        "Glyph name",
                        app.inspector.name_buf.clone(),
                        |app, value| app.inspector.name_buf = value,
                    )
                    .on_enter(Workspace::overview_rename),
                ),
                Row::FieldRow {
                    caption: "",
                    fields: [
                        TextField::new(
                            "Width",
                            "Width",
                            app.inspector.advance_buf.clone(),
                            |app, value| app.inspector.advance_buf = value,
                        )
                        .on_enter(Workspace::overview_set_advance),
                        TextField::new(
                            "Unicode",
                            "Unicode",
                            app.inspector.unicode_buf.clone(),
                            |app, value| app.inspector.unicode_buf = value,
                        )
                        .on_enter(Workspace::overview_set_unicode),
                    ],
                    third: None,
                },
            ]);
        }
        let target_glyph = if editing {
            Some(app.session.glyph_name.clone())
        } else {
            app.selected
                .and_then(|index| app.font.glyphs.get(index))
                .map(|glyph| glyph.name.clone())
        };
        if !neural && let Some(glyph_name) = target_glyph {
            if let Some(status) = project_glyph_status(&app.font.project, &glyph_name) {
                fields.push(Row::meta(format!("Status: {status}")));
            }
            let exported = app.font.glyph_is_exported(&glyph_name);
            let revision = app.font.project.document_revision();
            let prod_value = app
                .inspector
                .production_name_draft
                .as_ref()
                .filter(|(name, rev, _)| name == &glyph_name && *rev == revision)
                .map_or_else(
                    || {
                        app.font
                            .project
                            .source_id(app.font.active())
                            .and_then(|source| {
                                app.font
                                    .project
                                    .document_glyph_production_name(source, &glyph_name)
                            })
                            .unwrap_or_default()
                            .to_owned()
                    },
                    |(_, _, text)| text.clone(),
                );
            let export_glyph = glyph_name.clone();
            let prod_change_glyph = glyph_name.clone();
            let prod_commit_glyph = glyph_name;
            fields.push(Row::Field {
                caption: "Production Name",
                placeholder: "Auto",
                value: prod_value,
                on_change: std::sync::Arc::new(move |app, value| {
                    let rev = app.font.project.document_revision();
                    app.inspector.production_name_draft =
                        Some((prod_change_glyph.clone(), rev, value));
                }),
                on_enter: std::sync::Arc::new(move |app, value| {
                    app.set_glyph_production_name(&prod_commit_glyph, value);
                }),
            });
            fields.push(Row::Toggle {
                caption: "Export Glyph".into(),
                checked: exported,
                on_toggle: std::sync::Arc::new(move |app, checked| {
                    app.set_glyph_exported(&export_glyph, checked);
                }),
            });
        }
        if !fields.is_empty() {
            groups.push(Group::new("", fields));
        }
        if !editing {
            groups.push(Group::new(
                "Sort",
                vec![Row::Choice {
                    options: vec!["Name".into(), "Unicode".into(), "Order".into()],
                    chosen: match app.filters.sort {
                        Sort::Name => 0,
                        Sort::Unicode => 1,
                        Sort::GlyphOrder => 2,
                    },
                    on_pick: std::sync::Arc::new(|app, index| {
                        app.filters.sort = match index {
                            1 => Sort::Unicode,
                            2 => Sort::GlyphOrder,
                            _ => Sort::Name,
                        };
                    }),
                }],
            ));
        }
        if show_multi_mark {
            groups.push(Group::new("Color", vec![mark_row(app)]));
        }
        section_of_with_header_height(
            app,
            if editing { "Editor Glyph" } else { "Glyph" },
            "Glyph",
            groups,
            if nodes && app.collapsed.contains("Glyph") {
                design::node_section_header(pal)
            } else {
                pal.layout.row_height
            },
        )
        .mount()
    });
    Either::B(recipes::panel_stack((
        // Edit tools precede the glyph's own properties.
        recipes::panel_stack((
            (editing && app.tool == Tool::Pen).then(|| pen_section(app)),
            editing
                .then(|| component_group(app))
                .flatten()
                .map(|group| {
                    recipes::section_of(app, "Component", "Component", vec![group]).mount()
                }),
            editing.then(|| anchor_section(app)).flatten(),
            // The picture's properties belong to the picture: they show while it is selected.
            (editing && app.session.image_selected && app.image_frame().is_some())
                .then(|| super::super::image::panel(app)),
            (editing && app.tool == Tool::Label).then(|| {
                recipes::panel_section(app, "Samples", "Samples", super::super::label::panel(app))
                    .mount()
            }),
            (editing && app.font.project.is_neural()).then(|| {
                recipes::panel_section(app, "Neural", "Neural", super::super::neural::panel(app))
                    .mount()
            }),
            (editing && app.tool == Tool::AiShape).then(|| super::super::ai_shapes::panel(app)),
            (editing && app.tool == Tool::Metaball).then(|| super::super::metaballs::panel(app)),
            (editing && app.tool == Tool::Sketch).then(|| super::super::sketch::panel(app)),
            editing.then(|| curves_section(app)),
            (requested(super::live_proof::KEY) && !app.font.project.is_neural())
                .then(|| super::live_proof::section(app)),
        )),
        editing.then(|| transformations_section(app)),
        editing.then(|| path_operations_section(app)),
        glyph_section,
        editing.then(|| layers_section(app)),
        requested("Background").then(|| background_section(app)),
        requested("Mark").then(|| mark_section(app)),
        requested("Shaping").then(|| shaping_section(app)),
        requested("Related").then(|| related_section(app)),
        // One column for three sections: the panel's tuple is at
        // Xilem's sixteen-child limit, so the overview's first
        // three sections share a slot. Same region as the panel,
        // so the gap between them is the panel's own.
        (!editing).then(|| {
            recipes::panel_stack((
                font_info_section(app),
                super::sections::designspace_section(app),
                dimensions_section(app),
                font_advanced_section(app),
            ))
        }),
        (!editing).then(|| kerning_section(app)),
        (!editing).then(|| groups_section(app)),
        (!editing).then(|| compare_section(app)),
        (!editing).then(|| features_section(app)),
        (!editing && !nodes && !neural).then(|| super::qa::section(app).mount()),
        editing.then(|| measure_section(app)),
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
    let field = Row::Field {
        caption: "Name",
        placeholder: "Unnamed",
        value: name,
        on_change: std::sync::Arc::new(move |app, value| {
            app.inspector.anchor_name_draft = Some((id, value));
        }),
        on_enter: std::sync::Arc::new(move |app, value| app.rename_anchor(id, &value)),
    };
    Some(recipes::section_of(app, "Anchor", "Anchor", vec![Group::new("", vec![field])]).mount())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::views::render::panel_resize_tests_support::{
        context, workspace_for_layout,
    };
    use masonry::layout::Length;
    use masonry::properties::{BorderColor, BorderWidth};
    use masonry::widgets::TextInput;
    use masonry_testing::TestHarness;
    use xilem::core::View;

    #[test]
    fn glyph_inspector_fields_keep_their_stroke_width_on_focus() {
        let mut app = workspace_for_layout();
        app.mode = Mode::Overview;
        app.selected = app.font.index_of("A");
        app.collapsed.remove("Glyph");
        app.set_theme("dark-gray");
        let view = xilem::view::sized_box(inspector_sections(&app));
        let (pod, _) = view.build(&mut context(), &mut app);
        let mut harness = TestHarness::create_with_size(
            design::stock::widget_properties(&app.palette),
            pod.new_widget,
            (246, 720),
        );
        let mut inputs = Vec::new();
        harness.inspect_widgets(|widget| {
            if let Some(input) = widget.downcast::<TextInput>() {
                inputs.push((widget.id(), input.area_pod().id()));
            }
        });
        assert_eq!(
            inputs.len(),
            4,
            "Glyph name, Width, Unicode and Production name"
        );
        let width = Length::px(app.palette.field_stroke);
        for (input, editor) in inputs {
            let rest = harness.get_widget_with_id(input);
            assert_eq!(
                rest.get_prop::<BorderColor>().color,
                app.palette.field_outline
            );
            assert_eq!(rest.get_prop::<BorderWidth>().width, width);
            harness.focus_on(Some(editor));
            let active = harness.get_widget_with_id(input);
            assert_eq!(
                active.get_prop::<BorderColor>().color,
                app.palette.focus_ring
            );
            assert_eq!(active.get_prop::<BorderWidth>().width, width);
        }
    }

    #[test]
    fn bookmarks_parse_jump_coordinates_and_glyph_status_extract_from_lilufo() {
        use crate::application::state::workspace::AppState;

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("BookmarksStatus.lilufo.json");
        std::fs::write(
            &path,
            r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Bookmarks Info Test",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [{"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700}],
    "bookmarks": {
      "regular": {"at": {"wght": 400}, "coverage": "full"},
      "medium": {"at": {"wght": 550}, "coverage": "sparse"},
      "bold": {"at": {"wght": 700}, "coverage": "full"}
    }
  },
  "style": {
    "name": "Upright",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "I": {
      "unicodes": ["U+0049"],
      "status": "needs_review",
      "origin": {
        "at": "@regular",
        "width": 260,
        "contours": [
          {
            "id": "stem",
            "segments": [
              ["M", "bl", [80, 0]],
              ["L", "br", [180, 0]],
              ["L", "tr", [180, 700]],
              ["L", "tl", [80, 700]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "bold",
          "at": "@bold",
          "width": 320,
          "contours": {
            "stem": {
              "bl": [[60, 0]],
              "br": [[260, 0]],
              "tr": [[260, 700]],
              "tl": [[60, 700]]
            }
          }
        }
      ]
    }
  }
}"#,
        )
        .expect("write lilufo fixture");

        let mut app_state = AppState::open(Some(&path));
        let app = app_state
            .workspace
            .as_mut()
            .expect("lilufo workspace opens");
        let bookmarks = project_bookmarks(&app.font.project);
        assert_eq!(bookmarks.len(), 3, "expected 3 bridged bookmarks");
        assert!(
            bookmarks_section(app).is_some(),
            "Bookmarks section must appear when com.runebender.bookmarks is present"
        );

        let medium_index = bookmarks
            .iter()
            .position(|bm| bm.name == "medium")
            .expect("medium bookmark present");
        let coords = bookmark_axis_values(&app.font.axes, &bookmarks[medium_index]);
        assert_eq!(
            coords,
            vec![550.0],
            "medium jump coordinates match wght=550"
        );
        app.axis_values = coords;
        app.apply_axis_values(true, true);
        assert_eq!(
            active_bookmark_index(&app.font.axes, &app.axis_values, &bookmarks),
            Some(medium_index),
            "active bookmark chip matches jumped axis values"
        );

        assert_eq!(
            project_glyph_status(&app.font.project, "I").as_deref(),
            Some("needs_review"),
            "glyph status extracted from com.runebender.glyphStatus"
        );

        // Untitled UFO fonts have neither bookmarks nor glyphStatus metadata.
        let untitled = workspace_for_layout();
        assert!(
            project_bookmarks(&untitled.font.project).is_empty(),
            "untitled font should have no bookmarks"
        );
        assert_eq!(
            project_glyph_status(&untitled.font.project, "A"),
            None,
            "untitled font should have no glyph status metadata"
        );
    }
}
