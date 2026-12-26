// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Profile selection and triage for the live font's QA report.

#![allow(
    dead_code,
    reason = "retained while the Google Fonts QA panel is relocated in the inspector"
)]

use std::collections::HashMap;
use std::sync::Arc;

use runebender::analysis::google_fonts::{Finding, QaProfile, Severity};
use runebender::ui::sidebar::gf_glyphsets;
use xilem::WidgetView;

use crate::application::design::recipes::{DisclosureTone, Group, Row, click, section_of};
use crate::application::state::workspace::{QaSettings, Workspace};

const PROFILES: [QaProfile; 4] = [
    QaProfile::GoogleFonts,
    QaProfile::Universal,
    QaProfile::OpenType,
    QaProfile::Preflight,
];
const SEVERITIES: [(Severity, &str, DisclosureTone); 6] = [
    (Severity::Error, "Error", DisclosureTone::Danger),
    (Severity::Fail, "Fail", DisclosureTone::Danger),
    (Severity::Warn, "Warning", DisclosureTone::Warning),
    (Severity::Info, "Information", DisclosureTone::Neutral),
    (Severity::Pass, "Pass", DisclosureTone::Positive),
    (Severity::Skip, "Skipped", DisclosureTone::Neutral),
];

fn profile_name(profile: QaProfile) -> &'static str {
    match profile {
        QaProfile::GoogleFonts => "Google Fonts",
        QaProfile::Universal => "Universal",
        QaProfile::OpenType => "OpenType",
        QaProfile::Preflight => "Preflight Only",
    }
}

fn profile_row(settings: QaSettings) -> Row {
    Row::Dropdown {
        key: "QA profile",
        caption: "Profile".into(),
        choices: PROFILES
            .map(|profile| profile_name(profile).to_owned())
            .into(),
        chosen: PROFILES
            .iter()
            .position(|profile| *profile == settings.profile),
        on_pick: Arc::new(|app, index| app.jobs.qa.settings.profile = PROFILES[index]),
    }
}

fn glyphset_row(settings: QaSettings) -> Row {
    let sets = gf_glyphsets();
    let chosen = glyphset_choices()
        .position(|(id, _)| id == settings.glyphset)
        .unwrap_or_default();
    Row::Dropdown {
        key: "QA glyphset",
        caption: "Glyphset".into(),
        choices: glyphset_choices()
            .map(|(_, label)| label.to_owned())
            .collect(),
        chosen: Some(chosen),
        on_pick: Arc::new(move |app, index| {
            app.jobs.qa.settings.glyphset = index
                .checked_sub(1)
                .and_then(|index| sets.get(index))
                .map(|set| set.id.as_str());
        }),
    }
}

fn glyphset_choices() -> impl Iterator<Item = (Option<&'static str>, &'static str)> {
    std::iter::once((None, "Auto")).chain(
        gf_glyphsets()
            .iter()
            .map(|set| (Some(set.id.as_str()), set.label.as_str())),
    )
}

fn filter_row(app: &Workspace, findings: &[Finding]) -> Row {
    Row::ToggleChips {
        items: SEVERITIES
            .iter()
            .map(|&(severity, name, _)| {
                let count = findings
                    .iter()
                    .filter(|finding| finding.severity == severity)
                    .count();
                (
                    format!("{name} {count}"),
                    app.jobs.qa.filter.matches(severity),
                )
            })
            .collect(),
        on_toggle: Arc::new(|app, index| {
            if let Some(&(severity, _, _)) = SEVERITIES.get(index) {
                app.jobs.qa.filter.toggle_severity(severity);
            }
        }),
    }
}

fn glyph_links(app: &Workspace, names: &[String], codepoints: &[u32]) -> Vec<Row> {
    resolved_finding_glyphs(app, names, codepoints)
        .into_iter()
        .map(|name| Row::Quiet {
            text: format!("Open {name}"),
            on_click: click(move |app| app.open_glyph_tab(&name)),
        })
        .collect()
}

fn glyph_names_for_codepoints<'a>(app: &'a Workspace, codepoints: &[u32]) -> Vec<&'a str> {
    let project = &app.font.project;
    let Some(source) = project
        .source_id(app.font.active())
        .and_then(|source| project.document_source(source))
        .filter(|_| !codepoints.is_empty())
    else {
        return Vec::new();
    };
    let default_layer = source.default_layer();
    let mut names = HashMap::new();
    for name in project.glyph_names() {
        if let Some(layer) = project.document_layer(name, &default_layer) {
            for codepoint in layer.codepoints().map(u32::from) {
                if codepoints.contains(&codepoint) {
                    names
                        .entry(codepoint)
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some(name));
                }
            }
        }
    }
    let mut resolved = Vec::new();
    for codepoint in codepoints {
        if let Some(&Some(name)) = names.get(codepoint)
            && !resolved.contains(&name)
        {
            resolved.push(name);
        }
    }
    resolved
}

fn finding_details(app: &Workspace, finding: &Finding) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(section) = &finding.section {
        rows.push(Row::meta(section.clone()));
    }
    if let Some(file) = &finding.file {
        rows.push(Row::meta(file.clone()));
    }
    rows.push(Row::body_text(finding.message.clone()));
    if let Some(rationale) = &finding.rationale
        && rationale != &finding.message
    {
        rows.push(Row::meta(rationale.clone()));
    }
    if !finding.codepoints.is_empty() {
        rows.push(Row::meta(
            finding
                .codepoints
                .iter()
                .map(|value| format!("U+{value:04X}"))
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    let target_glyphs = resolved_finding_glyphs(app, &finding.glyphs, &finding.codepoints);
    rows.extend(glyph_links(app, &finding.glyphs, &finding.codepoints));
    let mut manual_suggestions = Vec::new();
    for op in &finding.suggested_operations {
        let font_scoped = match op.as_str() {
            "sync_vertical_metrics" => Some("Sync Vertical Metrics (GF)"),
            "sync_nbsp_width" => Some("Sync nbspace Width"),
            _ => None,
        };
        if let Some(label) = font_scoped {
            let op_name = op.clone();
            rows.push(Row::Secondary {
                text: format!("Fix: {label}"),
                on_click: click(move |app| {
                    app.apply_qa_remediation(&op_name, Vec::new());
                }),
            });
            continue;
        }
        let auto_label = match op.as_str() {
            "add_extrema" => Some("Add Extrema"),
            "correct_contour_direction" => Some("Correct Direction"),
            "remove_overlaps" => Some("Remove Overlaps"),
            "fix_compatibility" => Some("Fix Compatibility"),
            "fix_interpolation_kinks" => Some("Fix Interpolation Kinks"),
            "tidy_contours" => Some("Tidy Contours"),
            "round_coordinates" => Some("Round Coordinates"),
            _ => None,
        };
        if let Some(label) = auto_label
            && !target_glyphs.is_empty()
        {
            let op_name = op.clone();
            let glyphs = target_glyphs.clone();
            let count = glyphs.len();
            rows.push(Row::Secondary {
                text: format!("Fix: {label} ({count})"),
                on_click: click(move |app| {
                    app.apply_qa_remediation(&op_name, glyphs.clone());
                }),
            });
        } else {
            manual_suggestions.push(op.replace('_', " "));
        }
    }
    if !manual_suggestions.is_empty() {
        rows.push(Row::meta(format!(
            "Suggested fix: {}",
            manual_suggestions.join(", ")
        )));
    }
    rows
}

fn resolved_finding_glyphs(app: &Workspace, names: &[String], codepoints: &[u32]) -> Vec<String> {
    let mut resolved: Vec<String> = names
        .iter()
        .filter(|name| app.font.index_of(name).is_some())
        .cloned()
        .collect();
    if resolved.is_empty() {
        resolved = glyph_names_for_codepoints(app, codepoints)
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
    }
    resolved
}

fn finding_row(app: &Workspace, index: usize, finding: &Finding) -> Row {
    let (_, severity, tone) = SEVERITIES
        .iter()
        .find(|(severity, _, _)| *severity == finding.severity)
        .copied()
        .expect("all QA severities have a UI label and tone");
    let open = app.jobs.qa.expanded_finding == Some(index);
    Row::Disclosure {
        label: format!("{severity} · {}", finding.id),
        tone,
        open,
        on_toggle: click(move |app| {
            let expanded = &mut app.jobs.qa.expanded_finding;
            *expanded = (*expanded != Some(index)).then_some(index);
        }),
        rows: if open {
            finding_details(app, finding)
        } else {
            Vec::new()
        },
    }
}

fn result_rows(app: &Workspace) -> Option<Vec<Row>> {
    let completed = app.jobs.qa.report.as_ref()?;
    let name = profile_name(completed.settings.profile);
    let glyphset = glyphset_choices()
        .find_map(|(id, label)| (id == completed.settings.glyphset).then_some(label))
        .unwrap_or("Auto");
    let mut rows = vec![Row::meta(format!("{name} · {glyphset}"))];
    if completed.revision != app.font.project.document_revision() {
        rows.push(Row::meta("Results are from an earlier edit".into()));
    }
    match &completed.result {
        Ok(report) => {
            rows.push(filter_row(app, &report.findings));
            let visible = report
                .findings
                .iter()
                .enumerate()
                .filter(|(_, finding)| app.jobs.qa.filter.matches(finding.severity))
                .map(|(index, finding)| finding_row(app, index, finding));
            let first = rows.len();
            rows.extend(visible);
            if rows.len() == first {
                rows.push(Row::meta("No matching results".into()));
            }
        }
        Err(error) => rows.push(Row::body_text(format!("QA failed: {error}"))),
    }
    Some(rows)
}

pub(crate) fn section(
    app: &Workspace,
) -> crate::application::design::recipes::PanelSection<impl WidgetView<Workspace> + use<>> {
    let mut rows = Vec::new();
    if let Some(build) = &app.font.family_build {
        let filename = build
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config.yaml");
        rows.push(Row::meta(format!(
            "{filename} · {} sources",
            build.sources.len()
        )));
        if build.sources.len() > 1 {
            let choices = build
                .sources
                .iter()
                .map(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("source")
                        .to_owned()
                })
                .collect();
            rows.push(Row::Dropdown {
                key: "Family Source",
                caption: "Source".into(),
                choices,
                chosen: app.font.family_source_index(),
                on_pick: Arc::new(|app, index| {
                    app.switch_family_source(index);
                }),
            });
        }
    }
    rows.extend([
        profile_row(app.jobs.qa.settings),
        glyphset_row(app.jobs.qa.settings),
    ]);
    if let Some(job) = &app.jobs.qa.pending {
        rows.push(Row::Status {
            text: format!("Checking {}…", profile_name(job.settings.profile)),
            fraction: None,
        });
    } else {
        rows.push(Row::Primary {
            text: "Run QA Checks".into(),
            on_click: click(Workspace::start_google_fonts_qa),
        });
    }
    let mut groups = vec![Group::new("", rows)];
    groups.extend(result_rows(app).map(|rows| Group::new("Results", rows)));
    groups.push(Group::new(
        "Quick Font Fixes",
        vec![
            Row::Secondary {
                text: "Sync Vertical Metrics (GF)".into(),
                on_click: click(|app| {
                    app.apply_qa_remediation("sync_vertical_metrics", Vec::new());
                }),
            },
            Row::Secondary {
                text: "Sync nbspace Width".into(),
                on_click: click(|app| {
                    app.apply_qa_remediation("sync_nbsp_width", Vec::new());
                }),
            },
            Row::Secondary {
                text: "Round All Coordinates".into(),
                on_click: click(|app| {
                    app.apply_qa_remediation("round_coordinates", Vec::new());
                }),
            },
        ],
    ));
    section_of(app, "Google Fonts QA", "QA", groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::state::workspace::{AppState, Mode};

    #[test]
    fn severity_chips_filter_independently() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        let Row::ToggleChips { items, on_toggle } = filter_row(workspace, &[]) else {
            panic!("expected severity toggles");
        };
        assert_eq!(
            items.iter().map(|(_, active)| *active).collect::<Vec<_>>(),
            [true, true, true, false, false, false]
        );
        on_toggle(workspace, 2);
        on_toggle(workspace, 3);
        assert!(workspace.jobs.qa.filter.matches(Severity::Fail));
        assert!(workspace.jobs.qa.filter.matches(Severity::Info));
        assert!(!workspace.jobs.qa.filter.matches(Severity::Warn));
        assert!(!workspace.jobs.qa.filter.matches(Severity::Pass));
    }

    #[test]
    fn choosing_a_glyphset_captures_its_id_and_can_return_to_auto() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        let Row::Dropdown { on_pick, .. } = glyphset_row(workspace.jobs.qa.settings) else {
            panic!("expected a glyphset dropdown");
        };
        on_pick(workspace, 1);
        assert_eq!(
            workspace.jobs.qa.settings.glyphset,
            Some(gf_glyphsets()[0].id.as_str())
        );
        on_pick(workspace, 0);
        assert_eq!(workspace.jobs.qa.settings.glyphset, None);
    }

    #[test]
    fn a_finding_opens_only_existing_glyphs_and_reuses_their_tabs() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        let names = ["absent.qa.glyph".into(), "A".into()];
        let links = glyph_links(workspace, &names, &[]);
        let [Row::Quiet { text, on_click }] = links.as_slice() else {
            panic!("expected one glyph link");
        };
        assert_eq!(text, "Open A");
        on_click(workspace);
        assert_eq!(workspace.session.glyph_name, "A");
        assert!(matches!(workspace.mode, Mode::Editor(_)));
        let count = workspace.tabs.len();
        on_click(workspace);
        assert_eq!(workspace.tabs.len(), count);
    }

    #[test]
    fn a_codepoint_only_finding_opens_a_secondary_unicode_mapping() {
        let mut app = AppState::open(None);
        let workspace = app.workspace.as_mut().unwrap();
        assert!(workspace.font.set_glyph_codepoints("A", &[vec!['A', '一']]));
        let links = glyph_links(workspace, &[], &[u32::from('一'), 0x10FFFF]);
        let [Row::Quiet { text, on_click }] = links.as_slice() else {
            panic!("expected only the mapped glyph link");
        };
        assert_eq!(text, "Open A");
        on_click(workspace);
        assert_eq!(workspace.session.glyph_name, "A");
    }
}
