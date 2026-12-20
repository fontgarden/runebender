// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The font-wide Dimensions, Kerning, Groups, Compare, and Features sections, plus the editor's Related section.

use std::sync::Arc;

use crate::application::design::recipes::{
    Group, Row, click,
    rows::{ActionIcon, ActionItem, RowButton, TextAreaSize, TextField, Tone},
    section_of,
};
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

/// Dimensions: the narrowest stem and bar of the reference glyphs.
pub(crate) fn dimensions_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use runebender::analysis::dimensions::{REFERENCE_GLYPHS, stem_and_bar_project};
    let source = app.font.project.source_id(app.font.active());
    let fmt = |value: Option<i64>| value.map_or_else(|| "–".into(), |value| value.to_string());
    let pairs: Vec<_> = REFERENCE_GLYPHS
        .iter()
        .filter_map(|name| {
            let (stem, bar) = source.map_or((None, None), |source| {
                stem_and_bar_project(&app.font.project, source, name)
            });
            (stem.is_some() || bar.is_some()).then(|| {
                (
                    (*name).to_owned(),
                    format!("stem {} · bar {}", fmt(stem), fmt(bar)),
                )
            })
        })
        .collect();
    let row = if pairs.is_empty() {
        Row::meta("No reference glyphs with straight stems".into())
    } else {
        Row::KeyValue(pairs)
    };
    section_of(
        app,
        "Dimensions",
        "Dimensions",
        vec![Group::new("", vec![row])],
    )
    .mount()
}

const KERN_PAGE_SIZE: usize = 50;
const GROUP_PAGE_SIZE: usize = 20;
const GROUP_MEMBER_PREVIEW: usize = 24;
const MAX_FEATURE_DIAGNOSTICS: usize = 12;

fn short_kern_name(name: &str) -> String {
    name.strip_prefix("public.kern1.")
        .or_else(|| name.strip_prefix("public.kern2."))
        .map(|group| format!("@{group}"))
        .unwrap_or_else(|| name.to_owned())
}

fn short_kern_name_for_side(name: &str, prefix: &str) -> String {
    name.strip_prefix(prefix)
        .map(|group| format!("@{group}"))
        .unwrap_or_else(|| name.to_owned())
}

fn matches_kern_participant(raw: &str, short: &str, term: &str) -> bool {
    short.to_lowercase().contains(term) || raw.to_lowercase().contains(term)
}

fn matches_kern_filter(
    first_raw: &str,
    second_raw: &str,
    first_short: &str,
    second_short: &str,
    filter: &str,
) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let mut terms = filter.split_whitespace();
    let Some(first_term) = terms.next() else {
        return true;
    };
    let Some(second_term) = terms.next() else {
        return matches_kern_participant(first_raw, first_short, first_term)
            || matches_kern_participant(second_raw, second_short, first_term);
    };
    if !matches_kern_participant(first_raw, first_short, first_term)
        || !matches_kern_participant(second_raw, second_short, second_term)
    {
        return false;
    }
    terms.all(|term| {
        matches_kern_participant(first_raw, first_short, term)
            || matches_kern_participant(second_raw, second_short, term)
    })
}

fn matches_group_filter(full: &str, short: &str, members: &[String], filter: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let display = format!("@{short}").to_lowercase();
    display.contains(&filter)
        || full.to_lowercase().contains(&filter)
        || members
            .iter()
            .any(|member| member.to_lowercase().contains(&filter))
}

fn page_bounds(
    total: usize,
    page_size: usize,
    requested_page: usize,
) -> (usize, usize, usize, usize) {
    let page_count = total.div_ceil(page_size).max(1);
    let page = requested_page.min(page_count - 1);
    let start = page * page_size;
    let end = (start + page_size).min(total);
    (page, page_count, start, end)
}

/// Kerning: filter, Exceptions toggle, pair editor, paginated pair list, pair queue, and hygiene.
pub(crate) fn kerning_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    if app.collapsed.contains("Kerning") {
        return section_of(app, "Kerning", "Kerning", Vec::new()).mount();
    }
    let filter = app.inspector.kern_filter_buf.trim().to_lowercase();
    let exceptions_only = app.inspector.kern_exceptions_only;
    let metadata = app.font.font_metadata();
    let raw_kerning = metadata.raw_kerning();
    let groups = metadata.groups();
    // Map each glyph to its left (`public.kern1.*`) and right (`public.kern2.*`) kerning group.
    let mut kern1_of: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    let mut kern2_of: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for (group_name, members) in groups {
        if group_name.starts_with("public.kern1.") {
            for member in members {
                kern1_of
                    .entry(member.as_str())
                    .or_insert(group_name.as_str());
            }
        } else if group_name.starts_with("public.kern2.") {
            for member in members {
                kern2_of
                    .entry(member.as_str())
                    .or_insert(group_name.as_str());
            }
        }
    }
    let is_exception = |first: &str, second: &str| -> bool {
        let first_is_group = first.starts_with("public.kern1.");
        let second_is_group = second.starts_with("public.kern2.");
        if first_is_group && second_is_group {
            return false;
        }
        let g1 = if first_is_group {
            Some(first)
        } else {
            kern1_of.get(first).copied()
        };
        let g2 = if second_is_group {
            Some(second)
        } else {
            kern2_of.get(second).copied()
        };
        // A glyph-specific pair is an exception when any broader group pair exists for it.
        if let (Some(g1), Some(g2)) = (g1, g2)
            && raw_kerning
                .get(g1)
                .is_some_and(|seconds| seconds.contains_key(g2))
        {
            return true;
        }
        if !first_is_group
            && let Some(g1) = g1
            && raw_kerning
                .get(g1)
                .is_some_and(|seconds| seconds.contains_key(second))
        {
            return true;
        }
        if !second_is_group
            && let Some(g2) = g2
            && raw_kerning
                .get(first)
                .is_some_and(|seconds| seconds.contains_key(g2))
        {
            return true;
        }
        false
    };

    let mut matched: Vec<(&str, &str, f64, bool)> = Vec::new();
    let mut total_pairs = 0_usize;
    let mut exception_count = 0_usize;
    for (first, seconds) in &raw_kerning {
        let first_short = short_kern_name(first);
        for (second, value) in seconds.iter() {
            total_pairs += 1;
            let exception = is_exception(first, second);
            if exception {
                exception_count += 1;
            }
            if exceptions_only && !exception {
                continue;
            }
            if !filter.is_empty() {
                let second_short = short_kern_name(second);
                if !matches_kern_filter(first, second, &first_short, &second_short, &filter) {
                    continue;
                }
            }
            matched.push((first.as_str(), second.as_str(), *value, exception));
        }
    }

    let matched_count = matched.len();
    let (page, page_count, start, end) =
        page_bounds(matched_count, KERN_PAGE_SIZE, app.inspector.kern_page);
    let pairs = matched[start..end]
        .iter()
        .map(|&(first, second, value, exception)| {
            let name = format!("{} · {}", short_kern_name(first), short_kern_name(second));
            let detail = if exception {
                format!("{value:.0} · exc")
            } else {
                format!("{value:.0}")
            };
            let first_edit = short_kern_name_for_side(first, "public.kern1.");
            let second_edit = short_kern_name_for_side(second, "public.kern2.");
            let delete_first = first.to_owned();
            let delete_second = second.to_owned();
            ActionItem {
                name,
                detail,
                on_click: click(move |app| {
                    app.inspector.kern_first_buf.clone_from(&first_edit);
                    app.inspector.kern_second_buf.clone_from(&second_edit);
                    app.inspector.kern_value_buf = value.to_string();
                }),
                selected: false,
                action: Some(ActionIcon {
                    icon: "close",
                    label: "Delete Kerning Pair".into(),
                    on_click: click(move |app| app.delete_kern_pair(&delete_first, &delete_second)),
                }),
            }
        })
        .collect::<Vec<_>>();
    let mut rows = vec![
        Row::field(TextField::new(
            "",
            "Filter pairs · A V or @A",
            app.inspector.kern_filter_buf.clone(),
            |app, value| {
                app.inspector.kern_filter_buf = value;
                app.inspector.kern_page = 0;
            },
        )),
        Row::Toggle {
            caption: format!("Exceptions only ({exception_count})"),
            checked: exceptions_only,
            on_toggle: Arc::new(|app, checked| {
                app.inspector.kern_exceptions_only = checked;
                app.inspector.kern_page = 0;
            }),
        },
        Row::FieldRow {
            caption: "",
            fields: [
                TextField::new(
                    "",
                    "First",
                    app.inspector.kern_first_buf.clone(),
                    |app, value| app.inspector.kern_first_buf = value,
                )
                .on_enter(|app, _| app.set_kern_pair_from_bufs()),
                TextField::new(
                    "",
                    "Second",
                    app.inspector.kern_second_buf.clone(),
                    |app, value| app.inspector.kern_second_buf = value,
                )
                .on_enter(|app, _| app.set_kern_pair_from_bufs()),
            ],
            third: Some(
                TextField::new(
                    "",
                    "Value",
                    app.inspector.kern_value_buf.clone(),
                    |app, value| app.inspector.kern_value_buf = value,
                )
                .on_enter(|app, _| app.set_kern_pair_from_bufs()),
            ),
        },
    ];
    if !pairs.is_empty() {
        rows.push(Row::ActionList(pairs));
    }
    if page_count > 1 {
        let prev_page = page.saturating_sub(1);
        let next_page = (page + 1).min(page_count - 1);
        rows.push(Row::ButtonRow([
            RowButton::new("Previous", move |app| {
                app.inspector.kern_page = prev_page;
            })
            .enabled(page > 0),
            RowButton::new("Next", move |app| {
                app.inspector.kern_page = next_page;
            })
            .enabled(page + 1 < page_count),
        ]));
    }
    let filtered = !filter.is_empty() || exceptions_only;
    let pair_noun = if matched_count == 1 { "pair" } else { "pairs" };
    let mut summary = if page_count > 1 {
        format!(
            "Showing {}–{} of {matched_count} {pair_noun} · Page {}/{page_count}",
            start + 1,
            end,
            page + 1
        )
    } else if filtered {
        format!("{matched_count} of {total_pairs} pairs")
    } else {
        format!("{matched_count} {pair_noun}")
    };
    if filtered && page_count > 1 {
        summary.push_str(&format!(" ({total_pairs} total)"));
    }
    if exception_count > 0 {
        let exc_noun = if exception_count == 1 {
            "exception"
        } else {
            "exceptions"
        };
        summary.push_str(&format!(" · {exception_count} {exc_noun}"));
    }
    rows.push(Row::meta(summary));

    let queue = runebender::analysis::kerning_audit::default_kerning_pair_queue(&app.font.project);
    let has_queue = !queue.is_empty();
    let queue_status = if has_queue {
        let index = app.inspector.kerning_queue_index % queue.len();
        let pair = &queue[index];
        let pair_label = if pair.first.chars().count() == 1 && pair.second.chars().count() == 1 {
            format!("{}{}", pair.first, pair.second)
        } else {
            format!("{} {}", pair.first, pair.second)
        };
        format!("{pair_label} · {} / {}", index + 1, queue.len())
    } else {
        "No curated pairs in this font".into()
    };
    let queue_group = Group::new(
        "Pair Queue",
        vec![
            Row::meta(queue_status),
            Row::ButtonRow([
                RowButton::new("Prev", |app| app.kerning_queue_step(-1)).enabled(queue.len() > 1),
                RowButton::new("Next", |app| app.kerning_queue_step(1)).enabled(queue.len() > 1),
            ]),
            Row::Secondary {
                text: "Open Pair in Text".into(),
                on_click: click(Workspace::kerning_queue_open_in_text),
            }
            .enabled(has_queue),
        ],
    );

    let mut hygiene_rows = vec![Row::Secondary {
        text: "Audit Kerning".into(),
        on_click: click(Workspace::command_audit_kerning),
    }];
    if let Some(note) = app.inspector.kerning_audit_note.clone() {
        hygiene_rows.push(Row::meta(note));
    }
    hygiene_rows.push(Row::ButtonRow([
        RowButton::new("Compress", Workspace::command_compress_redundant_kerning),
        RowButton::new("Purge Zeros", Workspace::command_purge_zero_kerning),
    ]));
    let hygiene_group = Group::new("Kerning Hygiene", hygiene_rows);

    section_of(
        app,
        "Kerning",
        "Kerning",
        vec![Group::new("", rows), queue_group, hygiene_group],
    )
    .mount()
}

/// Groups: a creation field, filter, paginated kerning groups, and expandable members.
pub(crate) fn groups_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    if app.collapsed.contains("Groups") {
        return section_of(app, "Groups", "Groups", Vec::new()).mount();
    }
    let filter = app.inspector.group_filter_buf.trim().to_owned();
    let mut header_rows = vec![
        Row::field(
            TextField::new(
                "",
                "New group · o or |o",
                app.inspector.group_name_buf.clone(),
                |app, value| app.inspector.group_name_buf = value,
            )
            .on_enter(|app, value| {
                app.inspector.group_name_buf = value;
                app.new_group_from_buf();
            }),
        ),
        Row::field(TextField::new(
            "",
            "Filter groups or glyphs",
            app.inspector.group_filter_buf.clone(),
            |app, value| {
                app.inspector.group_filter_buf = value;
                app.inspector.group_page = 0;
            },
        )),
    ];
    let all_kerning_groups: Vec<(&str, &str, bool, &Vec<String>)> = app
        .font
        .font_metadata()
        .groups()
        .iter()
        .filter_map(|(full, members)| {
            let name = full.as_str();
            if let Some(short) = name.strip_prefix("public.kern1.") {
                Some((name, short, true, members))
            } else {
                name.strip_prefix("public.kern2.")
                    .map(|short| (name, short, false, members))
            }
        })
        .collect();
    let total_groups = all_kerning_groups.len();
    let matched: Vec<_> = all_kerning_groups
        .into_iter()
        .filter(|&(full, short, _, members)| matches_group_filter(full, short, members, &filter))
        .collect();
    let matched_count = matched.len();
    let (page, page_count, start, end) =
        page_bounds(matched_count, GROUP_PAGE_SIZE, app.inspector.group_page);

    if total_groups > 0 {
        let group_noun = if matched_count == 1 {
            "group"
        } else {
            "groups"
        };
        let summary = if page_count > 1 {
            if filter.is_empty() {
                format!(
                    "Showing {}–{} of {matched_count} {group_noun} · Page {}/{page_count}",
                    start + 1,
                    end,
                    page + 1
                )
            } else {
                format!(
                    "Showing {}–{} of {matched_count} {group_noun} · Page {}/{page_count} ({total_groups} total)",
                    start + 1,
                    end,
                    page + 1
                )
            }
        } else if filter.is_empty() {
            format!("{matched_count} {group_noun}")
        } else {
            format!("{matched_count} of {total_groups} groups")
        };
        header_rows.push(Row::meta(summary));
    }
    if page_count > 1 {
        let prev_page = page.saturating_sub(1);
        let next_page = (page + 1).min(page_count - 1);
        header_rows.push(Row::ButtonRow([
            RowButton::new("Previous", move |app| {
                app.inspector.group_page = prev_page;
            })
            .enabled(page > 0),
            RowButton::new("Next", move |app| {
                app.inspector.group_page = next_page;
            })
            .enabled(page + 1 < page_count),
        ]));
    }
    if matched_count > 0 {
        header_rows.push(Row::meta("Click a member to remove it.".into()));
    }

    let mut groups = vec![Group::new("", header_rows)];
    for &(name, short, left, members) in &matched[start..end] {
        let full_name = name.to_owned();
        let short_name = short.to_owned();
        let expanded = app.inspector.expanded_groups.contains(name);
        let visible_len = if expanded {
            members.len()
        } else {
            members.len().min(GROUP_MEMBER_PREVIEW)
        };
        let names: Vec<String> = members[..visible_len].to_vec();
        let remove_group = full_name.clone();
        let mut rows = vec![
            Row::body_text(format!("@{short} · {}", if left { "L" } else { "R" })),
            Row::Chips {
                items: names.clone(),
                chosen: None,
                on_pick: Arc::new(move |app, index| {
                    app.remove_from_group(&remove_group, &names[index]);
                }),
            },
        ];
        if members.len() > GROUP_MEMBER_PREVIEW {
            let toggle_group = full_name;
            let text = if expanded {
                "Show fewer".into()
            } else {
                format!("Show all {} members", members.len())
            };
            rows.push(Row::Quiet {
                text,
                on_click: click(move |app| {
                    if !app.inspector.expanded_groups.remove(&toggle_group) {
                        app.inspector.expanded_groups.insert(toggle_group.clone());
                    }
                }),
            });
        }
        rows.push(Row::Quiet {
            text: "Add Selection".into(),
            on_click: click(move |app| app.add_selection_to_group(left, &short_name)),
        });
        groups.push(Group::new("", rows));
    }
    section_of(app, "Groups", "Groups", groups).mount()
}

/// One vertical metric off canonical source information.
type Pick = fn(&runebender::font::model::font_info::CanonicalFontMetrics) -> Option<f64>;

/// Compare: each other master against the active one.
pub(crate) fn compare_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let masters = app.font.master_count();
    if masters < 2 || app.collapsed.contains("Compare") {
        return section_of(
            app,
            "Compare",
            "Compare",
            vec![Group::new(
                "",
                vec![Row::meta("One master · nothing to compare".into())],
            )],
        )
        .mount();
    }
    let active = app.font.active();
    let reference_info = app
        .font
        .font_info_at(active)
        .expect("the active source has canonical font information");
    let pair_count = |index| {
        app.font
            .font_metadata_at(index)
            .map_or(0, |metadata| metadata.kerning_pairs().count())
    };
    let metric = |index, pick: Pick| {
        app.font
            .font_info_at(index)
            .and_then(|info| pick(&info.metrics))
            .unwrap_or(0.0)
    };
    let mut groups: Vec<_> = (0..masters)
        .filter(|&i| i != active)
        .filter_map(|i| {
            let (glyph_count, missing, advance_diffs) = app.font.source_geometry_comparison(i)?;
            let mut diffs: Vec<&str> = Vec::new();
            let checks: [(&str, Pick); 4] = [
                ("asc", |fi| fi.ascender),
                ("desc", |fi| fi.descender),
                ("xh", |fi| fi.x_height),
                ("cap", |fi| fi.cap_height),
            ];
            for (tag, pick) in checks {
                if (metric(i, pick) - pick(&reference_info.metrics).unwrap_or(0.0)).abs() > 0.5 {
                    diffs.push(tag);
                }
            }
            Some(Group::new("", vec![
                Row::body_text(format!("{} vs {}", app.font.master_name(i), app.font.master_name(active))),
                Row::meta(format!(
                    "{glyph_count} glyphs · {missing} missing · {advance_diffs} advance diffs · kerning {} vs {}{}",
                    pair_count(i),
                    pair_count(active),
                    if diffs.is_empty() {
                        String::new()
                    } else {
                        format!(" · metrics differ: {}", diffs.join(", "))
                    },
                )),
            ]))
        }).collect();
    let names: Vec<_> = app.font.incompatible_names().map(str::to_owned).collect();
    let incompatible = names.len();
    let mut rows = vec![Row::Meta {
        text: format!("{incompatible} structurally incompatible glyph(s)"),
        tone: if incompatible == 0 {
            Tone::Neutral
        } else {
            Tone::Warning
        },
    }];
    match names.as_slice() {
        [] => {}
        [glyph] => {
            let glyph = glyph.clone();
            rows.push(Row::Secondary {
                text: format!("Compare {glyph}"),
                on_click: click(move |app| app.inspect_incompatible_glyph(&glyph)),
            });
        }
        _ => rows.push(Row::Dropdown {
            key: "Compare Incompatible Glyphs",
            caption: "Glyph".into(),
            choices: names.clone(),
            chosen: None,
            on_pick: Arc::new(move |app, index| {
                if let Some(glyph) = names.get(index) {
                    app.inspect_incompatible_glyph(glyph);
                }
            }),
        }),
    }
    groups.push(Group::new("", rows));
    section_of(app, "Compare", "Compare", groups).mount()
}

/// Features: an editable draft with generators and explicit Apply, Revert, and Check commands.
pub(crate) fn features_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use runebender::text::feature_diagnostics::FeatureDiagnosticSeverity;

    let mut rows = vec![
        Row::TextArea {
            caption: "OpenType Feature Code",
            value: app.inspector.features_buf.clone(),
            size: TextAreaSize::Editor,
            on_change: Arc::new(Workspace::edit_features),
        },
        Row::ButtonRow([
            RowButton::new("Generate", Workspace::generate_features),
            RowButton::new("Generate Joining", Workspace::generate_joining_features),
        ]),
        Row::ButtonRow([
            RowButton::new("Check", Workspace::check_features),
            RowButton::new("Revert", Workspace::revert_features),
        ]),
        Row::Primary {
            text: "Apply".into(),
            on_click: click(Workspace::apply_features),
        },
    ];
    let has_errors = app
        .inspector
        .features_diagnostics
        .iter()
        .any(|diag| diag.severity == FeatureDiagnosticSeverity::Error);
    let has_warnings = app
        .inspector
        .features_diagnostics
        .iter()
        .any(|diag| diag.severity == FeatureDiagnosticSeverity::Warning);
    if let Some(status) = app.inspector.features_status.clone() {
        let tone = if has_errors {
            Tone::Danger
        } else if has_warnings {
            Tone::Warning
        } else {
            Tone::Neutral
        };
        rows.push(Row::Meta { text: status, tone });
    }
    for diag in app
        .inspector
        .features_diagnostics
        .iter()
        .take(MAX_FEATURE_DIAGNOSTICS)
    {
        let tone = match diag.severity {
            FeatureDiagnosticSeverity::Error => Tone::Danger,
            FeatureDiagnosticSeverity::Warning => Tone::Warning,
            FeatureDiagnosticSeverity::Info => Tone::Neutral,
        };
        rows.push(Row::Meta {
            text: diag.summary_line(),
            tone,
        });
    }
    if app.inspector.features_diagnostics.len() > MAX_FEATURE_DIAGNOSTICS {
        rows.push(Row::meta(format!(
            "+{} more diagnostics",
            app.inspector.features_diagnostics.len() - MAX_FEATURE_DIAGNOSTICS
        )));
    }
    section_of(app, "Features", "Features", vec![Group::new("", rows)]).mount()
}

/// Related: the open glyph's components, its suffix siblings, and the
/// composites that place it, as chips that open the glyph.
pub(crate) fn related_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let name = app.session.glyph_name.clone();
    let stem = name.split('.').next().unwrap_or(&name).to_string();
    let mut groups: Vec<(&'static str, Vec<String>)> = Vec::new();
    // A folded section shows nothing, so it does not look through the font.
    let open = !app.collapsed.contains("Related");
    let active_layer = app.font.active_layer_address(&name);
    let components: Vec<String> = active_layer
        .as_ref()
        .filter(|_| open)
        .and_then(|address| app.font.project.document_layer(&name, &address.layer))
        .map(|layer| {
            layer
                .components()
                .map(|component| component.reference().to_owned())
                .collect()
        })
        .unwrap_or_default();
    if !components.is_empty() {
        groups.push(("Components", components));
    }
    let siblings: Vec<String> = app
        .font
        .glyphs
        .iter()
        .filter(|_| open)
        .map(|g| g.name.as_str())
        .filter(|other| *other != name && other.split('.').next() == Some(stem.as_str()))
        .take(24)
        .map(str::to_owned)
        .collect();
    if !siblings.is_empty() {
        groups.push(("Siblings", siblings));
    }
    let mut used_by = if open {
        app.font.composites_using(&name)
    } else {
        Vec::new()
    };
    used_by.truncate(24);
    if !used_by.is_empty() {
        groups.push(("Used by", used_by));
    }
    let groups = if groups.is_empty() {
        vec![Group::new("", vec![Row::meta("No related glyphs".into())])]
    } else {
        groups
            .into_iter()
            .map(|(caption, names)| {
                Group::new(
                    caption,
                    vec![Row::Chips {
                        items: names.clone(),
                        chosen: None,
                        on_pick: Arc::new(move |app, index| {
                            if let Some(target) = app.font.index_of(&names[index]) {
                                app.open_glyph(target);
                            }
                        }),
                    }],
                )
            })
            .collect()
    };
    section_of(app, "Related", "Related", groups).mount()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kern_filter_matches_shorthand_raw_and_two_token_pairs() {
        assert!(matches_kern_filter(
            "public.kern1.A",
            "public.kern2.V",
            "@A",
            "@V",
            ""
        ));
        assert!(matches_kern_filter(
            "public.kern1.A",
            "public.kern2.V",
            "@A",
            "@V",
            "@a"
        ));
        assert!(matches_kern_filter(
            "public.kern1.A",
            "public.kern2.V",
            "@A",
            "@V",
            "public.kern2.v"
        ));
        assert!(matches_kern_filter(
            "public.kern1.A",
            "public.kern2.V",
            "@A",
            "@V",
            "@a @v"
        ));
        assert!(matches_kern_filter("public.kern1.A", "V", "@A", "V", "A V"));
        assert!(!matches_kern_filter(
            "public.kern1.A",
            "public.kern2.V",
            "@A",
            "@V",
            "@v @a"
        ));
    }

    #[test]
    fn group_filter_matches_group_names_and_members() {
        let members = vec!["A".to_owned(), "Aacute".to_owned(), "Agrave".to_owned()];
        assert!(matches_group_filter("public.kern1.A", "A", &members, ""));
        assert!(matches_group_filter("public.kern1.A", "A", &members, "@a"));
        assert!(matches_group_filter(
            "public.kern1.A",
            "A",
            &members,
            "aacute"
        ));
        assert!(!matches_group_filter(
            "public.kern1.A",
            "A",
            &members,
            "oslash"
        ));
    }

    #[test]
    fn page_bounds_clamps_out_of_range_pages() {
        assert_eq!(page_bounds(0, 50, 0), (0, 1, 0, 0));
        assert_eq!(page_bounds(0, 50, 4), (0, 1, 0, 0));
        assert_eq!(page_bounds(50, 50, 0), (0, 1, 0, 50));
        assert_eq!(page_bounds(120, 50, 0), (0, 3, 0, 50));
        assert_eq!(page_bounds(120, 50, 2), (2, 3, 100, 120));
        assert_eq!(page_bounds(120, 50, 99), (2, 3, 100, 120));
    }

    #[test]
    fn short_kern_name_for_side_preserves_opposite_side_prefix() {
        assert_eq!(
            short_kern_name_for_side("public.kern1.A", "public.kern1."),
            "@A"
        );
        assert_eq!(
            short_kern_name_for_side("public.kern2.A", "public.kern1."),
            "public.kern2.A"
        );
        assert_eq!(short_kern_name_for_side("V", "public.kern2."), "V");
    }
}
