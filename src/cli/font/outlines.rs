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
    /// Tracing mode: `single`, `strip`, `sheet`, or `specimen`.
    #[arg(long, default_value = "single")]
    mode: String,
    /// Target glyph name (required for `single`, `strip`, and `specimen` modes).
    #[arg(long)]
    glyph: Option<String>,
    /// Tracing profile: `clean`, `wild`, or `photo` (defaults to `photo` in `specimen` mode, `clean` otherwise).
    #[arg(long)]
    profile: Option<String>,
    /// Additional calibration, specimen, sheet, and output flags.
    #[command(flatten)]
    extra: Box<TraceExtraArgs>,
}

/// Secondary options of `trace`, boxed to keep the top-level CLI `Command` enum compact.
#[derive(clap::Args)]
struct TraceExtraArgs {
    /// Optional font (UFO or designspace) used to read reference glyph vertical bounds.
    #[arg(long)]
    font: Option<PathBuf>,
    /// Stable source ID when `--font` or `--write-font` is a multi-master family.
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
    /// Pixel crop rectangle `X,Y,W,H` on the specimen sheet in `specimen` mode.
    #[arg(long)]
    crop: Option<String>,
    /// Repeatable neighbor glyph rectangle `X,Y,W,H` whose leaked ink is masked out in `specimen` mode.
    #[arg(long = "sibling-box")]
    sibling_boxes: Vec<String>,
    /// Pixel y coordinate of the baseline on the full specimen sheet in `specimen` mode.
    #[arg(long, visible_alias = "baseline-px-y")]
    baseline_y_px: Option<f64>,
    /// Optional pixel y coordinate of cap height on the specimen sheet for metric calibration.
    #[arg(long)]
    cap_height_px_y: Option<f64>,
    /// Optional pixel y coordinate of x-height on the specimen sheet for metric calibration.
    #[arg(long)]
    x_height_px_y: Option<f64>,
    /// Specimen scale in pixels per font unit in `specimen` mode (e.g. `0.1286`).
    #[arg(long)]
    px_per_upm: Option<f64>,
    /// Design standard governing metrics and coordinate grid: `font-garden` or `google-fonts`.
    #[arg(long, default_value = "font-garden")]
    standard: String,
    /// Optional outline design style: `organic`, `geometric`, `chamfered`, or `monoline`.
    #[arg(long)]
    design_style: Option<String>,
    /// Curve topology mode: `default`/`regular`, `smooth`/`organic`, `balanced`, `smooth-g2`, or `line`/`line-only`.
    #[arg(long)]
    trace_mode: Option<String>,
    /// Minimum turn angle in degrees that keeps a sharp corner in `organic` or `balanced` trace mode.
    #[arg(long)]
    keep_corner_deg: Option<f64>,
    /// Enable optical valley deconvolution for severely ink-bled mid-gray notches (off by default).
    #[arg(long, conflicts_with = "no_recover_valleys")]
    recover_valleys: bool,
    /// Disable optical valley deconvolution explicitly.
    #[arg(long, conflicts_with = "recover_valleys")]
    no_recover_valleys: bool,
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
    /// Trace light pixels as ink.
    #[arg(long)]
    invert: bool,
    /// Keep colored pixels instead of stripping non-ink guide lines.
    #[arg(long)]
    keep_colored_guides: bool,
    /// Optional high-resolution restored master image (e.g. Nano Banana 1024px PNG/JPEG) calibrated to `--crop`.
    #[arg(long)]
    restored_image: Option<PathBuf>,
    /// Optional `.ufo` or `.lilufo` path to create or update with traced outlines and specimen underlays.
    #[arg(long)]
    write_font: Option<PathBuf>,
    /// Create a minimal font containing only `.notdef`, `space`, and the traced glyphs when `--write-font` creates a new font.
    #[arg(long)]
    minimal: bool,
    /// Units per em to set on `--write-font`.
    #[arg(long)]
    upm: Option<f64>,
    /// Ascender in font units to set on `--write-font`.
    #[arg(long)]
    ascender: Option<f64>,
    /// Descender in font units to set on `--write-font`.
    #[arg(long, allow_hyphen_values = true)]
    descender: Option<f64>,
    /// Cap height in font units to set on `--write-font` and use for metric alignment.
    #[arg(long)]
    cap_height: Option<f64>,
    /// X-height in font units to set on `--write-font` and use for metric alignment.
    #[arg(long)]
    x_height: Option<f64>,
    /// Family name to set on `--write-font`.
    #[arg(long)]
    family: Option<String>,
}

/// Parse a `X,Y,W,H` pixel rectangle string.
fn parse_pixel_rect(spec: &str, flag: &str) -> Result<[u32; 4], CliError> {
    let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(CliError::usage(format!(
            "invalid {flag} '{spec}'; expected X,Y,W,H"
        )));
    }
    let mut values = [0_u32; 4];
    for (slot, raw) in values.iter_mut().zip(parts) {
        *slot = raw
            .parse::<u32>()
            .map_err(|_| CliError::usage(format!("invalid integer '{raw}' in {flag} '{spec}'")))?;
    }
    Ok(values)
}

/// Infer a Unicode scalar value from a single-character or standard AGL glyph name.
fn infer_glyph_unicode(name: &str) -> Option<u32> {
    let mut chars = name.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        return Some(u32::from(ch));
    }
    if let Some(hex) = name.strip_prefix("uni")
        && hex.len() == 4
        && let Ok(code) = u32::from_str_radix(hex, 16)
        && char::from_u32(code).is_some()
    {
        return Some(code);
    }
    if let Some(hex) = name.strip_prefix('u')
        && (4..=6).contains(&hex.len())
        && hex.chars().all(|c| c.is_ascii_hexdigit())
        && let Ok(code) = u32::from_str_radix(hex, 16)
        && char::from_u32(code).is_some()
    {
        return Some(code);
    }
    let ch = match name {
        "space" => ' ',
        "exclam" => '!',
        "quotedbl" => '"',
        "numbersign" => '#',
        "dollar" => '$',
        "percent" => '%',
        "ampersand" => '&',
        "quotesingle" => '\'',
        "parenleft" => '(',
        "parenright" => ')',
        "asterisk" => '*',
        "plus" => '+',
        "comma" => ',',
        "hyphen" => '-',
        "period" => '.',
        "slash" => '/',
        "zero" => '0',
        "one" => '1',
        "two" => '2',
        "three" => '3',
        "four" => '4',
        "five" => '5',
        "six" => '6',
        "seven" => '7',
        "eight" => '8',
        "nine" => '9',
        "colon" => ':',
        "semicolon" => ';',
        "less" => '<',
        "equal" => '=',
        "greater" => '>',
        "question" => '?',
        "at" => '@',
        "bracketleft" => '[',
        "backslash" => '\\',
        "bracketright" => ']',
        "asciicircum" => '^',
        "underscore" => '_',
        "grave" => '`',
        "braceleft" => '{',
        "bar" => '|',
        "braceright" => '}',
        "asciitilde" => '~',
        "AE" => '\u{00C6}',
        "ae" => '\u{00E6}',
        "OE" => '\u{0152}',
        "oe" => '\u{0153}',
        "germandbls" => '\u{00DF}',
        "Adieresis" => '\u{00C4}',
        "Odieresis" => '\u{00D6}',
        "Udieresis" => '\u{00DC}',
        "adieresis" => '\u{00E4}',
        "odieresis" => '\u{00F6}',
        "udieresis" => '\u{00FC}',
        "endash" => '\u{2013}',
        "emdash" => '\u{2014}',
        "quoteleft" => '\u{2018}',
        "quoteright" => '\u{2019}',
        "quotedblleft" => '\u{201C}',
        "quotedblright" => '\u{201D}',
        "guillemotleft" => '\u{00AB}',
        "guillemotright" => '\u{00BB}',
        "ellipsis" => '\u{2026}',
        _ => return None,
    };
    Some(u32::from(ch))
}

fn sanitize_trace_image_filename(glyph: &str) -> PathBuf {
    let mut stem = String::with_capacity(glyph.len() + 6);
    stem.push_str("trace-");
    for ch in glyph.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            stem.push(ch);
        } else {
            stem.push_str(&format!("u{:04x}", u32::from(ch)));
        }
    }
    stem.push_str(".png");
    PathBuf::from(stem)
}

fn is_lilufo_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    name.ends_with(".lilufo") || name.ends_with(".lilufo.json") || name.ends_with(".lilufo.jsonl")
}

/// Optional font-info overrides applied when writing traced drafts to a font.
#[derive(Clone, Copy, Debug, Default)]
struct TraceFontInfoOverrides<'a> {
    family: Option<&'a str>,
    upm: Option<f64>,
    ascender: Option<f64>,
    descender: Option<f64>,
    cap_height: Option<f64>,
    x_height: Option<f64>,
}

impl TraceFontInfoOverrides<'_> {
    fn has_any(self) -> bool {
        self.family.is_some()
            || self.upm.is_some()
            || self.ascender.is_some()
            || self.descender.is_some()
            || self.cap_height.is_some()
            || self.x_height.is_some()
    }
}

/// Options for writing traced drafts and calibrated grayscale underlays to a font.
#[derive(Clone, Copy, Debug)]
struct TraceFontWriteOptions<'a> {
    source_index: usize,
    standard: runebender::font::standard::DesignStandard,
    image_bytes: &'a [u8],
    sibling_boxes_px: &'a [[u32; 4]],
    filter_colored_guides: bool,
    invert: bool,
    minimal: bool,
    font_info: TraceFontInfoOverrides<'a>,
}

/// Write traced drafts and calibrated grayscale underlay images into a `.ufo` or `.lilufo` font.
fn write_traced_drafts_to_font(
    path: &Path,
    options: &TraceFontWriteOptions<'_>,
    drafts: &[runebender::formats::image_trace::TracedGlyphDraft],
) -> Result<(), CliError> {
    use runebender::font::LayerImage;
    use runebender::formats::image_trace::extract_calibrated_crop_png_masked;
    use runebender::formats::ufo::decode_drawing_contours;

    let existed = path.exists();
    let mut project = if existed {
        open_project(path)?
    } else {
        let mut created = Project::new_font_with_standard(path.to_path_buf(), options.standard);
        if options.minimal {
            let prune: Vec<String> = created
                .glyph_names()
                .filter(|&name| {
                    name != ".notdef"
                        && name != "space"
                        && !drafts.iter().any(|draft| draft.glyph == name)
                })
                .map(str::to_owned)
                .collect();
            for name in prune {
                created
                    .remove_document_glyph(&name)
                    .map_err(|error| CliError::failed(error.to_string()))?;
            }
        }
        created
    };
    let source_id = project.source_id(options.source_index).ok_or_else(|| {
        CliError::usage(format!("source {} does not exist", options.source_index))
    })?;
    if options.font_info.has_any() {
        project
            .edit_document_source_metadata(source_id, |draft| {
                let mut info = draft.font_info().clone();
                if let Some(family) = options.font_info.family {
                    info.names.family_name = Some(family.to_owned());
                }
                if let Some(upm) = options.font_info.upm {
                    info.metrics.units_per_em = Some(upm);
                }
                if let Some(ascender) = options.font_info.ascender {
                    info.metrics.ascender = Some(ascender);
                }
                if let Some(descender) = options.font_info.descender {
                    info.metrics.descender = Some(descender);
                }
                if let Some(cap_height) = options.font_info.cap_height {
                    info.metrics.cap_height = Some(cap_height);
                }
                if let Some(x_height) = options.font_info.x_height {
                    info.metrics.x_height = Some(x_height);
                }
                draft.set_font_info(info);
                Ok(())
            })
            .map_err(|error| CliError::failed(error.to_string()))?;
    }
    let layer_id = project
        .document_source(source_id)
        .ok_or_else(|| CliError::failed("missing document source"))?
        .default_layer();

    for draft in drafts {
        let unicode = infer_glyph_unicode(&draft.glyph);
        if project.document_layer(&draft.glyph, &layer_id).is_none() {
            project
                .add_document_glyph(&draft.glyph, draft.width, unicode)
                .map_err(|error| CliError::failed(error.to_string()))?;
        }
        let crop_png = extract_calibrated_crop_png_masked(
            options.image_bytes,
            draft.cell_bounds_px,
            options.sibling_boxes_px,
            options.filter_colored_guides,
            options.invert,
        )
        .map_err(CliError::failed)?;
        let file_name = sanitize_trace_image_filename(&draft.glyph);
        project
            .install_document_source_image(source_id, file_name.clone(), crop_png)
            .map_err(CliError::failed)?;
        let layer_image = LayerImage::new(file_name, None, draft.layer_image_transform())
            .map_err(|error| CliError::failed(error.to_string()))?;
        let imported = decode_drawing_contours(&draft.contours).map_err(CliError::failed)?;

        project
            .edit_document_layer(&draft.glyph, &layer_id, |layer_draft| {
                layer_draft.replace_imported_contours(imported)?;
                layer_draft.set_width(draft.width)?;
                layer_draft.set_image(Some(layer_image));
                if let Some(code) = unicode
                    && let Some(ch) = char::from_u32(code)
                    && layer_draft.view().codepoints().next().is_none()
                {
                    layer_draft.set_codepoints([ch]);
                }
                Ok(())
            })
            .map_err(|error| CliError::failed(error.to_string()))?;
    }

    if existed {
        project
            .save()
            .map_err(|error| CliError::failed(error.to_string()))?;
    } else if is_lilufo_path(path) {
        project
            .save_as(path)
            .map_err(|error| CliError::failed(error.to_string()))?;
    } else {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| CliError::failed(error.to_string()))?;
        }
        project
            .save()
            .map_err(|error| CliError::failed(error.to_string()))?;
    }
    Ok(())
}

/// Trace a single glyph, calibrated 3-glyph strip, contact sheet, or specimen crop with `img2bez`.
pub(in crate::cli) fn trace(args: &TraceArgs) -> CommandResult {
    use runebender::font::variable::SourceId;
    use runebender::formats::image_trace::{
        ContactSheetTraceOptions, ReferenceVerticalBounds, SheetCellSpec, SingleTraceOptions,
        SpecimenCropOptions, StripTraceOptions, TraceModeChoice, TraceProfile, TraceQualityOptions,
        read_draft_image_bytes, trace_calibrated_strip_draft_with_quality,
        trace_contact_sheet_drafts_with_quality, trace_single_glyph_draft_with_quality,
        trace_specimen_crop_draft,
    };

    let extra = &args.extra;
    let default_profile = if args.mode == "specimen" {
        "photo"
    } else {
        "clean"
    };
    let profile_raw = args.profile.as_deref().unwrap_or(default_profile);
    let profile = TraceProfile::from_name(profile_raw).map_err(CliError::usage)?;
    let standard: runebender::font::standard::DesignStandard =
        extra.standard.parse().map_err(CliError::usage)?;
    let design_style: Option<runebender::font::standard::DesignStyle> = extra
        .design_style
        .as_deref()
        .map(str::parse::<runebender::font::standard::DesignStyle>)
        .transpose()
        .map_err(CliError::usage)?;
    let filter_colored_guides = !extra.keep_colored_guides;
    let project = extra.font.as_deref().map(open_project).transpose()?;
    let source = SourceId(extra.source);

    let explicit_trace_mode = extra
        .trace_mode
        .as_deref()
        .map(TraceModeChoice::from_name)
        .transpose()
        .map_err(CliError::usage)?;

    let existing_write_project = if project.is_none() {
        extra
            .write_font
            .as_deref()
            .filter(|path| path.exists())
            .map(open_project)
            .transpose()?
    } else {
        None
    };
    let metric_project = project.as_ref().or(existing_write_project.as_ref());
    let font_metrics = metric_project
        .and_then(|p| p.document_font_info(source))
        .map(|info| &info.metrics);
    let cap_px = extra
        .baseline_y_px
        .zip(extra.cap_height_px_y)
        .map(|(baseline, cap)| (baseline - cap).abs());
    let x_px = extra
        .baseline_y_px
        .zip(extra.x_height_px_y)
        .map(|(baseline, x)| (baseline - x).abs());
    let calibrated = standard.calibrate_specimen_metrics(cap_px, x_px, None);
    let target_x_height = extra
        .x_height
        .or_else(|| font_metrics.and_then(|m| m.x_height))
        .or(Some(calibrated.x_height));
    let target_cap_height = extra
        .cap_height
        .or_else(|| font_metrics.and_then(|m| m.cap_height))
        .or(Some(calibrated.cap_height));

    let resolve_quality = |is_specimen: bool| -> TraceQualityOptions {
        let mut quality = if is_specimen {
            let mut q = TraceQualityOptions::specimen_default();
            q.standard = standard;
            q.allow_off_grid_handles = standard.spec().grid.allow_off_grid_handles;
            if let Some(style) = design_style {
                q.apply_design_style(style);
            }
            q
        } else {
            let mut q = TraceQualityOptions::legacy_for_profile(profile);
            q.standard = standard;
            if let Some(style) = design_style {
                q.apply_design_style(style);
            }
            q
        };
        if let Some(mode) = explicit_trace_mode {
            quality.mode = mode;
            quality.allow_off_grid_handles = standard.spec().grid.allow_off_grid_handles
                && matches!(mode, TraceModeChoice::Organic | TraceModeChoice::SmoothG2);
        }
        if let Some(deg) = extra.keep_corner_deg {
            quality.smooth_keep_corner_deg = deg;
        }
        if extra.recover_valleys {
            quality.recover_valleys = true;
        } else if extra.no_recover_valleys {
            quality.recover_valleys = false;
        }
        if is_specimen {
            quality.target_x_height = target_x_height;
            quality.target_cap_height = target_cap_height;
        }
        quality
    };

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

    let cap_height = target_cap_height
        .or_else(|| font_metrics.and_then(|m| m.ascender))
        .unwrap_or(calibrated.cap_height);

    let mut parsed_sibling_boxes_px = Vec::new();
    for raw in &extra.sibling_boxes {
        for piece in raw.split(';') {
            let trimmed = piece.trim();
            if !trimmed.is_empty() {
                parsed_sibling_boxes_px.push(parse_pixel_rect(trimmed, "--sibling-box")?);
            }
        }
    }

    let bytes = read_draft_image_bytes(&args.image).map_err(CliError::usage)?;
    let mut restored_underlay_bytes: Option<Vec<u8>> = None;
    let (drafts, used_quality) =
        match args.mode.as_str() {
            "single" => {
                let glyph = args
                    .glyph
                    .as_deref()
                    .ok_or_else(|| CliError::usage("--glyph is required for single mode"))?;
                let quality = resolve_quality(false);
                (
                    vec![
                        trace_single_glyph_draft_with_quality(
                            &bytes,
                            glyph,
                            &SingleTraceOptions {
                                profile,
                                invert: extra.invert,
                                filter_colored_guides,
                                band_bottom: extra.band_bottom,
                                band_top: extra.band_top.unwrap_or(cap_height),
                                lsb: extra.lsb,
                                rsb: extra.rsb,
                            },
                            quality,
                        )
                        .map_err(CliError::failed)?,
                    ],
                    quality,
                )
            }
            "strip" => {
                let glyph = args
                    .glyph
                    .as_deref()
                    .ok_or_else(|| CliError::usage("--glyph is required for strip mode"))?;
                let left = extra.left_reference.as_deref().ok_or_else(|| {
                    CliError::usage("--left-reference is required for strip mode")
                })?;
                let right = extra.right_reference.as_deref().ok_or_else(|| {
                    CliError::usage("--right-reference is required for strip mode")
                })?;
                let left_reference = read_ref_bounds(left)?;
                let right_reference = read_ref_bounds(right)?;
                let quality = resolve_quality(false);
                (
                    vec![
                        trace_calibrated_strip_draft_with_quality(
                            &bytes,
                            glyph,
                            &StripTraceOptions {
                                profile,
                                invert: extra.invert,
                                filter_colored_guides,
                                lsb: extra.lsb,
                                rsb: extra.rsb,
                                left_reference,
                                right_reference,
                            },
                            quality,
                        )
                        .map_err(CliError::failed)?,
                    ],
                    quality,
                )
            }
            "sheet" => {
                let rows = extra
                    .rows
                    .ok_or_else(|| CliError::usage("--rows is required for sheet mode"))?;
                let cols = extra
                    .cols
                    .ok_or_else(|| CliError::usage("--cols is required for sheet mode"))?;
                if extra.cells.is_empty() {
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
                let mut cells = Vec::with_capacity(extra.cells.len());
                for item in &extra.cells {
                    let (row, col, glyph) = parse_triple(item)?;
                    cells.push(SheetCellSpec {
                        row,
                        col,
                        glyph,
                        lsb: extra.lsb,
                        rsb: extra.rsb,
                    });
                }
                let reference_cell = if let Some(ref_spec) = &extra.reference_cell {
                    let (row, col, glyph) = parse_triple(ref_spec)?;
                    Some((row, col, read_ref_bounds(&glyph)?))
                } else {
                    None
                };
                let quality = resolve_quality(false);
                (
                    trace_contact_sheet_drafts_with_quality(
                        &bytes,
                        &cells,
                        &ContactSheetTraceOptions {
                            profile,
                            invert: extra.invert,
                            filter_colored_guides,
                            rows,
                            cols,
                            cap_height,
                            reference_cell,
                            ..Default::default()
                        },
                        quality,
                    )
                    .map_err(CliError::failed)?,
                    quality,
                )
            }
            "specimen" => {
                let glyph = args
                    .glyph
                    .as_deref()
                    .ok_or_else(|| CliError::usage("--glyph is required for specimen mode"))?;
                let crop_spec = extra.crop.as_deref().ok_or_else(|| {
                    CliError::usage("--crop X,Y,W,H is required for specimen mode")
                })?;
                let crop_px = parse_pixel_rect(crop_spec, "--crop")?;
                let baseline_y_px = extra.baseline_y_px.ok_or_else(|| {
                    CliError::usage("--baseline-y-px is required for specimen mode")
                })?;
                let px_per_upm = extra
                    .px_per_upm
                    .ok_or_else(|| CliError::usage("--px-per-upm is required for specimen mode"))?;
                let restored_image_bytes = extra
                    .restored_image
                    .as_deref()
                    .map(read_draft_image_bytes)
                    .transpose()
                    .map_err(CliError::usage)?;
                restored_underlay_bytes = restored_image_bytes.clone();
                let quality = resolve_quality(true);
                (
                    vec![
                        trace_specimen_crop_draft(
                            &bytes,
                            glyph,
                            &SpecimenCropOptions {
                                profile,
                                invert: extra.invert,
                                filter_colored_guides,
                                crop_px,
                                sibling_boxes_px: parsed_sibling_boxes_px.clone(),
                                pixel_baseline_y_in_sheet: baseline_y_px,
                                px_per_upm,
                                lsb: extra.lsb,
                                rsb: extra.rsb,
                                quality,
                                restored_image_bytes,
                            },
                        )
                        .map_err(CliError::failed)?,
                    ],
                    quality,
                )
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown --mode '{other}'; expected single, strip, sheet, or specimen"
                )));
            }
        };

    if let Some(write_path) = extra.write_font.as_deref() {
        let creating_new = !write_path.exists();
        let write_options = TraceFontWriteOptions {
            source_index: extra.source,
            standard,
            image_bytes: restored_underlay_bytes.as_deref().unwrap_or(&bytes),
            sibling_boxes_px: if restored_underlay_bytes.is_some() {
                &[]
            } else {
                &parsed_sibling_boxes_px
            },
            filter_colored_guides,
            invert: extra.invert,
            minimal: extra.minimal,
            font_info: TraceFontInfoOverrides {
                family: extra.family.as_deref(),
                upm: extra.upm.or(creating_new.then_some(calibrated.upm)),
                ascender: extra
                    .ascender
                    .or(creating_new.then_some(calibrated.ascender)),
                descender: extra
                    .descender
                    .or(creating_new.then_some(calibrated.descender)),
                cap_height: extra
                    .cap_height
                    .or(creating_new.then_some(calibrated.cap_height)),
                x_height: extra
                    .x_height
                    .or(creating_new.then_some(calibrated.x_height)),
            },
        };
        write_traced_drafts_to_font(write_path, &write_options, &drafts)?;
    }

    let mut text = String::new();
    for draft in &drafts {
        let points: usize = draft.contours.iter().map(|c| c.points.len()).sum();
        let audit = &draft.curve_audit;
        push_line!(
            text,
            "{}: {} contours, {} points ({} on, {} off), lines={}, corners={}, kinks={}, g1_jumps={}, bunched={}, non_hv={}, advance {:.0}",
            draft.glyph,
            draft.contours.len(),
            points,
            audit.on_curve_count,
            audit.off_curve_count,
            audit.line_segment_count,
            audit.corner_count,
            audit.kink_count,
            audit.g1_jump_count,
            audit.bunched_node_count,
            audit.non_hv_extrema_count,
            draft.width
        );
    }
    if let Some(write_path) = extra.write_font.as_deref() {
        push_line!(text, "wrote {}", write_path.display());
    }
    Ok(CommandOutput::new(
        json!({
            "ok": true,
            "mode": args.mode,
            "standard": standard.id(),
            "design_style": design_style.map(runebender::font::standard::DesignStyle::id),
            "profile": profile.name().to_ascii_lowercase(),
            "trace_mode": used_quality.mode.name(),
            "recover_valleys": used_quality.recover_valleys,
            "written_font": extra.write_font,
            "glyphs": drafts,
        }),
        text,
    ))
}
