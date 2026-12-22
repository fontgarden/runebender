// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The info panel's sections: layers, axes, paths, coordinates, curves, measure, background, marks, and font info.

use std::sync::Arc;

use crate::application::controller::session::Session;
use crate::application::design::recipes::{
    self, Group, Row, click,
    rows::{
        ActionIcon, ActionItem, AxisPosition, RowButton, SliderOptions, SliderSnap, TextField, Tone,
    },
    section_of,
};
#[cfg(test)]
use crate::application::design::recipes::{BoundsEditor, BoundsField};
use crate::application::state::workspace::{Mode, Workspace};

use xilem::WidgetView;

/// The glyph's layers and buttons to switch, overlay, copy, and remove them.
pub(crate) fn layers_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let items = app
        .glyph_layer_rows()
        .into_iter()
        .map(|row| {
            let eye_layer = row.layer.clone();
            let edit_layer = row.layer;
            let name = if row.editing && app.font.master_count() > 1 {
                format!(
                    "{} · {}",
                    row.name,
                    if app.can_edit_at_current_location() {
                        "Editing"
                    } else {
                        "Source"
                    }
                )
            } else if row.brace {
                format!("{} · Brace", row.name)
            } else {
                row.name
            };
            layer_item(
                name,
                row.editing,
                row.visible,
                move |app| app.toggle_glyph_layer_visible(&eye_layer),
                move |app| app.edit_glyph_layer(&edit_layer),
            )
        })
        .collect();
    let mut rows = vec![Row::ActionList(items)];
    let backup = app.editing_backup_layer();
    let brace = app.editing_brace_layer();
    if backup && !brace {
        rows.push(Row::field(
            TextField::new(
                "",
                "Layer name",
                app.inspector.layer_name_buf.clone(),
                |app, value| app.inspector.layer_name_buf = value,
            )
            .on_enter(|app, value| app.rename_glyph_layer(&value)),
        ));
    }
    let mut commands = vec![icon_command(
        "plus",
        "Copy Layer",
        Workspace::duplicate_glyph_layer,
    )];
    if backup {
        commands.push(icon_command(
            "minus",
            "Delete Layer",
            Workspace::remove_glyph_layer,
        ));
    }
    rows.push(Row::CommandGrid(commands));
    if backup && !brace {
        rows.push(Row::Secondary {
            text: "Use as Master".into(),
            on_click: click(Workspace::use_glyph_layer_as_master),
        });
    }
    let mut groups = vec![Group::new("", rows)];
    let brace_layers = app.glyph_brace_layers();
    if !brace_layers.is_empty() {
        let brace_items = brace_layers
            .into_iter()
            .map(|row| {
                let edit_layer = row.layer.clone();
                let remove_layer = row.layer;
                let detail = if row.name == format!("{{{}}}", row.coords) {
                    "Brace".into()
                } else {
                    row.coords
                };
                ActionItem {
                    name: row.name,
                    detail,
                    selected: row.editing,
                    on_click: click(move |app| app.edit_glyph_layer(&edit_layer)),
                    action: Some(ActionIcon {
                        icon: "close",
                        label: "Remove Brace Layer".into(),
                        on_click: click(move |app| app.remove_brace_layer(&remove_layer)),
                    }),
                }
            })
            .collect();
        let mut brace_rows = vec![Row::ActionList(brace_items)];
        if brace {
            brace_rows.push(Row::Secondary {
                text: "Remove Active Brace Layer".into(),
                on_click: click(Workspace::remove_active_brace_layer),
            });
        }
        groups.push(Group::new("Brace Layers", brace_rows));
    }
    let glyph = &app.session.glyph_name;
    if let Some(default_address) = app.font.default_layer_address(glyph) {
        let declared_axes = app
            .font
            .project
            .document_smart_component_axes(glyph, &default_address.layer)
            .map(|axes| axes.axes().to_vec())
            .unwrap_or_default();
        if backup && !declared_axes.is_empty() {
            let active_pole = app.session.canonical_address().and_then(|address| {
                app.font
                    .project
                    .document_smart_component_pole(&address.glyph, &address.layer)
            });
            let mut pole_rows = Vec::new();
            for axis in &declared_axes {
                let axis_name = axis.name().to_owned();
                let bottom = axis.bottom_value();
                let top = axis.top_value();
                let default = axis.default_value();
                let current = active_pole
                    .map(|pole| pole.coordinate(axis))
                    .unwrap_or(default);
                let is_default = (current - default).abs() < 1e-6;
                let is_bottom = (current - bottom).abs() < 1e-6 && !is_default;
                let is_top = (current - top).abs() < 1e-6 && !is_default;
                let mut options = vec![
                    "Default".into(),
                    format!("Min ({bottom:.0})"),
                    format!("Max ({top:.0})"),
                ];
                let chosen = if is_default {
                    0
                } else if is_bottom {
                    1
                } else if is_top {
                    2
                } else {
                    options.push(format!("{current:.0}"));
                    3
                };
                pole_rows.push(Row::meta(axis_name.clone()));
                pole_rows.push(Row::Choice {
                    options,
                    chosen,
                    on_pick: Arc::new(move |app, index| match index {
                        0 => app.set_active_layer_smart_pole(&axis_name, None),
                        1 => app.set_active_layer_smart_pole(&axis_name, Some(bottom)),
                        2 => app.set_active_layer_smart_pole(&axis_name, Some(top)),
                        _ => {}
                    }),
                });
            }
            groups.push(Group::new("Layer Pole", pole_rows));
        }

        let mut axis_rows = Vec::new();
        if !declared_axes.is_empty() {
            let axis_items = declared_axes
                .iter()
                .map(|axis| {
                    let name = axis.name().to_owned();
                    let edit_name = name.clone();
                    let delete_name = name.clone();
                    let bottom = axis.bottom_value();
                    let top = axis.top_value();
                    ActionItem {
                        name,
                        detail: format!("{bottom:.0}..{top:.0}"),
                        selected: false,
                        on_click: click(move |app| {
                            app.inspector.smart_axis.name_buf.clone_from(&edit_name);
                            app.inspector.smart_axis.min_buf = format!("{bottom:.0}");
                            app.inspector.smart_axis.max_buf = format!("{top:.0}");
                        }),
                        action: Some(ActionIcon {
                            icon: "close",
                            label: "Remove Smart Axis".into(),
                            on_click: click(move |app| app.remove_smart_axis(&delete_name)),
                        }),
                    }
                })
                .collect();
            axis_rows.push(Row::ActionList(axis_items));
        }
        axis_rows.push(Row::Field {
            caption: "Axis",
            placeholder: "e.g. Width",
            value: app.inspector.smart_axis.name_buf.clone(),
            on_change: Arc::new(|app, value| app.inspector.smart_axis.name_buf = value),
            on_enter: Arc::new(|app, _| app.add_smart_axis_from_bufs()),
        });
        axis_rows.push(Row::FieldRow {
            caption: "",
            fields: [
                TextField::new(
                    "",
                    "Min (0)",
                    app.inspector.smart_axis.min_buf.clone(),
                    |app, value| app.inspector.smart_axis.min_buf = value,
                )
                .on_enter(|app, _| app.add_smart_axis_from_bufs()),
                TextField::new(
                    "",
                    "Max (100)",
                    app.inspector.smart_axis.max_buf.clone(),
                    |app, value| app.inspector.smart_axis.max_buf = value,
                )
                .on_enter(|app, _| app.add_smart_axis_from_bufs()),
            ],
            third: None,
        });
        axis_rows.push(Row::Secondary {
            text: "Add Smart Axis".into(),
            on_click: click(Workspace::add_smart_axis_from_bufs),
        });
        groups.push(Group::new("Smart Axes", axis_rows));
    }
    section_of(app, "Editor Layers", "Layers", groups).mount()
}

fn layer_item(
    name: String,
    editing: bool,
    visible: bool,
    on_eye: impl Fn(&mut Workspace) + Send + Sync + 'static,
    on_name: impl Fn(&mut Workspace) + Send + Sync + 'static,
) -> ActionItem {
    let toggle = if visible { "Hide" } else { "Show" };
    ActionItem {
        action: Some(ActionIcon {
            icon: if visible { "eye-open" } else { "eye-closed" },
            label: format!("{toggle} {name} overlay"),
            on_click: click(on_eye),
        }),
        name,
        detail: String::new(),
        selected: editing,
        on_click: click(on_name),
    }
}

fn icon_command(
    icon: &'static str,
    label: &'static str,
    on_click: fn(&mut Workspace),
) -> recipes::rows::IconCommand {
    recipes::rows::IconCommand {
        icon,
        label,
        shortcut: None,
        enabled: true,
        on_click: click(on_click),
    }
}

/// Masters: a toggleable spatial designspace map or flat list of sources.
pub(crate) fn masters_section(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    use crate::application::widgets::font::designspace_map::{
        DesignspaceMapEvent, DesignspaceMapModel, MapAxis, MapMaster,
    };

    if app.font.project.document_designspace().is_none() && app.font.master_count() < 2 {
        return None;
    }
    let has_axes = !app.font.axes.is_empty();
    let mut rows = Vec::new();

    if has_axes && app.masters_map {
        let axis_count = app.font.axes.len();
        let x_idx = app.masters_map_axes[0].min(axis_count - 1);
        let y_idx = (axis_count > 1).then(|| {
            let candidate = app.masters_map_axes[1].min(axis_count - 1);
            if candidate == x_idx {
                usize::from(x_idx == 0)
            } else {
                candidate
            }
        });

        let make_axis = |index: usize| {
            let ax = &app.font.axes[index];
            MapAxis {
                index,
                tag: ax.tag.clone(),
                min: ax.min,
                max: ax.max,
                current: app.axis_values.get(index).copied().unwrap_or(ax.default),
            }
        };
        let x_axis = make_axis(x_idx);
        let y_axis = y_idx.map(make_axis);
        let normalize = |min: f64, max: f64, val: f64| {
            let span = max - min;
            if span.abs() <= f64::EPSILON {
                0.5
            } else {
                ((val - min) / span).clamp(0.0, 1.0)
            }
        };
        let on_current_slice = |values: &[f64]| {
            app.font.axes.iter().enumerate().all(|(i, ax)| {
                if i == x_idx || Some(i) == y_idx {
                    return true;
                }
                let cur = app.axis_values.get(i).copied().unwrap_or(ax.default);
                let val = values.get(i).copied().unwrap_or(ax.default);
                let tol = ((ax.max - ax.min) * 0.01).max(0.5);
                (cur - val).abs() <= tol
            })
        };

        let current_master = app.font.master_index_at_location(&app.axis_values);
        let masters: Vec<MapMaster> = app
            .font
            .short_master_names()
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let values = app.font.master_axis_values(index);
                let x_val = values
                    .get(x_idx)
                    .copied()
                    .unwrap_or(app.font.axes[x_idx].default);
                let y_val =
                    y_idx.map(|yi| values.get(yi).copied().unwrap_or(app.font.axes[yi].default));
                MapMaster {
                    index,
                    name,
                    nx: normalize(app.font.axes[x_idx].min, app.font.axes[x_idx].max, x_val),
                    ny: y_idx.zip(y_val).map_or(0.5, |(yi, yv)| {
                        normalize(app.font.axes[yi].min, app.font.axes[yi].max, yv)
                    }),
                    x_val,
                    y_val,
                    on_slice: on_current_slice(&values),
                    current: Some(index) == current_master,
                }
            })
            .collect();

        let active_edge = app
            .interpolation_is_active()
            .then(|| app.interpolation_active_map_edge(x_idx, y_idx))
            .flatten();
        let model = DesignspaceMapModel {
            x_axis,
            y_axis,
            masters,
            active_edge,
        };
        rows.push(Row::DesignspaceMap {
            model,
            on_event: Arc::new(move |app, event| match event {
                DesignspaceMapEvent::SelectMaster(index) => {
                    if app.interpolation_is_active() {
                        app.select_interpolation_master(index);
                    } else {
                        app.set_master(index);
                    }
                }
                DesignspaceMapEvent::SetLocation { x, y, commit } => {
                    app.set_axis_pair(x_idx, x, y_idx.zip(y), commit);
                }
            }),
        });

        // For 3+ axis fonts, let the designer pick which two axes form the 2D slice.
        if axis_count > 2 {
            let tags: Vec<String> = app.font.axes.iter().map(|ax| ax.tag.clone()).collect();
            rows.push(Row::Dropdown {
                key: "Masters Map X",
                caption: "X Axis".into(),
                choices: tags.clone(),
                chosen: Some(x_idx),
                on_pick: Arc::new(move |app, picked| {
                    if Some(picked) == y_idx {
                        app.masters_map_axes[1] = x_idx;
                    }
                    app.masters_map_axes[0] = picked;
                }),
            });
            rows.push(Row::Dropdown {
                key: "Masters Map Y",
                caption: "Y Axis".into(),
                choices: tags,
                chosen: y_idx,
                on_pick: Arc::new(move |app, picked| {
                    if picked == x_idx {
                        app.masters_map_axes[0] = y_idx.unwrap_or(0);
                    }
                    app.masters_map_axes[1] = picked;
                }),
            });
        }
    } else {
        let items = app
            .font
            .short_master_names()
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let active = index == app.font.active();
                let select = move |app: &mut Workspace| app.set_master(index);
                if matches!(app.mode, Mode::Editor(_)) && !active {
                    layer_item(
                        name,
                        false,
                        app.reference_layers.contains(&index),
                        move |app| {
                            if !app.reference_layers.remove(&index) {
                                app.reference_layers.insert(index);
                            }
                        },
                        select,
                    )
                } else {
                    ActionItem {
                        name,
                        detail: String::new(),
                        selected: active,
                        on_click: click(select),
                        action: None,
                    }
                }
            })
            .collect();
        rows.push(Row::ActionList(items));
    }

    if has_axes {
        rows.push(Row::Choice {
            options: vec!["Map".into(), "List".into()],
            chosen: usize::from(!app.masters_map),
            on_pick: Arc::new(|app, index| app.masters_map = index == 0),
        });
    }

    Some(section_of(app, "Masters", "Masters", vec![Group::new("", rows)]).mount())
}

/// Axes: one labeled slider per designspace axis.
pub(crate) fn axes_section(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    if app.font.axes.is_empty() {
        return None;
    }
    let axis_position = if app.font.at_master_location(&app.axis_values) {
        AxisPosition::Master
    } else {
        AxisPosition::BetweenMasters
    };
    let masters: Vec<_> = (0..app.font.master_count())
        .map(|index| app.font.master_axis_values(index))
        .collect();
    let size = app.palette.typography.body_size;
    let width = |text: &str| crate::application::widgets::text_label::width(text, size).ceil();
    let label_width = app
        .font
        .axes
        .iter()
        .map(|axis| width(&axis.tag))
        .fold(0.0, f64::max);
    let endpoints = || app.font.axes.iter().flat_map(|axis| [axis.min, axis.max]);
    let digits = endpoints()
        .map(|value| format!("{:.0}", value.abs()).len())
        .fold(3, usize::max);
    let readout = |value: f64| {
        let rounded = value.round_ties_even();
        let sign = if rounded < 0.0 { "-" } else { "" };
        format!("{sign}{:0digits$.0}", rounded.abs())
    };
    let readout_width = endpoints()
        .map(|value| width(&readout(value)))
        .fold(0.0, f64::max);
    let rows = app
        .font
        .axes
        .iter()
        .enumerate()
        .map(|(index, axis)| {
            let value = app.axis_values.get(index).copied().unwrap_or(axis.default);
            Row::Slider {
                caption: axis.tag.clone(),
                min: axis.min,
                max: axis.max,
                value,
                on_change: Arc::new(move |app, value| app.set_axis(index, value)),
                options: SliderOptions {
                    readout: Some(readout(value)),
                    accessibility_name: Some(axis.name.clone()),
                    axis_position: Some(axis_position),
                    columns: Some((label_width, readout_width)),
                    pointer_snap: Some(SliderSnap {
                        values: masters.iter().map(|master| master[index]).collect(),
                        // Keep short-range axes usable between snap targets.
                        tolerance: 10.0_f64.min((axis.max - axis.min) * 0.10),
                    }),
                    ..Default::default()
                },
            }
        })
        .collect::<Vec<_>>();
    let in_editor = matches!(app.mode, Mode::Editor(_)) && !app.collapsed.contains("Axes");
    let mismatch = in_editor
        .then(|| app.font.incompatibility_detail(&app.session.glyph_name))
        .flatten();
    let winding_mismatch = in_editor
        .then(|| app.font.winding_mismatch_detail(&app.session.glyph_name))
        .flatten();
    let kink_detail = in_editor
        .then(|| app.font.interpolation_kink_detail(&app.session.glyph_name))
        .flatten();
    let mut groups = vec![Group::new("", rows)];
    if in_editor && !app.on_active_master() && !app.interpolation_is_active() {
        let coords = app.current_axis_coordinates_label();
        if app.on_active_brace_layer() {
            let name = app
                .active_brace_layer_name()
                .unwrap_or_else(|| format!("{{{coords}}}"));
            groups.push(Group::new(
                "Brace Layer",
                vec![
                    Row::meta(format!("Editing brace layer {name} ({coords})")),
                    Row::Secondary {
                        text: "Remove Brace Layer".into(),
                        on_click: click(Workspace::remove_active_brace_layer),
                    },
                ],
            ));
        } else {
            use crate::application::state::workspace::OffMasterEditMode;
            const OFF_MASTER_MODES: [(&str, OffMasterEditMode); 3] = [
                ("Preview", OffMasterEditMode::ReadOnly),
                ("Auto-Brace", OffMasterEditMode::AutoBrace),
                ("Distribute", OffMasterEditMode::DistributeToMasters),
            ];
            let chosen_mode = OFF_MASTER_MODES
                .iter()
                .position(|(_, mode)| *mode == app.off_master_edit_mode);
            let status = match app.off_master_edit_mode {
                OffMasterEditMode::ReadOnly => {
                    format!("Previewing {coords} · read-only until you add a brace layer or master")
                }
                OffMasterEditMode::AutoBrace => {
                    if app.off_master_editable() {
                        "Drag any point to auto-create a brace layer".into()
                    } else {
                        format!("Previewing {coords} · glyph is not interpolatable here")
                    }
                }
                OffMasterEditMode::DistributeToMasters => {
                    if app.off_master_editable() {
                        app.off_master_distribution_summary()
                            .unwrap_or_else(|| format!("Distributing edits at {coords}"))
                    } else {
                        format!("Previewing {coords} · glyph is not interpolatable here")
                    }
                }
            };
            groups.push(Group::new(
                "Off-Master Location",
                vec![
                    Row::Chips {
                        items: OFF_MASTER_MODES.map(|(caption, _)| caption.into()).into(),
                        chosen: chosen_mode,
                        on_pick: Arc::new(|app, index| {
                            if let Some(&(_, mode)) = OFF_MASTER_MODES.get(index) {
                                app.set_off_master_edit_mode(mode);
                            }
                        }),
                    },
                    Row::meta(status),
                    Row::Primary {
                        text: "Edit Here (Add Brace Layer)".into(),
                        on_click: click(Workspace::add_brace_layer_at_current_location),
                    },
                    Row::Secondary {
                        text: "Add Full Master Here".into(),
                        on_click: click(Workspace::add_master_at_preview),
                    },
                ],
            ));
        }
    }
    if in_editor && app.font.master_count() > 1 {
        groups.push(Group::new(
            "Multi-Master",
            vec![
                Row::Toggle {
                    caption: "Edit Across Masters".into(),
                    checked: app.edit_all_masters,
                    on_toggle: Arc::new(|app, checked| app.edit_all_masters = checked),
                },
                Row::Toggle {
                    caption: "Live Instance Strip".into(),
                    checked: app.live_instance_strip,
                    on_toggle: Arc::new(|app, checked| app.live_instance_strip = checked),
                },
            ],
        ));
    }
    if mismatch.is_some() || winding_mismatch.is_some() || kink_detail.is_some() {
        let mut compat_rows = Vec::new();
        let has_structural_or_winding = mismatch.is_some() || winding_mismatch.is_some();
        if let Some(text) = mismatch {
            compat_rows.push(Row::Prose {
                text,
                tone: Tone::Warning,
            });
            compat_rows.push(
                Row::Secondary {
                    text: "Use Selected Start Point".into(),
                    on_click: click(|app| {
                        app.dispatch(crate::application::command::AppAction::SetStartPoint);
                    }),
                }
                .enabled(app.selected_start_matches_master()),
            );
        }
        if let Some(text) = winding_mismatch {
            compat_rows.push(Row::Prose {
                text,
                tone: Tone::Warning,
            });
        }
        if has_structural_or_winding
            && app
                .font
                .masters_share_contour_count(&app.session.glyph_name)
        {
            compat_rows.push(Row::Secondary {
                text: "Match Contours to Active Master".into(),
                on_click: click(Workspace::command_match_contours_to_active_master),
            });
        }
        if let Some(text) = kink_detail {
            compat_rows.push(Row::Prose {
                text,
                tone: Tone::Warning,
            });
            compat_rows.push(Row::Secondary {
                text: "Fix Interpolation Kinks".into(),
                on_click: click(Workspace::command_fix_interpolation_kinks),
            });
        }
        if has_structural_or_winding {
            compat_rows.push(Row::Secondary {
                text: "Correct Directions (All Masters)".into(),
                on_click: click(Workspace::command_correct_directions_all_masters),
            });
        }
        compat_rows.push(Row::Toggle {
            caption: "Show All Masters".into(),
            checked: app.show_all_masters,
            on_toggle: Arc::new(|app, checked| {
                if app.show_all_masters != checked {
                    app.dispatch(crate::application::command::AppAction::ShowAllMasters);
                }
            }),
        });
        groups.push(Group::new("Compatibility", compat_rows));
    }
    Some(recipes::rows::slider_section(app, "Axes", "Axes", groups).mount())
}

/// Shaping controls share the editor and preview text state.
pub(crate) fn shaping_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use runebender::text::buffer::TextDirection;
    const DIRECTIONS: [(&str, Option<TextDirection>); 4] = [
        ("LTR", Some(TextDirection::LeftToRight)),
        ("RTL", Some(TextDirection::RightToLeft)),
        ("Vertical", Some(TextDirection::TopToBottom)),
        ("Auto", None),
    ];
    const FEATURES: [&str; 5] = ["liga", "rlig", "kern", "mark", "mkmk"];
    const CJK_FEATURES: [&str; 5] = ["vert", "vrt2", "palt", "vpal", "halt"];
    const LOCALES: [(&str, Option<&str>, Option<&str>); 4] = [
        ("Auto", None, None),
        ("Arabic", Some("arab"), Some("ar")),
        ("Urdu", Some("arab"), Some("ur")),
        ("Japanese", Some("kana"), Some("ja")),
    ];
    let mut groups = vec![Group::new(
        "",
        vec![
            Row::field(TextField::new(
                "Preview Text",
                "Preview Text",
                app.preview.preview_text.clone(),
                |app, value| app.preview.preview_text = value,
            )),
            Row::Chips {
                items: DIRECTIONS.map(|(label, _)| label.into()).into(),
                chosen: DIRECTIONS
                    .iter()
                    .position(|(_, direction)| app.text_dir == *direction),
                on_pick: Arc::new(|app, index| app.text_dir = DIRECTIONS[index].1),
            },
            Row::ToggleChips {
                items: FEATURES
                    .map(|tag| {
                        (
                            tag.into(),
                            app.text_feature_overrides.get(tag) != Some(&false),
                        )
                    })
                    .into(),
                on_toggle: Arc::new(|app, index| {
                    let tag = FEATURES[index];
                    if app.text_feature_overrides.get(tag) == Some(&false) {
                        app.text_feature_overrides.remove(tag);
                    } else {
                        app.text_feature_overrides.insert(tag.into(), false);
                    }
                }),
            },
            Row::ToggleChips {
                items: CJK_FEATURES
                    .map(|tag| {
                        (
                            tag.into(),
                            app.text_feature_overrides.get(tag) == Some(&true),
                        )
                    })
                    .into(),
                on_toggle: Arc::new(|app, index| {
                    let tag = CJK_FEATURES[index];
                    if app.text_feature_overrides.get(tag) == Some(&true) {
                        app.text_feature_overrides.remove(tag);
                    } else {
                        app.text_feature_overrides.insert(tag.into(), true);
                    }
                }),
            },
            Row::Chips {
                items: LOCALES.map(|(label, _, _)| label.into()).into(),
                chosen: LOCALES.iter().position(|(_, script, language)| {
                    app.text_script.as_deref() == *script
                        && app.text_language.as_deref() == *language
                }),
                on_pick: Arc::new(|app, index| {
                    let (_, script, language) = LOCALES[index];
                    app.text_script = script.map(str::to_owned);
                    app.text_language = language.map(str::to_owned);
                }),
            },
        ],
    )];
    if matches!(app.mode, Mode::Editor(_)) {
        const CONTEXTS: [(&str, &str); 5] = [
            ("nn·oo", "nn?nn oo?oo"),
            ("HH·OO", "HH?HH OO?OO"),
            ("nn?oo", "nn?oo"),
            ("HH?OO", "HH?OO"),
            ("00?00", "00?00"),
        ];
        let is_arabic = app
            .font
            .index_of(&app.session.glyph_name)
            .and_then(|index| app.font.glyphs.get(index))
            .and_then(|glyph| glyph.codepoint)
            .is_some_and(|ch| !runebender::text::contexts::joining_forms(ch).is_empty());
        let mut labels: Vec<String> = CONTEXTS.iter().map(|(label, _)| (*label).into()).collect();
        let mut templates: Vec<&'static str> = CONTEXTS.iter().map(|(_, tpl)| *tpl).collect();
        if is_arabic {
            labels.push("Arabic".into());
            templates.push("ARABIC");
        }
        groups.push(Group::new(
            "Spacing Context",
            vec![Row::Chips {
                items: labels,
                chosen: None,
                on_pick: Arc::new(move |app, index| {
                    if let Some(&template) = templates.get(index) {
                        app.apply_spacing_context(template);
                    }
                }),
            }],
        ));
    }
    if !app.collapsed.contains("Shaping") {
        let live = app.font.live_layout(&app.axis_values);
        let options = shaping_font_options(app, live.options());
        if !options.rows.is_empty() {
            groups.push(options);
        }
    }
    section_of(app, "Shaping", "Shaping", groups).mount()
}

/// The inspector uses the same live tables as the text tool, including its last good features.
fn shaping_font_options(
    app: &Workspace,
    options: &runebender::text::layout_options::LayoutOptions,
) -> Group {
    let mut rows = Vec::new();
    if !options.systems.is_empty() {
        let mut labels = vec!["Auto".to_owned()];
        let mut settings = vec![(None, None)];
        for system in &options.systems {
            let language = system
                .language
                .map(|tag| tag.to_string().trim_end().to_owned())
                .unwrap_or_else(|| "default".to_owned());
            labels.push(format!(
                "{} / {language}",
                system.script.to_string().trim_end()
            ));
            let (script, language) = system.shaping_options();
            settings.push((Some(script), Some(language)));
        }
        let current = (app.text_script.clone(), app.text_language.clone());
        let chosen = settings
            .iter()
            .position(|value| *value == current)
            .unwrap_or_else(|| {
                // Presets, launch options and restored tabs can specify a BCP 47 locale directly.
                labels.push(format!(
                    "{} / {}",
                    current.0.as_deref().unwrap_or("Auto"),
                    current.1.as_deref().unwrap_or("default")
                ));
                settings.push(current);
                settings.len() - 1
            });
        rows.push(Row::Dropdown {
            key: "Shaping font systems",
            caption: "Script/Lang.".into(),
            choices: labels,
            chosen: Some(chosen),
            on_pick: Arc::new(move |app, index| {
                if let Some(setting) = settings.get(index) {
                    (app.text_script, app.text_language) = setting.clone();
                }
            }),
        });
    }
    let tags: Vec<_> = options.features.iter().map(ToString::to_string).collect();
    if !tags.is_empty() {
        let index = tags
            .iter()
            .position(|tag| Some(tag) == app.panel_shape_feature.as_ref())
            .unwrap_or(0);
        let tag = tags[index].clone();
        rows.push(Row::Dropdown {
            key: "Shaping font features",
            caption: "Feature".into(),
            choices: tags.clone(),
            chosen: Some(index),
            on_pick: Arc::new(move |app, index| app.panel_shape_feature = tags.get(index).cloned()),
        });
        rows.push(Row::Choice {
            options: vec!["Default".into(), "On".into(), "Off".into()],
            chosen: match app.text_feature_overrides.get(&tag) {
                None => 0,
                Some(true) => 1,
                Some(false) => 2,
            },
            on_pick: Arc::new(move |app, index| match index {
                1 | 2 => {
                    app.text_feature_overrides.insert(tag.clone(), index == 1);
                }
                _ => {
                    app.text_feature_overrides.remove(&tag);
                }
            }),
        });
    }
    Group::new("", rows)
}

/// The editor commands in keyboard and reading order, with their inspector icons.
pub(crate) fn transformations_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use crate::application::command::AppAction as A;
    use runebender::font::AlignAxis;

    let commands = super::super::menu_command_grid(
        app,
        [
            (A::FlipHorizontal, "flip-h"),
            (A::FlipVertical, "flip-v"),
            (A::Rotate90, "rot-ccw"),
            (A::RotateRight, "rot-cw"),
            (A::Duplicate, "duplicate"),
            (A::DuplicateRepeat, "duplicate-repeat"),
            (A::RemoveOverlap, "union"),
            (A::BooleanSubtract, "subtract"),
            (A::BooleanIntersect, "intersect"),
            (A::BooleanExclude, "exclude"),
        ],
    );
    let can_edit = app.can_edit_at_current_location();
    let align_row = Row::Chips {
        items: vec![
            "L".into(),
            "CX".into(),
            "R".into(),
            "T".into(),
            "CY".into(),
            "B".into(),
            "Dist H".into(),
            "Dist V".into(),
        ],
        chosen: None,
        on_pick: Arc::new(|app, index| match index {
            0 => app.command_align_selected(AlignAxis::Left),
            1 => app.command_align_selected(AlignAxis::CenterX),
            2 => app.command_align_selected(AlignAxis::Right),
            3 => app.command_align_selected(AlignAxis::Top),
            4 => app.command_align_selected(AlignAxis::CenterY),
            5 => app.command_align_selected(AlignAxis::Bottom),
            6 => app.command_distribute_selected(true),
            7 => app.command_distribute_selected(false),
            _ => {}
        }),
    }
    .enabled(can_edit);
    let transform_row = Row::FieldRow {
        caption: "",
        fields: [
            TextField::new(
                "Rotate °",
                "0",
                app.inspector.rotate_deg_buf.clone(),
                |app, value| app.inspector.rotate_deg_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.rotate_deg_buf = value;
                app.command_rotate_selected_buf();
            }),
            TextField::new(
                "Scale %",
                "100",
                app.inspector.scale_pct_buf.clone(),
                |app, value| app.inspector.scale_pct_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.scale_pct_buf = value;
                app.command_scale_selected_buf();
            }),
        ],
        third: None,
    }
    .enabled(can_edit);
    section_of(
        app,
        "Transformations",
        "Transformations",
        vec![
            Group::new("", vec![commands]),
            Group::new("Align & Distribute", vec![align_row, transform_row]),
        ],
    )
    .mount()
}

/// Curve and outline operations follow GPUI in their own disclosure below
/// geometric transformations.
pub(crate) fn path_operations_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let action = |text, command: fn(&mut Session) -> bool| {
        RowButton::new(text, move |app| app.apply_op(command))
    };
    let rows = vec![
        Row::ButtonRow([
            action("Harmonize", Session::harmonize),
            action("Balance", Session::balance),
        ]),
        Row::ButtonRow([
            action("Optimize", Session::optimize),
            action("Add Extremes", Session::add_extremes),
        ]),
        Row::ButtonRow([
            action("Round Corners", Session::round_corners),
            action("Reverse", Session::reverse),
        ]),
        Row::Secondary {
            text: "Snap to Grid".into(),
            on_click: click(|app| app.apply_op(Session::snap_to_dot_grid)),
        },
        Row::Secondary {
            text: "Open / Close Contour".into(),
            on_click: click(Workspace::command_toggle_contour_open),
        }
        .enabled(app.selected_on_curve_location().is_some()),
        Row::InlineField(
            TextField::new(
                "Slant °",
                "",
                app.inspector.slant_buf.clone(),
                |app, value| app.inspector.slant_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.slant_buf = value;
                app.command_filter_slant();
            }),
        ),
        Row::InlineField(
            TextField::new(
                "Stroke",
                "w[,h,°,pos]",
                app.inspector.stroke_buf.clone(),
                |app, value| app.inspector.stroke_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.stroke_buf = value;
                app.command_expand_stroke();
            }),
        ),
        Row::ButtonRow([
            if app
                .session
                .current_layer()
                .is_some_and(|layer| !layer.contour_strokes().is_empty())
                && app.inspector.stroke_buf.trim().is_empty()
            {
                RowButton::new("Clear Stroke", Workspace::command_clear_live_stroke)
            } else {
                RowButton::new("Live Stroke", Workspace::command_set_live_stroke)
            },
            RowButton::new("Expand Stroke", Workspace::command_expand_stroke),
        ]),
        Row::InlineField(
            TextField::new(
                "Offset ±",
                "",
                app.inspector.offset_buf.clone(),
                |app, value| app.inspector.offset_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.offset_buf = value;
                app.command_filter_offset();
            }),
        ),
        Row::InlineField(
            TextField::new(
                "Extrude d,°",
                "15,30",
                app.inspector.extrude_buf.clone(),
                |app, value| app.inspector.extrude_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.extrude_buf = value;
                app.command_filter_extrude();
            }),
        ),
        Row::InlineField(
            TextField::new(
                "Roughen s,h,v",
                "15,15,10",
                app.inspector.roughen_buf.clone(),
                |app, value| app.inspector.roughen_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.roughen_buf = value;
                app.command_filter_roughen();
            }),
        ),
    ];
    let mut groups = vec![Group::new("", rows)];
    const FIT_CURVE_PRESETS: [(&str, f64); 4] =
        [("55%", 0.55), ("65%", 0.65), ("75%", 0.75), ("85%", 0.85)];
    groups.push(Group::new(
        "Fit Curve",
        vec![
            Row::Chips {
                items: FIT_CURVE_PRESETS.map(|(label, _)| label.into()).into(),
                chosen: None,
                on_pick: Arc::new(|app, index| {
                    if let Some(&(_, fraction)) = FIT_CURVE_PRESETS.get(index) {
                        app.command_fit_curve(fraction);
                    }
                }),
            }
            .enabled(app.can_edit_at_current_location()),
        ],
    ));
    let available_corners: Vec<String> = app
        .font
        .glyphs
        .iter()
        .filter(|g| {
            runebender::font::model::corner_components::is_corner_or_cap_glyph_name(&g.name)
        })
        .map(|g| g.name.clone())
        .collect();
    let attached_corners = app
        .session
        .current_layer()
        .map(|layer| layer.corner_components())
        .unwrap_or_default();
    if !available_corners.is_empty() || !attached_corners.is_empty() {
        use runebender::font::model::corner_components::{CornerAlignment, CornerComponentKind};

        let mut corner_rows = Vec::new();
        if !attached_corners.is_empty() {
            let align_short = |alignment: CornerAlignment| match alignment {
                CornerAlignment::Left => "L",
                CornerAlignment::Right => "R",
                CornerAlignment::Center => "C",
                CornerAlignment::Unaligned => "U",
            };
            let items = attached_corners
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let align = match item.kind {
                        CornerComponentKind::Corner => {
                            format!(" · {}", align_short(item.alignment))
                        }
                        CornerComponentKind::Cap => String::new(),
                    };
                    let flipped = if item.scale.0 < 0.0 { " · flip" } else { "" };
                    ActionItem {
                        name: item.name.clone(),
                        detail: format!(
                            "c{} p{}{align}{flipped}",
                            item.contour_index, item.point_index
                        ),
                        selected: false,
                        on_click: click(move |app| app.flip_corner_component(index)),
                        action: Some(ActionIcon {
                            icon: "close",
                            label: "Remove Corner Component".into(),
                            on_click: click(move |app| app.remove_corner_component(index)),
                        }),
                    }
                })
                .collect();
            corner_rows.push(Row::ActionList(items));

            let corner_entries: Vec<(usize, String)> = attached_corners
                .iter()
                .enumerate()
                .filter(|(_, item)| item.kind == CornerComponentKind::Corner)
                .map(|(index, item)| {
                    (
                        index,
                        format!(
                            "c{} p{} · {}",
                            item.contour_index,
                            item.point_index,
                            align_short(item.alignment)
                        ),
                    )
                })
                .collect();
            match corner_entries.as_slice() {
                [] => {}
                [(index, _)] => {
                    let index = *index;
                    let align_name = match attached_corners[index].alignment {
                        CornerAlignment::Left => "Left",
                        CornerAlignment::Right => "Right",
                        CornerAlignment::Center => "Center",
                        CornerAlignment::Unaligned => "Unaligned",
                    };
                    corner_rows.push(Row::ButtonRow([
                        RowButton::new("Flip Corner", move |app| app.flip_corner_component(index)),
                        RowButton::new(format!("Align · {align_name}"), move |app| {
                            app.cycle_corner_component_alignment(index);
                        }),
                    ]));
                }
                _ => {
                    let indices: Vec<usize> =
                        corner_entries.iter().map(|(index, _)| *index).collect();
                    let labels: Vec<String> =
                        corner_entries.into_iter().map(|(_, text)| text).collect();
                    corner_rows.push(Row::meta("Cycle Alignment".into()));
                    corner_rows.push(Row::Chips {
                        items: labels,
                        chosen: None,
                        on_pick: Arc::new(move |app, picked| {
                            if let Some(&index) = indices.get(picked) {
                                app.cycle_corner_component_alignment(index);
                            }
                        }),
                    });
                }
            }
        }
        if !available_corners.is_empty() && app.selected_on_curve_location().is_some() {
            let choices = available_corners.clone();
            corner_rows.push(Row::Dropdown {
                key: "Attach Corner Component",
                caption: "Attach".into(),
                choices: available_corners,
                chosen: None,
                on_pick: Arc::new(move |app, index| {
                    if let Some(name) = choices.get(index) {
                        app.attach_corner_component_to_selected(name.clone());
                    }
                }),
            });
        }
        if !attached_corners.is_empty() {
            corner_rows.push(Row::Secondary {
                text: "Decompose Corner / Cap".into(),
                on_click: click(Workspace::command_decompose_corner_components),
            });
        }
        if !corner_rows.is_empty() {
            groups.push(Group::new("Corner & Cap", corner_rows));
        }
    }
    section_of(app, "Path Operations", "Path Operations", groups).mount()
}

/// The LSB/RSB text-buffer strings for a session.
pub(crate) fn metric_bufs(session: &Session) -> (String, String) {
    match session.side_bearings() {
        Some(sb) => (format!("{}", sb.lsb), format!("{}", sb.rsb)),
        None => (String::new(), String::new()),
    }
}

/// The selection's position and size about a reference point, also shown when no points are selected.
///
/// The floating canvas card owns live Coordinates editing; this section remains for unit tests.
#[cfg(test)]
pub(crate) fn coordinates_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let positioned = app.inspector.coord_bounds.is_some();
    let bounds = BoundsEditor {
        reference: app.inspector.coord_quadrant,
        on_reference: Workspace::set_coord_reference,
        x: BoundsField::new(&app.inspector.coord_x_buf, positioned, |app, value| {
            app.set_coord(0, value);
        }),
        y: BoundsField::new(&app.inspector.coord_y_buf, positioned, |app, value| {
            app.set_coord(1, value);
        }),
        width: BoundsField::new(
            &app.inspector.coord_w_buf,
            app.can_resize_coords(true),
            |app, value| app.set_coord_size(true, value),
        ),
        height: BoundsField::new(
            &app.inspector.coord_h_buf,
            app.can_resize_coords(false),
            |app, value| app.set_coord_size(false, value),
        ),
    };
    section_of(
        app,
        "Coordinates",
        "Coordinates",
        vec![Group::new("", vec![Row::Bounds(bounds)])],
    )
    .mount()
}

pub(crate) fn curves_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let view = app.view;
    let mut rows = vec![
        Row::ToggleButtons(vec![
            (
                "Comb".into(),
                view.comb,
                Arc::new(|app| app.view.comb = !app.view.comb),
            ),
            (
                "Thickness".into(),
                view.thickness,
                Arc::new(|app| app.view.thickness = !app.view.thickness),
            ),
        ]),
        Row::ToggleButtons(vec![
            (
                "Continuity".into(),
                view.continuity,
                Arc::new(|app| app.view.continuity = !app.view.continuity),
            ),
            (
                "Maintain G2".into(),
                view.maintain_g2,
                Arc::new(|app| app.view.maintain_g2 = !app.view.maintain_g2),
            ),
        ]),
    ];
    let mut extras: Vec<(String, bool, recipes::rows::Click)> = Vec::new();
    if view.comb {
        extras.push((
            "Flip Comb".into(),
            view.comb_flipped,
            Arc::new(|app| app.view.comb_flipped = !app.view.comb_flipped),
        ));
    }
    if view.thickness
        && view.width_mode == runebender::analysis::thickness::Measurement::StrokeWidth
    {
        extras.push((
            "Values".into(),
            !view.hide_width_values,
            Arc::new(|app| app.view.hide_width_values = !app.view.hide_width_values),
        ));
    }
    if !extras.is_empty() {
        rows.push(Row::ToggleButtons(extras));
    }
    if view.thickness {
        use runebender::analysis::thickness::{Measurement, ThicknessField};
        rows.push(Row::Choice {
            options: vec!["Stroke Width".into(), "Ink Thickness".into()],
            chosen: usize::from(view.width_mode == Measurement::InkThickness),
            on_pick: Arc::new(|app, index| {
                app.view.width_mode = if index == 0 {
                    Measurement::StrokeWidth
                } else {
                    Measurement::InkThickness
                };
            }),
        });
        let reference = super::glyph_editor::width_reference(app);
        let window = ThicknessField::RAMP_WINDOW;
        rows.push(Row::ColorScale {
            stops: [0., 0.5, 1.].map(|t| app.palette.thickness_fill(t)),
            labels: [1. - window, 1., 1. + window]
                .map(|factor| format!("{:.0}", reference * factor)),
            span: (view.width_mode == Measurement::StrokeWidth)
                .then(|| ("Measured".into(), app.palette.text)),
        });
    }
    section_of(app, "Curves", "Curves", vec![Group::new("", rows)]).mount()
}

/// Labels for handle and segment lengths, spans, and side bearings.
pub(crate) fn measure_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let view = app.view;
    let rows = vec![
        toggle_row("Color", view.colorize, |app, checked| {
            app.view.colorize = checked;
        }),
        toggle_row("Handles", view.handles, |app, checked| {
            app.view.handles = checked;
        }),
        toggle_row("Segments", view.segments, |app, checked| {
            app.view.segments = checked;
        }),
        toggle_row("Bearings", view.bearings, |app, checked| {
            app.view.bearings = checked;
        }),
        toggle_row("Popcount Sums", view.popcount, |app, checked| {
            app.view.popcount = checked;
        }),
    ];
    section_of(app, "Measure", "Measure", vec![Group::new("", rows)]).mount()
}

/// The UFO's background layer, local guidelines, and a reference glyph to trace against.
pub(crate) fn background_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let editing_bg = app.editing_background_layer();
    let can_edit = app.can_edit_at_current_location();
    let rows = vec![
        toggle_row("Background", app.show_background, |app, checked| {
            app.show_background = checked;
        }),
        toggle_row("Edit Background", editing_bg, |app, checked| {
            if app.editing_background_layer() != checked {
                app.command_toggle_edit_background();
            }
        }),
        toggle_row("Mark Cloud", app.show_mark_cloud, |app, checked| {
            app.show_mark_cloud = checked;
        }),
        Row::Secondary {
            text: "Send to Background".into(),
            on_click: click(Workspace::send_to_background),
        }
        .enabled(!editing_bg),
        Row::ButtonRow([
            RowButton::new("Swap", Workspace::swap_background).enabled(!editing_bg),
            RowButton::new("Clear", Workspace::clear_background),
        ]),
        Row::InlineField(
            TextField::new(
                "Reference",
                "Glyph name",
                app.inspector.reference_buf.clone(),
                |app, value| app.inspector.reference_buf = value,
            )
            .on_enter(|app, value| app.inspector.reference_buf = value),
        ),
    ];
    let mut guide_rows = vec![
        Row::ButtonRow([
            RowButton::new("Add H Guide", |app| {
                app.command_add_local_guideline(true);
            }),
            RowButton::new("Add V Guide", |app| {
                app.command_add_local_guideline(false);
            }),
        ])
        .enabled(can_edit),
    ];
    let local_guides = app
        .session
        .canonical_address()
        .and_then(|address| {
            app.font
                .project
                .document_layer(&address.glyph, &address.layer)
        })
        .map(runebender::font::LayerView::guidelines)
        .unwrap_or_default();
    if !local_guides.is_empty() {
        let items = local_guides
            .iter()
            .enumerate()
            .map(|(index, guide)| {
                let (default_name, detail) = match (guide.x, guide.y) {
                    (None, Some(y)) => ("H Guide".to_owned(), format!("y={y:.0}")),
                    (Some(x), None) => ("V Guide".to_owned(), format!("x={x:.0}")),
                    (Some(x), Some(y)) => (
                        "Angle Guide".to_owned(),
                        format!("{x:.0}, {y:.0} · {:.0}°", guide.angle),
                    ),
                    (None, None) => ("Guide".to_owned(), String::new()),
                };
                ActionItem {
                    name: guide.name.clone().unwrap_or(default_name),
                    detail,
                    selected: false,
                    on_click: click(|_| {}),
                    action: Some(ActionIcon {
                        icon: "close",
                        label: "Remove Guideline".into(),
                        on_click: click(move |app| app.command_remove_local_guideline(index)),
                    }),
                }
            })
            .collect();
        guide_rows.push(Row::ActionList(items));
    }
    section_of(
        app,
        "Background",
        "Background",
        vec![Group::new("", rows), Group::new("Guidelines", guide_rows)],
    )
    .mount()
}

fn toggle_row(caption: &str, checked: bool, on_toggle: fn(&mut Workspace, bool)) -> Row {
    Row::Toggle {
        caption: caption.into(),
        checked,
        on_toggle: Arc::new(on_toggle),
    }
}

pub(crate) fn mark_row(app: &Workspace) -> Row {
    let current = app
        .selected
        .and_then(|index| app.font.glyphs.get(index))
        .and_then(|glyph| glyph.mark.clone());
    Row::MarkSwatches {
        current,
        on_pick: Arc::new(Workspace::set_mark),
    }
}

pub(crate) fn mark_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    section_of(
        app,
        "Mark",
        "Color",
        vec![Group::new("", vec![mark_row(app)])],
    )
    .mount()
}

/// Editable Designspace master management controls for the Font Info Masters tab.
pub(crate) fn designspace_masters_group(app: &Workspace) -> Option<Group> {
    let _ = app.font.project.document_designspace()?;
    let active = app.font.active();
    let count = app.font.master_count();
    let master_rows = vec![
        Row::field(
            TextField::new(
                "New Master",
                "Style name",
                app.inspector.designspace.master_name_buf.clone(),
                |app, value| app.inspector.designspace.master_name_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.designspace.master_name_buf = value;
                app.add_interpolated_master_here();
            }),
        ),
        Row::Secondary {
            text: "Add Interpolated Master Here".into(),
            on_click: click(Workspace::add_interpolated_master_here),
        },
        Row::ButtonRow([
            RowButton::new("Move Up", |app| app.move_active_master(-1)),
            RowButton::new("Move Down", |app| app.move_active_master(1)),
        ])
        .enabled(count > 1),
        Row::Secondary {
            text: "Remove Active Master".into(),
            on_click: click(Workspace::remove_active_master),
        }
        .enabled(count > 1 && active < count),
    ];
    Some(Group::new("Manage Masters", master_rows))
}

/// Editable Designspace named instances for the Font Info Axes & Instances tab.
pub(crate) fn designspace_instances_group(app: &Workspace) -> Option<Group> {
    let ds = app.font.project.document_designspace()?;
    let mut inst_rows = Vec::new();
    let inst_items: Vec<ActionItem> = ds
        .instances()
        .iter()
        .enumerate()
        .map(|(index, instance)| {
            let id = instance.id();
            ActionItem {
                name: instance.display_name().to_owned(),
                detail: String::new(),
                selected: false,
                on_click: click(move |app| app.jump_to_designspace_instance(index)),
                action: Some(ActionIcon {
                    icon: "close",
                    label: "Remove instance".into(),
                    on_click: click(move |app| app.remove_designspace_instance(id)),
                }),
            }
        })
        .collect();
    if !inst_items.is_empty() {
        inst_rows.push(Row::ActionList(inst_items));
    }
    inst_rows.push(Row::field(
        TextField::new(
            "New Instance",
            "Style name",
            app.inspector.designspace.instance_name_buf.clone(),
            |app, value| app.inspector.designspace.instance_name_buf = value,
        )
        .on_enter(|app, value| {
            app.inspector.designspace.instance_name_buf = value;
            app.add_designspace_instance_here();
        }),
    ));
    inst_rows.push(Row::Secondary {
        text: "Add Instance Here".into(),
        on_click: click(Workspace::add_designspace_instance_here),
    });
    Some(Group::new("Named Instances", inst_rows))
}

/// Editable Designspace axis `avar` mappings, `avar2` cross-axis mappings, and bracket rules.
pub(crate) fn designspace_axes_groups(app: &Workspace) -> Option<Vec<Group>> {
    let ds = app.font.project.document_designspace()?;
    let mut groups = Vec::new();
    if !ds.axes().is_empty() {
        let axis_idx = app
            .inspector
            .designspace
            .axis_map_axis
            .min(ds.axes().len() - 1);
        let axis_labels: Vec<String> = ds
            .axes()
            .iter()
            .map(|a| a.coordinates.tag.clone())
            .collect();
        let axis = &ds.axes()[axis_idx];
        let current_map = if app.inspector.designspace.axis_map_buf.is_empty() {
            crate::application::controller::sources::format_axis_map(&axis.coordinates.map)
        } else {
            app.inspector.designspace.axis_map_buf.clone()
        };
        const AVAR_PRESETS: [(&str, &str); 4] = [
            ("Linear", "linear"),
            ("Ease In", "ease_in"),
            ("Ease Out", "ease_out"),
            ("S-Curve", "s_curve"),
        ];
        let chosen_preset = AVAR_PRESETS.iter().position(|&(_, key)| {
            crate::application::controller::sources::avar_preset_map(
                axis.coordinates.min,
                axis.coordinates.max,
                key,
            )
            .is_some_and(|expected| expected == axis.coordinates.map)
        });
        groups.push(Group::new(
            "Axis Mapping (avar)",
            vec![
                Row::Chips {
                    items: axis_labels,
                    chosen: Some(axis_idx),
                    on_pick: Arc::new(|app, index| app.select_designspace_map_axis(index)),
                },
                Row::field(
                    TextField::new("Map", "400=400, 700=650", current_map, |app, value| {
                        app.inspector.designspace.axis_map_buf = value;
                    })
                    .on_enter(Workspace::commit_designspace_axis_map),
                ),
                Row::Chips {
                    items: AVAR_PRESETS.map(|(caption, _)| caption.into()).into(),
                    chosen: chosen_preset,
                    on_pick: Arc::new(move |app, index| {
                        if let Some(&(_, preset)) = AVAR_PRESETS.get(index) {
                            app.apply_avar_preset(axis_idx, preset);
                        }
                    }),
                },
            ],
        ));

        if ds.axes().len() >= 2 || !ds.cross_axis_mappings().is_empty() {
            let mut cross_rows = Vec::new();
            let cross_items: Vec<ActionItem> = ds
                .cross_axis_mappings()
                .iter()
                .enumerate()
                .map(|(index, mapping)| {
                    let input = crate::application::controller::sources::format_canonical_location(
                        &mapping.input,
                        ds.axes(),
                    );
                    let output = crate::application::controller::sources::format_canonical_location(
                        &mapping.output,
                        ds.axes(),
                    );
                    let (name, detail) = match mapping
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                    {
                        Some(description) => {
                            (description.to_owned(), format!("{input} → {output}"))
                        }
                        None => (format!("{input} → {output}"), String::new()),
                    };
                    ActionItem {
                        name,
                        detail,
                        selected: false,
                        on_click: click(|_| {}),
                        action: Some(ActionIcon {
                            icon: "close",
                            label: "Remove cross-axis mapping".into(),
                            on_click: click(move |app| app.remove_cross_axis_mapping(index)),
                        }),
                    }
                })
                .collect();
            if !cross_items.is_empty() {
                cross_rows.push(Row::ActionList(cross_items));
            }
            cross_rows.push(Row::field(
                TextField::new(
                    "Input",
                    "wght=700, wdth=75",
                    app.inspector.designspace.cross_axis_input_buf.clone(),
                    |app, value| app.inspector.designspace.cross_axis_input_buf = value,
                )
                .on_enter(|app, value| {
                    app.inspector.designspace.cross_axis_input_buf = value;
                    app.add_cross_axis_mapping_from_bufs();
                }),
            ));
            cross_rows.push(Row::field(
                TextField::new(
                    "Output",
                    "wght=600",
                    app.inspector.designspace.cross_axis_output_buf.clone(),
                    |app, value| app.inspector.designspace.cross_axis_output_buf = value,
                )
                .on_enter(|app, value| {
                    app.inspector.designspace.cross_axis_output_buf = value;
                    app.add_cross_axis_mapping_from_bufs();
                }),
            ));
            cross_rows.push(Row::Secondary {
                text: "Add Cross-Axis Mapping".into(),
                on_click: click(Workspace::add_cross_axis_mapping_from_bufs),
            });
            groups.push(Group::new("Cross-Axis (avar2)", cross_rows));
        }

        let mut rule_rows = Vec::new();
        let rule_items: Vec<ActionItem> = ds
            .rules()
            .iter()
            .map(|rule| {
                let id = rule.id();
                let label = rule.name.clone().unwrap_or_else(|| {
                    rule.substitutions.first().map_or_else(
                        || "Rule".into(),
                        |s| format!("{} → {}", s.name, s.replacement),
                    )
                });
                let detail = rule
                    .condition_sets
                    .first()
                    .and_then(|set| set.conditions.first())
                    .map(|c| {
                        let lo = c.minimum.map_or_else(|| "..".into(), |v| format!("{v}"));
                        let hi = c.maximum.map_or_else(|| "..".into(), |v| format!("{v}"));
                        format!("{lo}–{hi}")
                    })
                    .unwrap_or_default();
                ActionItem {
                    name: label,
                    detail,
                    selected: false,
                    on_click: click(|_| {}),
                    action: Some(ActionIcon {
                        icon: "close",
                        label: "Remove rule".into(),
                        on_click: click(move |app| app.remove_designspace_rule(id)),
                    }),
                }
            })
            .collect();
        if !rule_items.is_empty() {
            rule_rows.push(Row::ActionList(rule_items));
        }
        rule_rows.push(Row::FieldRow {
            caption: "From · To",
            fields: [
                TextField::new(
                    "From",
                    "dollar",
                    app.inspector.designspace.rule_from_buf.clone(),
                    |app, value| app.inspector.designspace.rule_from_buf = value,
                ),
                TextField::new(
                    "To",
                    "dollar.bold",
                    app.inspector.designspace.rule_to_buf.clone(),
                    |app, value| app.inspector.designspace.rule_to_buf = value,
                ),
            ],
            third: None,
        });
        rule_rows.push(Row::FieldRow {
            caption: "Range (Min · Max)",
            fields: [
                TextField::new(
                    "Min",
                    "min",
                    app.inspector.designspace.rule_min_buf.clone(),
                    |app, value| app.inspector.designspace.rule_min_buf = value,
                ),
                TextField::new(
                    "Max",
                    "max",
                    app.inspector.designspace.rule_max_buf.clone(),
                    |app, value| app.inspector.designspace.rule_max_buf = value,
                ),
            ],
            third: None,
        });
        rule_rows.push(Row::Secondary {
            text: "Add Bracket Rule".into(),
            on_click: click(Workspace::add_designspace_rule),
        });
        groups.push(Group::new("Bracket Rules", rule_rows));
    }

    (!groups.is_empty()).then_some(groups)
}

/// Editable font identification and OS/2 metadata for the Font Info Font tab.
pub(crate) fn font_info_identity_groups(app: &Workspace) -> Vec<Group> {
    use crate::application::state::workspace::FontInfoField as F;
    let info = &app.inspector.font_info;
    let identity_rows = vec![
        Row::field(
            TextField::new(
                "Family",
                "Family name",
                info.family_name.clone(),
                |app, v| {
                    app.inspector.font_info.family_name = v;
                },
            )
            .on_enter(|app, v| app.commit_font_info_field(F::FamilyName, v)),
        ),
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new("Style", "Style name", info.style_name.clone(), |app, v| {
                    app.inspector.font_info.style_name = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::StyleName, v)),
                TextField::new("Version", "1.0", info.version.clone(), |app, v| {
                    app.inspector.font_info.version = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::Version, v)),
            ],
            third: None,
        },
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new("UPM", "1000", info.upm.clone(), |app, v| {
                    app.inspector.font_info.upm = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::Upm, v)),
                TextField::new("Italic", "0", info.italic_angle.clone(), |app, v| {
                    app.inspector.font_info.italic_angle = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::ItalicAngle, v)),
            ],
            third: None,
        },
    ];
    let os2_rows = vec![
        Row::FieldRow {
            caption: "Weight · Width · Vendor",
            fields: [
                TextField::new("Weight", "400", info.weight_class.clone(), |app, v| {
                    app.inspector.font_info.weight_class = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::WeightClass, v)),
                TextField::new("Width", "5", info.width_class.clone(), |app, v| {
                    app.inspector.font_info.width_class = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::WidthClass, v)),
            ],
            third: Some(
                TextField::new("Vendor", "NONE", info.vendor_id.clone(), |app, v| {
                    app.inspector.font_info.vendor_id = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::VendorId, v)),
            ),
        },
        Row::Toggle {
            caption: "Use Typo Metrics (fsSelection bit 7)".into(),
            checked: info.use_typo_metrics,
            on_toggle: Arc::new(Workspace::set_font_info_use_typo_metrics),
        },
    ];
    vec![
        Group::new("Identification", identity_rows),
        Group::new("OS/2", os2_rows),
    ]
}

/// Editable copyright, author, foundry, license, and description fields for the Font Info Font tab.
pub(crate) fn font_info_legal_groups(app: &Workspace) -> Vec<Group> {
    use crate::application::state::workspace::FontInfoField as F;
    let info = &app.inspector.font_info;
    let legal_rows = vec![
        Row::Field {
            caption: "Copyright",
            placeholder: "Copyright notice",
            value: info.copyright.clone(),
            on_change: Arc::new(|app, v| app.inspector.font_info.copyright = v),
            on_enter: Arc::new(|app, v| app.commit_font_info_field(F::Copyright, v)),
        },
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new("Designer", "Designer", info.designer.clone(), |app, v| {
                    app.inspector.font_info.designer = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::Designer, v)),
                TextField::new(
                    "Manufacturer",
                    "Foundry",
                    info.manufacturer.clone(),
                    |app, v| {
                        app.inspector.font_info.manufacturer = v;
                    },
                )
                .on_enter(|app, v| app.commit_font_info_field(F::Manufacturer, v)),
            ],
            third: None,
        },
        Row::Field {
            caption: "Designer URL",
            placeholder: "https://",
            value: info.designer_url.clone(),
            on_change: Arc::new(|app, v| app.inspector.font_info.designer_url = v),
            on_enter: Arc::new(|app, v| app.commit_font_info_field(F::DesignerUrl, v)),
        },
        Row::Field {
            caption: "License",
            placeholder: "OFL-1.1",
            value: info.license.clone(),
            on_change: Arc::new(|app, v| app.inspector.font_info.license = v),
            on_enter: Arc::new(|app, v| app.commit_font_info_field(F::License, v)),
        },
        Row::Field {
            caption: "License URL",
            placeholder: "https://",
            value: info.license_url.clone(),
            on_change: Arc::new(|app, v| app.inspector.font_info.license_url = v),
            on_enter: Arc::new(|app, v| app.commit_font_info_field(F::LicenseUrl, v)),
        },
        Row::Field {
            caption: "Description",
            placeholder: "Font description",
            value: info.description.clone(),
            on_change: Arc::new(|app, v| app.inspector.font_info.description = v),
            on_enter: Arc::new(|app, v| app.commit_font_info_field(F::Description, v)),
        },
    ];
    vec![Group::new("Names & Legal", legal_rows)]
}

/// Editable design and OpenType vertical metrics for the active master.
pub(crate) fn font_master_metrics_groups(app: &Workspace) -> Vec<Group> {
    use crate::application::state::workspace::FontInfoField as F;
    let info = &app.inspector.font_info;
    let design_rows = vec![
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new("Style", "Style name", info.style_name.clone(), |app, v| {
                    app.inspector.font_info.style_name = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::StyleName, v)),
                TextField::new("Italic", "0", info.italic_angle.clone(), |app, v| {
                    app.inspector.font_info.italic_angle = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::ItalicAngle, v)),
            ],
            third: None,
        },
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new("Ascender", "800", info.ascender.clone(), |app, v| {
                    app.inspector.font_info.ascender = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::Ascender, v)),
                TextField::new("Descender", "-200", info.descender.clone(), |app, v| {
                    app.inspector.font_info.descender = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::Descender, v)),
            ],
            third: None,
        },
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new("x-height", "500", info.x_height.clone(), |app, v| {
                    app.inspector.font_info.x_height = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::XHeight, v)),
                TextField::new("Cap", "700", info.cap_height.clone(), |app, v| {
                    app.inspector.font_info.cap_height = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::CapHeight, v)),
            ],
            third: None,
        },
    ];
    let vertical_rows = vec![
        Row::FieldRow {
            caption: "OS/2 Typo",
            fields: [
                TextField::new("Asc", "—", info.typo_asc.clone(), |app, v| {
                    app.inspector.font_info.typo_asc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::TypoAsc, v)),
                TextField::new("Desc", "—", info.typo_desc.clone(), |app, v| {
                    app.inspector.font_info.typo_desc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::TypoDesc, v)),
            ],
            third: None,
        },
        Row::FieldRow {
            caption: "hhea",
            fields: [
                TextField::new("Asc", "—", info.hhea_asc.clone(), |app, v| {
                    app.inspector.font_info.hhea_asc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::HheaAsc, v)),
                TextField::new("Desc", "—", info.hhea_desc.clone(), |app, v| {
                    app.inspector.font_info.hhea_desc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::HheaDesc, v)),
            ],
            third: None,
        },
        Row::FieldRow {
            caption: "OS/2 Win",
            fields: [
                TextField::new("Asc", "—", info.win_asc.clone(), |app, v| {
                    app.inspector.font_info.win_asc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::WinAsc, v)),
                TextField::new("Desc", "—", info.win_desc.clone(), |app, v| {
                    app.inspector.font_info.win_desc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::WinDesc, v)),
            ],
            third: None,
        },
        Row::FieldRow {
            caption: "vhea (CJKV)",
            fields: [
                TextField::new("Asc", "—", info.vhea_asc.clone(), |app, v| {
                    app.inspector.font_info.vhea_asc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::VheaAsc, v)),
                TextField::new("Desc", "—", info.vhea_desc.clone(), |app, v| {
                    app.inspector.font_info.vhea_desc = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::VheaDesc, v)),
            ],
            third: Some(
                TextField::new("Gap", "—", info.vhea_gap.clone(), |app, v| {
                    app.inspector.font_info.vhea_gap = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::VheaGap, v)),
            ),
        },
    ];
    vec![
        Group::new("Design Metrics", design_rows),
        Group::new("Vertical Metrics", vertical_rows),
    ]
}

/// Editable PostScript alignment zones and stem snaps for the active master.
pub(crate) fn font_master_hinting_groups(app: &Workspace) -> Vec<Group> {
    use crate::application::state::workspace::FontInfoField as F;
    let info = &app.inspector.font_info;
    let hinting_rows = vec![
        Row::field(
            TextField::new(
                "Blue Values",
                "-15 0 500 515 700 715",
                info.blue_values.clone(),
                |app, v| app.inspector.font_info.blue_values = v,
            )
            .on_enter(|app, v| app.commit_font_info_field(F::BlueValues, v)),
        ),
        Row::field(
            TextField::new(
                "Other Blues",
                "-250 -235",
                info.other_blues.clone(),
                |app, v| app.inspector.font_info.other_blues = v,
            )
            .on_enter(|app, v| app.commit_font_info_field(F::OtherBlues, v)),
        ),
        Row::FieldRow {
            caption: "Stem Snap (H · V)",
            fields: [
                TextField::new("H", "—", info.stem_snap_h.clone(), |app, v| {
                    app.inspector.font_info.stem_snap_h = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::StemSnapH, v)),
                TextField::new("V", "—", info.stem_snap_v.clone(), |app, v| {
                    app.inspector.font_info.stem_snap_v = v;
                })
                .on_enter(|app, v| app.commit_font_info_field(F::StemSnapV, v)),
            ],
            third: None,
        },
    ];
    vec![Group::new("PostScript Hinting", hinting_rows)]
}

#[cfg(test)]
mod shaping_tests {
    use super::*;
    use crate::application::views::render::panel_resize_tests_support::workspace_for_layout;

    #[test]
    fn font_controls_apply_and_clear_the_registered_system_and_feature() {
        let mut app = workspace_for_layout();
        let live = app.font.live_layout(&app.axis_values);
        let choices = shaping_font_options(&app, live.options());
        let [
            Row::Dropdown {
                choices: systems,
                on_pick: locale,
                ..
            },
            Row::Dropdown {
                choices: tags,
                on_pick: feature,
                ..
            },
            _,
        ] = choices.rows.as_slice()
        else {
            panic!("the core font exposes its layout systems and features");
        };
        let latin = systems
            .iter()
            .position(|name| name == "latn / default")
            .unwrap();
        locale(&mut app, latin);
        assert_eq!(app.text_script.as_deref(), Some("latn"));
        assert_eq!(app.text_language.as_deref(), Some("x-hbsclatn"));
        locale(&mut app, 0);
        assert_eq!((&app.text_script, &app.text_language), (&None, &None));

        let kern = tags.iter().position(|tag| tag == "kern").unwrap();
        feature(&mut app, kern);
        let choices = shaping_font_options(&app, live.options());
        let Row::Choice { on_pick, .. } = choices.rows.last().unwrap() else {
            panic!("the chosen feature offers default, on and off");
        };
        for (index, expected) in [(2, Some(false)), (1, Some(true)), (0, None)] {
            on_pick(&mut app, index);
            assert_eq!(app.text_feature_overrides.get("kern").copied(), expected);
        }
    }
}
