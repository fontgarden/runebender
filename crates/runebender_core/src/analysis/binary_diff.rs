// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Diffenator-style comparison of compiled OpenType and TrueType font binaries.
//!
//! Uses `skrifa` and `kurbo` to compare glyph inventories, `cmap` coverage, font-wide vertical
//! and `fvar` metrics, advance widths, and rendered outlines at optional user-space variation
//! coordinates.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use kurbo::{BezPath, PathEl, Point, Shape as _};
use serde::{Deserialize, Serialize};
use skrifa::{
    FontRef, GlyphId, MetadataProvider as _, Tag,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlineGlyphCollection, OutlinePen},
    raw::TableProvider as _,
};

/// Minimum advance-width difference (in font units) reported as a width change.
const WIDTH_EPSILON: f32 = 1e-3;
/// Minimum bounding-box edge shift (in font units) reported as an outline change.
const BBOX_EPSILON: f64 = 1e-3;
/// Minimum unsigned area delta (in square font units) reported as an outline change.
const AREA_EPSILON: f64 = 1e-2;
/// Point coordinate tolerance (in font units) when checking exact outline equivalence.
const POINT_EPSILON: f64 = 1e-3;

/// Difference in one font-wide metric or `fvar` axis range between two binaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricDiff {
    /// Table field or axis identifier, such as `"hhea.ascender"` or `"fvar.wght"`.
    pub field: String,
    /// Formatted value from the baseline binary, or `"(missing)"`/`"(absent)"`.
    pub before: String,
    /// Formatted value from the candidate binary, or `"(missing)"`/`"(absent)"`.
    pub after: String,
}

/// Advance-width change for a glyph present in both compiled binaries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GlyphWidthDiff {
    /// Glyph name shared by both binaries.
    pub glyph: String,
    /// Unscaled advance width in the baseline binary.
    pub before: f32,
    /// Unscaled advance width in the candidate binary.
    pub after: f32,
    /// Signed advance change (`after - before`).
    pub delta: f32,
}

/// Outline geometry change for a glyph present in both compiled binaries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GlyphOutlineDiff {
    /// Glyph name shared by both binaries.
    pub glyph: String,
    /// Maximum absolute shift across the four bounding-box edges (`x0`, `y0`, `x1`, `y1`).
    pub bbox_delta: f64,
    /// Signed change in unsigned outline area (`after_area - before_area`).
    pub area_delta: f64,
    /// Number of `PathEl` elements in the baseline glyph outline.
    pub element_count_before: usize,
    /// Number of `PathEl` elements in the candidate glyph outline.
    pub element_count_after: usize,
}

/// Structured Diffenator-style comparison report for two compiled font binaries.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BinaryDiffReport {
    /// Glyph names present in the candidate binary but absent from the baseline.
    pub added_glyphs: Vec<String>,
    /// Glyph names present in the baseline binary but absent from the candidate.
    pub removed_glyphs: Vec<String>,
    /// Unicode scalar values encoded in the candidate binary but not the baseline.
    pub added_codepoints: Vec<u32>,
    /// Unicode scalar values encoded in the baseline binary but not the candidate.
    pub removed_codepoints: Vec<u32>,
    /// Differences in `head`, `hhea`, `OS/2`, and `fvar` metrics or axis ranges.
    pub metric_diffs: Vec<MetricDiff>,
    /// Advance-width differences on shared glyphs, sorted by `|delta|` descending.
    pub width_diffs: Vec<GlyphWidthDiff>,
    /// Outline differences on shared glyphs, sorted by `bbox_delta + area_delta.abs().sqrt()`
    /// descending.
    pub outline_diffs: Vec<GlyphOutlineDiff>,
}

impl BinaryDiffReport {
    /// Return `true` when no glyph, codepoint, metric, width, or outline changes were detected.
    pub fn is_identical(&self) -> bool {
        self.added_glyphs.is_empty()
            && self.removed_glyphs.is_empty()
            && self.added_codepoints.is_empty()
            && self.removed_codepoints.is_empty()
            && self.metric_diffs.is_empty()
            && self.width_diffs.is_empty()
            && self.outline_diffs.is_empty()
    }

    /// Return a concise single-line summary of all detected differences.
    pub fn summary_line(&self) -> String {
        if self.is_identical() {
            return "Identical: no glyph, codepoint, metric, width, or outline differences"
                .to_owned();
        }
        let mut parts = Vec::new();
        if let Some(glyphs) = format_add_remove(
            self.added_glyphs.len(),
            self.removed_glyphs.len(),
            "glyph",
            "glyphs",
        ) {
            parts.push(glyphs);
        }
        if let Some(codepoints) = format_add_remove(
            self.added_codepoints.len(),
            self.removed_codepoints.len(),
            "codepoint",
            "codepoints",
        ) {
            parts.push(codepoints);
        }
        if !self.metric_diffs.is_empty() {
            parts.push(plural(self.metric_diffs.len(), "metric", "metrics"));
        }
        if !self.width_diffs.is_empty() {
            parts.push(plural(self.width_diffs.len(), "width", "widths"));
        }
        if !self.outline_diffs.is_empty() {
            parts.push(plural(self.outline_diffs.len(), "outline", "outlines"));
        }
        format!("Differences: {}", parts.join(", "))
    }

    /// Render the diff report as Markdown.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "# Font Binary Diff");
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", self.summary_line());
        if self.is_identical() {
            return out;
        }

        if !self.added_glyphs.is_empty() || !self.removed_glyphs.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "## Glyph Set");
            let _ = writeln!(out);
            if !self.added_glyphs.is_empty() {
                let names = self
                    .added_glyphs
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "- Added ({}): {names}", self.added_glyphs.len());
            }
            if !self.removed_glyphs.is_empty() {
                let names = self
                    .removed_glyphs
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "- Removed ({}): {names}", self.removed_glyphs.len());
            }
        }

        if !self.added_codepoints.is_empty() || !self.removed_codepoints.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "## Codepoints");
            let _ = writeln!(out);
            if !self.added_codepoints.is_empty() {
                let cps = self
                    .added_codepoints
                    .iter()
                    .map(|cp| format!("`U+{cp:04X}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "- Added ({}): {cps}", self.added_codepoints.len());
            }
            if !self.removed_codepoints.is_empty() {
                let cps = self
                    .removed_codepoints
                    .iter()
                    .map(|cp| format!("`U+{cp:04X}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "- Removed ({}): {cps}", self.removed_codepoints.len());
            }
        }

        if !self.metric_diffs.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "## Metrics");
            let _ = writeln!(out);
            let _ = writeln!(out, "| Field | Before | After |");
            let _ = writeln!(out, "| --- | --- | --- |");
            for diff in &self.metric_diffs {
                let _ = writeln!(
                    out,
                    "| `{}` | {} | {} |",
                    diff.field, diff.before, diff.after
                );
            }
        }

        if !self.width_diffs.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "## Advance Widths");
            let _ = writeln!(out);
            let _ = writeln!(out, "| Glyph | Before | After | Delta |");
            let _ = writeln!(out, "| --- | ---: | ---: | ---: |");
            for diff in &self.width_diffs {
                let _ = writeln!(
                    out,
                    "| `{}` | {:.2} | {:.2} | {:+.2} |",
                    diff.glyph, diff.before, diff.after, diff.delta
                );
            }
        }

        if !self.outline_diffs.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "## Outlines");
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "| Glyph | BBox Delta | Area Delta | Elements (Before -> After) |"
            );
            let _ = writeln!(out, "| --- | ---: | ---: | ---: |");
            for diff in &self.outline_diffs {
                let _ = writeln!(
                    out,
                    "| `{}` | {:.2} | {:+.2} | {} -> {} |",
                    diff.glyph,
                    diff.bbox_delta,
                    diff.area_delta,
                    diff.element_count_before,
                    diff.element_count_after
                );
            }
        }

        out
    }
}

/// Compare two compiled OpenType or TrueType font binaries at optional user-space axis
/// coordinates.
pub fn diff_compiled_fonts(
    before: &[u8],
    after: &[u8],
    axis_coords: &[(String, f32)],
) -> Result<BinaryDiffReport, String> {
    let before_font =
        FontRef::new(before).map_err(|error| format!("invalid baseline font binary: {error}"))?;
    let after_font =
        FontRef::new(after).map_err(|error| format!("invalid candidate font binary: {error}"))?;
    let parsed_coords = parse_axis_coords(axis_coords)?;

    let before_glyphs = glyph_inventory(&before_font)?;
    let after_glyphs = glyph_inventory(&after_font)?;

    let added_glyphs: Vec<String> = after_glyphs
        .keys()
        .filter(|name| !before_glyphs.contains_key(name.as_str()))
        .cloned()
        .collect();
    let removed_glyphs: Vec<String> = before_glyphs
        .keys()
        .filter(|name| !after_glyphs.contains_key(name.as_str()))
        .cloned()
        .collect();

    let before_codepoints = encoded_codepoints(&before_font);
    let after_codepoints = encoded_codepoints(&after_font);
    let added_codepoints: Vec<u32> = after_codepoints
        .difference(&before_codepoints)
        .copied()
        .collect();
    let removed_codepoints: Vec<u32> = before_codepoints
        .difference(&after_codepoints)
        .copied()
        .collect();

    let metric_diffs = collect_metric_diffs(&before_font, &after_font);

    let before_location = before_font.axes().location(parsed_coords.clone());
    let after_location = after_font.axes().location(parsed_coords);
    let before_loc_ref = LocationRef::new(before_location.coords());
    let after_loc_ref = LocationRef::new(after_location.coords());

    let before_metrics = before_font.glyph_metrics(Size::unscaled(), before_loc_ref);
    let after_metrics = after_font.glyph_metrics(Size::unscaled(), after_loc_ref);
    let before_outlines = before_font.outline_glyphs();
    let after_outlines = after_font.outline_glyphs();

    let mut width_diffs = Vec::new();
    let mut outline_diffs = Vec::new();

    for (name, &before_gid) in &before_glyphs {
        let Some(&after_gid) = after_glyphs.get(name) else {
            continue;
        };

        let before_width = before_metrics.advance_width(before_gid).unwrap_or(0.0);
        let after_width = after_metrics.advance_width(after_gid).unwrap_or(0.0);
        let delta = after_width - before_width;
        if delta.abs() > WIDTH_EPSILON {
            width_diffs.push(GlyphWidthDiff {
                glyph: name.clone(),
                before: before_width,
                after: after_width,
                delta,
            });
        }

        let before_path = draw_outline(&before_outlines, before_gid, before_loc_ref)?;
        let after_path = draw_outline(&after_outlines, after_gid, after_loc_ref)?;
        let element_count_before = before_path.elements().len();
        let element_count_after = after_path.elements().len();
        let bbox_delta = outline_bbox_delta(&before_path, &after_path);
        let area_delta = after_path.area().abs() - before_path.area().abs();

        if bbox_delta > BBOX_EPSILON
            || area_delta.abs() > AREA_EPSILON
            || element_count_before != element_count_after
            || !paths_approx_equal(&before_path, &after_path)
        {
            outline_diffs.push(GlyphOutlineDiff {
                glyph: name.clone(),
                bbox_delta,
                area_delta,
                element_count_before,
                element_count_after,
            });
        }
    }

    width_diffs.sort_by(|a, b| {
        b.delta
            .abs()
            .total_cmp(&a.delta.abs())
            .then_with(|| a.glyph.cmp(&b.glyph))
    });
    let outline_score = |diff: &GlyphOutlineDiff| diff.bbox_delta + diff.area_delta.abs().sqrt();
    outline_diffs.sort_by(|a, b| {
        outline_score(b)
            .total_cmp(&outline_score(a))
            .then_with(|| a.glyph.cmp(&b.glyph))
    });

    Ok(BinaryDiffReport {
        added_glyphs,
        removed_glyphs,
        added_codepoints,
        removed_codepoints,
        metric_diffs,
        width_diffs,
        outline_diffs,
    })
}

/// Read and compare two compiled OpenType or TrueType font files on disk.
pub fn diff_font_files(
    before: &Path,
    after: &Path,
    axis_coords: &[(String, f32)],
) -> Result<BinaryDiffReport, String> {
    let before_bytes = std::fs::read(before)
        .map_err(|error| format!("failed to read {}: {error}", before.display()))?;
    let after_bytes = std::fs::read(after)
        .map_err(|error| format!("failed to read {}: {error}", after.display()))?;
    diff_compiled_fonts(&before_bytes, &after_bytes, axis_coords)
}

#[derive(Default)]
struct PathPen(BezPath);

impl OutlinePen for PathPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(x), f64::from(y)),
        );
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(cx1), f64::from(cy1)),
            (f64::from(x), f64::from(y)),
        );
    }

    fn close(&mut self) {
        self.0.close_path();
    }
}

fn parse_axis_coords(axis_coords: &[(String, f32)]) -> Result<Vec<(Tag, f32)>, String> {
    let mut parsed = Vec::with_capacity(axis_coords.len());
    for (tag_str, value) in axis_coords {
        if !value.is_finite() {
            return Err(format!(
                "axis {tag_str:?} coordinate must be finite, got {value}"
            ));
        }
        let tag = tag_str
            .parse::<Tag>()
            .map_err(|_| format!("invalid OpenType axis tag {tag_str:?}"))?;
        parsed.push((tag, *value));
    }
    Ok(parsed)
}

fn glyph_inventory(font: &FontRef<'_>) -> Result<BTreeMap<String, GlyphId>, String> {
    let count = font
        .maxp()
        .map_err(|error| format!("font is missing a readable maxp table: {error}"))?
        .num_glyphs();
    let names = font.glyph_names();
    let mut map = BTreeMap::new();
    for raw_gid in 0..u32::from(count) {
        let gid = GlyphId::new(raw_gid);
        let mut name = names.get(gid).map_or_else(
            || format!("glyph{raw_gid:05}"),
            |glyph_name| glyph_name.to_string(),
        );
        if map.contains_key(&name) {
            name = format!("{name}.gid{raw_gid}");
        }
        map.insert(name, gid);
    }
    Ok(map)
}

fn encoded_codepoints(font: &FontRef<'_>) -> BTreeSet<u32> {
    font.charmap()
        .mappings()
        .filter(|(_, gid)| gid.to_u32() != 0)
        .map(|(codepoint, _)| codepoint)
        .collect()
}

fn collect_metric_diffs(before: &FontRef<'_>, after: &FontRef<'_>) -> Vec<MetricDiff> {
    let mut diffs = Vec::new();
    let mut push_opt = |field: &str, before_val: Option<String>, after_val: Option<String>| {
        if before_val != after_val {
            diffs.push(MetricDiff {
                field: field.to_owned(),
                before: before_val.unwrap_or_else(|| "(missing)".to_owned()),
                after: after_val.unwrap_or_else(|| "(missing)".to_owned()),
            });
        }
    };

    push_opt(
        "unitsPerEm",
        before
            .head()
            .ok()
            .map(|head| head.units_per_em().to_string()),
        after
            .head()
            .ok()
            .map(|head| head.units_per_em().to_string()),
    );
    push_opt(
        "hhea.ascender",
        before
            .hhea()
            .ok()
            .map(|hhea| hhea.ascender().to_i16().to_string()),
        after
            .hhea()
            .ok()
            .map(|hhea| hhea.ascender().to_i16().to_string()),
    );
    push_opt(
        "hhea.descender",
        before
            .hhea()
            .ok()
            .map(|hhea| hhea.descender().to_i16().to_string()),
        after
            .hhea()
            .ok()
            .map(|hhea| hhea.descender().to_i16().to_string()),
    );
    push_opt(
        "hhea.lineGap",
        before
            .hhea()
            .ok()
            .map(|hhea| hhea.line_gap().to_i16().to_string()),
        after
            .hhea()
            .ok()
            .map(|hhea| hhea.line_gap().to_i16().to_string()),
    );
    push_opt(
        "OS/2.sTypoAscender",
        before
            .os2()
            .ok()
            .map(|os2| os2.s_typo_ascender().to_string()),
        after
            .os2()
            .ok()
            .map(|os2| os2.s_typo_ascender().to_string()),
    );
    push_opt(
        "OS/2.sTypoDescender",
        before
            .os2()
            .ok()
            .map(|os2| os2.s_typo_descender().to_string()),
        after
            .os2()
            .ok()
            .map(|os2| os2.s_typo_descender().to_string()),
    );
    push_opt(
        "OS/2.sTypoLineGap",
        before
            .os2()
            .ok()
            .map(|os2| os2.s_typo_line_gap().to_string()),
        after
            .os2()
            .ok()
            .map(|os2| os2.s_typo_line_gap().to_string()),
    );
    push_opt(
        "OS/2.usWinAscent",
        before.os2().ok().map(|os2| os2.us_win_ascent().to_string()),
        after.os2().ok().map(|os2| os2.us_win_ascent().to_string()),
    );
    push_opt(
        "OS/2.usWinDescent",
        before
            .os2()
            .ok()
            .map(|os2| os2.us_win_descent().to_string()),
        after.os2().ok().map(|os2| os2.us_win_descent().to_string()),
    );

    let before_axes = axis_ranges(before);
    let after_axes = axis_ranges(after);
    let all_tags: BTreeSet<&str> = before_axes
        .keys()
        .chain(after_axes.keys())
        .map(String::as_str)
        .collect();
    for tag in all_tags {
        let before_range = before_axes
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "(absent)".to_owned());
        let after_range = after_axes
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "(absent)".to_owned());
        if before_range != after_range {
            diffs.push(MetricDiff {
                field: format!("fvar.{tag}"),
                before: before_range,
                after: after_range,
            });
        }
    }

    let before_order: Vec<String> = before
        .axes()
        .iter()
        .map(|axis| axis.tag().to_string())
        .collect();
    let after_order: Vec<String> = after
        .axes()
        .iter()
        .map(|axis| axis.tag().to_string())
        .collect();
    if !before_order.is_empty()
        && before_order.len() == after_order.len()
        && before_order != after_order
        && before_axes.keys().eq(after_axes.keys())
    {
        diffs.push(MetricDiff {
            field: "fvar.axisOrder".to_owned(),
            before: before_order.join(", "),
            after: after_order.join(", "),
        });
    }

    diffs
}

fn axis_ranges(font: &FontRef<'_>) -> BTreeMap<String, String> {
    font.axes()
        .iter()
        .map(|axis| {
            let range = format!(
                "{}..{} (default {})",
                format_axis_value(axis.min_value()),
                format_axis_value(axis.max_value()),
                format_axis_value(axis.default_value())
            );
            (axis.tag().to_string(), range)
        })
        .collect()
}

fn format_axis_value(value: f32) -> String {
    if value.abs() < 1e-4 {
        return "0".to_owned();
    }
    let rounded = value.round();
    if (value - rounded).abs() < 1e-4 {
        format!("{rounded:.0}")
    } else {
        let text = format!("{value:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn draw_outline(
    outlines: &OutlineGlyphCollection<'_>,
    gid: GlyphId,
    location: LocationRef<'_>,
) -> Result<BezPath, String> {
    let mut pen = PathPen::default();
    if let Some(outline) = outlines.get(gid) {
        outline
            .draw(DrawSettings::unhinted(Size::unscaled(), location), &mut pen)
            .map_err(|error| format!("outline draw failed for glyph {}: {error}", gid.to_u32()))?;
    }
    Ok(pen.0)
}

fn outline_bbox_delta(before: &BezPath, after: &BezPath) -> f64 {
    match (before.elements().is_empty(), after.elements().is_empty()) {
        (true, true) => 0.0,
        (true, false) => {
            let bounds = after.bounding_box();
            bounds.width().max(bounds.height())
        }
        (false, true) => {
            let bounds = before.bounding_box();
            bounds.width().max(bounds.height())
        }
        (false, false) => {
            let b = before.bounding_box();
            let a = after.bounding_box();
            (a.x0 - b.x0)
                .abs()
                .max((a.y0 - b.y0).abs())
                .max((a.x1 - b.x1).abs())
                .max((a.y1 - b.y1).abs())
        }
    }
}

fn points_close(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() <= POINT_EPSILON && (a.y - b.y).abs() <= POINT_EPSILON
}

fn paths_approx_equal(before: &BezPath, after: &BezPath) -> bool {
    let before_els = before.elements();
    let after_els = after.elements();
    if before_els.len() != after_els.len() {
        return false;
    }
    before_els
        .iter()
        .zip(after_els)
        .all(|(a, b)| match (*a, *b) {
            (PathEl::MoveTo(p1), PathEl::MoveTo(p2)) | (PathEl::LineTo(p1), PathEl::LineTo(p2)) => {
                points_close(p1, p2)
            }
            (PathEl::QuadTo(c1, p1), PathEl::QuadTo(c2, p2)) => {
                points_close(c1, c2) && points_close(p1, p2)
            }
            (PathEl::CurveTo(c1a, c1b, p1), PathEl::CurveTo(c2a, c2b, p2)) => {
                points_close(c1a, c2a) && points_close(c1b, c2b) && points_close(p1, p2)
            }
            (PathEl::ClosePath, PathEl::ClosePath) => true,
            _ => false,
        })
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

fn format_add_remove(
    added: usize,
    removed: usize,
    singular: &str,
    plural_word: &str,
) -> Option<String> {
    match (added, removed) {
        (0, 0) => None,
        (a, 0) => {
            let noun = if a == 1 { singular } else { plural_word };
            Some(format!("+{a} {noun}"))
        }
        (0, r) => {
            let noun = if r == 1 { singular } else { plural_word };
            Some(format!("-{r} {noun}"))
        }
        (a, r) => Some(format!("+{a} / -{r} {plural_word}")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kurbo::Vec2;

    use super::*;
    use crate::font::project::Project;
    use crate::font::source::SourceInput;

    fn rect_contour(x0: f64, y0: f64, x1: f64, y1: f64) -> norad::Contour {
        norad::Contour::new(
            vec![
                norad::ContourPoint::new(x0, y0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(x1, y0, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(x1, y1, norad::PointType::Line, false, None, None),
                norad::ContourPoint::new(x0, y1, norad::PointType::Line, false, None, None),
            ],
            None,
        )
    }

    fn rect_glyph(
        name: &str,
        codepoint: Option<char>,
        width: f64,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    ) -> norad::Glyph {
        let mut glyph = norad::Glyph::new(name);
        glyph.width = width;
        if let Some(cp) = codepoint {
            glyph.codepoints = norad::Codepoints::new([cp]);
        }
        glyph.contours.push(rect_contour(x0, y0, x1, y1));
        glyph
    }

    fn base_ufo() -> norad::Font {
        let mut font = norad::Font::new();
        font.font_info.family_name = Some("Binary Diff Fixture".into());
        font.font_info.style_name = Some("Regular".into());
        font.font_info.units_per_em = Some(1000_u32.into());
        font.font_info.ascender = Some(800.0);
        font.font_info.descender = Some(-200.0);
        font.font_info.open_type_hhea_ascender = Some(800);
        font.font_info.open_type_hhea_descender = Some(-200);
        font.font_info.open_type_hhea_line_gap = Some(0);
        font.font_info.open_type_os2_typo_ascender = Some(800);
        font.font_info.open_type_os2_typo_descender = Some(-200);
        font.font_info.open_type_os2_typo_line_gap = Some(0);
        font.font_info.open_type_os2_win_ascent = Some(900);
        font.font_info.open_type_os2_win_descent = Some(250);

        let layer = font.default_layer_mut();
        layer.insert_glyph(rect_glyph(".notdef", None, 500.0, 50.0, 0.0, 450.0, 700.0));
        layer.insert_glyph(rect_glyph("A", Some('A'), 600.0, 50.0, 0.0, 550.0, 700.0));
        layer.insert_glyph(rect_glyph("B", Some('B'), 620.0, 60.0, 0.0, 560.0, 700.0));
        layer.insert_glyph(rect_glyph("H", Some('H'), 700.0, 80.0, 0.0, 620.0, 700.0));
        font
    }

    fn compile_ufo(font: norad::Font) -> Vec<u8> {
        let project = Project::from_source(SourceInput::from_font(
            font,
            PathBuf::from("DiffFixture.ufo"),
        ))
        .expect("construct project from fixture UFO");
        let compiled = project.compile().expect("compile fixture UFO");
        compiled.bytes.as_ref().clone()
    }

    #[test]
    fn identical_compiled_fonts_report_clean() {
        let bytes = compile_ufo(base_ufo());
        let report = diff_compiled_fonts(&bytes, &bytes, &[]).expect("diff identical fonts");
        assert!(
            report.is_identical(),
            "identical binaries should report no differences: {report:?}"
        );
        assert!(
            report.summary_line().starts_with("Identical"),
            "identical summary should start with Identical: {}",
            report.summary_line()
        );
        let markdown = report.to_markdown();
        assert!(
            markdown.contains("# Font Binary Diff") && markdown.contains("Identical"),
            "markdown output should report identical status: {markdown}"
        );
        let json = serde_json::to_value(&report).expect("serialize report to JSON");
        assert_eq!(
            json["added_glyphs"],
            serde_json::json!([]),
            "serialized identical report should have empty added_glyphs"
        );
    }

    #[test]
    fn detects_added_and_removed_glyphs_and_codepoints() {
        let before = compile_ufo(base_ufo());
        let mut after_ufo = base_ufo();
        after_ufo.default_layer_mut().remove_glyph("B");
        after_ufo.default_layer_mut().insert_glyph(rect_glyph(
            "C",
            Some('C'),
            610.0,
            50.0,
            0.0,
            560.0,
            700.0,
        ));
        let after = compile_ufo(after_ufo);

        let report = diff_compiled_fonts(&before, &after, &[]).expect("diff glyph inventory");
        assert!(
            !report.is_identical(),
            "inventory change should not be identical"
        );
        assert_eq!(
            report.added_glyphs,
            vec!["C".to_owned()],
            "should report added glyph C"
        );
        assert_eq!(
            report.removed_glyphs,
            vec!["B".to_owned()],
            "should report removed glyph B"
        );
        assert_eq!(
            report.added_codepoints,
            vec![u32::from('C')],
            "should report added codepoint U+0043"
        );
        assert_eq!(
            report.removed_codepoints,
            vec![u32::from('B')],
            "should report removed codepoint U+0042"
        );
        let markdown = report.to_markdown();
        assert!(
            markdown.contains("`C`") && markdown.contains("`U+0043`"),
            "markdown should include added glyph and codepoint: {markdown}"
        );
    }

    #[test]
    fn detects_width_deltas_sorted_by_magnitude() {
        let before = compile_ufo(base_ufo());
        let mut after_ufo = base_ufo();
        after_ufo
            .default_layer_mut()
            .get_glyph_mut("A")
            .expect("glyph A")
            .width = 620.0;
        after_ufo
            .default_layer_mut()
            .get_glyph_mut("H")
            .expect("glyph H")
            .width = 620.0;
        let after = compile_ufo(after_ufo);

        let report = diff_compiled_fonts(&before, &after, &[]).expect("diff advance widths");
        assert_eq!(
            report.width_diffs.len(),
            2,
            "expected exactly two width diffs: {:?}",
            report.width_diffs
        );
        assert_eq!(
            report.width_diffs[0].glyph, "H",
            "larger |delta| (-80) should sort before smaller (+20)"
        );
        assert!(
            (report.width_diffs[0].delta + 80.0).abs() < 1e-3,
            "expected H delta -80, got {}",
            report.width_diffs[0].delta
        );
        assert_eq!(
            report.width_diffs[1].glyph, "A",
            "second width diff should be A"
        );
        assert!(
            (report.width_diffs[1].delta - 20.0).abs() < 1e-3,
            "expected A delta +20, got {}",
            report.width_diffs[1].delta
        );
    }

    #[test]
    fn detects_outline_bbox_area_and_element_changes_sorted_by_score() {
        let before = compile_ufo(base_ufo());
        let mut after_ufo = base_ufo();
        after_ufo.default_layer_mut().insert_glyph(rect_glyph(
            "A",
            Some('A'),
            600.0,
            50.0,
            0.0,
            560.0,
            700.0,
        ));
        let mut tall_h = rect_glyph("H", Some('H'), 700.0, 80.0, 0.0, 620.0, 700.0);
        tall_h
            .contours
            .push(rect_contour(200.0, 720.0, 300.0, 780.0));
        after_ufo.default_layer_mut().insert_glyph(tall_h);
        let after = compile_ufo(after_ufo);

        let report = diff_compiled_fonts(&before, &after, &[]).expect("diff outlines");
        assert_eq!(
            report.outline_diffs.len(),
            2,
            "expected outline diffs for A and H: {:?}",
            report.outline_diffs
        );
        assert_eq!(
            report.outline_diffs[0].glyph, "H",
            "larger outline change on H should rank first"
        );
        assert!(
            (report.outline_diffs[0].bbox_delta - 80.0).abs() < 1e-2,
            "expected H bbox_delta ~80, got {}",
            report.outline_diffs[0].bbox_delta
        );
        assert!(
            report.outline_diffs[0].element_count_after
                > report.outline_diffs[0].element_count_before,
            "adding a second contour should increase element count"
        );
        assert_eq!(
            report.outline_diffs[1].glyph, "A",
            "smaller outline change on A should rank second"
        );
        assert!(
            (report.outline_diffs[1].bbox_delta - 10.0).abs() < 1e-2,
            "expected A bbox_delta ~10, got {}",
            report.outline_diffs[1].bbox_delta
        );
        assert!(
            (report.outline_diffs[1].area_delta - 7_000.0).abs() < 1.0,
            "expected A area_delta ~+7000, got {}",
            report.outline_diffs[1].area_delta
        );
    }

    #[test]
    fn detects_vertical_metric_and_upm_shifts() {
        let before = compile_ufo(base_ufo());
        let mut after_ufo = base_ufo();
        after_ufo.font_info.units_per_em = Some(1024_u32.into());
        after_ufo.font_info.open_type_hhea_ascender = Some(850);
        after_ufo.font_info.open_type_hhea_descender = Some(-220);
        after_ufo.font_info.open_type_hhea_line_gap = Some(40);
        after_ufo.font_info.open_type_os2_typo_ascender = Some(840);
        after_ufo.font_info.open_type_os2_typo_descender = Some(-210);
        after_ufo.font_info.open_type_os2_typo_line_gap = Some(30);
        after_ufo.font_info.open_type_os2_win_ascent = Some(950);
        after_ufo.font_info.open_type_os2_win_descent = Some(280);
        let after = compile_ufo(after_ufo);

        let report = diff_compiled_fonts(&before, &after, &[]).expect("diff vertical metrics");
        let by_field: BTreeMap<&str, (&str, &str)> = report
            .metric_diffs
            .iter()
            .map(|diff| {
                (
                    diff.field.as_str(),
                    (diff.before.as_str(), diff.after.as_str()),
                )
            })
            .collect();

        for (field, expected_before, expected_after) in [
            ("unitsPerEm", "1000", "1024"),
            ("hhea.ascender", "800", "850"),
            ("hhea.descender", "-200", "-220"),
            ("hhea.lineGap", "0", "40"),
            ("OS/2.sTypoAscender", "800", "840"),
            ("OS/2.sTypoDescender", "-200", "-210"),
            ("OS/2.sTypoLineGap", "0", "30"),
            ("OS/2.usWinAscent", "900", "950"),
            ("OS/2.usWinDescent", "250", "280"),
        ] {
            assert_eq!(
                by_field.get(field).copied(),
                Some((expected_before, expected_after)),
                "metric diff mismatch for {field}: {by_field:?}"
            );
        }
    }

    #[test]
    fn evaluates_variable_axis_coordinates_and_fvar_ranges() {
        let base_project =
            Project::load(&crate::testing::fonts::designspace()).expect("load Core.designspace");
        let before = base_project
            .compile()
            .expect("compile baseline variable font");

        let mut edited_project =
            Project::load(&crate::testing::fonts::designspace()).expect("load Core.designspace");
        let bold_layer = edited_project
            .document_sources()
            .nth(1)
            .expect("bold master in Core.designspace")
            .default_layer();
        let old_width = edited_project
            .document_layer("H", &bold_layer)
            .expect("glyph H in bold master")
            .width();
        let first_point = edited_project
            .document_layer("H", &bold_layer)
            .expect("glyph H in bold master")
            .contours()
            .next()
            .expect("first contour of H")
            .points()
            .next()
            .expect("first point of H");
        let (point_id, point_pos) = (first_point.id(), first_point.position());
        edited_project
            .edit_document_layer("H", &bold_layer, |draft| {
                draft.set_width(old_width + 50.0)?;
                draft.set_point_position(point_id, point_pos + Vec2::new(24.0, 0.0))?;
                Ok(())
            })
            .expect("edit H on bold master");
        let after = edited_project
            .compile()
            .expect("compile edited variable font");

        let at_regular =
            diff_compiled_fonts(&before.bytes, &after.bytes, &[("wght".into(), 400.0)])
                .expect("diff variable fonts at wght=400");
        assert!(
            at_regular.width_diffs.is_empty(),
            "untouched regular master should have no width diffs: {:?}",
            at_regular.width_diffs
        );
        assert!(
            at_regular.outline_diffs.is_empty(),
            "untouched regular master should have no outline diffs: {:?}",
            at_regular.outline_diffs
        );

        let at_bold = diff_compiled_fonts(&before.bytes, &after.bytes, &[("wght".into(), 700.0)])
            .expect("diff variable fonts at wght=700");
        assert!(
            at_bold
                .width_diffs
                .iter()
                .any(|diff| diff.glyph == "H" && (diff.delta - 50.0).abs() < 1e-2),
            "bold master should report +50 width delta on H: {:?}",
            at_bold.width_diffs
        );
        assert!(
            at_bold.outline_diffs.iter().any(|diff| diff.glyph == "H"),
            "bold master should report outline diff on H: {:?}",
            at_bold.outline_diffs
        );

        let static_regular = Project::load(&crate::testing::fonts::regular_ufo())
            .expect("load Core-Regular.ufo")
            .compile()
            .expect("compile static regular");
        let vs_variable = diff_compiled_fonts(&static_regular.bytes, &before.bytes, &[])
            .expect("diff static against variable font");
        assert!(
            vs_variable
                .metric_diffs
                .iter()
                .any(|diff| diff.field == "fvar.wght" && diff.before == "(absent)"),
            "diffing static vs variable should report fvar.wght addition: {:?}",
            vs_variable.metric_diffs
        );
    }

    #[test]
    fn diff_font_files_reads_disk_and_rejects_invalid_inputs() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let before_path = dir.path().join("before.ttf");
        let after_path = dir.path().join("after.ttf");
        let before_bytes = compile_ufo(base_ufo());
        let mut after_ufo = base_ufo();
        after_ufo
            .default_layer_mut()
            .get_glyph_mut("A")
            .expect("glyph A")
            .width = 640.0;
        let after_bytes = compile_ufo(after_ufo);

        std::fs::write(&before_path, &before_bytes).expect("write before.ttf");
        std::fs::write(&after_path, &after_bytes).expect("write after.ttf");

        let report =
            diff_font_files(&before_path, &after_path, &[]).expect("diff compiled files on disk");
        assert_eq!(
            report.width_diffs.len(),
            1,
            "file diff should report A's width change"
        );
        assert_eq!(
            report.width_diffs[0].glyph, "A",
            "width diff should be on glyph A"
        );

        assert!(
            diff_compiled_fonts(b"not a font", &after_bytes, &[]).is_err(),
            "invalid baseline bytes must fail"
        );
        assert!(
            diff_compiled_fonts(&before_bytes, &after_bytes, &[("badtag".into(), 400.0)]).is_err(),
            "invalid axis tag must fail"
        );
        assert!(
            diff_compiled_fonts(&before_bytes, &after_bytes, &[("wght".into(), f32::NAN)]).is_err(),
            "non-finite axis coordinate must fail"
        );
    }
}
