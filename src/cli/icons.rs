// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Icon linting and Vello contact-sheet rendering for `assets/icons/icons.lilufo`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use kurbo::{Affine, BezPath, Cap, Circle, Join, Line, Point, Rect, Stroke};
use masonry::imaging::Painter;
use masonry::imaging::record::{Scene, replay_transformed};
use masonry::imaging::render::ImageRenderer as _;
use runebender::formats::icon_lilufo::{
    EvaluatedIcon, ICON_FRAME_UNITS, ICON_SAFE_MAX, ICON_SAFE_MIN, IconDocument, IconLintSeverity,
    evaluate_icon, lint_icon_document, load_icon_document,
};

use super::*;
use crate::application::design::theme::Palette;
use crate::application::widgets::primitives::text_label::{self, Anchor};

const DEFAULT_ICONS_PATH: &str = "assets/icons/icons.lilufo";
const SHEET_SIZES: &[f64] = &[12.0, 16.0, 20.0, 24.0];

#[derive(clap::Subcommand)]
pub(super) enum IconsAction {
    /// Validate an icon `.lilufo` source against Runebender's grid, stroke, and geometry rules.
    Lint(IconsLintArgs),
    /// Render a retina PNG contact sheet of all icons at 12/16/20/24 px (or 4x wireframe).
    Sheet(IconsSheetArgs),
}

#[derive(clap::Args)]
pub(super) struct IconsLintArgs {
    /// Path to the icon `.lilufo` directory or file.
    #[arg(default_value = DEFAULT_ICONS_PATH)]
    path: PathBuf,
}

#[derive(clap::Args)]
pub(super) struct IconsSheetArgs {
    /// Path to the icon `.lilufo` directory or file (ignored with `--legacy-ufo`).
    #[arg(default_value = DEFAULT_ICONS_PATH)]
    path: PathBuf,
    /// Output PNG path for the rendered contact sheet.
    #[arg(long)]
    out: PathBuf,
    /// Render 4x keyline and editable centerline wireframes instead of multi-size theme strips.
    #[arg(long)]
    wireframe: bool,
    /// Theme surface to render on: `both`, `dark-gray`, `gray`, or `light`.
    #[arg(long, default_value = "both")]
    theme: String,
    /// Comma-separated subset of icon names to render.
    #[arg(long)]
    only: Option<String>,
    /// Render the currently embedded icon set instead of loading a `.lilufo` file from disk.
    #[arg(long)]
    embedded: bool,
    /// Optical weight coordinate on the `wght` axis (default 400).
    #[arg(long, default_value_t = 400.0)]
    wght: f64,
}

pub(super) fn icons_command(action: &IconsAction) -> CommandResult {
    match action {
        IconsAction::Lint(args) => icons_lint(args),
        IconsAction::Sheet(args) => icons_sheet(args),
    }
}

fn icons_lint(args: &IconsLintArgs) -> CommandResult {
    let doc = load_icon_document(&args.path)
        .map_err(|error| CliError::usage(format!("{}: {error}", args.path.display())))?;
    let report = lint_icon_document(&doc);
    let mut text = String::new();
    push_line!(
        text,
        "Icons: {}  Errors: {}  Warnings: {}",
        report.icon_count,
        report.errors,
        report.warnings
    );
    for issue in &report.issues {
        let tag = match issue.severity {
            IconLintSeverity::Error => "ERROR",
            IconLintSeverity::Warning => "WARN ",
        };
        let target = issue.glyph.as_deref().unwrap_or("<document>");
        push_line!(
            text,
            "  [{tag}] {target}: {} ({})",
            issue.message,
            issue.code
        );
    }
    if !report.ok {
        return Err(CliError::failed(format!(
            "icon lint failed with {} error(s)\n{text}",
            report.errors
        )));
    }
    Ok(CommandOutput::new(
        serde_json::to_value(&report).map_err(CliError::failed)?,
        text,
    ))
}

struct SheetEntry {
    name: String,
    codepoint: Option<u32>,
    /// Expanded outline and view box per requested logical size.
    sized: Vec<(f64, Rect, BezPath)>,
    /// Default 16px evaluation (centerlines + filled accents for wireframe mode).
    wireframe: Option<EvaluatedIcon>,
}

fn icons_sheet(args: &IconsSheetArgs) -> CommandResult {
    let filter: Option<BTreeSet<String>> = args.only.as_deref().map(|raw| {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    });

    let entries = if args.embedded {
        collect_embedded_entries(filter.as_ref())
    } else {
        let doc = load_icon_document(&args.path)
            .map_err(|error| CliError::usage(format!("{}: {error}", args.path.display())))?;
        collect_lilufo_entries(&doc, args.wght, filter.as_ref()).map_err(CliError::failed)?
    };
    if entries.is_empty() {
        return Err(CliError::usage("no matching icons to render"));
    }

    let png = if args.wireframe {
        render_wireframe_sheet(&entries, &args.theme)?
    } else {
        render_multi_size_sheet(&entries, &args.theme)?
    };
    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(CliError::failed)?;
    }
    png.save(&args.out).map_err(CliError::failed)?;

    let summary = format!(
        "Rendered {} icon(s) ({}x{} px) to {}\n",
        entries.len(),
        png.width(),
        png.height(),
        args.out.display()
    );
    Ok(CommandOutput::new(
        json!({
            "ok": true,
            "count": entries.len(),
            "width": png.width(),
            "height": png.height(),
            "out": args.out.display().to_string(),
            "wireframe": args.wireframe,
        }),
        summary,
    ))
}

fn collect_embedded_entries(filter: Option<&BTreeSet<String>>) -> Vec<SheetEntry> {
    let icons = runebender::ui::icons::icons();
    let mut names: Vec<&String> = icons.keys().collect();
    names.sort();
    names
        .into_iter()
        .filter(|name| filter.is_none_or(|set| set.contains(name.as_str())))
        .map(|name| {
            let sized = SHEET_SIZES
                .iter()
                .filter_map(|&sz| {
                    runebender::ui::icons::icon_at_size(name, sz)
                        .map(|icon| (sz, icon.view_box, icon.path.clone()))
                })
                .collect();
            SheetEntry {
                name: name.clone(),
                codepoint: None,
                sized,
                wireframe: None,
            }
        })
        .collect()
}

fn collect_lilufo_entries(
    doc: &IconDocument,
    wght: f64,
    filter: Option<&BTreeSet<String>>,
) -> Result<Vec<SheetEntry>, String> {
    let mut out = Vec::new();
    for name in doc.glyphs.keys() {
        if let Some(set) = filter
            && !set.contains(name)
        {
            continue;
        }
        let mut sized = Vec::with_capacity(SHEET_SIZES.len());
        let mut default_eval = None;
        for &sz in SHEET_SIZES {
            let eval = evaluate_icon(doc, name, sz, wght)?;
            sized.push((sz, eval.view_box, eval.path.clone()));
            if (sz - 16.0).abs() < 1e-4 {
                default_eval = Some(eval);
            }
        }
        let codepoint = default_eval.as_ref().and_then(|e| e.codepoint);
        out.push(SheetEntry {
            name: name.clone(),
            codepoint,
            sized,
            wireframe: default_eval,
        });
    }
    Ok(out)
}

fn fit_path(view_box: Rect, path: &BezPath, frame: Rect) -> BezPath {
    let scale = (frame.width() / view_box.width()).min(frame.height() / view_box.height());
    let x = frame.x0 + (frame.width() - view_box.width() * scale) / 2.0;
    let y = frame.y0 + (frame.height() - view_box.height() * scale) / 2.0;
    let transform = Affine::translate((x, y))
        * Affine::scale(scale)
        * Affine::translate((-view_box.x0, -view_box.y0));
    transform * path.clone()
}

fn load_palette_or_default(id: &str) -> Palette {
    match id {
        "light" | "dark-gray" | "gray" => Palette::load(id),
        _ => Palette::load("dark-gray"),
    }
}

fn render_scene_to_png(
    scene: &mut Scene,
    logical_width: f64,
    logical_height: f64,
    scale: f64,
) -> Result<image::RgbaImage, CliError> {
    let width = (logical_width * scale).ceil() as u32;
    let height = (logical_height * scale).ceil() as u32;
    let mut scaled = Scene::new();
    replay_transformed(scene, &mut scaled, Affine::scale(scale));
    let mut renderer = imaging_vello_cpu::VelloCpuRenderer::new(1, 1);
    let rendered = renderer
        .render_source(&mut scaled, width, height)
        .map_err(|error| CliError::failed(format!("vello render failed: {error:?}")))?;
    image::RgbaImage::from_vec(rendered.width, rendered.height, rendered.data)
        .ok_or_else(|| CliError::failed("vello produced malformed image buffer"))
}

fn render_multi_size_sheet(
    entries: &[SheetEntry],
    theme_arg: &str,
) -> Result<image::RgbaImage, CliError> {
    let palettes: Vec<Palette> = if theme_arg == "both" {
        vec![Palette::load("dark-gray"), Palette::load("light")]
    } else {
        vec![load_palette_or_default(theme_arg)]
    };
    let chrome = &palettes[0];
    let cols = entries.len().clamp(1, 8);
    let rows = entries.len().div_ceil(cols);

    let pad = 16.0;
    let gap = 10.0;
    let card_w = 148.0;
    let strip_h = 34.0;
    let header_h = 22.0;
    let card_h = header_h + strip_h * (palettes.len() as f64) + 6.0;
    let sheet_w = pad * 2.0 + (cols as f64) * card_w + ((cols - 1) as f64) * gap;
    let sheet_h = pad * 2.0 + (rows as f64) * card_h + ((rows - 1) as f64) * gap;

    let mut scene = Scene::new();
    {
        let mut dyn_painter = Painter::new(&mut scene);
        let painter = &mut dyn_painter.as_dyn();
        painter
            .fill(Rect::new(0.0, 0.0, sheet_w, sheet_h), chrome.app)
            .draw();

        for (index, entry) in entries.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let x0 = pad + (col as f64) * (card_w + gap);
            let y0 = pad + (row as f64) * (card_h + gap);
            let card = Rect::new(x0, y0, x0 + card_w, y0 + card_h);
            let rr = card.to_rounded_rect(chrome.corner_radius);
            painter.fill(rr, chrome.panel).draw();
            painter
                .stroke(rr, &Stroke::new(chrome.stroke), chrome.divider)
                .draw();

            let title = if let Some(cp) = entry.codepoint {
                format!("{}  {:04X}", entry.name, cp)
            } else {
                entry.name.clone()
            };
            text_label::draw_elided(
                painter,
                Point::new(x0 + 8.0, y0 + header_h * 0.5),
                &title,
                chrome.typography.caption_size,
                chrome.text_muted,
                Anchor::Start,
                card_w - 16.0,
            );

            for (p_idx, pal) in palettes.iter().enumerate() {
                let sy0 = y0 + header_h + (p_idx as f64) * strip_h;
                let strip = Rect::new(x0 + 4.0, sy0, x0 + card_w - 4.0, sy0 + strip_h - 3.0);
                let srr = strip.to_rounded_rect(pal.control_radius);
                painter.fill(srr, pal.panel).draw();
                painter
                    .stroke(srr, &Stroke::new(pal.stroke), pal.divider)
                    .draw();

                let mut cursor_x = strip.x0 + 10.0;
                let cy = (strip.y0 + strip.y1) * 0.5;
                for (sz, view_box, path) in &entry.sized {
                    let frame = Rect::new(cursor_x, cy - *sz * 0.5, cursor_x + *sz, cy + *sz * 0.5);
                    let fitted = fit_path(*view_box, path, frame);
                    painter.fill(&fitted, pal.text).draw();
                    cursor_x += *sz + 12.0;
                }
            }
        }
    }
    render_scene_to_png(&mut scene, sheet_w, sheet_h, 2.0)
}

fn render_wireframe_sheet(
    entries: &[SheetEntry],
    theme_arg: &str,
) -> Result<image::RgbaImage, CliError> {
    let pal = load_palette_or_default(theme_arg);
    let cols = entries.len().clamp(1, 8);
    let rows = entries.len().div_ceil(cols);

    let pad = 16.0;
    let gap = 10.0;
    let box_sz = 96.0;
    let card_w = box_sz + 16.0;
    let header_h = 22.0;
    let card_h = header_h + box_sz + 12.0;
    let sheet_w = pad * 2.0 + (cols as f64) * card_w + ((cols - 1) as f64) * gap;
    let sheet_h = pad * 2.0 + (rows as f64) * card_h + ((rows - 1) as f64) * gap;

    let mut scene = Scene::new();
    {
        let mut dyn_painter = Painter::new(&mut scene);
        let painter = &mut dyn_painter.as_dyn();
        painter
            .fill(Rect::new(0.0, 0.0, sheet_w, sheet_h), pal.app)
            .draw();

        let grid_color = pal.divider.with_alpha(pal.opacity.ghost);
        let keyline_color = pal.text_muted.with_alpha(pal.opacity.underlay);
        let fill_color = pal.text.with_alpha(pal.opacity.underlay);
        let skeleton_color = pal.role("accent");
        let accent_fill_color = pal.role("warning");

        for (index, entry) in entries.iter().enumerate() {
            let col = index % cols;
            let row = index / cols;
            let x0 = pad + (col as f64) * (card_w + gap);
            let y0 = pad + (row as f64) * (card_h + gap);
            let card = Rect::new(x0, y0, x0 + card_w, y0 + card_h);
            let rr = card.to_rounded_rect(pal.corner_radius);
            painter.fill(rr, pal.panel).draw();
            painter
                .stroke(rr, &Stroke::new(pal.stroke), pal.divider)
                .draw();

            text_label::draw_elided(
                painter,
                Point::new(x0 + 8.0, y0 + header_h * 0.5),
                &entry.name,
                pal.typography.caption_size,
                pal.text_muted,
                Anchor::Start,
                card_w - 16.0,
            );

            let frame = Rect::new(
                x0 + 8.0,
                y0 + header_h,
                x0 + 8.0 + box_sz,
                y0 + header_h + box_sz,
            );
            painter.fill(frame, pal.canvas).draw();

            // 16x16 pixel grid.
            let step = box_sz / 16.0;
            for i in 1..16 {
                let offset = (i as f64) * step;
                painter
                    .stroke(
                        Line::new((frame.x0 + offset, frame.y0), (frame.x0 + offset, frame.y1)),
                        &Stroke::new(pal.stroke),
                        grid_color,
                    )
                    .draw();
                painter
                    .stroke(
                        Line::new((frame.x0, frame.y0 + offset), (frame.x1, frame.y0 + offset)),
                        &Stroke::new(pal.stroke),
                        grid_color,
                    )
                    .draw();
            }

            // Safe margin box (48..720) and optical circle keyline (diameter 624).
            let scale = box_sz / ICON_FRAME_UNITS;
            let safe = Rect::new(
                frame.x0 + ICON_SAFE_MIN * scale,
                frame.y0 + ICON_SAFE_MIN * scale,
                frame.x0 + ICON_SAFE_MAX * scale,
                frame.y0 + ICON_SAFE_MAX * scale,
            );
            painter
                .stroke(safe, &Stroke::new(pal.stroke), keyline_color)
                .draw();
            let circle = Circle::new(
                Point::new(frame.x0 + box_sz * 0.5, frame.y0 + box_sz * 0.5),
                312.0 * scale,
            );
            painter
                .stroke(circle, &Stroke::new(pal.stroke), keyline_color)
                .draw();

            if let Some(eval) = &entry.wireframe {
                let expanded = fit_path(eval.view_box, &eval.path, frame);
                painter.fill(&expanded, fill_color).draw();
                for center in &eval.centerlines {
                    let fitted = fit_path(eval.view_box, center, frame);
                    painter
                        .stroke(
                            &fitted,
                            &Stroke::new(pal.stroke_emphasis)
                                .with_caps(Cap::Round)
                                .with_join(Join::Round),
                            skeleton_color,
                        )
                        .draw();
                }
                for filled in &eval.filled_paths {
                    let fitted = fit_path(eval.view_box, filled, frame);
                    painter
                        .stroke(
                            &fitted,
                            &Stroke::new(pal.stroke_emphasis),
                            accent_fill_color,
                        )
                        .draw();
                }
            } else if let Some((_, vb, path)) = entry.sized.first() {
                let fitted = fit_path(*vb, path, frame);
                painter.fill(&fitted, fill_color).draw();
            }
        }
    }
    render_scene_to_png(&mut scene, sheet_w, sheet_h, 2.0)
}
