// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Scoped interpolation controls built from the shared panel vocabulary.

use crate::application::controller::features::interpolation::InterpolationEvent;
use crate::application::design::recipes::rows::{Group, Row, SliderOptions, click, section_of};
use crate::application::state::workspace::{Tool, Workspace};
use runebender::font::model::hoi_trajectories::HoiEasing;
use std::sync::Arc;
use xilem::WidgetView;

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut groups = Vec::new();
    match (app.interpolation_intervals(), app.interpolation_canvas()) {
        (Ok(intervals), Ok(canvas)) => {
            let active_index = app.interpolation_interval_index(&intervals);
            let mut axes: Vec<(runebender::font::model::designspace::AxisId, String)> = Vec::new();
            for span in &intervals {
                if !axes.iter().any(|(id, _)| *id == span.axis) {
                    axes.push((span.axis, span.axis_name.clone()));
                }
            }
            let active_axis = canvas.interval.axis;
            let visible_indices: Vec<usize> = intervals
                .iter()
                .enumerate()
                .filter(|(_, span)| span.axis == active_axis)
                .map(|(index, _)| index)
                .collect();
            let labels = visible_indices
                .iter()
                .map(|&index| {
                    let span = &intervals[index];
                    let name = |layer: &runebender::font::variable::LayerId| {
                        let source = app.font.project.document_source(layer.source);
                        let label = source
                            .map(|source| source.name().to_owned())
                            .unwrap_or_default();
                        if source.is_some_and(|source| source.default_layer().name != layer.name) {
                            format!("{label} / {}", layer.name)
                        } else {
                            label
                        }
                    };
                    if axes.len() > 1 {
                        format!("{} - {}", name(&span.lower), name(&span.upper))
                    } else {
                        format!("{} to {}", name(&span.lower), name(&span.upper))
                    }
                })
                .collect();
            let chosen_visible = visible_indices
                .iter()
                .position(|&index| index == active_index);
            let mut interval_rows = Vec::new();
            if axes.len() > 1 {
                let axis_first_indices: Vec<usize> = axes
                    .iter()
                    .map(|(axis_id, _)| {
                        intervals
                            .iter()
                            .position(|span| span.axis == *axis_id)
                            .unwrap_or(0)
                    })
                    .collect();
                let chosen_axis = axes.iter().position(|(axis_id, _)| *axis_id == active_axis);
                interval_rows.push(Row::Chips {
                    items: axes.iter().map(|(_, name)| name.clone()).collect(),
                    chosen: chosen_axis,
                    on_pick: Arc::new(move |app, index| {
                        if let Some(&target) = axis_first_indices.get(index) {
                            app.set_interpolation_interval(target);
                        }
                    }),
                });
            } else {
                interval_rows.push(Row::meta(canvas.interval.axis_name.clone()));
            }
            interval_rows.push(Row::Picker {
                choices: labels,
                chosen: chosen_visible,
                on_pick: Arc::new(move |app, index| {
                    if let Some(&target) = visible_indices.get(index) {
                        app.set_interpolation_interval(target);
                    }
                }),
            });
            groups.push(Group::new("Interval", interval_rows));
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
            let progress = app.interpolation.progress * 100.0;
            groups.push(Group::new(
                "Preview",
                vec![
                    Row::Choice {
                        options: vec!["Edit Paths".into(), "Preview".into()],
                        chosen: usize::from(canvas.preview_only),
                        on_pick: Arc::new(Workspace::set_interpolation_preview),
                    },
                    Row::Slider {
                        options: SliderOptions {
                            readout: Some(format!("{progress:.0}%")),
                            ..Default::default()
                        },
                        caption: "Progress".into(),
                        min: 0.0,
                        max: 100.0,
                        value: progress,
                        on_change: Arc::new(Workspace::scrub_interpolation),
                    },
                    Row::Choice {
                        options: vec!["Exact".into(), "Compare Export".into()],
                        chosen: usize::from(app.interpolation.compare),
                        on_pick: Arc::new(|app, index| app.interpolation.compare = index == 1),
                    },
                    Row::meta(canvas.comparison_status.clone()),
                    Row::meta("Endpoint drawings locked".into()),
                ],
            ));
            if !canvas.preview_only {
                groups.push(Group::new(
                    "Selected Paths",
                    vec![
                        Row::meta(format!(
                            "{} of {} selected",
                            canvas.selected.len(),
                            canvas.connections.len()
                        )),
                        Row::Chips {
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
                        },
                        Row::Secondary {
                            text: "Reset Selected".into(),
                            on_click: click(|app| {
                                app.interpolation_event(InterpolationEvent::Reset);
                            }),
                        },
                        Row::Quiet {
                            text: "Select All Paths".into(),
                            on_click: click(|app| {
                                app.interpolation_event(InterpolationEvent::SelectAll);
                            }),
                        },
                    ],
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
