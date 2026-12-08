// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The live metaball inspector, shown beside the glyph while its tool is active.

use std::sync::Arc;

use crate::application::design::recipes::{
    Group, Row, click,
    rows::{RowButton, SliderDrag, SliderOptions, Tone},
    section_of,
};
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let selected = !app.session.metaballs.selected.is_empty();
    let upm = app.session.metrics.upm;
    let fields = ["X", "Y", "Radius", "Threshold"]
        .into_iter()
        .map(|field| {
            let value = app.session.metaball_slider_value(field);
            let (min, max, step) = match field {
                "X" | "Y" => (-2.0 * upm, 2.0 * upm, 1.0),
                "Radius" => (1.0, upm, 1.0),
                _ => (0.01, 2.0, 0.01),
            };
            let readout = if !selected {
                "—".into()
            } else if matches!(field, "X" | "Y") {
                format!("{value:.0}")
            } else {
                let text = app.session.metaball_value(field);
                if text.is_empty() {
                    "Mixed".into()
                } else {
                    let value = text.parse::<f64>().unwrap_or(value);
                    if field == "Radius" {
                        format!("{value:.0}")
                    } else {
                        format!("{:.0}%", value * 100.0)
                    }
                }
            };
            Row::Slider {
                caption: field.into(),
                min,
                max,
                value,
                on_change: Arc::new(move |app, value| {
                    app.slide_metaball_value(field, value, false);
                }),
                options: SliderOptions {
                    step: Some(step),
                    readout: Some(readout),
                    drag: Some(SliderDrag {
                        on_change: Arc::new(move |app, value| {
                            app.slide_metaball_value(field, value, true);
                        }),
                        on_end: Arc::new(Workspace::finish_metaball_slider),
                    }),
                    ..Default::default()
                },
            }
            .enabled(selected)
        })
        .collect();
    let mut actions = vec![
        Row::Quiet {
            text: "Select All Centers".into(),
            on_click: click(|app| Arc::make_mut(&mut app.session).select_all_metaballs()),
        },
        Row::ButtonRow([
            RowButton::new("Convert to Cubic", |app| {
                app.edit_metaballs(|s| s.collapse_metaballs(false));
            }),
            RowButton::new("Convert to Hyperbezier", |app| {
                app.edit_metaballs(|s| s.collapse_metaballs_to_hyperbezier());
            }),
        ]),
    ];
    actions.extend(app.session.metaballs.error.clone().map(|text| Row::Meta {
        text,
        tone: Tone::Danger,
    }));
    section_of(
        app,
        "Metaballs",
        "Metaballs",
        vec![
            Group::new("Centers", fields),
            Group::new("Outline", actions),
        ],
    )
    .mount()
}
