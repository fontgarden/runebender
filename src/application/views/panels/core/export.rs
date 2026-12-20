// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The native font export inspector, including the last compiler report.

use std::sync::Arc;

use xilem::WidgetView;

use crate::application::design::recipes::{Group, Row, click, section_of};
use crate::application::services::export::{ExportFormat, ExportSettings};
use crate::application::state::workspace::Workspace;

const HOI_PRECISION_PRESETS: [(&str, f64); 3] = [
    ("Fine (0.1 u)", 0.1),
    ("Standard (0.25 u)", 0.25),
    ("Compact (0.5 u)", 0.5),
];

fn settings_rows(app: &Workspace) -> Vec<Row> {
    let settings = &app.export.settings;
    let mut rows = vec![Row::Dropdown {
        key: "Export format",
        caption: "Format".into(),
        choices: ExportFormat::ALL
            .map(|format| format!("{} (.{})", format.name(), format.extension()))
            .into(),
        chosen: ExportFormat::ALL
            .iter()
            .position(|&format| format == settings.format),
        on_pick: Arc::new(|app, index| app.export.settings.format = ExportFormat::ALL[index]),
    }];
    rows.extend(instance_row(app));
    rows.push(toggle_row(
        "Production Names",
        settings.compile.production_names,
        |settings, enabled| settings.compile.production_names = enabled,
    ));
    if settings.instance.is_none() {
        rows.push(toggle_row(
            "VARC",
            settings.compile.produce_varc_table,
            |settings, enabled| settings.compile.produce_varc_table = enabled,
        ));
    }
    rows.push(toggle_row(
        "Google Fonts QA",
        settings.check_google_fonts,
        |settings, enabled| settings.check_google_fonts = enabled,
    ));
    rows.extend(hoi_precision_rows(app));
    rows
}

fn hoi_precision_rows(app: &Workspace) -> Vec<Row> {
    let settings = &app.export.settings;
    if settings.instance.is_some()
        || app
            .font
            .project
            .hoi_trajectories()
            .unwrap_or_default()
            .is_empty()
    {
        return Vec::new();
    }
    let chosen = HOI_PRECISION_PRESETS
        .iter()
        .position(|(_, tolerance)| (settings.hoi_tolerance - *tolerance).abs() <= 1e-6);
    vec![
        Row::meta("HOI Precision".into()),
        Row::Chips {
            items: HOI_PRECISION_PRESETS
                .map(|(caption, _)| caption.into())
                .into(),
            chosen,
            on_pick: Arc::new(|app, index| {
                if let Some(&(_, tolerance)) = HOI_PRECISION_PRESETS.get(index) {
                    app.export.settings.hoi_tolerance = tolerance;
                }
            }),
        },
    ]
}

fn instance_row(app: &Workspace) -> Option<Row> {
    let designspace = app.font.project.document_designspace()?;
    let instances = designspace.instances();
    let mut choices = vec!["Variable Font".into()];
    let mut selectors = vec![None];
    for instance in instances {
        let display_name = instance.display_name();
        let unique = |selector: &str| {
            instances
                .iter()
                .filter(|other| {
                    other.display_name() == selector || other.name.as_deref() == Some(selector)
                })
                .take(2)
                .count()
                == 1
        };
        let (selector, label) = if unique(display_name) {
            (display_name, display_name.to_owned())
        } else {
            let Some(name) = instance.name.as_deref().filter(|name| unique(name)) else {
                continue;
            };
            (name, format!("{display_name} · {name}"))
        };
        choices.push(label);
        selectors.push(Some(selector.to_owned()));
    }
    (choices.len() > 1).then(|| Row::Dropdown {
        key: "Export instance",
        caption: "Instance".into(),
        choices,
        chosen: selectors
            .iter()
            .position(|selector| selector == &app.export.settings.instance),
        on_pick: Arc::new(move |app, index| {
            app.export.settings.instance.clone_from(&selectors[index]);
        }),
    })
}

fn toggle_row(caption: &str, enabled: bool, set: fn(&mut ExportSettings, bool)) -> Row {
    Row::Toggle {
        caption: caption.into(),
        checked: enabled,
        on_toggle: Arc::new(move |app, checked| set(&mut app.export.settings, checked)),
    }
}

fn result_rows(app: &Workspace) -> Option<Group> {
    match app.export.result.as_ref()? {
        Ok(message) => Some(Group::new("Result", vec![Row::body_text(message.clone())])),
        Err(report) => Some(Group::new(
            "Diagnostics",
            vec![
                Row::SelectableText(report.clone()),
                Row::Secondary {
                    text: "Copy Diagnostics".into(),
                    on_click: click(Workspace::copy_export_diagnostics),
                },
            ],
        )),
    }
}

pub(crate) fn panel(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut rows = settings_rows(app);
    if app.jobs.export_job.is_some() {
        rows.push(Row::Status {
            text: "Exporting…".into(),
            fraction: None,
        });
    } else {
        rows.push(Row::Primary {
            text: "Choose Destination…".into(),
            on_click: click(Workspace::choose_export_destination),
        });
    }
    rows.push(Row::Quiet {
        text: "Close Export".into(),
        on_click: click(Workspace::close_export),
    });
    let mut groups = vec![Group::new("", rows)];
    groups.extend(result_rows(app));
    section_of(app, "Export Font", "Export Font", groups).mount()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::state::workspace::AppState;

    #[test]
    fn native_export_controls_update_the_compiler_settings() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        assert_eq!(workspace.export.settings.format.extension(), "ttf");
        assert!(workspace.export.settings.compile.production_names);
        assert!(!workspace.export.settings.compile.produce_varc_table);

        let rows = settings_rows(workspace);
        let [
            Row::Dropdown {
                on_pick: format, ..
            },
            Row::Toggle {
                on_toggle: names, ..
            },
            Row::Toggle {
                on_toggle: varc, ..
            },
            Row::Toggle { on_toggle: qa, .. },
        ] = rows.as_slice()
        else {
            panic!("expected export controls")
        };
        format(workspace, 1);
        names(workspace, false);
        varc(workspace, true);
        qa(workspace, true);
        assert!(workspace.export.settings.check_google_fonts);
        assert_eq!(workspace.export.settings.format.extension(), "woff2");
        assert!(!workspace.export.settings.compile.production_names);
        assert!(workspace.export.settings.compile.produce_varc_table);
    }

    #[test]
    fn native_export_can_select_a_named_static_instance() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = AppState::open(Some(&source));
        let workspace = app.workspace.as_mut().unwrap();
        let Row::Dropdown {
            choices,
            chosen,
            on_pick,
            ..
        } = instance_row(workspace).unwrap()
        else {
            panic!("expected a named instance selector");
        };
        assert_eq!(chosen, Some(0));
        let medium = choices
            .iter()
            .position(|choice| choice == "Medium")
            .unwrap();
        on_pick(workspace, medium);
        assert_eq!(
            workspace.export.settings.instance.as_deref(),
            Some("Medium")
        );
        on_pick(workspace, 0);
        assert!(workspace.export.settings.instance.is_none());
    }

    #[test]
    fn native_export_shows_hoi_precision_chips_when_trajectories_exist() {
        use crate::application::state::workspace::Tool;
        use runebender::font::hoi::HoiCurvePreset;

        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/font-sources/variable-fonts/HOIShapes/HOIShapes.designspace");
        let mut app = AppState::open(Some(&source));
        let workspace = app.workspace.as_mut().unwrap();
        assert!(
            hoi_precision_rows(workspace).is_empty(),
            "fonts without HOI trajectories hide precision chips"
        );

        let box_index = workspace.font.index_of("box").unwrap();
        workspace.open_glyph(box_index);
        workspace.select_tool(Tool::Interpolation);
        workspace.set_interpolation_interval(0);
        workspace.apply_hoi_curve_preset(HoiCurvePreset::ArcCw);

        let Some(Row::Chips {
            items,
            chosen,
            on_pick,
        }) = settings_rows(workspace)
            .into_iter()
            .find(|row| matches!(row, Row::Chips { .. }))
        else {
            panic!("expected HOI precision chips once trajectories exist");
        };
        assert_eq!(
            items,
            ["Fine (0.1 u)", "Standard (0.25 u)", "Compact (0.5 u)"],
            "HOI precision chips match expected presets"
        );
        assert_eq!(chosen, Some(1), "Standard (0.25 u) is selected by default");

        on_pick(workspace, 0);
        assert!(
            (workspace.export.settings.hoi_tolerance - 0.1).abs() <= 1e-9,
            "Fine chip sets 0.1 u tolerance"
        );
        on_pick(workspace, 2);
        assert!(
            (workspace.export.settings.hoi_tolerance - 0.5).abs() <= 1e-9,
            "Compact chip sets 0.5 u tolerance"
        );

        workspace.export.settings.instance = Some("Regular".into());
        assert!(
            hoi_precision_rows(workspace).is_empty(),
            "static instance exports hide variable HOI precision chips"
        );
    }
}
