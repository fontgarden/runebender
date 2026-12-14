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

/// Kerning: a filter, an editor row (first, second, value; Enter
/// Kerning: filter, Exceptions toggle, pair editor, and capped pair list with exception badges.
pub(crate) fn kerning_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    const CAP: usize = 200;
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

    let mut pairs: Vec<(String, String, f64, bool)> = Vec::new();
    let mut hidden = 0_usize;
    let mut exception_count = 0_usize;
    for (first, seconds) in &raw_kerning {
        for (second, value) in seconds.iter() {
            let exception = is_exception(first, second);
            if exception {
                exception_count += 1;
            }
            if exceptions_only && !exception {
                continue;
            }
            if !filter.is_empty()
                && !first.as_str().to_lowercase().contains(&filter)
                && !second.as_str().to_lowercase().contains(&filter)
            {
                continue;
            }
            if pairs.len() >= CAP {
                hidden += 1;
                continue;
            }
            pairs.push((first.clone(), second.clone(), *value, exception));
        }
    }
    let total = pairs.len() + hidden;
    let short = |name: &str| {
        name.strip_prefix("public.kern1.")
            .or_else(|| name.strip_prefix("public.kern2."))
            .map(|g| format!("@{g}"))
            .unwrap_or_else(|| name.to_string())
    };
    let pairs = pairs
        .into_iter()
        .map(|(first, second, value, exception)| {
            let name = format!("{} · {}", short(&first), short(&second));
            let detail = if exception {
                format!("{value:.0} · exc")
            } else {
                format!("{value:.0}")
            };
            let (delete_first, delete_second) = (first.clone(), second.clone());
            ActionItem {
                name,
                detail,
                on_click: click(move |app| {
                    app.inspector.kern_first_buf.clone_from(&first);
                    app.inspector.kern_second_buf.clone_from(&second);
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
            "Filter pairs",
            app.inspector.kern_filter_buf.clone(),
            |app, value| app.inspector.kern_filter_buf = value,
        )),
        Row::Toggle {
            caption: format!("Exceptions only ({exception_count})"),
            checked: exceptions_only,
            on_toggle: Arc::new(|app, checked| app.inspector.kern_exceptions_only = checked),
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
    rows.push(Row::meta(if hidden > 0 {
        format!("{total} pairs · {exception_count} exceptions · showing {CAP}")
    } else if exception_count > 0 {
        format!("{total} pairs · {exception_count} exceptions")
    } else {
        format!("{total} pairs")
    }));
    section_of(app, "Kerning", "Kerning", vec![Group::new("", rows)]).mount()
}

/// Groups: a name field and the current kerning groups with their members.
pub(crate) fn groups_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let mut groups = vec![Group::new(
        "",
        vec![Row::field(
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
        )],
    )];
    let kerning_groups = app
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
        });
    for (name, short, left, members) in kerning_groups.take(40) {
        let full_name = name.to_owned();
        let short_name = short.to_owned();
        let names: Vec<String> = members.iter().take(24).map(ToString::to_string).collect();
        let mut rows = vec![
            Row::body_text(format!("@{short} · {}", if left { "L" } else { "R" })),
            Row::Chips {
                items: names.clone(),
                chosen: None,
                on_pick: Arc::new(move |app, index| {
                    app.remove_from_group(&full_name, &names[index]);
                }),
            },
        ];
        if members.len() > 24 {
            rows.push(Row::meta(format!("+{}", members.len() - 24)));
        }
        rows.push(Row::Quiet {
            text: "Add Selection".into(),
            on_click: click(move |app| app.add_selection_to_group(left, &short_name)),
        });
        groups.push(Group::new("", rows));
    }
    if groups.len() > 1 {
        groups[0]
            .rows
            .push(Row::meta("Click a member to remove it.".into()));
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
    rows.extend(app.inspector.features_status.clone().map(Row::meta));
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
