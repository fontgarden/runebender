// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The image inspector, shown while the picture behind the glyph is selected.

use std::sync::Arc;

use crate::application::design::recipes::{
    Group, Row, click,
    rows::{RowButton, SliderOptions, TextField},
    section_of,
};
use crate::application::controller::features::trace::ImageAdjust;
use crate::application::state::workspace::Workspace;
use runebender::formats::image_trace::TraceProfile;
use xilem::WidgetView;

/// One display adjustment: its name, range, readout and the field it sets.
fn adjust_slider(
    app: &Workspace,
    name: &'static str,
    (min, max): (f64, f64),
    get: fn(&ImageAdjust) -> f64,
    set: fn(&mut ImageAdjust, f64),
) -> Row {
    Row::Slider {
        caption: name.into(),
        min,
        max,
        value: get(&app.image_adjust),
        on_change: Arc::new(move |app, value| set(&mut app.image_adjust, value)),
        options: SliderOptions {
            step: Some(0.01),
            ..Default::default()
        },
    }
}

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut groups = Vec::new();
    if let Some((x, y, height)) = app.image_frame() {
        let locked = app.session.image_locked();
        let shown = |typed: &Option<String>, value: f64| {
            typed.clone().unwrap_or_else(|| format!("{value:.0}"))
        };
        groups.push(Group::new(
            "Placement",
            vec![
                Row::FieldRow {
                    caption: "",
                    fields: [
                        TextField::new(
                            "X",
                            "X",
                            shown(&app.inspector.image_x_buf, x),
                            |app, text| {
                                app.inspector.image_x_buf = Some(text);
                            },
                        )
                        .on_enter(|app, text| {
                            app.inspector.image_x_buf = None;
                            app.set_image_frame(text.trim().parse().ok(), None, None);
                        }),
                        TextField::new(
                            "Y",
                            "Y",
                            shown(&app.inspector.image_y_buf, y),
                            |app, text| {
                                app.inspector.image_y_buf = Some(text);
                            },
                        )
                        .on_enter(|app, text| {
                            app.inspector.image_y_buf = None;
                            app.set_image_frame(None, text.trim().parse().ok(), None);
                        }),
                    ],
                    third: Some(
                        TextField::new(
                            "Height",
                            "Height",
                            shown(&app.inspector.image_height_buf, height),
                            |app, text| app.inspector.image_height_buf = Some(text),
                        )
                        .on_enter(|app, text| {
                            app.inspector.image_height_buf = None;
                            app.set_image_frame(None, None, text.trim().parse().ok());
                        }),
                    ),
                },
                Row::Toggle {
                    caption: "Show".into(),
                    checked: app.show_background,
                    on_toggle: Arc::new(|app, checked| app.show_background = checked),
                },
                Row::Toggle {
                    caption: "Lock".into(),
                    checked: locked,
                    on_toggle: Arc::new(|app, _| {
                        app.apply_op(|session| session.toggle_image_lock());
                    }),
                },
                Row::Quiet {
                    text: "Remove".into(),
                    on_click: click(|app| app.apply_op(|session| session.remove_image())),
                }
                .enabled(!locked),
            ],
        ));

        const PROFILES: [TraceProfile; 3] =
            [TraceProfile::Wild, TraceProfile::Clean, TraceProfile::Photo];
        groups.push(Group::new(
            "Trace",
            vec![
                Row::InlineField(TextField::new(
                    "Threshold",
                    "Auto (0 to 255)",
                    app.inspector.trace_threshold_buf.clone(),
                    |app, text| app.inspector.trace_threshold_buf = text,
                )),
                Row::Dropdown {
                    key: "Image Trace Profile",
                    caption: "Profile".into(),
                    choices: PROFILES.map(|profile| profile.name().into()).into(),
                    chosen: PROFILES
                        .iter()
                        .position(|profile| *profile == app.trace.profile),
                    on_pick: Arc::new(|app, index| app.trace.profile = PROFILES[index]),
                },
                Row::Toggle {
                    caption: "Invert Ink".into(),
                    checked: app.trace.invert,
                    on_toggle: Arc::new(|app, checked| app.trace.invert = checked),
                },
                Row::ButtonRow([
                    RowButton::new("Trace Image", |app| app.command_trace_placed_image(false)),
                    RowButton::new("Trace to Grid", |app| app.command_trace_placed_image(true)),
                ]),
            ],
        ));

        if app.session.image_selected {
            groups.push(Group::new(
                "Display",
                vec![
                    adjust_slider(
                        app,
                        "Brightness",
                        (-1.0, 1.0),
                        |a| a.brightness,
                        |a, v| a.brightness = v,
                    ),
                    adjust_slider(
                        app,
                        "Contrast",
                        (0.0, 2.0),
                        |a| a.contrast,
                        |a, v| a.contrast = v,
                    ),
                    adjust_slider(
                        app,
                        "Saturation",
                        (0.0, 2.0),
                        |a| a.saturation,
                        |a, v| a.saturation = v,
                    ),
                    adjust_slider(
                        app,
                        "Opacity",
                        (0.0, 1.0),
                        |a| a.opacity,
                        |a, v| a.opacity = v,
                    ),
                    Row::Quiet {
                        text: "Reset".into(),
                        on_click: click(|app| app.image_adjust = ImageAdjust::default()),
                    },
                ],
            ));
        }
    }
    section_of(app, "Image", "Image", groups).mount()
}
