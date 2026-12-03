// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The inspector's font-wide sections: Dimensions, Kerning, Groups,
//! Compare, Features, and the editor's Related.
//!
//! Xilem 0.4 has no multi-line text view, so Features shows the file
//! and offers Generate and Apply; editing the text by hand waits for
//! a text area.

use crate::application::design;
use crate::application::design::recipes;
use crate::application::design::recipes::button;
use crate::application::design::theme::Palette;
use crate::application::design::{
    ControlKind, ControlSize, ControlStyle, Region, Space, TextSize, column as xcolumn, row as xrow,
};
use crate::application::view::{label, text_input};
use crate::application::widgets::icon_paint;
use crate::application::widgets::input_typography;
use crate::application::widgets::scroll_viewport::portal;
use crate::application::workspace::Workspace;
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::sized_box;

/// A folding section header with its body, the way `info.rs` builds
/// the Glyph section.
fn section<V>(
    app: &Workspace,
    title: &'static str,
    body: V,
) -> impl WidgetView<Workspace, Widget = masonry::widgets::Flex> + use<V>
where
    V: WidgetView<Workspace> + 'static,
{
    recipes::section(app, title, title, body)
}

/// Group shelves use square, full-line chips; other chip consumers retain
/// their existing compact treatment.
#[derive(Clone, Copy)]
enum ChipStyle {
    Compact,
    GroupMember,
    GroupAdd,
}

/// Chips on as many rows as the inspector's width takes. Xilem has no
/// wrapping row, so the rows are cut by an estimate of each chip's
/// width at the one type size.
fn chip_rows<F: Fn(&mut Workspace, &str) + Clone + Send + Sync + 'static>(
    pal: &Palette,
    names: &[String],
    style: ChipStyle,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    const WIDTH: f64 = 224.0;
    let gap = match style {
        ChipStyle::Compact => Space::Xs,
        ChipStyle::GroupMember | ChipStyle::GroupAdd => Space::Sm,
    };
    let width_of = |s: &str| 16.0 + 7.0 * s.chars().count() as f64;
    let mut rows: Vec<Vec<_>> = vec![Vec::new()];
    let mut used = 0.0;
    for name in names {
        let w = width_of(name);
        if used + w > WIDTH && !rows.last().is_some_and(Vec::is_empty) {
            rows.push(Vec::new());
            used = 0.0;
        }
        used += w + gap.px();
        let on_click = on_click.clone();
        let owned = name.clone();
        let chip = styled_chip(pal, name.clone(), style, move |app: &mut Workspace| {
            on_click(app, &owned);
        });
        rows.last_mut().expect("one row").push(chip);
    }
    let rows: Vec<_> = rows
        .into_iter()
        .map(|row| xrow(Region::Inline, row).gap(gap))
        .collect();
    xcolumn(Region::List, rows).gap(gap)
}

/// A small keylined chip using the application's square control silhouette.
fn chip<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    styled_chip(pal, text, ChipStyle::Compact, on_click)
}

fn styled_chip<F: Fn(&mut Workspace) + Send + Sync + 'static>(
    pal: &Palette,
    text: String,
    style: ChipStyle,
    on_click: F,
) -> impl WidgetView<Workspace> + use<F> {
    let control = ControlStyle::new(pal, ControlKind::Secondary);
    let (height, ink) = match style {
        ChipStyle::Compact => (ControlSize::Row.px(), control.ink()),
        ChipStyle::GroupMember => (design::GROUP_CHIP_HEIGHT, control.ink()),
        ChipStyle::GroupAdd => (design::GROUP_CHIP_HEIGHT, control.secondary_ink(pal)),
    };
    sized_box(
        button(
            control,
            label(text).text_size(TextSize::Body.px()).color(ink),
            move |app: &mut Workspace| on_click(app),
        )
        .padding(Space::Sm),
    )
    .dims(Dimensions::new(Dim::Auto, Dim::Fixed(Length::px(height))))
}

/// Dimensions: the narrowest stem and bar of the reference glyphs.
pub(crate) fn dimensions_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use runebender::analysis::dimensions::{REFERENCE_GLYPHS, stem_and_bar_project};
    let pal = &app.palette;
    let source = app.font.project.source_id(app.font.active());
    let fmt = |v: Option<i64>| {
        v.map(|v| v.to_string())
            .unwrap_or_else(|| "\u{2013}".into())
    };
    let rows: Vec<_> = REFERENCE_GLYPHS
        .iter()
        .filter_map(|name| {
            let (stem, bar) = source.map_or((None, None), |source| {
                stem_and_bar_project(&app.font.project, source, name)
            });
            if stem.is_none() && bar.is_none() {
                return None;
            }
            Some(
                // Fix the state before collecting rows. Inferring it through the
                // nested section makes rustc explore an enormous trait graph.
                xrow::<Workspace, (), _>(
                    Region::Inline,
                    (
                        sized_box(label(*name).text_size(TextSize::Body.px()).color(pal.text))
                            .dims(Dimensions::new(
                                Dim::Fixed(Length::px(design::DIMENSIONS_GLYPH_LABEL_WIDTH)),
                                Dim::Auto,
                            )),
                        label(format!("stem {}", fmt(stem)))
                            .text_size(TextSize::Body.px())
                            .color(pal.text_muted),
                        label(format!("bar {}", fmt(bar)))
                            .text_size(TextSize::Body.px())
                            .color(pal.text_muted),
                    ),
                )
                .gap(Space::Md)
                .dims(Dimensions::new(Dim::Stretch, Dim::from(ControlSize::Row))),
            )
        })
        .collect();
    let empty = rows.is_empty().then(|| {
        label("No reference glyphs with straight stems")
            .text_size(TextSize::Body.px())
            .color(pal.text_muted)
    });
    section(
        app,
        "Dimensions",
        xcolumn(Region::List, (xcolumn(Region::List, rows), empty)),
    )
}

/// Kerning: a filter, an editor row (first, second, value; Enter
/// sets), and the pairs, capped, each with a delete.
pub(crate) fn kerning_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    const CAP: usize = 200;
    let filter = app.inspector.kern_filter_buf.trim().to_lowercase();
    let mut pairs: Vec<(String, String, f64)> = Vec::new();
    let mut hidden = 0_usize;
    for (first, seconds) in app.font.font_metadata().raw_kerning() {
        for (second, value) in seconds.iter() {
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
            pairs.push((first.clone(), second.clone(), *value));
        }
    }
    let total = pairs.len() + hidden;
    let short = |name: &str| {
        name.strip_prefix("public.kern1.")
            .or_else(|| name.strip_prefix("public.kern2."))
            .map(|g| format!("@{g}"))
            .unwrap_or_else(|| name.to_string())
    };
    let pair_row = ControlStyle::new(pal, ControlKind::Row);
    let delete = ControlStyle::new(pal, ControlKind::Quiet);
    let rows: Vec<_> = pairs
        .iter()
        .map(|(first, second, value)| {
            let (f2, s2) = (first.clone(), second.clone());
            let (f3, s3, v3) = (first.clone(), second.clone(), *value);
            xrow(
                Region::Inline,
                (
                    button(
                        pair_row,
                        xrow(
                            Region::Inline,
                            (
                                label(format!("{} \u{00b7} {}", short(first), short(second)))
                                    .text_size(TextSize::Body.px())
                                    .color(pair_row.ink())
                                    .prop(masonry::properties::LineBreaking::Clip)
                                    .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                                    .flex(1.0),
                                label(format!("{value:.0}"))
                                    .text_size(TextSize::Body.px())
                                    .color(pair_row.secondary_ink(pal)),
                            ),
                        ),
                        // The name and value both load the pair into the editor.
                        move |app: &mut Workspace| {
                            app.inspector.kern_first_buf = f3.clone();
                            app.inspector.kern_second_buf = s3.clone();
                            app.inspector.kern_value_buf = format!("{v3}");
                        },
                    )
                    .padding(Space::None)
                    .flex(1.0),
                    button(
                        delete,
                        icon_paint::view(
                            "close",
                            "Delete kerning pair",
                            delete.ink(),
                            design::SMALL_ICON_SIZE,
                        ),
                        move |app: &mut Workspace| app.delete_kern_pair(&f2, &s2),
                    )
                    .padding(masonry::properties::Padding::from_vh(
                        Space::None.length(),
                        Space::Sm.length(),
                    )),
                ),
            )
            .padding(masonry::properties::Padding::from_vh(
                Space::Xs.length(),
                Space::Sm.length(),
            ))
            .dims(Dimensions::new(
                Dim::Stretch,
                Dim::Fixed(Length::px(design::KERN_PAIR_ROW_HEIGHT)),
            ))
        })
        .collect();
    // Equal flexible slots follow a resized dock without letting the text's
    // intrinsic width force the inspector wider than its splitter allows.
    let editor_row = xrow(
        Region::Inline,
        (
            recipes::field_bare(
                pal,
                "First",
                app.inspector.kern_first_buf.clone(),
                |app: &mut Workspace, v| app.inspector.kern_first_buf = v,
                |app: &mut Workspace, _| app.set_kern_pair_from_bufs(),
            )
            .flex(1.0),
            recipes::field_bare(
                pal,
                "Second",
                app.inspector.kern_second_buf.clone(),
                |app: &mut Workspace, v| app.inspector.kern_second_buf = v,
                |app: &mut Workspace, _| app.set_kern_pair_from_bufs(),
            )
            .flex(1.0),
            recipes::field_bare(
                pal,
                "Value",
                app.inspector.kern_value_buf.clone(),
                |app: &mut Workspace, v| app.inspector.kern_value_buf = v,
                |app: &mut Workspace, _| app.set_kern_pair_from_bufs(),
            )
            .flex(1.0),
        ),
    );
    section(
        app,
        "Kerning",
        xcolumn(
            Region::Inline,
            (
                recipes::field_bare(
                    pal,
                    "Filter pairs",
                    app.inspector.kern_filter_buf.clone(),
                    |app: &mut Workspace, v| {
                        app.inspector.kern_filter_buf = v;
                    },
                    |_: &mut Workspace, _| {},
                ),
                editor_row,
                sized_box(
                    portal(xcolumn(Region::List, rows).gap(Space::None)).constrain_horizontal(true),
                )
                .dims(Dimensions::new(
                    Dim::Stretch,
                    Dim::Fixed(Length::px(
                        (pairs.len() as f64 * design::KERN_PAIR_ROW_HEIGHT)
                            .min(design::KERN_LIST_MAX_HEIGHT),
                    )),
                )),
                sized_box(
                    label(if hidden > 0 {
                        format!("{total} pairs \u{00b7} showing {CAP}")
                    } else {
                        format!("{total} pairs")
                    })
                    .text_size(TextSize::Body.px())
                    .color(pal.text_muted),
                )
                .dims(Dimensions::new(Dim::Stretch, Dim::from(ControlSize::Row))),
            ),
        ),
    )
}

/// Groups: a name field, then each kerning group as chips. A chip
/// removes its member; "+ sel" adds the grid selection.
pub(crate) fn groups_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let mut rows: Vec<_> = Vec::new();
    let mut shown = 0_usize;
    for (full, members) in app.font.font_metadata().groups() {
        let name = full.as_str();
        let (side, short) = if let Some(s) = name.strip_prefix("public.kern1.") {
            ("L", s)
        } else if let Some(s) = name.strip_prefix("public.kern2.") {
            ("R", s)
        } else {
            continue;
        };
        shown += 1;
        if shown > 40 {
            break;
        }
        let full_owned = name.to_string();
        let short_owned = short.to_string();
        let side_first = side == "L";
        let names: Vec<String> = members.iter().take(24).map(|m| m.to_string()).collect();
        let chips = chip_rows(
            pal,
            &names,
            ChipStyle::GroupMember,
            move |app: &mut Workspace, member| {
                app.remove_from_group(&full_owned, member);
            },
        );
        let more = (members.len() > 24).then(|| {
            label(format!("+{}", members.len() - 24))
                .text_size(TextSize::Body.px())
                .color(pal.text_muted)
        });
        rows.push(xcolumn(
            Region::List,
            (
                xrow(
                    Region::Inline,
                    (
                        label(format!("@{short} \u{00b7} {side}"))
                            .text_size(TextSize::Body.px())
                            .color(pal.text),
                        styled_chip(
                            pal,
                            "+ sel".into(),
                            ChipStyle::GroupAdd,
                            move |app: &mut Workspace| {
                                app.add_selection_to_group(side_first, &short_owned);
                            },
                        ),
                    ),
                ),
                chips,
                more,
            ),
        ));
    }
    section(
        app,
        "Groups",
        xcolumn(
            Region::Section,
            (
                recipes::field_bare(
                    pal,
                    "new group · o or |o",
                    app.inspector.group_name_buf.clone(),
                    |app: &mut Workspace, v| app.inspector.group_name_buf = v,
                    |app: &mut Workspace, v| {
                        app.inspector.group_name_buf = v;
                        app.new_group_from_buf();
                    },
                ),
                xcolumn(Region::Inline, rows),
                label("Chip removes \u{00b7} + sel adds the grid selection")
                    .text_size(TextSize::Body.px())
                    .color(pal.text_muted),
            ),
        ),
    )
}

/// One vertical metric off canonical source information.
type Pick = fn(&runebender::font::model::font_info::CanonicalFontMetrics) -> Option<f64>;

/// Compare: each other master against the active one.
pub(crate) fn compare_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    use xilem::core::one_of::Either;
    let readout = |text: String, ink| {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the integral control-height token is exactly representable as f32"
        )]
        let line_height = ControlSize::Row.px() as f32;
        label(text)
            .text_size(TextSize::Body.px())
            .line_height(masonry::parley::LineHeight::Absolute(line_height))
            .color(ink)
            .prop(masonry::properties::LineBreaking::WordWrap)
            .dims(Dimensions::new(Dim::Stretch, Dim::Auto))
    };
    let masters = app.font.master_count();
    if masters < 2 {
        return section(
            app,
            "Compare",
            Either::A(readout(
                "One master \u{00b7} nothing to compare".into(),
                pal.text_muted,
            )),
        );
    }
    // A folded section shows no body. Do not compare every master with the active one
    // for it: that reads each glyph of each master on every switch of master.
    if app.collapsed.contains("Compare") {
        return section(
            app,
            "Compare",
            Either::A(readout(String::new(), pal.text_muted)),
        );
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
    let rows: Vec<_> = (0..masters)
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
            Some(xcolumn(
                Region::List,
                (
                    readout(
                        format!("{} vs {}", app.font.master_name(i), app.font.master_name(active)),
                        pal.text,
                    ),
                    readout(
                        format!(
                            "{} glyphs \u{00b7} {} missing \u{00b7} {} advance diffs \u{00b7} kerning {} vs {}{}",
                            glyph_count,
                            missing,
                            advance_diffs,
                            pair_count(i),
                            pair_count(active),
                            if diffs.is_empty() {
                                String::new()
                            } else {
                                format!(" \u{00b7} metrics differ: {}", diffs.join(", "))
                            },
                        ),
                        pal.text_muted,
                    ),
                ),
            ))
        })
        .collect();
    let names: Vec<_> = app.font.incompatible_names().map(str::to_owned).collect();
    let incompatible = names.len();
    let inspect = (!names.is_empty()).then(|| {
        let row = if let [glyph] = names.as_slice() {
            let glyph = glyph.clone();
            recipes::Row::Secondary {
                text: format!("Compare {glyph}"),
                on_click: recipes::click(move |app| app.inspect_incompatible_glyph(&glyph)),
            }
        } else {
            recipes::Row::Dropdown {
                key: "Compare Incompatible Glyphs",
                caption: "Compare glyph".into(),
                choices: names.clone(),
                chosen: None,
                on_pick: std::sync::Arc::new(move |app, index| {
                    if let Some(glyph) = names.get(index) {
                        app.inspect_incompatible_glyph(glyph);
                    }
                }),
            }
        };
        recipes::body_of(app, vec![recipes::Group::new("", vec![row])])
    });
    section(
        app,
        "Compare",
        Either::B(xcolumn(
            Region::Inline,
            (
                xcolumn(Region::Inline, rows),
                readout(
                    format!("{incompatible} structurally incompatible glyph(s)"),
                    if incompatible == 0 {
                        pal.text_muted
                    } else {
                        pal.role("warning")
                    },
                ),
                inspect,
            ),
        )),
    )
}

/// Features: an editable `features.fea` draft, with explicit Apply/Revert,
/// generation of mark and mkmk lookups from anchors, and generation of the
/// Arabic joining features from glyph names.
pub(crate) fn features_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    section(
        app,
        "Features",
        xcolumn(
            Region::List,
            (
                sized_box(portal(input_typography::input_typography(
                    text_input(
                        app.inspector.features_buf.clone(),
                        |app: &mut Workspace, value| {
                            app.edit_features(value);
                        },
                    )
                    .placeholder("OpenType feature code")
                    .insert_newline(masonry::widgets::InsertNewline::OnEnter)
                    .text_color(pal.text)
                    .clip(true),
                    pal.text,
                )))
                .dims(Dimensions::new(Dim::Stretch, Dim::Fixed(Length::px(260.0)))),
                xrow(
                    Region::Inline,
                    (
                        chip(pal, "Generate".into(), |app: &mut Workspace| {
                            app.generate_features();
                        }),
                        chip(pal, "Generate Joining".into(), |app: &mut Workspace| {
                            app.generate_joining_features();
                        }),
                        chip(pal, "Apply".into(), |app: &mut Workspace| {
                            app.apply_features();
                        }),
                        chip(pal, "Revert".into(), |app: &mut Workspace| {
                            app.revert_features();
                        }),
                        chip(pal, "Check".into(), |app: &mut Workspace| {
                            app.check_features();
                        }),
                        app.inspector.features_status.clone().map(|s| {
                            label(s)
                                .text_size(TextSize::Body.px())
                                .color(pal.text_muted)
                        }),
                    ),
                ),
            ),
        ),
    )
}

/// Related: the open glyph's components, its suffix siblings, and the
/// composites that place it, as chips that open the glyph.
pub(crate) fn related_section(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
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
    let empty = groups.is_empty().then(|| {
        label("No related glyphs")
            .text_size(TextSize::Body.px())
            .color(pal.text_muted)
    });
    let rows: Vec<_> = groups
        .into_iter()
        .map(|(title, names)| {
            let chips = chip_rows(
                pal,
                &names,
                ChipStyle::Compact,
                |app: &mut Workspace, related| {
                    if let Some(target) = app.font.index_of(related) {
                        app.open_glyph(target);
                    }
                },
            );
            xcolumn(
                Region::List,
                (
                    label(title)
                        .text_size(TextSize::Body.px())
                        .color(pal.text_muted),
                    chips,
                ),
            )
        })
        .collect();
    section(
        app,
        "Related",
        xcolumn(Region::List, (xcolumn(Region::List, rows), empty)),
    )
}
