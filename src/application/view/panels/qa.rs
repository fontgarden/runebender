// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The preparation checks for the live font and its configured family.

use runebender::analysis::google_fonts::Severity;
use xilem::WidgetView;

use crate::application::design::recipes::{Group, Row, click, section_of};
use crate::application::workspace::Workspace;

pub(crate) fn section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut rows = Vec::new();
    if let Some(build) = &app.font.family_build {
        let filename = build
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config.yaml");
        rows.push(Row::Meta(format!(
            "{filename} · {} sources",
            build.sources.len()
        )));
    }
    if app.jobs.qa.pending.is_some() {
        rows.push(Row::Status {
            text: "Checking Google Fonts requirements…".into(),
            fraction: None,
        });
    } else {
        rows.push(Row::Primary {
            text: "Run QA Checks".into(),
            on_click: click(Workspace::start_google_fonts_qa),
        });
    }
    if let Some((revision, result)) = &app.jobs.qa.report {
        if *revision != app.font.project.document_revision() {
            rows.push(Row::Meta("Results are from an earlier edit".into()));
        }
        match result {
            Ok(report) => {
                let pass = report
                    .findings
                    .iter()
                    .filter(|finding| finding.severity == Severity::Pass)
                    .count();
                let warn = report
                    .findings
                    .iter()
                    .filter(|finding| finding.severity == Severity::Warn)
                    .count();
                let fail = report
                    .findings
                    .iter()
                    .filter(|finding| finding.severity == Severity::Fail)
                    .count();
                rows.push(Row::Meta(format!(
                    "{pass} passed · {warn} warnings · {fail} failed"
                )));
                rows.extend(
                    report
                        .findings
                        .iter()
                        .filter(|finding| {
                            matches!(finding.severity, Severity::Warn | Severity::Fail)
                        })
                        .map(|finding| Row::Meta(finding.message.clone())),
                );
            }
            Err(error) => rows.push(Row::Meta(format!("QA failed: {error}"))),
        }
    }
    section_of(
        app,
        "Google Fonts QA",
        "Google Fonts QA",
        vec![Group::new("", rows)],
    )
}
