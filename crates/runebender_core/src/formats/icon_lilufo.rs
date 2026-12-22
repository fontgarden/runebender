// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Load, evaluate, and lint Runebender's `.lilufo` application icon source.
//!
//! Icons live on disk as non-destructive open Bézier centerlines (plus optional filled accents)
//! with live `Contour.stroke` metadata and `opsz`/`wght` axes.
//! At evaluation time, each icon is evaluated at the requested optical size, expanded through
//! `outline::effects::expand_and_merge_strokes`, and returned as a single non-overlapping filled
//! `BezPath` in Y-down paint coordinates.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/icon_lilufo.rs"));
}

use kurbo::{Affine, BezPath, PathEl, Rect, Shape as _};
use lilufo::model::glyph::{ResolvedStroke, StrokeCap as LilufoCap, StrokeJoin as LilufoJoin};

use crate::outline::effects::{StrokeCap, StrokeJoin, StrokeStyle, expand_and_merge_strokes};

/// Canonical square icon frame width and height in font units (`16 px × 48 u/px`).
pub const ICON_FRAME_UNITS: f64 = 768.0;

/// Half-pixel snapping increment on the `16×16` grid (`0.5 px × 48 u/px`).
pub const ICON_GRID_STEP: f64 = 24.0;

/// Safe live-area minimum coordinate (`1 px` margin).
pub const ICON_SAFE_MIN: f64 = 48.0;

/// Safe live-area maximum coordinate (`15 px` margin).
pub const ICON_SAFE_MAX: f64 = 720.0;

/// Optical size buckets cached for runtime icon rendering.
pub const ICON_OPSZ_BUCKETS: &[u16] = &[12, 14, 16, 20, 24];

/// Map any requested UI icon pixel size to the nearest cached optical size bucket.
pub fn optical_size_bucket(size_px: f64) -> u16 {
    if !size_px.is_finite() {
        return 16;
    }
    ICON_OPSZ_BUCKETS
        .iter()
        .copied()
        .min_by(|&a, &b| {
            let da = (f64::from(a) - size_px).abs();
            let db = (f64::from(b) - size_px).abs();
            da.total_cmp(&db)
        })
        .unwrap_or(16)
}

/// One icon evaluated at a specific `(opsz, wght)` coordinate.
#[derive(Clone, Debug)]
pub struct EvaluatedIcon {
    /// Glyph name used by UI controls (for example `"pen"` or `"sidebar-open"`).
    pub name: String,
    /// Primary PUA codepoint if declared on the glyph.
    pub codepoint: Option<u32>,
    /// Display frame in Y-down paint coordinates (`x: 0..width`, `y: -height..0`).
    pub view_box: Rect,
    /// Expanded, overlap-unioned fill outline in Y-down paint coordinates.
    pub path: BezPath,
    /// Unexpanded stroked centerline skeletons in Y-down coordinates (for wireframe proofs).
    pub centerlines: Vec<BezPath>,
    /// Unstroked filled accent paths in Y-down coordinates (for wireframe proofs).
    pub filled_paths: Vec<BezPath>,
    /// Resolved stroke widths in font units for every stroked contour.
    pub stroke_widths: Vec<f64>,
}

/// Severity of one diagnostic emitted by [`lint_icon_document`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IconLintSeverity {
    /// Blocks merging or shipping the icon set.
    Error,
    /// Advisory warning for grid alignment or optical weight review.
    Warning,
}

/// One lint diagnostic for a `.lilufo` icon set.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct IconLintIssue {
    /// Glyph name when the diagnostic belongs to one icon.
    pub glyph: Option<String>,
    /// Diagnostic severity.
    pub severity: IconLintSeverity,
    /// Short stable machine code.
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

/// Aggregate lint result for an icon `.lilufo` source.
#[derive(Clone, Debug, serde::Serialize)]
pub struct IconLintReport {
    /// True when zero errors were reported.
    pub ok: bool,
    /// Total number of icon glyphs checked.
    pub icon_count: usize,
    /// Total number of error diagnostics.
    pub errors: usize,
    /// Total number of warning diagnostics.
    pub warnings: usize,
    /// Ordered list of all diagnostics.
    pub issues: Vec<IconLintIssue>,
}

/// Re-exported `lilufo` document type for icon loaders and CLI tools.
pub use lilufo::Document as IconDocument;

/// Parse and cache the bundled `assets/icons/icons.lilufo` document.
pub fn embedded_icon_document() -> &'static IconDocument {
    static DOC: OnceLock<IconDocument> = OnceLock::new();
    DOC.get_or_init(|| {
        parse_embedded_document(
            embedded::FONT_JSON,
            embedded::AXES_JSON,
            embedded::STYLE_JSON,
            embedded::GLYPHS,
        )
        .expect("bundled assets/icons/icons.lilufo is valid")
    })
}

/// Evaluate every bundled icon at the requested optical size bucket (`12`, `14`, `16`, `20`, `24`).
pub fn embedded_icons_at(opsz: u16) -> Vec<EvaluatedIcon> {
    evaluate_all_icons(embedded_icon_document(), f64::from(opsz), 400.0)
        .expect("bundled icons evaluate cleanly")
}

/// Load a `.lilufo` icon source directory or file from disk.
pub fn load_icon_document(path: &Path) -> Result<IconDocument, String> {
    lilufo::load_path(path)
}

/// Parse a `.lilufo` icon document from embedded JSON text files.
///
/// This builds the exact same [`lilufo::Document`] on native and WebAssembly builds without any
/// runtime filesystem I/O.
pub fn parse_embedded_document(
    font_json: &str,
    axes_json: Option<&str>,
    style_json: &str,
    glyph_files: &[(&str, &str)],
) -> Result<lilufo::Document, String> {
    let font = serde_json::from_str(font_json).map_err(|e| format!("icon font.json: {e}"))?;
    let axes = match axes_json {
        Some(raw) => Some(serde_json::from_str(raw).map_err(|e| format!("icon axes.json: {e}"))?),
        None => None,
    };
    let style = serde_json::from_str(style_json).map_err(|e| format!("icon style.json: {e}"))?;
    #[derive(serde::Deserialize)]
    struct EmbeddedGlyphShard {
        glyphs: BTreeMap<String, lilufo::model::Glyph>,
    }
    let mut glyphs = BTreeMap::new();
    for &(file_label, raw) in glyph_files {
        let shard: EmbeddedGlyphShard =
            serde_json::from_str(raw).map_err(|e| format!("icon glyph shard {file_label}: {e}"))?;
        glyphs.extend(shard.glyphs);
    }
    Ok(lilufo::Document {
        font,
        axes,
        design: None,
        design_md: None,
        specimens: None,
        color: None,
        features: None,
        proofs: None,
        styles: BTreeMap::new(),
        style: Some(style),
        kerning: BTreeMap::new(),
        glyphs,
    })
}

/// Evaluate one named icon in `doc` at the requested `(opsz, wght)` axis coordinates.
pub fn evaluate_icon(
    doc: &lilufo::Document,
    name: &str,
    opsz: f64,
    wght: f64,
) -> Result<EvaluatedIcon, String> {
    let mut at = BTreeMap::new();
    if let Some(axes) = &doc.axes {
        if let Some(ax) = axes.axis("opsz") {
            at.insert("opsz".to_owned(), opsz.clamp(ax.min, ax.max));
        }
        if let Some(ax) = axes.axis("wght") {
            at.insert("wght".to_owned(), wght.clamp(ax.min, ax.max));
        }
    }
    let glyph = doc
        .glyphs
        .get(name)
        .ok_or_else(|| format!("unknown icon glyph {name:?}"))?;
    let codepoint = glyph
        .unicodes
        .first()
        .and_then(|raw| parse_unicode_hex(raw));
    let mut expanded_y_up = BezPath::new();
    let mut centerlines_y_up = Vec::new();
    let mut filled_y_up = Vec::new();
    let mut stroke_widths = Vec::new();
    let (width, height) = collect_evaluated_glyph(
        doc,
        name,
        &at,
        Affine::IDENTITY,
        0,
        &mut expanded_y_up,
        &mut centerlines_y_up,
        &mut filled_y_up,
        &mut stroke_widths,
    )?;
    let flip = Affine::scale_non_uniform(1.0, -1.0);
    Ok(EvaluatedIcon {
        name: name.to_owned(),
        codepoint,
        view_box: Rect::new(0.0, -height, width, 0.0),
        path: flip * expanded_y_up,
        centerlines: centerlines_y_up.into_iter().map(|p| flip * p).collect(),
        filled_paths: filled_y_up.into_iter().map(|p| flip * p).collect(),
        stroke_widths,
    })
}

/// Evaluate every icon glyph in `doc` in sorted glyph-name order at `(opsz, wght)`.
pub fn evaluate_all_icons(
    doc: &lilufo::Document,
    opsz: f64,
    wght: f64,
) -> Result<Vec<EvaluatedIcon>, String> {
    let mut out = Vec::with_capacity(doc.glyphs.len());
    for name in doc.glyphs.keys() {
        out.push(evaluate_icon(doc, name, opsz, wght)?);
    }
    Ok(out)
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive glyph collector keeps separate output accumulators without allocating an intermediate wrapper"
)]
fn collect_evaluated_glyph(
    doc: &lilufo::Document,
    name: &str,
    at: &BTreeMap<String, f64>,
    transform: Affine,
    depth: u8,
    expanded_out: &mut BezPath,
    centerlines_out: &mut Vec<BezPath>,
    filled_out: &mut Vec<BezPath>,
    stroke_widths_out: &mut Vec<f64>,
) -> Result<(f64, f64), String> {
    if depth > 8 {
        return Ok((ICON_FRAME_UNITS, ICON_FRAME_UNITS));
    }
    let eval = lilufo::evaluate_glyph(doc, None, name, at)?;
    let width = eval.width;
    let height = eval.v_advance.unwrap_or(ICON_FRAME_UNITS);

    let mut items: Vec<(BezPath, Option<StrokeStyle>)> = Vec::with_capacity(eval.contours.len());
    for contour in &eval.contours {
        if contour.path.is_empty() {
            continue;
        }
        let world_path = transform * contour.path.clone();
        if let Some(stroke) = contour.stroke {
            let style = resolved_stroke_to_icon_style(stroke);
            stroke_widths_out.push(style.width);
            centerlines_out.push(world_path.clone());
            items.push((world_path, Some(style)));
        } else if matches!(contour.path.elements().last(), Some(PathEl::ClosePath)) {
            filled_out.push(world_path.clone());
            items.push((world_path, None));
        }
    }
    if !items.is_empty() {
        let refs: Vec<(&BezPath, Option<&StrokeStyle>)> = items
            .iter()
            .map(|(path, style)| (path, style.as_ref()))
            .collect();
        let merged = expand_and_merge_strokes(&refs, false);
        expanded_out.extend(merged.elements().iter().copied());
    }

    for comp in &eval.components {
        let m = comp.to_affine();
        let comp_affine = transform * Affine::new(m);
        let _ = collect_evaluated_glyph(
            doc,
            &comp.base,
            at,
            comp_affine,
            depth + 1,
            expanded_out,
            centerlines_out,
            filled_out,
            stroke_widths_out,
        )?;
    }

    Ok((width, height))
}

fn resolved_stroke_to_icon_style(stroke: ResolvedStroke) -> StrokeStyle {
    let map_cap = |cap| match cap {
        LilufoCap::Butt => StrokeCap::Butt,
        LilufoCap::Round => StrokeCap::Round,
        LilufoCap::Square => StrokeCap::Square,
    };
    StrokeStyle {
        width: stroke.width,
        height: stroke.height,
        angle: stroke.angle,
        position: stroke.position,
        start_cap: map_cap(stroke.start_cap),
        end_cap: map_cap(stroke.end_cap),
        join: match stroke.join {
            LilufoJoin::Round => StrokeJoin::Round,
            LilufoJoin::Miter => StrokeJoin::Miter,
            LilufoJoin::Bevel => StrokeJoin::Bevel,
        },
        miter_limit: stroke.miter_limit,
        remove_overlap: stroke.remove_overlap,
        round_coords: false,
        tolerance: 0.08,
    }
}

fn parse_unicode_hex(raw: &str) -> Option<u32> {
    let hex = raw
        .trim()
        .strip_prefix("U+")
        .or_else(|| raw.trim().strip_prefix("u+"))
        .unwrap_or(raw.trim());
    u32::from_str_radix(hex, 16).ok()
}

/// Lint a `.lilufo` icon set against Runebender's optical grid, stroke, and geometry contract.
pub fn lint_icon_document(doc: &lilufo::Document) -> IconLintReport {
    let mut issues = Vec::new();
    let val = lilufo::validate(doc);
    for diag in val.diagnostics {
        let severity = match diag.severity {
            lilufo::Severity::Error => IconLintSeverity::Error,
            lilufo::Severity::Warning => IconLintSeverity::Warning,
        };
        issues.push(IconLintIssue {
            glyph: None,
            severity,
            code: diag.code.to_owned(),
            message: format!("{} ({})", diag.message, diag.path),
        });
    }

    let mut seen_codepoints: HashSet<u32> = HashSet::new();
    for (name, glyph) in &doc.glyphs {
        // 1. Frame dimensions must be exactly 768 x 768.
        if (glyph.origin.width - ICON_FRAME_UNITS).abs() > 1e-4 {
            issues.push(IconLintIssue {
                glyph: Some(name.clone()),
                severity: IconLintSeverity::Error,
                code: "icon.frame.width".into(),
                message: format!(
                    "expected square width {ICON_FRAME_UNITS}, got {}",
                    glyph.origin.width
                ),
            });
        }
        if let Some(va) = glyph.origin.v_advance
            && (va - ICON_FRAME_UNITS).abs() > 1e-4
        {
            issues.push(IconLintIssue {
                glyph: Some(name.clone()),
                severity: IconLintSeverity::Error,
                code: "icon.frame.height".into(),
                message: format!("expected square v_advance {ICON_FRAME_UNITS}, got {va}"),
            });
        }

        // 2. Exactly one unique PUA codepoint.
        if glyph.unicodes.len() != 1 {
            issues.push(IconLintIssue {
                glyph: Some(name.clone()),
                severity: IconLintSeverity::Error,
                code: "icon.unicode.count".into(),
                message: format!(
                    "expected exactly 1 PUA unicode, got {}",
                    glyph.unicodes.len()
                ),
            });
        } else {
            match parse_unicode_hex(&glyph.unicodes[0]) {
                Some(cp) if (0xE000..=0xF8FF).contains(&cp) => {
                    if !seen_codepoints.insert(cp) {
                        issues.push(IconLintIssue {
                            glyph: Some(name.clone()),
                            severity: IconLintSeverity::Error,
                            code: "icon.unicode.duplicate".into(),
                            message: format!("duplicate PUA codepoint U+{cp:04X}"),
                        });
                    }
                }
                _ => issues.push(IconLintIssue {
                    glyph: Some(name.clone()),
                    severity: IconLintSeverity::Error,
                    code: "icon.unicode.range".into(),
                    message: format!(
                        "codepoint {:?} must be in Private Use Area U+E000..=U+F8FF",
                        glyph.unicodes[0]
                    ),
                }),
            }
        }

        // 3. Check coordinate finiteness and 0.5px (24u) grid snapping on authored on-curve nodes.
        let mut off_grid = 0_usize;
        for contour in &glyph.origin.contours {
            for seg in &contour.segments {
                let coords = seg.coords();
                for pt in &coords {
                    if !pt[0].is_finite() || !pt[1].is_finite() {
                        issues.push(IconLintIssue {
                            glyph: Some(name.clone()),
                            severity: IconLintSeverity::Error,
                            code: "icon.coord.non_finite".into(),
                            message: "contour contains non-finite coordinate".into(),
                        });
                    }
                }
                let on_curve = match seg {
                    lilufo::model::glyph::Segment::Move { to, .. }
                    | lilufo::model::glyph::Segment::Line { to, .. }
                    | lilufo::model::glyph::Segment::Cubic { to, .. }
                    | lilufo::model::glyph::Segment::Quad { to, .. }
                    | lilufo::model::glyph::Segment::Hyper { to, .. } => Some(*to),
                    lilufo::model::glyph::Segment::Close
                    | lilufo::model::glyph::Segment::CloseCubic { .. }
                    | lilufo::model::glyph::Segment::CloseQuad { .. }
                    | lilufo::model::glyph::Segment::QuadRing { .. } => None,
                };
                if let Some(endpoint) = on_curve
                    && ((endpoint[0] / ICON_GRID_STEP - (endpoint[0] / ICON_GRID_STEP).round())
                        .abs()
                        > 0.02
                        || (endpoint[1] / ICON_GRID_STEP - (endpoint[1] / ICON_GRID_STEP).round())
                            .abs()
                            > 0.02)
                {
                    off_grid += 1;
                }
            }
        }
        if off_grid > 0 {
            issues.push(IconLintIssue {
                glyph: Some(name.clone()),
                severity: IconLintSeverity::Warning,
                code: "icon.grid.off_half_px".into(),
                message: format!("{off_grid} on-curve point(s) lie off the 24u (0.5px) grid"),
            });
        }

        // 4. Evaluate and expand across optical sizes [12, 16, 24].
        for opsz in [12.0, 16.0, 24.0] {
            match evaluate_icon(doc, name, opsz, 400.0) {
                Err(err) => issues.push(IconLintIssue {
                    glyph: Some(name.clone()),
                    severity: IconLintSeverity::Error,
                    code: "icon.evaluate.failed".into(),
                    message: format!("opsz={opsz}: {err}"),
                }),
                Ok(eval) => {
                    if eval.path.elements().is_empty() {
                        issues.push(IconLintIssue {
                            glyph: Some(name.clone()),
                            severity: IconLintSeverity::Error,
                            code: "icon.geometry.empty".into(),
                            message: format!("opsz={opsz}: icon expands to empty geometry"),
                        });
                        continue;
                    }
                    let bbox = eval.path.bounding_box();
                    // Y-down view_box is x: 0..768, y: -768..0.
                    let overflow_eps = 4.0;
                    if bbox.x0 < -overflow_eps
                        || bbox.x1 > ICON_FRAME_UNITS + overflow_eps
                        || bbox.y0 < -ICON_FRAME_UNITS - overflow_eps
                        || bbox.y1 > overflow_eps
                    {
                        issues.push(IconLintIssue {
                            glyph: Some(name.clone()),
                            severity: IconLintSeverity::Error,
                            code: "icon.bounds.overflow".into(),
                            message: format!(
                                "opsz={opsz}: expanded bounds ({:.1}..{:.1}, {:.1}..{:.1}) overflow 768x768 frame",
                                bbox.x0, bbox.x1, -bbox.y1, -bbox.y0
                            ),
                        });
                    }
                    if (opsz - 16.0).abs() < 1e-6 {
                        let area = eval.path.area().abs();
                        let fill_pct = area / (ICON_FRAME_UNITS * ICON_FRAME_UNITS) * 100.0;
                        if fill_pct < 0.2 {
                            issues.push(IconLintIssue {
                                glyph: Some(name.clone()),
                                severity: IconLintSeverity::Error,
                                code: "icon.ink.too_light".into(),
                                message: format!(
                                    "opsz=16 ink density is {fill_pct:.2}% (expected >= 0.2%)"
                                ),
                            });
                        } else if fill_pct > 65.0 {
                            issues.push(IconLintIssue {
                                glyph: Some(name.clone()),
                                severity: IconLintSeverity::Warning,
                                code: "icon.ink.too_dense".into(),
                                message: format!("opsz=16 ink density is {fill_pct:.1}% (> 65%)"),
                            });
                        }
                    }
                }
            }
        }
    }

    let errors = issues
        .iter()
        .filter(|issue| issue.severity == IconLintSeverity::Error)
        .count();
    let warnings = issues
        .iter()
        .filter(|issue| issue.severity == IconLintSeverity::Warning)
        .count();
    IconLintReport {
        ok: errors == 0,
        icon_count: doc.glyphs.len(),
        errors,
        warnings,
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;

    #[test]
    fn optical_size_bucket_snaps_to_nearest_stop() {
        assert_eq!(optical_size_bucket(10.0), 12);
        assert_eq!(optical_size_bucket(12.0), 12);
        assert_eq!(optical_size_bucket(14.0), 14);
        assert_eq!(optical_size_bucket(16.0), 16);
        assert_eq!(optical_size_bucket(19.0), 20);
        assert_eq!(optical_size_bucket(24.0), 24);
        assert_eq!(optical_size_bucket(32.0), 24);
    }

    #[test]
    fn evaluates_and_lints_live_stroke_icon_document() {
        let raw = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Runebender Icons",
    "upm": 1024,
    "sharding": "per_glyph",
    "version": [1, 0],
    "license": {"spdx": "Apache-2.0"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 200, "default": 400, "max": 700},
      {"tag": "opsz", "name": "Optical Size", "min": 12, "default": 16, "max": 24}
    ]
  },
  "style": {
    "name": "Regular",
    "vertical_metrics": {
      "typo_ascender": 768,
      "typo_descender": -256,
      "typo_line_gap": 0,
      "win_ascent": 768,
      "win_descent": 256,
      "hhea_ascender": 768,
      "hhea_descender": -256,
      "hhea_line_gap": 0
    },
    "ascender": 768,
    "descender": -256,
    "cap_height": 768,
    "x_height": 576,
    "default_stroke": {
      "width": 72,
      "cap": "round",
      "join": "round"
    },
    "stroke_samples": [
      {"at": {"opsz": 12}, "width": 84},
      {"at": {"opsz": 24}, "width": 56}
    ]
  },
  "glyphs": {
    "plus": {
      "unicodes": ["U+E01D"],
      "origin": {
        "at": {},
        "width": 768,
        "v_advance": 768,
        "contours": [
          {
            "id": "v",
            "role": "open",
            "winding": "open",
            "stroke": {"inherit": true},
            "segments": [["M", "m0", [384, 144]], ["L", "l1", [384, 624]]]
          },
          {
            "id": "h",
            "role": "open",
            "winding": "open",
            "stroke": {"inherit": true},
            "segments": [["M", "m0", [144, 384]], ["L", "l1", [624, 384]]]
          }
        ]
      }
    }
  }
}"#;
        let doc: lilufo::Document = serde_json::from_str(raw).expect("parse icon doc");
        let report = lint_icon_document(&doc);
        assert!(report.ok, "lint passes: {:?}", report.issues);
        assert_eq!(report.warnings, 0, "no warnings: {:?}", report.issues);

        let at_12 = evaluate_icon(&doc, "plus", 12.0, 400.0).expect("eval 12");
        let at_16 = evaluate_icon(&doc, "plus", 16.0, 400.0).expect("eval 16");
        let at_24 = evaluate_icon(&doc, "plus", 24.0, 400.0).expect("eval 24");
        assert!((at_12.stroke_widths[0] - 84.0).abs() < 1e-4);
        assert!((at_16.stroke_widths[0] - 72.0).abs() < 1e-4);
        assert!((at_24.stroke_widths[0] - 56.0).abs() < 1e-4);
        // Crossing center has winding == 1 (never 2!) at all optical sizes.
        assert_eq!(at_16.path.winding(Point::new(384.0, -384.0)).abs(), 1);
    }
}
