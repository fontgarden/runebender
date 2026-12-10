// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The info panel's sections: layers, axes, paths, coordinates, curves, measure, background, marks, and font info.

use std::sync::Arc;

use crate::application::controller::session::Session;
use crate::application::design;
use crate::application::design::recipes::{
    self, BoundsEditor, BoundsField, Group, Row, click,
    rows::{
        ActionIcon, ActionItem, AxisPosition, RowButton, SliderOptions, SliderSnap, TextField,
        Tone, section_of_with_header_height,
    },
    section_of,
};
use crate::application::state::workspace::{Mode, Workspace};

use xilem::WidgetView;

/// The glyph's layers and buttons to switch, overlay, copy, and remove them.
pub(crate) fn layers_section(app: &Workspace) -> Option<impl WidgetView<Workspace> + use<>> {
    if app.font.master_names().len() < 2 && !app.can_manage_glyph_layers() {
        return None;
    }
    let editor = app.can_manage_glyph_layers();
    let mut items = Vec::new();
    if editor {
        for row in app.glyph_layer_rows() {
            let eye_layer = row.layer.clone();
            let edit_layer = row.layer;
            let name = if row.editing && app.font.master_count() > 1 {
                format!(
                    "{} · {}",
                    row.name,
                    if app.on_active_master() {
                        "Editing"
                    } else {
                        "Source"
                    }
                )
            } else {
                row.name
            };
            items.push(layer_item(
                name,
                row.editing,
                row.visible,
                move |app| app.toggle_glyph_layer_visible(&eye_layer),
                move |app| app.edit_glyph_layer(&edit_layer),
            ));
        }
    }
    let active = app.font.active();
    for (index, name) in app.font.short_master_names().into_iter().enumerate() {
        if index == active {
            continue;
        }
        items.push(layer_item(
            name,
            false,
            app.reference_layers.contains(&index),
            move |app| {
                if !app.reference_layers.remove(&index) {
                    app.reference_layers.insert(index);
                }
            },
            move |app| app.set_master(index),
        ));
    }
    let mut rows = vec![Row::ActionList(items)];
    let backup = editor && app.editing_backup_layer();
    if backup {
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
    if editor {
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
        if backup {
            rows.push(Row::Secondary {
                text: "Use as Master".into(),
                on_click: click(Workspace::use_glyph_layer_as_master),
            });
        }
    }
    let key = if matches!(app.mode, Mode::Editor(_)) {
        "Editor Layers"
    } else {
        "Layers"
    };
    Some(section_of(app, key, "Layers", vec![Group::new("", rows)]).mount())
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
        DesignspaceMapEvent, DesignspaceMapModel, MapAxis, MapInstance, MapMaster,
    };

    app.font.project.document_designspace()?;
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

        let active_master = app.font.active();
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
                let y_val = y_idx.map(|yi| {
                    values
                        .get(yi)
                        .copied()
                        .unwrap_or(app.font.axes[yi].default)
                });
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
                    active: index == active_master,
                }
            })
            .collect();

        // Plot named designspace instances that do not sit directly on top of a master.
        let instances: Vec<MapInstance> = app
            .font
            .project
            .instances()
            .iter()
            .filter_map(|(name, loc)| {
                let values: Vec<f64> = app
                    .font
                    .axes
                    .iter()
                    .map(|ax| match loc.get(&ax.name) {
                        Some(&1.0) => ax.max,
                        Some(&-1.0) => ax.min,
                        Some(v) => ax.normalized_to_user(*v),
                        None => ax.default,
                    })
                    .collect();
                let x_val = values[x_idx];
                let y_val = y_idx.map(|yi| values[yi]);
                let nx = normalize(app.font.axes[x_idx].min, app.font.axes[x_idx].max, x_val);
                let ny = y_idx.zip(y_val).map_or(0.5, |(yi, yv)| {
                    normalize(app.font.axes[yi].min, app.font.axes[yi].max, yv)
                });
                let on_master = masters
                    .iter()
                    .any(|m| (m.nx - nx).abs() < 0.01 && (m.ny - ny).abs() < 0.01);
                if on_master {
                    return None;
                }
                Some(MapInstance {
                    name: name.to_string(),
                    nx,
                    ny,
                    x_val,
                    y_val,
                    on_slice: on_current_slice(&values),
                    values,
                })
            })
            .collect();

        let model = DesignspaceMapModel {
            x_axis,
            y_axis,
            masters,
            instances,
            at_active_master: app.font.at_active_master(&app.axis_values),
        };
        rows.push(Row::DesignspaceMap {
            model,
            on_event: Arc::new(move |app, event| match event {
                DesignspaceMapEvent::SelectMaster(index) => app.set_master(index),
                DesignspaceMapEvent::SelectInstance(values) => app.set_axis_location(&values),
                DesignspaceMapEvent::SetLocation { x, y } => {
                    app.set_axis_pair(x_idx, x, y_idx.zip(y));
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
            .map(|(index, name)| ActionItem {
                name,
                detail: String::new(),
                selected: index == app.font.active(),
                on_click: click(move |app| app.set_master(index)),
                action: None,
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
pub(crate) fn axes_section(
    app: &Workspace,
    key: &'static str,
) -> Option<impl WidgetView<Workspace> + use<>> {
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
                    readout: Some(format!("{value:.0}")),
                    accessibility_name: Some(axis.name.clone()),
                    axis_position: Some(axis_position),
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
    let mismatch = (matches!(app.mode, Mode::Editor(_)) && !app.collapsed.contains(key))
        .then(|| app.font.incompatibility_detail(&app.session.glyph_name))
        .flatten();
    let mut groups = vec![Group::new("", rows)];
    if let Some(text) = mismatch {
        let start_point = Row::Secondary {
            text: "Use Selected Start Point".into(),
            on_click: click(|app| {
                app.dispatch(crate::application::command::AppAction::SetStartPoint);
            }),
        }
        .enabled(app.selected_start_matches_master());
        groups.push(Group::new(
            "Incompatible Masters",
            vec![
                Row::Prose {
                    text,
                    tone: Tone::Warning,
                },
                start_point,
            ],
        ));
    }
    Some(section_of(app, key, "Axes", groups).mount())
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
    const LOCALES: [(&str, Option<&str>, Option<&str>); 3] = [
        ("Auto", None, None),
        ("Arabic", Some("arab"), Some("ar")),
        ("Urdu", Some("arab"), Some("ur")),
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
    section_of(
        app,
        "Transformations",
        "Transformations",
        vec![Group::new("", vec![commands])],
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
                "",
                app.inspector.stroke_buf.clone(),
                |app, value| app.inspector.stroke_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.stroke_buf = value;
                app.command_expand_stroke();
            }),
        ),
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
    section_of(
        app,
        "Path Operations",
        "Path Operations",
        vec![Group::new("", rows)],
    )
    .mount()
}

/// The LSB/RSB text-buffer strings for a session.
pub(crate) fn metric_bufs(session: &Session) -> (String, String) {
    match session.side_bearings() {
        Some(sb) => (format!("{}", sb.lsb), format!("{}", sb.rsb)),
        None => (String::new(), String::new()),
    }
}

/// The selection's position and size about a reference point, also shown when no points are selected.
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
        toggle_row("Curvature Comb", view.comb, |app, checked| {
            app.view.comb = checked;
        }),
        toggle_row("Thickness", view.thickness, |app, checked| {
            app.view.thickness = checked;
        }),
        toggle_row("Continuity", view.continuity, |app, checked| {
            app.view.continuity = checked;
        }),
        toggle_row("Maintain G2", view.maintain_g2, |app, checked| {
            app.view.maintain_g2 = checked;
        }),
    ];
    if view.comb {
        rows.push(toggle_row(
            "Flip Comb Side",
            view.comb_flipped,
            |app, checked| app.view.comb_flipped = checked,
        ));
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

/// The UFO's background layer and a reference glyph to trace against.
pub(crate) fn background_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let rows = vec![
        toggle_row("Background", app.show_background, |app, checked| {
            app.show_background = checked;
        }),
        toggle_row("Mark Cloud", app.show_mark_cloud, |app, checked| {
            app.show_mark_cloud = checked;
        }),
        Row::Secondary {
            text: "Send to Background".into(),
            on_click: click(Workspace::send_to_background),
        },
        Row::ButtonRow([
            RowButton::new("Swap", Workspace::swap_background),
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
    section_of(app, "Background", "Background", vec![Group::new("", rows)]).mount()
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

/// The names and design metrics shown when no glyph is picked.
pub(crate) fn font_info_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let rows = app
        .font
        .info_rows()
        .into_iter()
        .take(8)
        .map(|(name, value)| (name.into(), value))
        .collect();
    section_of_with_header_height(
        app,
        "Font info",
        "Font Info",
        vec![Group::new("", vec![Row::KeyValue(rows)])],
        if matches!(app.mode, Mode::Graph) && app.collapsed.contains("Font info") {
            design::node_section_header(&app.palette)
        } else {
            app.palette.layout.row_height
        },
    )
    .mount()
}

/// The typo, hhea, and win metrics.
pub(crate) fn font_advanced_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let rows = app
        .font
        .info_rows()
        .into_iter()
        .skip(8)
        .map(|(name, value)| (name.into(), value))
        .collect();
    section_of(
        app,
        "Advanced",
        "Advanced",
        vec![Group::new("", vec![Row::KeyValue(rows)])],
    )
    .mount()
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
