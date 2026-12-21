// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Scoped interpolation controls built from the shared panel vocabulary.

use crate::application::controller::features::interpolation::InterpolationEvent;
use crate::application::design::recipes::rows::{Group, Row, RowButton, click, section_of};
use crate::application::state::workspace::{Tool, Workspace};
use runebender::font::hoi::HoiCurvePreset;
use runebender::font::model::hoi_trajectories::HoiEasing;
use std::sync::Arc;
use xilem::WidgetView;

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut groups = Vec::new();
    match (app.interpolation_intervals(), app.interpolation_canvas()) {
        (Ok(intervals), Ok(canvas)) => {
            let active_index = app.interpolation_interval_index(&intervals);
            let multi_axis = intervals
                .first()
                .is_some_and(|first| intervals.iter().any(|span| span.axis != first.axis));
            let interval_label = |span: &runebender::font::hoi::HoiInterval| {
                let ds_axis = app
                    .font
                    .project
                    .document_designspace()
                    .and_then(|ds| ds.axes().iter().find(|axis| axis.id() == span.axis));
                let tag = ds_axis.map_or(span.axis_name.as_str(), |axis| {
                    axis.coordinates.tag.as_str()
                });
                let lo = ds_axis.map_or(span.lower_location, |axis| {
                    axis.coordinates.design_to_user(span.lower_location)
                });
                let hi = ds_axis.map_or(span.upper_location, |axis| {
                    axis.coordinates.design_to_user(span.upper_location)
                });
                let orth = app
                    .font
                    .project
                    .hoi_interval_orthogonal_user_coords(span)
                    .unwrap_or_default();
                let mut label = if multi_axis || !orth.is_empty() {
                    format!("{tag} · {:.0} – {:.0}", lo.round(), hi.round())
                } else {
                    format!("{:.0} – {:.0}", lo.round(), hi.round())
                };
                if !orth.is_empty() {
                    let suffix = orth
                        .iter()
                        .map(|(orth_tag, val)| format!("{orth_tag} {:.0}", val.round()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    label.push_str(&format!(" ({suffix})"));
                }
                label
            };
            let choices: Vec<String> = intervals.iter().map(interval_label).collect();
            let interval_row = if choices.len() > 1 {
                Row::Dropdown {
                    key: "HOI Interval",
                    caption: String::new(),
                    choices,
                    chosen: Some(active_index),
                    on_pick: Arc::new(Workspace::set_interpolation_interval),
                }
            } else {
                Row::meta(
                    choices
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| canvas.interval.axis_name.clone()),
                )
            };
            let play_row = Row::Secondary {
                text: if app.interpolation.playing {
                    "Pause".into()
                } else {
                    "Play Loop".into()
                },
                on_click: click(Workspace::toggle_interpolation_playback),
            };
            groups.push(Group::new("", vec![interval_row, play_row]));

            let mut view_rows = vec![Row::ToggleChips {
                items: vec![
                    ("All Paths".into(), app.interpolation.show_all_paths),
                    ("Linear".into(), app.interpolation.show_linear_ghost),
                    ("Steps".into(), app.interpolation.show_steps),
                    ("Fill".into(), canvas.preview_only),
                    ("Export".into(), app.interpolation.compare),
                ],
                on_toggle: Arc::new(|app, index| match index {
                    0 => app.interpolation.show_all_paths = !app.interpolation.show_all_paths,
                    1 => app.interpolation.show_linear_ghost = !app.interpolation.show_linear_ghost,
                    2 => app.interpolation.show_steps = !app.interpolation.show_steps,
                    3 => {
                        app.set_interpolation_preview(usize::from(!app.interpolation.preview_only));
                    }
                    4 => app.interpolation.compare = !app.interpolation.compare,
                    _ => {}
                }),
            }];
            if app.interpolation.compare {
                view_rows.push(Row::meta(canvas.comparison_status.clone()));
            }
            groups.push(Group::new("View", view_rows));

            if !canvas.preview_only {
                let easings = [
                    HoiEasing::Linear,
                    HoiEasing::EaseIn,
                    HoiEasing::EaseOut,
                    HoiEasing::EaseInOut,
                ];
                let chosen = easings.iter().position(|easing| {
                    !canvas.selected.is_empty()
                        && canvas
                            .selected
                            .iter()
                            .all(|&index| canvas.connections[index].record.easing == *easing)
                });
                let curved_count = canvas
                    .connections
                    .iter()
                    .filter(|connection| connection.is_curved())
                    .count();
                let summary = if canvas.selected.is_empty() {
                    format!("{curved_count} curved · drag any node on outline")
                } else {
                    format!(
                        "{} of {} selected · {curved_count} curved",
                        canvas.selected.len(),
                        canvas.connections.len()
                    )
                };
                let total = app.font_hoi_trajectory_count();
                let mut trajectory_rows = vec![Row::meta(summary)];
                if total > curved_count {
                    trajectory_rows.push(Row::meta(format!(
                        "{curved_count} curved here · {total} in font"
                    )));
                }
                trajectory_rows.push(Row::Chips {
                    items: vec![
                        "Linear".into(),
                        "Ease In".into(),
                        "Ease Out".into(),
                        "Ease In/Out".into(),
                    ],
                    chosen,
                    on_pick: Arc::new(move |app, index| {
                        app.ease_interpolation(easings[index]);
                    }),
                });
                trajectory_rows.push(Row::ButtonRow([
                    RowButton::new("Select Curved", |app| {
                        app.interpolation_event(InterpolationEvent::SelectCurved);
                    }),
                    RowButton::new("Reset", |app| {
                        app.interpolation_event(InterpolationEvent::Reset);
                    }),
                ]));
                groups.push(Group::new("Trajectories", trajectory_rows));

                let presets = HoiCurvePreset::ALL;
                groups.push(Group::new(
                    "Shape Presets",
                    vec![Row::Chips {
                        items: presets
                            .iter()
                            .map(|preset| preset.label().to_owned())
                            .collect(),
                        chosen: None,
                        on_pick: Arc::new(move |app, index| {
                            app.apply_hoi_curve_preset(presets[index]);
                        }),
                    }],
                ));
            }
        }
        (_, Err(error)) | (Err(error), _) => {
            groups.push(Group::new("", vec![Row::body_text(error)]));
        }
    }
    groups.push(Group::new(
        "",
        vec![Row::Primary {
            text: "Done".into(),
            on_click: click(|app| app.select_tool(Tool::Select)),
        }],
    ));
    section_of(app, "Interpolation", "Interpolation", groups).mount()
}
