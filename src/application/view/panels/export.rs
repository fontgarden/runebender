// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The native font export inspector, including the last compiler report.

use std::sync::Arc;

use xilem::WidgetView;

use crate::application::design::recipes::{Group, Row, click, panel_group, section_of};
use crate::application::platform::export::{ExportFormat, ExportSettings};
use crate::application::workspace::Workspace;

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
        "Export production names",
        "Production Names",
        settings.compile.production_names,
        |settings, enabled| settings.compile.production_names = enabled,
    ));
    if settings.instance.is_none() {
        rows.push(toggle_row(
            "Export VARC",
            "VARC",
            settings.compile.produce_varc_table,
            |settings, enabled| settings.compile.produce_varc_table = enabled,
        ));
    }
    rows.push(toggle_row(
        "Export Google Fonts QA",
        "Google Fonts QA",
        settings.check_google_fonts,
        |settings, enabled| settings.check_google_fonts = enabled,
    ));
    rows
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

fn toggle_row(
    key: &'static str,
    caption: &str,
    enabled: bool,
    set: fn(&mut ExportSettings, bool),
) -> Row {
    Row::Dropdown {
        key,
        caption: caption.into(),
        choices: vec!["Off".into(), "On".into()],
        chosen: Some(usize::from(enabled)),
        on_pick: Arc::new(move |app, index| set(&mut app.export.settings, index == 1)),
    }
}

fn result_rows(app: &Workspace) -> Option<Group> {
    match app.export.result.as_ref()? {
        Ok(message) => Some(Group::new("Result", vec![Row::Prose(message.clone())])),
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
    panel_group(
        &app.palette,
        section_of(app, "Export Font", "Export Font", groups),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::workspace::AppState;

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
            Row::Dropdown { on_pick: names, .. },
            Row::Dropdown { on_pick: varc, .. },
            Row::Dropdown { on_pick: qa, .. },
        ] = rows.as_slice()
        else {
            panic!("expected export controls")
        };
        format(workspace, 1);
        names(workspace, 0);
        varc(workspace, 1);
        qa(workspace, 1);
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
}
