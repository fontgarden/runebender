// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The font-wide Dimensions, Kerning, Groups, Compare, and Features sections, plus the editor's Related section.

#![allow(
    dead_code,
    reason = "retained while Kerning, Groups, and Compare sections are reorganized in the inspector"
)]

use std::sync::Arc;

use crate::application::design::recipes::{
    Group, Row, click,
    rows::{ActionIcon, ActionItem, RowButton, TextAreaSize, TextField, Tone},
    section_of,
};
use crate::application::state::workspace::Workspace;
use xilem::WidgetView;

/// Reference glyph stem and bar measurements for the active master.
pub(crate) fn dimensions_group(app: &Workspace) -> Group {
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
    Group::new("Reference Dimensions", vec![row])
}

/// Dimensions: the narrowest stem and bar of the reference glyphs.
pub(crate) fn dimensions_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut group = dimensions_group(app);
    group.caption = "";
    section_of(app, "Dimensions", "Dimensions", vec![group]).mount()
}

const KERN_PAGE_SIZE: usize = 50;
const GROUP_PAGE_SIZE: usize = 20;
const GROUP_MEMBER_PREVIEW: usize = 24;
const MAX_FEATURE_DIAGNOSTICS: usize = 12;
const KERN_MATRIX_LIMIT: usize = 12;
const CRITICAL_KERN_PAIRS: [(&str, &str); 12] = [
    ("A", "V"),
    ("A", "W"),
    ("A", "Y"),
    ("A", "T"),
    ("V", "A"),
    ("T", "A"),
    ("T", "o"),
    ("T", "r"),
    ("W", "e"),
    ("Y", "o"),
    ("L", "T"),
    ("P", "A"),
];

/// Collect up to 12 interactive kerning matrix pairs for the active master.
///
/// Prioritizes high-frequency critical pairs present in the font, then fills any remaining slots
/// with the highest-magnitude authored kerning pairs resolved to representative member glyphs.
fn kerning_matrix_pairs(app: &Workspace) -> Vec<(String, String, Option<f64>)> {
    let metadata = app.font.font_metadata();
    let groups = metadata.groups();
    let mut pairs = Vec::with_capacity(KERN_MATRIX_LIMIT);
    let mut seen = std::collections::HashSet::with_capacity(KERN_MATRIX_LIMIT);

    for (first, second) in CRITICAL_KERN_PAIRS {
        if pairs.len() >= KERN_MATRIX_LIMIT {
            break;
        }
        if app.font.index_of(first).is_some()
            && app.font.index_of(second).is_some()
            && seen.insert((first.to_owned(), second.to_owned()))
        {
            let value = metadata
                .resolved_kerning(first, second)
                .filter(|value| *value != 0.0);
            pairs.push((first.to_owned(), second.to_owned(), value));
        }
    }

    if pairs.len() < KERN_MATRIX_LIMIT {
        let resolve_member = |raw: &str| -> Option<String> {
            if let Some(members) = groups.get(raw) {
                members
                    .iter()
                    .find(|member| app.font.index_of(member).is_some())
                    .cloned()
            } else if app.font.index_of(raw).is_some() {
                Some(raw.to_owned())
            } else {
                None
            }
        };
        let mut authored: Vec<(String, String, f64)> = metadata
            .kerning_pairs()
            .filter_map(|(left, right, value)| {
                let first = resolve_member(left.as_raw_name())?;
                let second = resolve_member(right.as_raw_name())?;
                let effective = metadata.resolved_kerning(&first, &second).unwrap_or(value);
                Some((first, second, effective))
            })
            .collect();
        authored.sort_by(|a, b| {
            b.2.abs()
                .total_cmp(&a.2.abs())
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.cmp(&b.1))
        });
        for (first, second, value) in authored {
            if pairs.len() >= KERN_MATRIX_LIMIT {
                break;
            }
            if seen.insert((first.clone(), second.clone())) {
                let display_value = (value != 0.0).then_some(value);
                pairs.push((first, second, display_value));
            }
        }
    }

    pairs
}

fn format_matrix_pair_chip(first: &str, second: &str, value: Option<f64>) -> String {
    let pair = if first.chars().count() == 1 && second.chars().count() == 1 {
        format!("{first}{second}")
    } else {
        format!("{first} {second}")
    };
    match value {
        Some(val) if val.abs() >= 0.5 => format!("{pair} {val:.0}"),
        Some(val) if val != 0.0 => format!("{pair} {val:.1}"),
        _ => pair,
    }
}

fn glyph_text_token(app: &Workspace, name: &str) -> String {
    if let Some(ch) = app.font.glyph_codepoints(name).and_then(|lists| {
        lists
            .get(app.font.active())
            .and_then(|chars| chars.first().copied())
    }) {
        return ch.to_string();
    }
    if name.chars().count() == 1 {
        name.to_owned()
    } else {
        format!("/{name}")
    }
}

fn open_matrix_pair_in_text(app: &mut Workspace, first: &str, second: &str) {
    let Some(glyph_index) = app.font.index_of(first) else {
        app.note = format!("Glyph {first} is unavailable in the active master");
        return;
    };
    let context = format!(
        "{}{}",
        glyph_text_token(app, first),
        glyph_text_token(app, second)
    );
    let label = format!("{first} · {second}");
    app.open_glyph(glyph_index);
    app.set_editor_text(context);
    app.select_tool(crate::application::state::workspace::Tool::Text);
    app.note = format!("Kerning {label}");
}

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

    let mut groups = vec![Group::new("", rows)];
    let matrix_pairs = kerning_matrix_pairs(app);
    if !matrix_pairs.is_empty() {
        let chip_items: Vec<String> = matrix_pairs
            .iter()
            .map(|(first, second, value)| format_matrix_pair_chip(first, second, *value))
            .collect();
        let matrix_targets: Vec<(String, String)> = matrix_pairs
            .into_iter()
            .map(|(first, second, _)| (first, second))
            .collect();
        groups.push(Group::new(
            "Pair Matrix",
            vec![Row::Chips {
                items: chip_items,
                chosen: None,
                on_pick: Arc::new(move |app, index| {
                    if let Some((first, second)) = matrix_targets.get(index) {
                        open_matrix_pair_in_text(app, first, second);
                    }
                }),
            }],
        ));
    }
    groups.push(queue_group);
    groups.push(hygiene_group);

    section_of(app, "Kerning", "Kerning", groups).mount()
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

#[derive(Debug, Default, PartialEq, Eq)]
struct FeaSummary {
    features: Vec<String>,
    classes: usize,
}

fn summarize_fea(text: &str) -> FeaSummary {
    let mut features: Vec<String> = Vec::new();
    let mut classes: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for raw_line in text.lines() {
        let code = raw_line.split('#').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        let mut words = code.split_whitespace();
        let Some(first) = words.next() else {
            continue;
        };
        if first == "feature"
            && let Some(second) = words.next()
        {
            let rest = words.next().unwrap_or("");
            // Exclude `feature tag;` references inside `aalt` blocks.
            if !second.ends_with(';') && !rest.starts_with(';') {
                let tag = second.trim_end_matches('{');
                if !tag.is_empty() && !features.iter().any(|seen| seen == tag) {
                    features.push(tag.to_owned());
                }
            }
        } else if first == "markClass" {
            for token in words {
                if token.starts_with('@') {
                    let name = token.trim_end_matches(';');
                    if name.len() > 1 {
                        classes.insert(name.to_owned());
                    }
                }
            }
        } else if first.starts_with('@') {
            if let Some((name, _)) = first.split_once('=') {
                if name.len() > 1 {
                    classes.insert(name.to_owned());
                }
            } else if words.next().is_some_and(|next| next.starts_with('=')) && first.len() > 1 {
                classes.insert(first.to_owned());
            }
        }
    }
    FeaSummary {
        features,
        classes: classes.len(),
    }
}

fn format_fea_summary(summary: &FeaSummary, unapplied: bool) -> String {
    let mut out = if summary.features.is_empty() && summary.classes == 0 {
        "No features or classes defined".to_owned()
    } else {
        let feature_noun = if summary.features.len() == 1 {
            "feature"
        } else {
            "features"
        };
        let feature_part = if summary.features.is_empty() {
            "0 features".to_owned()
        } else if summary.features.len() <= 6 {
            format!(
                "{} {feature_noun} ({})",
                summary.features.len(),
                summary.features.join(", ")
            )
        } else {
            format!(
                "{} {feature_noun} ({}, +{})",
                summary.features.len(),
                summary.features[..6].join(", "),
                summary.features.len() - 6
            )
        };
        let class_noun = if summary.classes == 1 {
            "class"
        } else {
            "classes"
        };
        format!("{feature_part} · {} {class_noun}", summary.classes)
    };
    if unapplied {
        out.push_str(" · Unapplied");
    }
    out
}

fn predict_generatable_features(app: &Workspace, existing_fea: &str) -> Vec<String> {
    let mut tags = Vec::new();
    if !runebender::text::features::defines_mark_features(existing_fea)
        && let Some(source) = app.font.project.source_id(app.font.active())
        && let Some(generated) =
            runebender::text::features::generate_project(&app.font.project, source)
        && !generated.is_empty()
    {
        for tag in summarize_fea(&generated.fea).features {
            if !tags.iter().any(|seen| seen == &tag) {
                tags.push(tag);
            }
        }
    }
    let gsub = runebender::text::features::generate_substitution_features(
        app.font.project.glyph_names(),
        existing_fea,
    );
    if !gsub.is_empty() {
        for tag in summarize_fea(&gsub).features {
            if !tags.iter().any(|seen| seen == &tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

fn format_quick_generate_preview(tags: &[String], has_existing_features: bool) -> String {
    if tags.is_empty() {
        return if has_existing_features {
            "All detected standard features are defined".into()
        } else {
            "No standard anchor or suffix features detected".into()
        };
    }
    let shown = if tags.len() <= 8 {
        tags.join(", ")
    } else {
        format!("{}, +{}", tags[..8].join(", "), tags.len() - 8)
    };
    let noun = if tags.len() == 1 {
        "feature"
    } else {
        "features"
    };
    format!("Will emit {} {noun}: {shown}", tags.len())
}

fn diagnostic_glyph_target(
    app: &Workspace,
    diag: &runebender::text::feature_diagnostics::FeatureDiagnostic,
) -> Option<usize> {
    let snippet = diag.source_line.as_deref()?;
    for token in snippet.split(|ch: char| {
        ch.is_whitespace() || matches!(ch, ';' | ',' | '[' | ']' | '{' | '}' | '(' | ')' | '\'')
    }) {
        let name = token.trim_start_matches('\\');
        if !name.is_empty()
            && !name.starts_with('@')
            && let Some(index) = app.font.index_of(name)
        {
            return Some(index);
        }
    }
    None
}

fn diagnostic_jump_note(diag: &runebender::text::feature_diagnostics::FeatureDiagnostic) -> String {
    let summary = diag.summary_line();
    match diag.source_line.as_deref() {
        Some(snippet) if !snippet.is_empty() => format!("{summary} · {snippet}"),
        _ => summary,
    }
}

/// Features: live FEA summary, editable draft, quick-generate preview, and structured diagnostics.
pub(crate) fn features_groups(app: &Workspace) -> Vec<Group> {
    use runebender::text::feature_diagnostics::FeatureDiagnosticSeverity;

    let summary = summarize_fea(&app.inspector.features_buf);
    let editor_rows = vec![
        Row::meta(format_fea_summary(&summary, app.inspector.features_edited)),
        Row::TextArea {
            caption: "OpenType Feature Code",
            value: app.inspector.features_buf.clone(),
            size: TextAreaSize::Editor,
            on_change: Arc::new(Workspace::edit_features),
        },
        Row::ButtonRow([
            RowButton::new("Check", Workspace::check_features),
            RowButton::new("Revert", Workspace::revert_features),
        ]),
        Row::Primary {
            text: "Apply".into(),
            on_click: click(Workspace::apply_features),
        },
    ];

    let pending_features = predict_generatable_features(app, &app.inspector.features_buf);
    let quick_generate_group = Group::new(
        "Quick Generate",
        vec![
            Row::meta(format_quick_generate_preview(
                &pending_features,
                !summary.features.is_empty(),
            )),
            Row::ButtonRow([
                RowButton::new("Generate", Workspace::generate_features),
                RowButton::new("Generate Joining", Workspace::generate_joining_features),
            ]),
        ],
    );

    let mut groups = vec![Group::new("", editor_rows), quick_generate_group];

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
    let mut diag_rows = Vec::new();
    if let Some(status) = app.inspector.features_status.clone() {
        let tone = if has_errors {
            Tone::Danger
        } else if has_warnings {
            Tone::Warning
        } else if status.contains("compiled clean") {
            Tone::Positive
        } else {
            Tone::Neutral
        };
        diag_rows.push(Row::Meta { text: status, tone });
    }
    if !app.inspector.features_diagnostics.is_empty() {
        if let Some(first) = app.inspector.features_diagnostics.first() {
            let first_tone = match first.severity {
                FeatureDiagnosticSeverity::Error => Tone::Danger,
                FeatureDiagnosticSeverity::Warning => Tone::Warning,
                FeatureDiagnosticSeverity::Info => Tone::Neutral,
            };
            diag_rows.push(Row::Meta {
                text: diagnostic_jump_note(first),
                tone: first_tone,
            });
        }
        let diag_items = app
            .inspector
            .features_diagnostics
            .iter()
            .take(MAX_FEATURE_DIAGNOSTICS)
            .map(|diag| {
                let severity_prefix = match diag.severity {
                    FeatureDiagnosticSeverity::Error => "Error",
                    FeatureDiagnosticSeverity::Warning => "Warning",
                    FeatureDiagnosticSeverity::Info => "Note",
                };
                let location = diag.location_label();
                let detail = if location.is_empty() {
                    severity_prefix.to_owned()
                } else {
                    location
                };
                let name = format!("{severity_prefix} · {}", diag.message);
                let note = diagnostic_jump_note(diag);
                let diag_clone = diag.clone();
                ActionItem {
                    name,
                    detail,
                    selected: false,
                    on_click: click(move |app| {
                        if let Some(glyph_index) = diagnostic_glyph_target(app, &diag_clone) {
                            app.selected = Some(glyph_index);
                        }
                        app.note.clone_from(&note);
                    }),
                    action: None,
                }
            })
            .collect();
        diag_rows.push(Row::ActionList(diag_items));
        if app.inspector.features_diagnostics.len() > MAX_FEATURE_DIAGNOSTICS {
            diag_rows.push(Row::meta(format!(
                "+{} more diagnostics",
                app.inspector.features_diagnostics.len() - MAX_FEATURE_DIAGNOSTICS
            )));
        }
    }
    if !diag_rows.is_empty() {
        groups.push(Group::new("Diagnostics", diag_rows));
    }

    groups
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

    #[test]
    fn fea_summary_counts_features_and_classes_ignoring_comments_and_aalt_refs() {
        assert_eq!(
            format_fea_summary(&summarize_fea(""), false),
            "No features or classes defined",
            "empty draft reports no features or classes"
        );
        let fea = "\
# feature ignored { } ignored;
@UPPER = [A B];
@LOWER=[a b];
@DIGITS = [zero one];
@PUNCT = [period comma];
markClass acutecomb <anchor 164 -40> @MC_top;
markClass gravecomb <anchor 120 -40> @MC_top;
markClass cedillacomb <anchor 100 0> @MC_bottom;
feature mark {
    pos base A <anchor 300 720> mark @MC_top;
} mark;
feature mkmk {
    pos mark acutecomb <anchor 164 720> mark @MC_top;
} mkmk;
feature locl {
    script latn;
    language ROM;
    sub Scedilla by Scommaaccent;
} locl;
feature ss01 {
    sub @UPPER by @LOWER;
} ss01;
";
        let summary = summarize_fea(fea);
        assert_eq!(
            summary.features,
            vec!["mark", "mkmk", "locl", "ss01"],
            "extracts top-level feature blocks in source order"
        );
        assert_eq!(
            summary.classes, 6,
            "counts unique glyph classes and deduplicated mark classes"
        );
        assert_eq!(
            format_fea_summary(&summary, false),
            "4 features (mark, mkmk, locl, ss01) · 6 classes",
            "formats compact feature and class readout"
        );
        assert_eq!(
            format_fea_summary(&summary, true),
            "4 features (mark, mkmk, locl, ss01) · 6 classes · Unapplied",
            "marks unapplied drafts cleanly"
        );

        let aalt_only = "feature aalt {\n    feature locl;\n    feature ss01;\n} aalt;\n";
        assert_eq!(
            summarize_fea(aalt_only).features,
            vec!["aalt"],
            "does not count feature references inside aalt as top-level blocks"
        );
    }

    #[test]
    fn quick_generate_preview_formats_pending_and_empty_states() {
        assert_eq!(
            format_quick_generate_preview(&[], false),
            "No standard anchor or suffix features detected",
            "empty font reports no standard features"
        );
        assert_eq!(
            format_quick_generate_preview(&[], true),
            "All detected standard features are defined",
            "fully covered draft reports all standard features defined"
        );
        assert_eq!(
            format_quick_generate_preview(&["locl".into(), "ss01".into()], false),
            "Will emit 2 features: locl, ss01",
            "lists pending standard feature tags"
        );
        let many: Vec<String> = (1..=10).map(|n| format!("ss{n:02}")).collect();
        assert_eq!(
            format_quick_generate_preview(&many, false),
            "Will emit 10 features: ss01, ss02, ss03, ss04, ss05, ss06, ss07, ss08, +2",
            "truncates long feature tag previews cleanly"
        );
    }

    #[test]
    fn diagnostic_jump_note_includes_location_and_source_snippet() {
        use runebender::text::feature_diagnostics::{FeatureDiagnostic, FeatureDiagnosticSeverity};

        let diag = FeatureDiagnostic {
            severity: FeatureDiagnosticSeverity::Error,
            file: Some("features.fea".into()),
            line: Some(4),
            column: Some(14),
            message: "undefined glyph 'missing'".into(),
            source_line: Some("sub A by missing;".into()),
        };
        assert_eq!(
            diagnostic_jump_note(&diag),
            "L4:14 · undefined glyph 'missing' · sub A by missing;",
            "combines location, message, and source snippet"
        );
    }

    #[test]
    fn kerning_matrix_pairs_resolves_critical_pairs_and_effective_values() {
        let path = std::env::temp_dir().join(format!(
            "runebender-kern-matrix-critical-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        for (name, ch) in [("A", 'A'), ("V", 'V'), ("T", 'T'), ("o", 'o')] {
            let mut glyph = norad::Glyph::new(name);
            glyph.codepoints = norad::Codepoints::new([ch]);
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.groups.insert(
            norad::Name::new("public.kern1.A").unwrap(),
            vec![norad::Name::new("A").unwrap()],
        );
        font.groups.insert(
            norad::Name::new("public.kern2.V").unwrap(),
            vec![norad::Name::new("V").unwrap()],
        );
        font.kerning
            .entry(norad::Name::new("public.kern1.A").unwrap())
            .or_default()
            .insert(norad::Name::new("public.kern2.V").unwrap(), -64.0);
        font.kerning
            .entry(norad::Name::new("T").unwrap())
            .or_default()
            .insert(norad::Name::new("o").unwrap(), -30.0);
        font.save(&path).expect("fixture saves");

        let mut app = Workspace::open(&path).expect("fixture opens");
        let pairs = kerning_matrix_pairs(&app);
        assert_eq!(
            pairs,
            vec![
                ("A".to_owned(), "V".to_owned(), Some(-64.0)),
                ("A".to_owned(), "T".to_owned(), None),
                ("V".to_owned(), "A".to_owned(), None),
                ("T".to_owned(), "A".to_owned(), None),
                ("T".to_owned(), "o".to_owned(), Some(-30.0)),
            ]
        );
        assert_eq!(format_matrix_pair_chip("A", "V", Some(-64.0)), "AV -64");
        assert_eq!(format_matrix_pair_chip("V", "A", None), "VA");

        open_matrix_pair_in_text(&mut app, "A", "V");
        assert_eq!(app.tool, crate::application::state::workspace::Tool::Text);
        assert_eq!(app.initial_text, "AV");

        std::fs::remove_dir_all(path).expect("fixture removes");
    }

    #[test]
    fn kerning_matrix_pairs_falls_back_to_authored_pairs_on_small_fonts() {
        let path = std::env::temp_dir().join(format!(
            "runebender-kern-matrix-fallback-{}-{}.ufo",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after Unix epoch")
                .as_nanos(),
        ));
        let mut font = norad::Font::new();
        for name in ["B", "D", "E", "F"] {
            font.default_layer_mut()
                .insert_glyph(norad::Glyph::new(name));
        }
        font.groups.insert(
            norad::Name::new("public.kern1.B").unwrap(),
            vec![norad::Name::new("B").unwrap()],
        );
        font.kerning
            .entry(norad::Name::new("public.kern1.B").unwrap())
            .or_default()
            .insert(norad::Name::new("D").unwrap(), -45.0);
        font.kerning
            .entry(norad::Name::new("E").unwrap())
            .or_default()
            .insert(norad::Name::new("F").unwrap(), 20.0);
        font.save(&path).expect("fixture saves");

        let app = Workspace::open(&path).expect("fixture opens");
        let pairs = kerning_matrix_pairs(&app);
        assert_eq!(
            pairs,
            vec![
                ("B".to_owned(), "D".to_owned(), Some(-45.0)),
                ("E".to_owned(), "F".to_owned(), Some(20.0)),
            ]
        );

        std::fs::remove_dir_all(path).expect("fixture removes");
    }
}
