// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Headless source inspection, proof generation, and MCP proof content.

use super::*;
use runebender::font::compiler::proof::vision::{Annotation, Comparison, VisionOptions};

fn parse_lens<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, String> {
    serde_json::from_value(json!(s)).map_err(|e| e.to_string())
}

/// Arguments of `info`.
#[derive(clap::Args)]
pub(in crate::cli) struct InfoArgs {
    /// The UFO.
    pub(in crate::cli) source: PathBuf,
    /// List every glyph with its codepoints.
    #[arg(long)]
    pub(in crate::cli) glyphs: bool,
}

/// What a font is, for a person or a program about to work on it.
pub(in crate::cli) fn info(args: &InfoArgs) -> CommandResult {
    let source = &args.source;
    let project = open_project(source)?;
    let source_id = project
        .source_id(0)
        .expect("one source has a stable identity");
    let default_layer = project
        .document_source(source_id)
        .expect("one source")
        .default_layer();
    let glyph_names = project
        .glyph_names()
        .filter(|name| project.document_layer(name, &default_layer).is_some())
        .collect::<Vec<_>>();
    let drawn = glyph_names
        .iter()
        .filter(|name| {
            project
                .document_layer(name, &default_layer)
                .is_some_and(|layer| {
                    layer.contours().next().is_some() || layer.components().next().is_some()
                })
        })
        .count();
    let proposals = proposal::list_project(&project, source_id);
    let layers = project
        .document_source_layer_names(source_id)
        .expect("one source retains layer structure");
    let info = project
        .document_font_info(source_id)
        .expect("one source retains canonical font information");
    let metrics = info.metrics.resolved();
    let metadata = project
        .document_font_metadata(source_id)
        .expect("one source retains canonical metadata");
    let glyph_codepoints = |name: &str| {
        let layer = project
            .document_layer(name, &default_layer)
            .expect("collected default-layer glyph");
        codepoints(layer.codepoints())
    };
    let mut value = json!({
        "ok": true,
        "source": source,
        "family": info.names.family_name,
        "style": info.names.style_name,
        "unitsPerEm": metrics.units_per_em,
        "ascender": metrics.ascender,
        "descender": metrics.descender,
        "xHeight": info.metrics.x_height,
        "capHeight": info.metrics.cap_height,
        "glyphs": glyph_names.len(),
        "drawn": drawn,
        "layers": layers,
        "kerningPairs": metadata.kerning_pairs().count(),
        "proposals": proposals,
    });
    let mut text = String::new();
    push_line!(
        text,
        "{} {}",
        info.names.family_name.as_deref().unwrap_or("(no family)"),
        info.names.style_name.as_deref().unwrap_or("")
    );
    push_line!(
        text,
        "{} upm, ascender {}, descender {}",
        metrics.units_per_em,
        metrics.ascender,
        metrics.descender
    );
    push_line!(
        text,
        "{} glyphs, {drawn} drawn, layers: {}",
        glyph_names.len(),
        layers.join(", ")
    );
    for p in &proposals {
        push_line!(
            text,
            "proposal {}: {} glyphs ({} compatible, {} not, {} missing)",
            p.task,
            p.glyphs.len(),
            p.compatible.len(),
            p.incompatible.len(),
            p.missing.len()
        );
    }
    if args.glyphs {
        value["glyphList"] = glyph_names
            .iter()
            .map(|name| json!({ "name": name, "codepoints": glyph_codepoints(name) }))
            .collect();
        for name in &glyph_names {
            push_line!(text, "  {name:<24} {}", glyph_codepoints(name).join(" "));
        }
    }
    Ok(CommandOutput::new(value, text))
}

/// Glyphs per row of a proof sheet when the caller names no other count.
pub(in crate::cli) const PROOF_COLUMNS: usize = 10;

/// Arguments of `proof`.
#[derive(clap::Args)]
pub(in crate::cli) struct ProofArgs {
    /// The UFO.
    pub(in crate::cli) source: PathBuf,
    /// Output path (proof.svg for normal proofs or proof.png for vision lenses).
    #[arg(long)]
    pub(in crate::cli) out: Option<PathBuf>,
    /// Glyphs to draw. Defaults to every drawn glyph.
    #[arg(long, value_delimiter = ',')]
    pub(in crate::cli) glyphs: Option<Vec<String>>,
    /// Glyphs per row.
    #[arg(long, default_value_t = PROOF_COLUMNS)]
    pub(in crate::cli) columns: usize,
    /// Optional UFO layer to proof.
    #[arg(long)]
    pub(in crate::cli) layer: Option<String>,
    /// Comma-separated points, anchors, metrics, collisions, `stroke_width` (thickness), `ink_thickness`, curvature, continuity or underlay.
    #[arg(long, value_delimiter=',',value_parser=parse_lens::<Annotation>)]
    pub(in crate::cli) annotate: Vec<Annotation>,
    /// `onion_skin` or `side_by_side` against a reference glyph or proposal foreground.
    #[arg(long,value_parser=parse_lens::<Comparison>)]
    pub(in crate::cli) compare_overlay: Option<Comparison>,
    /// Foreground glyph to compare against.
    #[arg(long, requires = "compare_overlay")]
    pub(in crate::cli) reference_glyph: Option<String>,
    /// Render up to 24 named glyphs as a labeled PNG.
    #[arg(long)]
    pub(in crate::cli) contact_sheet: bool,
}

/// A proof sheet: every glyph in a grid with its metric lines, as
/// SVG, and the numbers a reviewer wants next to it.
pub(in crate::cli) fn proof(args: &ProofArgs) -> CommandResult {
    let source = &args.source;
    let project = open_project(source)?;
    let source_id = project
        .source_id(0)
        .expect("one source has a stable identity");
    let default_layer = project
        .document_source(source_id)
        .expect("one source")
        .default_layer();
    let requested_layer = args.layer.as_deref().map(|name| LayerId {
        source: source_id,
        name: name.into(),
    });
    let names: Vec<String> = match (&args.glyphs, &requested_layer) {
        (Some(list), _) => list.clone(),
        (None, Some(requested)) => {
            if !project
                .document_source_layer_names(source_id)
                .is_some_and(|names| names.iter().any(|name| *name == requested.name))
            {
                return Err(CliError::usage("no such layer"));
            }
            project
                .glyph_names()
                .filter(|name| project.document_layer(name, requested).is_some())
                .map(str::to_owned)
                .collect()
        }
        (None, None) => project
            .glyph_names()
            .filter(|name| {
                project
                    .document_layer_path(&GlyphLayerAddress {
                        glyph: (*name).to_owned(),
                        layer: default_layer.clone(),
                    })
                    .is_ok_and(|path| !path.is_empty())
            })
            .map(str::to_owned)
            .collect(),
    };
    if names.is_empty() {
        return Err(CliError::usage("no glyph to draw"));
    }
    let options = VisionOptions {
        annotate: args.annotate.clone(),
        compare_overlay: args.compare_overlay,
        reference_glyph: args.reference_glyph.clone(),
        contact_sheet: args.contact_sheet,
    };
    if options.enabled() {
        let scene = runebender::analysis::vision::scene(
            &project,
            source_id,
            None,
            args.layer.as_deref(),
            runebender::analysis::vision::Subject::Glyphs(&names),
            &options,
        )
        .map_err(CliError::usage)?;
        let out = args
            .out
            .clone()
            .unwrap_or_else(|| source.with_file_name("proof.png"));
        let bytes =
            runebender::formats::designbot::render(&scene, false).map_err(CliError::failed)?;
        std::fs::write(&out, bytes)
            .map_err(|e| CliError::failed(format!("{}: {e}", out.display())))?;
        return Ok(CommandOutput::new(
            json!({"ok":true,"png":out,"glyphs":names,"vision":options}),
            format!("{} glyphs → {}", names.len(), out.display()),
        ));
    }
    let sheet = runebender::formats::svg::proof_sheet_project(
        &project,
        source_id,
        args.layer.as_deref(),
        &names,
        args.columns,
    )
    .map_err(CliError::usage)?;
    let out = args.out.clone().unwrap_or_else(|| {
        source
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("proof.svg")
    });
    std::fs::write(&out, sheet.svg)
        .map_err(|error| CliError::failed(format!("{}: {error}", out.display())))?;
    let mut text = String::new();
    push_line!(text, "{} glyphs → {}", names.len(), out.display());
    for m in &sheet.metrics {
        push_line!(
            text,
            "  {:<24} advance {:>5}  lsb {:>5}  rsb {:>5}",
            m["glyph"].as_str().unwrap_or(""),
            m["advance"],
            m["lsb"],
            m["rsb"]
        );
    }
    Ok(CommandOutput::new(
        json!({ "ok": true, "svg": out, "glyphs": sheet.metrics }),
        text,
    ))
}

/// Arguments of `diff-fonts`.
#[derive(clap::Args)]
pub(in crate::cli) struct DiffFontsArgs {
    /// Baseline compiled OpenType or TrueType font binary.
    pub(in crate::cli) before: PathBuf,
    /// Candidate compiled OpenType or TrueType font binary.
    pub(in crate::cli) after: PathBuf,
    /// User-space variation axis coordinate (`TAG=VAL`, repeatable or comma-separated).
    #[arg(long = "axis", value_name = "TAG=VAL", value_delimiter = ',')]
    pub(in crate::cli) axis: Vec<String>,
    /// Format human-readable output as Markdown.
    #[arg(long)]
    pub(in crate::cli) markdown: bool,
}

fn parse_diff_axis_coords(raw: &[String]) -> Result<Vec<(String, f32)>, CliError> {
    let mut coords = Vec::with_capacity(raw.len());
    let mut seen = std::collections::HashSet::with_capacity(raw.len());
    for spec in raw {
        let (tag, value_text) = spec
            .split_once('=')
            .ok_or_else(|| CliError::usage(format!("--axis expects TAG=VAL, got {spec:?}")))?;
        let tag = tag.trim();
        if tag.is_empty() || tag.len() > 4 || !tag.is_ascii() {
            return Err(CliError::usage(format!(
                "invalid OpenType axis tag {tag:?} in --axis {spec:?}"
            )));
        }
        let value = value_text
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| {
                CliError::usage(format!("invalid axis coordinate in --axis {spec:?}"))
            })?;
        if !seen.insert(tag.to_owned()) {
            return Err(CliError::usage(format!("duplicate --axis tag {tag:?}")));
        }
        coords.push((tag.to_owned(), value));
    }
    Ok(coords)
}

/// Compare two compiled OpenType or TrueType font binaries.
pub(in crate::cli) fn diff_fonts(args: &DiffFontsArgs) -> CommandResult {
    let axis_coords = parse_diff_axis_coords(&args.axis)?;
    for path in [&args.before, &args.after] {
        if !path.exists() {
            return Err(CliError::usage(format!(
                "{}: font file does not exist",
                path.display()
            )));
        }
    }
    let report =
        runebender::analysis::binary_diff::diff_font_files(&args.before, &args.after, &axis_coords)
            .map_err(CliError::failed)?;

    let mut value = serde_json::to_value(&report).map_err(CliError::failed)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("ok".into(), json!(true));
        object.insert("before".into(), json!(args.before));
        object.insert("after".into(), json!(args.after));
        object.insert("identical".into(), json!(report.is_identical()));
        object.insert("summary".into(), json!(report.summary_line()));
    }

    let text = if args.markdown {
        report.to_markdown()
    } else {
        format_diff_text(&report)
    };
    Ok(CommandOutput::new(value, text))
}

fn format_diff_text(report: &runebender::analysis::binary_diff::BinaryDiffReport) -> String {
    let mut text = String::new();
    push_line!(text, "{}", report.summary_line());
    if report.is_identical() {
        return text;
    }
    if !report.added_glyphs.is_empty() {
        push_line!(
            text,
            "added glyphs ({}): {}",
            report.added_glyphs.len(),
            report.added_glyphs.join(", ")
        );
    }
    if !report.removed_glyphs.is_empty() {
        push_line!(
            text,
            "removed glyphs ({}): {}",
            report.removed_glyphs.len(),
            report.removed_glyphs.join(", ")
        );
    }
    if !report.added_codepoints.is_empty() {
        let cps = report
            .added_codepoints
            .iter()
            .map(|cp| format!("U+{cp:04X}"))
            .collect::<Vec<_>>()
            .join(", ");
        push_line!(
            text,
            "added codepoints ({}): {cps}",
            report.added_codepoints.len()
        );
    }
    if !report.removed_codepoints.is_empty() {
        let cps = report
            .removed_codepoints
            .iter()
            .map(|cp| format!("U+{cp:04X}"))
            .collect::<Vec<_>>()
            .join(", ");
        push_line!(
            text,
            "removed codepoints ({}): {cps}",
            report.removed_codepoints.len()
        );
    }
    if !report.metric_diffs.is_empty() {
        push_line!(text, "metrics ({}):", report.metric_diffs.len());
        for diff in &report.metric_diffs {
            push_line!(text, "  {}: {} -> {}", diff.field, diff.before, diff.after);
        }
    }
    if !report.width_diffs.is_empty() {
        push_line!(text, "widths ({}):", report.width_diffs.len());
        for diff in &report.width_diffs {
            push_line!(
                text,
                "  {:<24} {:>7.2} -> {:>7.2} ({:+.2})",
                diff.glyph,
                diff.before,
                diff.after,
                diff.delta
            );
        }
    }
    if !report.outline_diffs.is_empty() {
        push_line!(text, "outlines ({}):", report.outline_diffs.len());
        for diff in &report.outline_diffs {
            push_line!(
                text,
                "  {:<24} bbox {:>7.2}  area {:>+10.2}  elements {}->{}",
                diff.glyph,
                diff.bbox_delta,
                diff.area_delta,
                diff.element_count_before,
                diff.element_count_after
            );
        }
    }
    text
}

/// Metadata and compatibility content derived from the same proof result.
/// Image bytes are emitted once, outside the JSON metadata.
pub(in crate::cli) struct ProofContent {
    pub(in crate::cli) metadata: serde_json::Value,
    pub(in crate::cli) content: Vec<serde_json::Value>,
}

/// Return an actual MCP image alongside proof metadata, without external resources.
pub(in crate::cli) fn proof_content(mut value: serde_json::Value) -> ProofContent {
    use base64::Engine as _;
    let mut content = Vec::new();
    if let Some(png) = value
        .as_object_mut()
        .and_then(|object| object.remove("png_base64"))
    {
        content.push(serde_json::json!({"type":"image", "mimeType":"image/png", "data":png}));
    } else if let Some(scene) = value.get("scene") {
        let rendered = runebender::formats::designbot::render(scene, false);
        match rendered {
            Ok(png) => {
                content.push(serde_json::json!({"type":"image", "mimeType":"image/png",
                    "data":base64::engine::general_purpose::STANDARD.encode(png)}));
                value.as_object_mut().unwrap().remove("svg_content");
                value.as_object_mut().unwrap().remove("scene");
            }
            Err(error) => value["image_error"] = serde_json::json!(error),
        }
    }
    content.insert(
        0,
        serde_json::json!({"type":"text", "text":value.to_string()}),
    );
    ProofContent {
        metadata: value,
        content,
    }
}
