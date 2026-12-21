// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native glyph review, following the Virtua proof's quiet page hierarchy.
//!
//! Compare and Toggle read the same explicit comparison and fit both drawings
//! together. The pinned Before survives a return to editing; proposals are
//! chosen by identity and Apply is limited to the glyph actually reviewed.

use crate::application::controller::features::review::{
    ReviewComparison, ReviewDrawing, ReviewMode,
};
use crate::application::design::areas::proof as design;
use crate::application::design::recipes::{self, proof as page};
use crate::application::design::theme::Palette;
use crate::application::design::{Region, Space, column, row};
use crate::application::state::workspace::Workspace;
use crate::application::views::label;
use masonry::imaging::Painter;
use masonry::kurbo::{Affine, Rect, Shape, Size};
use masonry::layout::{Dim, Length};
use masonry::properties::Dimensions;
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::{FlexExt as _, FlexSpacer, canvas, sized_box};

pub(crate) fn proof_view(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    if app.review.agent_vision
        && let Some(png) = &app.review.last_vision
    {
        let appearance = app.palette.proof_page(app.review.dark);
        let pal = appearance.as_ref();
        let content = super::node_graph::decoded_png(png).map_or_else(
            || recipes::prose(pal, "The captured image could not be decoded.".into()).boxed(),
            |pixels| {
                xilem::view::image(pixels)
                    .alt_text("Last source geometry proof delivered to the agent")
                    .boxed()
            },
        );
        return page::surface(
            pal,
            column(
                Region::List,
                (
                    page::header_band(page::heading_row(
                        pal,
                        "Agent vision".into(),
                        page::tab(pal, "Return to proof", false, false, |app| {
                            app.review.agent_vision = false;
                        }),
                    )),
                    page::rule(pal),
                    content.flex(1.0),
                ),
            )
            .gap(Space::None)
            .padding(page::inset()),
        )
        .boxed();
    }
    if matches!(app.review.mode, ReviewMode::Waterfall | ReviewMode::Text) {
        return reading::reading_view(app).boxed();
    }
    let appearance = app.palette.proof_page(app.review.dark);
    let pal = appearance.as_ref();
    let comparison = app.review_comparison();
    let qa_badge = proposal_qa_badge(app, pal, &comparison);
    let family = app
        .font
        .font_info()
        .names
        .family_name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Untitled".into());
    let codepoint = app
        .font
        .glyphs
        .iter()
        .find(|entry| entry.name == comparison.glyph)
        .and_then(|entry| entry.codepoint);
    let has_pair = comparison.before.is_some();
    let toggle = app.review.mode == ReviewMode::Toggle;
    let show_before = app.review.show_before && has_pair;
    let mode_bar = mode_bar(app, pal);
    let revision_controls = toggle.then(|| {
        row(
            Region::Inline,
            (
                page::tab(
                    pal,
                    comparison.left_caption,
                    show_before,
                    !has_pair,
                    |app| app.show_review_revision(true),
                ),
                page::tab(pal, comparison.right_caption, !show_before, false, |app| {
                    app.show_review_revision(false);
                }),
                FlexSpacer::Flex(1.0),
                page::tab(
                    pal,
                    "Toggle",
                    false,
                    !has_pair,
                    Workspace::toggle_review_revision,
                ),
            ),
        )
        .gap(Length::px(design::COMPACT_GAP))
    });
    let actions = comparison.proposal_task.as_ref().map(|task| {
        let task = task.clone();
        let multi = comparison.proposal_glyph_count > 1;
        let discard_label = if multi {
            format!("Discard all ({})", comparison.proposal_glyph_count)
        } else {
            "Discard proposal".into()
        };
        row(
            Region::Inline,
            (
                sized_box(page::action(
                    pal,
                    "Apply glyph".into(),
                    false,
                    !comparison.can_apply_glyph,
                    Workspace::apply_review_glyph,
                ))
                .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                .flex(1.0),
                multi.then(|| {
                    sized_box(page::action(
                        pal,
                        "Reject glyph".into(),
                        false,
                        false,
                        Workspace::reject_review_glyph,
                    ))
                    .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                    .flex(1.0)
                }),
                sized_box(page::action(pal, discard_label, false, false, move |app| {
                    app.discard_proposal(&task);
                }))
                .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                .flex(1.0),
            ),
        )
        .gap(Length::px(design::COMPACT_GAP))
    });
    let hint = comparison
        .message
        .clone()
        .or_else(|| proposal_shortcuts(&comparison));
    let captions = if toggle || !has_pair {
        vec![if show_before {
            comparison.left_caption
        } else {
            comparison.right_caption
        }]
    } else {
        vec![comparison.left_caption, comparison.right_caption]
    };
    let captions: Vec<_> = captions
        .into_iter()
        .map(|caption| {
            sized_box(page::caption(pal, caption.into()))
                .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                .flex(1.0)
        })
        .collect();
    let show_references =
        app.review.reading.show_references && !app.review.reading.references.faces.is_empty();
    let hinted_note = hinted_preview_note(app).map(|note| page::band(recipes::prose(pal, note)));
    let specimens = if show_references {
        column(
            Region::List,
            (
                references::specimens(app, pal, comparison, codepoint).flex(1.0),
                hinted_note,
            ),
        )
        .gap(Space::None)
        .boxed()
    } else {
        column(
            Region::List,
            (
                row(Region::Inline, captions).gap(Length::px(design::COLUMN_GAP)),
                specimen(app, pal, comparison, app.review.mode, show_before).flex(1.0),
                hinted_note,
            ),
        )
        .gap(Space::None)
        .boxed()
    };
    page::surface(
        pal,
        column(
            Region::List,
            (
                page::header_band(page::heading_row(
                    pal,
                    family,
                    row(
                        Region::Inline,
                        (
                            agent_vision_button(app, pal),
                            reading::reference_button(app, pal),
                            reference_binary_button(app, pal),
                            page::tab(pal, "Dark", app.review.dark, false, |app| {
                                app.review.dark = !app.review.dark;
                            }),
                        ),
                    )
                    .gap(Length::px(design::COMPACT_GAP)),
                )),
                page::rule(pal),
                mode_bar,
                page::band(
                    row(
                        Region::Inline,
                        (
                            page::tab(pal, "Red pencil", app.review.pencil, false, |app| {
                                app.review.pencil = !app.review.pencil;
                            }),
                            page::tab(pal, "Undo ink", false, false, |app| {
                                let prefix = crate::application::widgets::proof_pencil::prefix(app);
                                app.review.annotations.lock().unwrap().undo(&prefix);
                            }),
                            page::tab(pal, "Clear ink", false, false, |app| {
                                let prefix = crate::application::widgets::proof_pencil::prefix(app);
                                app.review.annotations.lock().unwrap().clear(&prefix);
                            }),
                        ),
                    )
                    .gap(Length::px(design::COMPACT_GAP)),
                ),
                (app.review.mode != ReviewMode::Compare).then(|| page::rule(pal)),
                comparison_picker(app, pal),
                revision_controls.map(page::band),
                actions.map(page::band),
                qa_badge.map(page::band),
                hint.map(|text| page::band(recipes::prose(pal, text))),
                reference_binary_diff_band(app, pal),
                reading::reference_errors(app, pal).map(page::band),
                specimens.flex(1.0),
            ),
        )
        .gap(Space::None)
        .padding(page::inset()),
    )
    .boxed()
}

fn proposal_qa_badge(
    app: &Workspace,
    pal: &Palette,
    comparison: &ReviewComparison,
) -> Option<impl WidgetView<Workspace> + use<>> {
    app.review_qa_badge(comparison)
        .map(|badge| page::caption(pal, badge))
}

fn proposal_shortcuts(comparison: &ReviewComparison) -> Option<String> {
    comparison
        .proposal_task
        .as_ref()
        .map(|_| "Y Apply glyph · N Discard proposal · Shift+N Next proposal".into())
}

fn agent_vision_button(
    app: &Workspace,
    pal: &Palette,
) -> Option<impl WidgetView<Workspace> + use<>> {
    app.review.last_vision.as_ref().map(|_| {
        page::tab(pal, "Agent vision", false, false, |app| {
            app.review.agent_vision = true;
        })
    })
}

/// Maximum number of changed glyph chips shown in the reference binary diff summary.
const MAX_DIFF_GLYPH_CHIPS: usize = 8;

/// Collect up to [`MAX_DIFF_GLYPH_CHIPS`] unique changed glyph names, prioritizing outline
/// changes, then advance-width changes, then newly added glyphs.
fn changed_glyph_chips(
    report: &runebender::analysis::binary_diff::BinaryDiffReport,
) -> Vec<String> {
    let mut glyphs = Vec::with_capacity(MAX_DIFF_GLYPH_CHIPS);
    let candidates = report
        .outline_diffs
        .iter()
        .map(|diff| diff.glyph.as_str())
        .chain(report.width_diffs.iter().map(|diff| diff.glyph.as_str()))
        .chain(report.added_glyphs.iter().map(String::as_str));
    for name in candidates {
        if glyphs.len() == MAX_DIFF_GLYPH_CHIPS {
            break;
        }
        if !glyphs.iter().any(|existing: &String| existing == name) {
            glyphs.push(name.to_owned());
        }
    }
    glyphs
}

fn reference_binary_button(app: &Workspace, pal: &Palette) -> impl WidgetView<Workspace> + use<> {
    let active = app.reference_binary_label().is_some();
    page::tab(
        pal,
        "Diff binary…",
        active,
        false,
        Workspace::choose_reference_binary_diff,
    )
}

fn reference_binary_diff_band(
    app: &Workspace,
    pal: &Palette,
) -> Option<impl WidgetView<Workspace> + use<>> {
    let label_text = app.reference_binary_label()?;
    let header = row(
        Region::Inline,
        (
            sized_box(recipes::prose(pal, format!("Reference: {label_text}")))
                .dims(Dimensions::new(Dim::Fixed(Length::ZERO), Dim::Auto))
                .flex(1.0),
            page::tab(
                pal,
                "Clear",
                false,
                false,
                Workspace::clear_reference_binary_diff,
            ),
        ),
    )
    .gap(Length::px(design::COMPACT_GAP));
    let report = app.reference_binary_diff_report();
    let summary = report
        .as_ref()
        .map(|report| recipes::prose(pal, report.summary_line()));
    let chips = report.as_ref().and_then(|report| {
        let names = changed_glyph_chips(report);
        if names.is_empty() {
            return None;
        }
        let current = app.session.glyph_name.as_str();
        let controls: Vec<_> = names
            .into_iter()
            .map(|name| {
                let active = name == current;
                let target = name.clone();
                recipes::rows::chip(pal, name, active, move |app| {
                    if let Some(index) = app.font.index_of(&target) {
                        app.open_glyph(index);
                    } else {
                        app.open_glyph_tab(&target);
                    }
                })
            })
            .collect();
        Some(crate::application::widgets::even_row::flex_wrap(
            controls,
            Space::Sm.px(),
        ))
    });
    Some(page::band(
        column(Region::List, (header, summary, chips)).gap(Length::px(design::COMPACT_GAP)),
    ))
}

fn mode_bar(app: &Workspace, pal: &Palette) -> impl WidgetView<Workspace> + use<> {
    let modes = [
        ("Compare", ReviewMode::Compare),
        ("Toggle", ReviewMode::Toggle),
        ("Waterfall", ReviewMode::Waterfall),
        ("Text", ReviewMode::Text),
    ];
    let tabs: Vec<_> = modes
        .into_iter()
        .map(|(name, mode)| {
            page::tab(pal, name, app.review.mode == mode, false, move |app| {
                app.select_review_mode(mode);
            })
        })
        .collect();
    let glyph = &app.session.glyph_name;
    let identity = app
        .font
        .glyphs
        .iter()
        .find(|entry| &entry.name == glyph)
        .and_then(|entry| entry.codepoint)
        .map_or_else(
            || "Unencoded glyph".into(),
            |c| format!("U+{:04X}", u32::from(c)),
        );
    column(
        Region::List,
        (
            page::heading_band(page::heading_row(
                pal,
                format!("{glyph}  {identity}"),
                row(Region::Inline, tabs).gap(Length::px(design::COMPACT_GAP)),
            )),
            // Compare's specimen captions supply the next rule without a revision toolbar.
            (app.review.mode != ReviewMode::Compare).then(|| page::rule(pal)),
        ),
    )
    .gap(Space::None)
}

mod reading;
pub(crate) mod references;

fn project_specimens(
    project: &runebender::font::project::Project,
) -> Vec<runebender::formats::lilufo::BridgedSpecimen> {
    if let Some(lib) = project.document_designspace_lib() {
        let specimens = runebender::formats::lilufo::read_specimens_from_lib(&lib);
        if !specimens.is_empty() {
            return specimens;
        }
    }
    project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        .and_then(|source| project.document_source_lib(source))
        .map(|lib| runebender::formats::lilufo::read_specimens_from_lib(&lib))
        .unwrap_or_default()
}

fn format_specimen_size(size: f64) -> String {
    let rounded = (size * 10.0).round() / 10.0;
    if (rounded - rounded.round()).abs() < 1e-6 {
        format!("{:.0}", rounded.round())
    } else {
        format!("{rounded:.1}")
    }
}

fn apply_project_specimen(
    app: &mut Workspace,
    specimen: &runebender::formats::lilufo::BridgedSpecimen,
) {
    use crate::application::controller::features::review_reading::Sample;

    app.review.reading.custom = specimen.text.clone();
    app.review.reading.sample = Sample::Custom;
    app.review.reading.sample_menu_open = false;
    if specimen.size.is_finite() && specimen.size > 0.0 {
        let clamped = specimen.size.clamp(8.0, 160.0);
        app.review.reading.size = clamped;
        app.review.reading.size_buf = format_specimen_size(clamped);
    }
}

fn specimen_picker(app: &Workspace, pal: &Palette) -> Option<impl WidgetView<Workspace> + use<>> {
    use crate::application::controller::features::review_reading::Sample;

    if !matches!(app.review.mode, ReviewMode::Waterfall | ReviewMode::Text) {
        return None;
    }
    let specimens = project_specimens(&app.font.project);
    if specimens.is_empty() {
        return None;
    }
    let choices: Vec<_> = specimens
        .into_iter()
        .map(|spec| {
            let active = app.review.reading.sample == Sample::Custom
                && app.review.reading.custom == spec.text;
            let title = format!("Specimen · {}", spec.name);
            page::action(pal, title, active, false, move |app| {
                apply_project_specimen(app, &spec);
            })
        })
        .collect();
    Some(page::band(
        column(
            Region::List,
            (
                label("Specimens")
                    .text_size(pal.typography.body_size)
                    .color(pal.text),
                column(Region::List, choices).gap(Length::px(design::COMPACT_GAP)),
            ),
        )
        .gap(Length::px(design::COMPACT_GAP)),
    ))
}

fn comparison_picker(app: &Workspace, pal: &Palette) -> Option<impl WidgetView<Workspace> + use<>> {
    let selected = app.ai_tools.ai.preview_task.clone();
    let tasks: Vec<_> = app
        .ai_tools
        .ai
        .proposals
        .iter()
        .filter(|proposal| proposal.glyphs.contains(&app.session.glyph_name))
        .map(|proposal| proposal.task.clone())
        .collect();
    // A comparison source is not a revision switch. Keep sources visible and omit
    // the redundant chooser entirely when only Before / Working is available.
    let comparisons = (!tasks.is_empty()).then(|| {
        let choices: Vec<_> = std::iter::once(None)
            .chain(tasks.into_iter().map(Some))
            .map(|task| {
                let active = task == selected;
                let title = task.as_ref().map_or_else(
                    || "Before / Working".into(),
                    |name| format!("Working / {name}"),
                );
                page::action(pal, title, active, false, move |app| {
                    app.select_review_proposal(task.clone());
                })
            })
            .collect();
        page::band(
            column(
                Region::List,
                (
                    label("Comparison source")
                        .text_size(pal.typography.body_size)
                        .color(pal.text),
                    column(Region::List, choices).gap(Length::px(design::COMPACT_GAP)),
                ),
            )
            .gap(Length::px(design::COMPACT_GAP)),
        )
    });
    let specimens = specimen_picker(app, pal);
    (comparisons.is_some() || specimens.is_some())
        .then(|| column(Region::List, (comparisons, specimens)).gap(Space::None))
}

/// Draw both sides in one field, so layout cannot give them different fit constraints.
fn specimen(
    app: &Workspace,
    pal: &Palette,
    comparison: ReviewComparison,
    mode: ReviewMode,
    show_before: bool,
) -> impl WidgetView<Workspace> + use<> {
    let ink = pal.proof_ink();
    let bounds = comparison_bounds(&comparison.working, comparison.before.as_ref());
    let paired = comparison.before.is_some() && mode == ReviewMode::Compare;
    use crate::application::widgets::proof_pencil::{self, Mapping};
    let drawings = if paired {
        vec![comparison.before.as_ref().unwrap(), &comparison.working]
    } else if show_before {
        vec![comparison.before.as_ref().unwrap_or(&comparison.working)]
    } else {
        vec![&comparison.working]
    };
    let mapping = Mapping {
        keys: drawings
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                proof_pencil::card_key(
                    app,
                    d,
                    if (paired && i == 0) || (!paired && show_before) {
                        comparison.left_caption
                    } else {
                        comparison.right_caption
                    },
                )
            })
            .collect(),
        bounds,
        paired,
        centered: false,
    };
    sized_box(proof_pencil::proof_pencil(
        canvas(move |_: &mut Workspace, _, scene, size: Size| {
            let (left, right) = comparison_transforms(bounds, size, paired);
            let mut painter = Painter::new(scene);
            if paired {
                if let Some(before) = &comparison.before {
                    painter.fill(&(left * &*before.outline), ink).draw();
                }
                painter
                    .fill(&(right * &*comparison.working.outline), ink)
                    .draw();
            } else {
                let drawing = if show_before {
                    comparison.before.as_ref().unwrap_or(&comparison.working)
                } else {
                    &comparison.working
                };
                painter.fill(&(left * &*drawing.outline), ink).draw();
            }
        }),
        mapping,
        app.review.annotations.clone(),
        app.review.pencil,
        app.palette.proof_pencil_ink(),
    ))
    .dims(Dimensions::new(Dim::Stretch, Dim::Stretch))
}

/// Draw one glyph's hinted outline preview from a compiled font snapshot.
///
/// Shares the `skrifa` smooth hinting configuration used by the proof compiler so native proof
/// inspection matches rendered proofs without mutating workspace state.
pub(crate) fn hinted_glyph_preview(
    compiled: &runebender::font::compiler::CompiledFont,
    glyph_name: &str,
    pixels_per_em: f64,
    normalized_location: &[f64],
) -> Option<kurbo::BezPath> {
    let glyph_id = *compiled.glyph_ids.get(glyph_name)?;
    runebender::font::compiler::proof::hinted_outline_for_glyph(
        &compiled.bytes,
        glyph_id,
        pixels_per_em,
        normalized_location,
    )
    .ok()
}

/// Summarize hinted outline preview status for the open glyph's compiled baseline, when ready.
fn hinted_preview_note(app: &Workspace) -> Option<String> {
    let compiled = app.review_before_font()?.result()?.ok()?;
    let ppem = app.review.reading.size;
    let normalized = app.font.normalized_values(&app.axis_values);
    let outline = hinted_glyph_preview(&compiled, &app.session.glyph_name, ppem, &normalized)?;
    let engine =
        if runebender::font::compiler::proof::font_prefers_hinting_interpreter(&compiled.bytes) {
            "embedded hints"
        } else {
            "auto-hinter"
        };
    let contours = outline
        .elements()
        .iter()
        .filter(|element| matches!(element, kurbo::PathEl::MoveTo(_)))
        .count();
    if contours == 0 {
        Some(format!("Hinted preview ({ppem:.0} px, {engine})"))
    } else {
        let noun = if contours == 1 { "contour" } else { "contours" };
        Some(format!(
            "Hinted preview ({ppem:.0} px, {engine}, {contours} {noun})"
        ))
    }
}

/// Include sidebearings, overhangs and both revisions, even when Toggle hides one.
pub(crate) fn comparison_bounds(working: &ReviewDrawing, before: Option<&ReviewDrawing>) -> Rect {
    let drawings = [Some(working), before];
    let advance = drawings
        .iter()
        .flatten()
        .map(|drawing| drawing.advance)
        .fold(1.0, f64::max);
    let ink = drawings
        .into_iter()
        .flatten()
        .filter(|drawing| !drawing.outline.elements().is_empty())
        .map(|drawing| drawing.outline.bounding_box())
        .reduce(|a, b| a.union(b));
    ink.map_or(Rect::new(0.0, 0.0, advance, 1.0), |ink| {
        Rect::new(
            ink.x0.min(0.0),
            ink.y0.min(0.0),
            ink.x1.max(advance),
            ink.y1.max(1.0),
        )
    })
}

/// Fit one shared ink/advance box into equal fields, with a shared baseline.
pub(crate) fn comparison_transforms(bounds: Rect, size: Size, paired: bool) -> (Affine, Affine) {
    let gap = if paired {
        design::COLUMN_GAP.min(size.width.max(0.0))
    } else {
        0.0
    };
    let width = if paired {
        (size.width - gap) / 2.0
    } else {
        size.width
    };
    let inset = design::INK_INSET
        .min(width.max(0.0) / 2.0)
        .min(size.height.max(0.0) / 2.0);
    let scale = ((width - 2.0 * inset).max(0.0) / bounds.width().max(1.0))
        .min((size.height - 2.0 * inset).max(0.0) / bounds.height().max(1.0));
    let x = (width - bounds.width() * scale) / 2.0 - bounds.x0 * scale;
    let y = (size.height - bounds.height() * scale) / 2.0 + bounds.y1 * scale;
    let left = Affine::scale_non_uniform(scale, -scale).then_translate((x, y).into());
    (left, left.then_translate((width + gap, 0.0).into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::kurbo::{BezPath, Point};
    use std::sync::Arc;

    fn drawing(ink: Rect, advance: f64) -> ReviewDrawing {
        ReviewDrawing {
            outline: Arc::new(ink.to_path(0.1)),
            advance,
        }
    }

    #[test]
    fn unequal_revisions_share_scale_baseline_and_room_for_overhangs() {
        let working = drawing(Rect::new(-120.0, -220.0, 840.0, 900.0), 600.0);
        let before = drawing(Rect::new(0.0, 0.0, 300.0, 700.0), 700.0);
        let bounds = comparison_bounds(&working, Some(&before));
        for size in [
            Size::new(240.0, 160.0),
            Size::new(800.0, 500.0),
            Size::new(1400.0, 900.0),
        ] {
            let (a, b) = comparison_transforms(bounds, size, true);
            assert_eq!(a.as_coeffs()[..4], b.as_coeffs()[..4]);
            assert_eq!((a * Point::ORIGIN).y, (b * Point::ORIGIN).y);
            let width = (size.width - design::COLUMN_GAP) / 2.0;
            for (transform, start) in [(a, 0.0), (b, width + design::COLUMN_GAP)] {
                let fit = transform.transform_rect_bbox(bounds);
                assert!(fit.x0 >= start && fit.x1 <= start + width);
                assert!(fit.y0 >= 0.0 && fit.y1 <= size.height);
            }
        }
    }

    #[test]
    fn toggle_uses_both_revisions_for_fitting_even_when_one_is_hidden() {
        let before = drawing(Rect::new(0.0, 0.0, 200.0, 700.0), 300.0);
        let working = drawing(Rect::new(-100.0, -300.0, 1000.0, 900.0), 900.0);
        let size = Size::new(500.0, 400.0);
        let bounds = comparison_bounds(&working, Some(&before));
        let swapped = comparison_bounds(&before, Some(&working));
        assert_eq!(
            comparison_transforms(bounds, size, false),
            comparison_transforms(swapped, size, false)
        );
        assert_ne!(
            comparison_transforms(bounds, size, false),
            comparison_transforms(comparison_bounds(&before, None), size, false)
        );
    }

    #[test]
    fn empty_glyphs_and_a_collapsed_specimen_have_finite_transforms() {
        let empty = ReviewDrawing {
            outline: Arc::new(BezPath::new()),
            advance: 0.0,
        };
        let bounds = comparison_bounds(&empty, None);
        for size in [Size::ZERO, Size::new(12.0, 8.0), Size::new(800.0, 400.0)] {
            for paired in [true, false] {
                let (a, b) = comparison_transforms(bounds, size, paired);
                assert!(
                    a.as_coeffs()
                        .iter()
                        .chain(b.as_coeffs().iter())
                        .all(|v| v.is_finite())
                );
            }
        }
    }

    #[test]
    fn hinted_glyph_preview_draws_compiled_outline_at_requested_size() {
        let mut app = Workspace::untitled().expect("a new font opens");
        let address = app.font.active_layer_address("A").unwrap();
        app.font
            .project
            .edit_document_layer("A", &address.layer, |draft| {
                draft.add_shape_contour(Rect::new(100.0, 0.0, 500.0, 700.0), false)?;
                Ok(())
            })
            .unwrap();
        let snapshot = runebender::font::compiler::proof::compile(
            runebender::font::compiler::proof::capture(&app.font.project).unwrap(),
        )
        .unwrap();
        let compiled = snapshot.compiled_font();
        let hinted = hinted_glyph_preview(&compiled, "A", 32.0, &[])
            .expect("compiled glyph A should produce a hinted preview outline");
        let bounds = hinted.bounding_box();
        assert!(
            !hinted.is_empty() && bounds.width() > 1.0 && bounds.height() > 1.0,
            "hinted preview outline should have non-zero pixel bounds, got {bounds:?}"
        );
        assert!(
            bounds.x0.is_finite()
                && bounds.y0.is_finite()
                && bounds.x1.is_finite()
                && bounds.y1.is_finite(),
            "hinted preview outline bounds must be finite"
        );
    }

    #[test]
    fn project_specimens_extract_from_lilufo_and_apply_in_reading_proof() {
        use crate::application::controller::features::review_reading::Sample;
        use crate::application::state::workspace::AppState;

        let untitled = Workspace::untitled().expect("untitled workspace opens");
        assert!(
            project_specimens(&untitled.font.project).is_empty(),
            "untitled font has no project specimens"
        );

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("SpecimensProof.lilufo.json");
        std::fs::write(
            &path,
            r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Specimen Proof Test",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"},
    "assets": {
      "sheet_scan": {
        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "size": 64,
        "media_type": "image/png",
        "uri": "assets/sheet.png"
      }
    }
  },
  "axes": {
    "axes": [{"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700}],
    "bookmarks": {
      "regular": {"at": {"wght": 400}},
      "bold": {"at": {"wght": 700}}
    }
  },
  "specimens": {
    "sheets": {
      "revival": {
        "asset": "sheet_scan",
        "provenance": "public_domain_scan",
        "width_px": 1600,
        "height_px": 600,
        "lines": [
          {
            "id": "headline",
            "text": "Hamburgefonstiv",
            "at": {"opsz": 64},
            "baseline_px": [[0, 300], [1500, 300]],
            "px_per_upm": 0.064
          }
        ]
      }
    }
  },
  "style": {
    "name": "Upright",
    "vertical_metrics": {
      "typo_ascender": 800,
      "typo_descender": -200,
      "typo_line_gap": 0,
      "win_ascent": 900,
      "win_descent": 250,
      "hhea_ascender": 800,
      "hhea_descender": -200,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "I": {
      "unicodes": ["U+0049"],
      "origin": {
        "at": "@regular",
        "width": 260,
        "contours": [
          {
            "id": "stem",
            "segments": [
              ["M", "bl", [80, 0]],
              ["L", "br", [180, 0]],
              ["L", "tr", [180, 700]],
              ["L", "tl", [80, 700]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "bold",
          "at": "@bold",
          "width": 320,
          "contours": {
            "stem": {
              "bl": [[60, 0]],
              "br": [[260, 0]],
              "tr": [[260, 700]],
              "tl": [[60, 700]]
            }
          }
        }
      ]
    }
  }
}"#,
        )
        .expect("write lilufo specimen fixture");

        let mut app_state = AppState::open(Some(&path));
        let app = app_state
            .workspace
            .as_mut()
            .expect("lilufo workspace opens");
        let specimens = project_specimens(&app.font.project);
        assert_eq!(specimens.len(), 1, "expected 1 calibrated specimen entry");
        assert_eq!(
            specimens[0].name, "revival · headline",
            "specimen display name matches sheet and line id"
        );
        assert_eq!(
            specimens[0].text, "Hamburgefonstiv",
            "specimen text extracted"
        );
        assert!(
            (specimens[0].size - 64.0).abs() < 1e-6,
            "specimen opsz size extracted"
        );

        app.review.mode = ReviewMode::Text;
        {
            let appearance = app.palette.proof_page(app.review.dark);
            assert!(
                specimen_picker(app, appearance.as_ref()).is_some(),
                "specimen picker shows in Reading Proof mode"
            );
        }
        apply_project_specimen(app, &specimens[0]);
        assert_eq!(
            app.review.reading.sample,
            Sample::Custom,
            "applying a specimen switches reading sample to Custom"
        );
        assert_eq!(
            app.review_sample_text(),
            "Hamburgefonstiv",
            "reading sample text updates to specimen text"
        );
        assert!(
            (app.review.reading.size - 64.0).abs() < 1e-6,
            "reading proof size updates to specimen size"
        );
        assert_eq!(
            app.review.reading.size_buf, "64",
            "reading proof size input buffer updates"
        );
    }

    #[test]
    fn changed_glyph_chips_prioritizes_outlines_widths_and_added_up_to_limit() {
        use runebender::analysis::binary_diff::{
            BinaryDiffReport, GlyphOutlineDiff, GlyphWidthDiff,
        };

        let outline = |glyph: &str| GlyphOutlineDiff {
            glyph: glyph.into(),
            bbox_delta: 10.0,
            area_delta: 100.0,
            element_count_before: 4,
            element_count_after: 4,
        };
        let width = |glyph: &str| GlyphWidthDiff {
            glyph: glyph.into(),
            before: 500.0,
            after: 540.0,
            delta: 40.0,
        };

        let report = BinaryDiffReport {
            outline_diffs: vec![outline("A"), outline("B"), outline("C")],
            width_diffs: vec![width("B"), width("D"), width("E"), width("F")],
            added_glyphs: vec!["G".into(), "H".into(), "I".into(), "J".into(), "K".into()],
            ..BinaryDiffReport::default()
        };

        assert_eq!(
            changed_glyph_chips(&report),
            vec!["A", "B", "C", "D", "E", "F", "G", "H"],
            "chips prioritize unique outline diffs, then width diffs, then added glyphs, capped at 8"
        );
        assert!(
            changed_glyph_chips(&BinaryDiffReport::default()).is_empty(),
            "identical report yields no changed glyph chips"
        );
    }
}

#[cfg(test)]
#[path = "proof_tests.rs"]
mod layout_tests;
