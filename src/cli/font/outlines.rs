// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Outline analysis and metaball conversion commands.

use super::*;
use runebender::analysis::weight_debt;
use runebender::outline::embolden;

/// Arguments of `bolden`.
#[derive(clap::Args)]
pub(in crate::cli) struct BoldenArgs {
    /// The lighter master.
    #[arg(long)]
    from: PathBuf,
    /// The heavier master, part-drawn.
    #[arg(long)]
    to: PathBuf,
    /// Glyphs to learn from. Defaults to n,o,H,O.
    #[arg(long, value_delimiter = ',')]
    references: Option<Vec<String>>,
    /// Glyphs to report on. Defaults to every one still identical
    /// in both masters, which is the work not yet done.
    #[arg(long, value_delimiter = ',')]
    glyphs: Option<Vec<String>>,
    /// Stop after this many.
    #[arg(long, default_value = "40")]
    limit: usize,
    /// Score the learned offset against glyphs drawn in both
    /// masters instead of listing what is undrawn.
    #[arg(long)]
    check: bool,
}

/// What the reference glyphs say the heavier master should do.
///
/// Reports rather than writes. Seeing the offset and the list first is
/// the difference between a tool you can trust with a font and one you
/// run once and then undo.
/// The debt and the scores come from [`weight_debt`]; this function only orders and prints them.
pub(in crate::cli) fn bolden(args: &BoldenArgs) -> CommandResult {
    let light = open_project(&args.from)?;
    let heavy = open_project(&args.to)?;
    let light_master = (&light, light.source_id(0).expect("one source"));
    let heavy_master = (&heavy, heavy.source_id(0).expect("one source"));
    let light_layer =
        weight_debt::default_layer(light_master.0, light_master.1).expect("one source");
    let heavy_layer =
        weight_debt::default_layer(heavy_master.0, heavy_master.1).expect("one source");
    let default_refs = ["n", "o", "H", "O"].map(str::to_owned);
    let refs: &[String] = args.references.as_deref().unwrap_or(&default_refs);
    let pairs: Vec<_> = refs
        .iter()
        .filter_map(|n| {
            Some((
                light.document_layer(n, &light_layer)?,
                heavy.document_layer(n, &heavy_layer)?,
            ))
        })
        .collect();
    let offset = embolden::learn_layer_offset(&pairs).ok_or_else(|| {
        CliError::usage("no reference glyph is drawn and compatible in both masters")
    })?;
    let debt = || weight_debt::report(light_master, heavy_master).map_err(CliError::failed);
    if args.check {
        // Glyphs drawn in both masters, where the answer is already known.
        let names = match &args.glyphs {
            Some(list) => list.clone(),
            None => in_glyph_order(
                &light,
                debt()?.groups.into_iter().flat_map(|group| group.drawn),
            ),
        };
        let limited: Vec<String> = names.into_iter().take(args.limit).collect();
        let score = weight_debt::score_offset(light_master, heavy_master, &limited, offset)
            .ok_or_else(|| CliError::failed("no glyph is drawn in both masters"))?;
        let per_glyph: Vec<_> = score
            .glyphs
            .iter()
            .map(|glyph| {
                json!({ "glyph": glyph.glyph, "offset": glyph.error, "baseline": glyph.baseline_error })
            })
            .collect();
        return Ok(CommandOutput::new(
            json!({
                "ok": true, "glyphs": score.glyphs.len(),
                "offset_mae": score.mean_error,
                "baseline_mae": score.baseline_error,
                "beats_baseline": score.wins,
                "per_glyph": per_glyph,
            }),
            format!(
                "{} glyphs drawn in both: offset {:.1}, baseline {:.1}, offset wins on {}\n",
                score.glyphs.len(),
                score.mean_error,
                score.baseline_error,
                score.wins
            ),
        ));
    }
    // What is left to do: glyphs whose heavier master still matches
    // the lighter one point for point.
    let todo: Vec<String> = match &args.glyphs {
        Some(list) => list.clone(),
        None => in_glyph_order(
            &light,
            debt()?.groups.into_iter().flat_map(|group| group.pending),
        ),
    };
    let rows: Vec<_> = todo
        .iter()
        .take(args.limit)
        .filter_map(|name| {
            let glyph = light.document_layer(name, &light_layer)?;
            let original = weight_debt::flat_points(glyph);
            let predicted = embolden::layer_point_moves(glyph, offset, 0.0);
            let moved = original
                .iter()
                .zip(&predicted)
                .filter(|(a, b)| a != b)
                .count();
            Some((name, moved, original.len()))
        })
        .collect();
    let mut text = String::new();
    push_line!(
        text,
        "learned from {} reference glyphs: push out {:.1} horizontally, {:.1} vertically",
        pairs.len(),
        offset.x,
        offset.y
    );
    push_line!(
        text,
        "{} glyphs still undrawn in the heavier master",
        todo.len()
    );
    for (name, moved, points) in &rows {
        push_line!(text, "  {name:<22} {moved}/{points} points would move");
    }
    if todo.len() > rows.len() {
        push_line!(text, "  ... and {} more", todo.len() - rows.len());
    }
    let value = json!({
        "ok": true,
        "offset": { "x": offset.x, "y": offset.y },
        "references": refs,
        "pending": todo.len(),
        "glyphs": rows.iter().map(|(n, m, p)| json!({
            "glyph": n, "pointsMoved": m, "points": p,
        })).collect::<Vec<_>>(),
    });
    Ok(CommandOutput::new(value, text))
}

/// Glyph names in the glyph order of `project`.
///
/// [`weight_debt::report`] groups glyphs by script; the command lists them in font order.
fn in_glyph_order(project: &Project, names: impl Iterator<Item = String>) -> Vec<String> {
    let order: std::collections::HashMap<&str, usize> = project
        .glyph_names()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect();
    let mut names: Vec<String> = names.collect();
    names.sort_by_key(|name| order.get(name.as_str()).copied().unwrap_or(usize::MAX));
    names
}

/// Arguments of `collapse-metaballs`.
#[derive(clap::Args)]
pub(in crate::cli) struct CollapseMetaballsArgs {
    /// Input UFO; never modified.
    source: PathBuf,
    /// New output UFO directory. Must not already exist.
    #[arg(long)]
    out: PathBuf,
    /// Sampling grid spacing in font units; smaller captures finer details.
    #[arg(long, default_value = "2")]
    resolution: f64,
    /// Cubic fitting accuracy relative to the sampled boundary, in font units.
    #[arg(long, default_value = "0.25")]
    accuracy: f64,
}

/// Convert every metaball group in a single source and save the result as a new UFO.
pub(in crate::cli) fn collapse_metaballs(args: &CollapseMetaballsArgs) -> CommandResult {
    use runebender::outline::metaballs::OutlineOptions;
    let out = &args.out;
    if out.exists() {
        return Err(CliError::usage(
            "output already exists; choose a new UFO path",
        ));
    }
    let mut project = open_project(&args.source)?;
    let source_id = project.source_id(0).expect("one source");
    let layer = project
        .document_source(source_id)
        .expect("one source")
        .default_layer();
    let names = project.glyph_names().map(str::to_owned).collect::<Vec<_>>();
    let mut count = 0;
    for glyph in names {
        let address = GlyphLayerAddress {
            glyph,
            layer: layer.clone(),
        };
        let Ok(mut transaction) = project.begin_document_layer_transaction(&address) else {
            continue;
        };
        let converted = transaction
            .draft_mut()
            .collapse_metaballs(
                None,
                OutlineOptions {
                    resolution: args.resolution,
                    accuracy: args.accuracy,
                },
            )
            .map_err(CliError::failed)?;
        if converted == 0 {
            continue;
        }
        project
            .commit_document_layer_transaction(transaction)
            .map_err(CliError::failed)?;
        count += converted;
    }
    project.save_as(out).map_err(CliError::failed)?;
    Ok(CommandOutput::new(
        json!({"ok": true, "groups_converted": count, "output": out}),
        format!(
            "Converted {count} metaball groups to cubic outlines in {}\n",
            out.display()
        ),
    ))
}

/// Arguments of `trace`.
#[derive(clap::Args)]
pub(in crate::cli) struct TraceArgs {
    /// Local raster image (PNG/JPEG/WebP, up to 16 MiB).
    image: PathBuf,
    /// Tracing mode: `single`, `strip`, or `sheet`.
    #[arg(long, default_value = "single")]
    mode: String,
    /// Target glyph name (required for `single` and `strip` modes).
    #[arg(long)]
    glyph: Option<String>,
    /// Optional font (UFO or designspace) used to read reference glyph vertical bounds.
    #[arg(long)]
    font: Option<PathBuf>,
    /// Stable source ID when `--font` is a multi-master family.
    #[arg(long, default_value_t = 0)]
    source: usize,
    /// Left flanking reference glyph name in `strip` mode (e.g. `H` or `n`).
    #[arg(long)]
    left_reference: Option<String>,
    /// Right flanking reference glyph name in `strip` mode (e.g. `O` or `o`).
    #[arg(long)]
    right_reference: Option<String>,
    /// Grid row count in `sheet` mode.
    #[arg(long)]
    rows: Option<u32>,
    /// Grid column count in `sheet` mode.
    #[arg(long)]
    cols: Option<u32>,
    /// Comma-separated `row:col:glyph` mappings in `sheet` mode (e.g. `0:1:eng,1:0:AE`).
    #[arg(long, value_delimiter = ',')]
    cells: Vec<String>,
    /// Optional reference cell `row:col:glyph` inside the sheet for exact calibration.
    #[arg(long)]
    reference_cell: Option<String>,
    /// Bottom font y in `single` mode.
    #[arg(long, default_value_t = 0.0)]
    band_bottom: f64,
    /// Top font y in `single` mode (defaults to cap height from `--font` or 700).
    #[arg(long)]
    band_top: Option<f64>,
    /// Default left sidebearing in font units.
    #[arg(long, default_value_t = 64.0)]
    lsb: f64,
    /// Default right sidebearing in font units.
    #[arg(long, default_value_t = 64.0)]
    rsb: f64,
    /// Tracing profile: `clean`, `wild`, or `photo`.
    #[arg(long, default_value = "clean")]
    profile: String,
    /// Trace light pixels as ink.
    #[arg(long)]
    invert: bool,
    /// Keep colored pixels instead of stripping non-ink guide lines.
    #[arg(long)]
    keep_colored_guides: bool,
}

/// Trace a single glyph, calibrated 3-glyph strip, or batch contact sheet with `img2bez`.
pub(in crate::cli) fn trace(args: &TraceArgs) -> CommandResult {
    use runebender::font::variable::SourceId;
    use runebender::formats::image_trace::{
        ContactSheetTraceOptions, ReferenceVerticalBounds, SheetCellSpec, SingleTraceOptions,
        StripTraceOptions, TraceProfile, read_draft_image_bytes, trace_calibrated_strip_draft,
        trace_contact_sheet_drafts, trace_single_glyph_draft,
    };

    let profile = TraceProfile::from_name(&args.profile).map_err(CliError::usage)?;
    let filter_colored_guides = !args.keep_colored_guides;
    let project = args.font.as_deref().map(open_project).transpose()?;
    let source = SourceId(args.source);

    let read_ref_bounds = |name: &str| -> Result<ReferenceVerticalBounds, CliError> {
        let project = project
            .as_ref()
            .ok_or_else(|| CliError::usage("--font is required to read reference glyph bounds"))?;
        let glyph = runebender::analysis::glyph::read_project_glyph(project, source, name, None);
        if glyph["ok"] != true {
            return Err(CliError::usage(format!(
                "reference glyph '{name}': {}",
                glyph["error"].as_str().unwrap_or("not found")
            )));
        }
        let bounds = glyph["bounds"]
            .as_array()
            .filter(|b| b.len() == 4)
            .ok_or_else(|| CliError::usage(format!("reference glyph '{name}' has no bounds")))?;
        let min_y = bounds[1]
            .as_f64()
            .ok_or_else(|| CliError::failed("invalid reference min_y"))?;
        let max_y = bounds[3]
            .as_f64()
            .ok_or_else(|| CliError::failed("invalid reference max_y"))?;
        Ok(ReferenceVerticalBounds { min_y, max_y })
    };

    let cap_height = project
        .as_ref()
        .and_then(|p| p.document_font_info(source))
        .and_then(|info| info.metrics.cap_height.or(info.metrics.ascender))
        .unwrap_or(700.0);

    let bytes = read_draft_image_bytes(&args.image).map_err(CliError::usage)?;
    let drafts =
        match args.mode.as_str() {
            "single" => {
                let glyph = args
                    .glyph
                    .as_deref()
                    .ok_or_else(|| CliError::usage("--glyph is required for single mode"))?;
                vec![
                    trace_single_glyph_draft(
                        &bytes,
                        glyph,
                        &SingleTraceOptions {
                            profile,
                            invert: args.invert,
                            filter_colored_guides,
                            band_bottom: args.band_bottom,
                            band_top: args.band_top.unwrap_or(cap_height),
                            lsb: args.lsb,
                            rsb: args.rsb,
                        },
                    )
                    .map_err(CliError::failed)?,
                ]
            }
            "strip" => {
                let glyph = args
                    .glyph
                    .as_deref()
                    .ok_or_else(|| CliError::usage("--glyph is required for strip mode"))?;
                let left = args.left_reference.as_deref().ok_or_else(|| {
                    CliError::usage("--left-reference is required for strip mode")
                })?;
                let right = args.right_reference.as_deref().ok_or_else(|| {
                    CliError::usage("--right-reference is required for strip mode")
                })?;
                let left_reference = read_ref_bounds(left)?;
                let right_reference = read_ref_bounds(right)?;
                vec![
                    trace_calibrated_strip_draft(
                        &bytes,
                        glyph,
                        &StripTraceOptions {
                            profile,
                            invert: args.invert,
                            filter_colored_guides,
                            lsb: args.lsb,
                            rsb: args.rsb,
                            left_reference,
                            right_reference,
                        },
                    )
                    .map_err(CliError::failed)?,
                ]
            }
            "sheet" => {
                let rows = args
                    .rows
                    .ok_or_else(|| CliError::usage("--rows is required for sheet mode"))?;
                let cols = args
                    .cols
                    .ok_or_else(|| CliError::usage("--cols is required for sheet mode"))?;
                if args.cells.is_empty() {
                    return Err(CliError::usage(
                        "--cells row:col:glyph is required for sheet mode",
                    ));
                }
                let parse_triple = |spec: &str| -> Result<(u32, u32, String), CliError> {
                    let parts: Vec<_> = spec.splitn(3, ':').collect();
                    if parts.len() != 3 || parts[2].is_empty() {
                        return Err(CliError::usage(format!(
                            "invalid cell spec '{spec}'; expected row:col:glyph"
                        )));
                    }
                    let row = parts[0]
                        .parse::<u32>()
                        .map_err(|_| CliError::usage(format!("invalid row in '{spec}'")))?;
                    let col = parts[1]
                        .parse::<u32>()
                        .map_err(|_| CliError::usage(format!("invalid col in '{spec}'")))?;
                    Ok((row, col, parts[2].to_owned()))
                };
                let mut cells = Vec::with_capacity(args.cells.len());
                for item in &args.cells {
                    let (row, col, glyph) = parse_triple(item)?;
                    cells.push(SheetCellSpec {
                        row,
                        col,
                        glyph,
                        lsb: args.lsb,
                        rsb: args.rsb,
                    });
                }
                let reference_cell = if let Some(ref_spec) = &args.reference_cell {
                    let (row, col, glyph) = parse_triple(ref_spec)?;
                    Some((row, col, read_ref_bounds(&glyph)?))
                } else {
                    None
                };
                trace_contact_sheet_drafts(
                    &bytes,
                    &cells,
                    &ContactSheetTraceOptions {
                        profile,
                        invert: args.invert,
                        filter_colored_guides,
                        rows,
                        cols,
                        cap_height,
                        reference_cell,
                        ..Default::default()
                    },
                )
                .map_err(CliError::failed)?
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown --mode '{other}'; expected single, strip, or sheet"
                )));
            }
        };

    let mut text = String::new();
    for draft in &drafts {
        let points: usize = draft.contours.iter().map(|c| c.points.len()).sum();
        push_line!(
            text,
            "{}: {} contours, {} points, advance {:.0}",
            draft.glyph,
            draft.contours.len(),
            points,
            draft.width
        );
    }
    Ok(CommandOutput::new(
        json!({
            "ok": true,
            "mode": args.mode,
            "profile": profile.name().to_ascii_lowercase(),
            "glyphs": drafts,
        }),
        text,
    ))
}
