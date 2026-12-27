// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapter for `lilufo` font sources (`.lilufo/` directories, `.lilufo/styles/<style>`,
//! `.lilufo.json`, and `.lilufo.jsonl`).
//!
//! Opening a `lilufo` source lowers its authored masters directly in memory into a canonical
//! [`Project`] with zero temporary disk files and bridges `lilufo` `trajectories`, live strokes,
//! calibrated specimen evidence, and staged proposals directly into Runebender's native models.
//! Saving merges edited glyph outlines, widths, anchors, components, kerning, and native HOI
//! trajectories back into the original `lilufo` document while preserving non-outline metadata
//! and untouched sibling styles.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use lilufo::model::axes::{
    AxesDocument, Axis as LilufoAxis, AxisKind, Bookmark, BookmarkCoverage, CoordMap, LocationSpec,
    NamedInstance,
};
use lilufo::model::features::FeaturesDocument;
use lilufo::model::font::{
    AssetPointer, ExtraNames, FORMAT_NAME, FORMAT_VERSION, FontInfo, LicenseInfo, LocalizedText,
};
use lilufo::model::glyph::{
    Contour, ContourRole, ContourStrokeOverride, EvidenceRef, Glyph, GlyphStatus, NodeAttrs,
    OriginSample, Proposal, Sample, SampleInterpolation, Segment, SmoothKind,
    StrokeCap as LilufoStrokeCap, StrokeJoin as LilufoStrokeJoin, StrokeSpec as LilufoStrokeSpec,
    TangentAxis, TangentConstraint, VarcComponent, Winding,
};
use lilufo::model::hoi::{
    HandlePolicy, Trajectory, TrajectoryCurve, TrajectoryFrame, TrajectoryTiming,
    catmull_rom_hermite_controls, chord_to_world, circular_arc_sweep, circular_arc_to_cubic,
    nonlinear_deviations, quad_to_cubic_controls,
};
use lilufo::model::kerning::{KerningDirection, KerningPair, KerningTable};
use lilufo::model::ops::{EditOp, HandleSide as LilufoHandleSide};
use lilufo::model::specimen::{SpecimenLine, SpecimenProvenance, SpecimenSheet, SpecimensDocument};
use lilufo::model::style::{StyleDocument, StyleInfo, VerticalMetrics};
use lilufo::model::{ColorDocument, DesignSystem, ProofsDocument};
use sha2::{Digest as _, Sha256};

use super::lilufo_codec::{BridgedOpenMetadata, build_project_in_memory};
use crate::font::canonical_metadata::{FIRST_KERN_GROUP_PREFIX, SECOND_KERN_GROUP_PREFIX};
use crate::font::hoi::HoiInterval;
use crate::font::model::contour_strokes::{ContourStroke, DefaultStrokeSpec};
use crate::font::model::designspace::{AxisId, CanonicalDesignspace, CanonicalLocation};
use crate::font::model::font_info::{CanonicalFontInfo, CanonicalFontMetrics};
use crate::font::model::hoi_trajectories::{HoiEasing, HoiTrajectory};
use crate::font::persistence::{fresh_sibling, move_to_vacant_path};
use crate::font::project::Project;
use crate::font::var_model::normalize_value;
use crate::font::variable::{LayerId, SourceId};
use crate::font::{ContourView, LayerPointType, LayerView, PointId, PointView};
use crate::outline::effects::{StrokeCap, StrokeJoin};

/// Lib key storing named `lilufo` designspace bookmarks as an array of dictionaries.
pub const BOOKMARKS_LIB_KEY: &str = "com.runebender.bookmarks";
/// Lib key storing per-glyph workflow statuses as a glyph-name-to-status dictionary.
pub const GLYPH_STATUS_LIB_KEY: &str = "com.runebender.glyphStatus";
/// Lib key storing calibrated `lilufo` proof specimens as an array of dictionaries.
pub const SPECIMENS_LIB_KEY: &str = "com.runebender.specimens";

/// One named designspace bookmark bridged through `com.runebender.bookmarks`.
#[derive(Clone, Debug, PartialEq)]
pub struct BridgedBookmark {
    /// Bookmark name without the leading `@` prefix.
    pub name: String,
    /// User-space axis coordinates keyed by 4-character axis tag.
    pub location: BTreeMap<String, f64>,
    /// Bookmark coverage kind (`"full"` or `"sparse"`).
    pub coverage: String,
}

/// One calibrated proof specimen entry bridged through `com.runebender.specimens`.
#[derive(Clone, Debug, PartialEq)]
pub struct BridgedSpecimen {
    /// Display name identifying the specimen sheet and line.
    pub name: String,
    /// Text string to proof.
    pub text: String,
    /// Suggested proof size in pixels.
    pub size: f64,
}

fn plist_f64(value: &plist::Value) -> Option<f64> {
    value
        .as_real()
        .or_else(|| value.as_signed_integer().map(|v| v as f64))
        .or_else(|| value.as_unsigned_integer().map(|v| v as f64))
        .filter(|v| v.is_finite())
}

/// Read named designspace bookmarks from a `DesignSpace` or UFO `lib` dictionary.
pub fn read_bookmarks_from_lib(lib: &plist::Dictionary) -> Vec<BridgedBookmark> {
    let Some(entries) = lib.get(BOOKMARKS_LIB_KEY).and_then(plist::Value::as_array) else {
        return Vec::new();
    };
    let mut bookmarks = Vec::new();
    for entry in entries {
        let Some(dict) = entry.as_dictionary() else {
            continue;
        };
        let Some(name) = dict
            .get("name")
            .and_then(plist::Value::as_string)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let mut location = BTreeMap::new();
        if let Some(loc_dict) = dict.get("location").and_then(plist::Value::as_dictionary) {
            for (tag, val) in loc_dict {
                if let Some(coord) = plist_f64(val) {
                    location.insert(tag.clone(), coord);
                }
            }
        }
        let coverage = dict
            .get("coverage")
            .and_then(plist::Value::as_string)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("full")
            .to_owned();
        bookmarks.push(BridgedBookmark {
            name: name.to_owned(),
            location,
            coverage,
        });
    }
    bookmarks
}

/// Write named designspace bookmarks to a `DesignSpace` or UFO `lib` dictionary.
pub fn write_bookmarks_to_lib(lib: &mut plist::Dictionary, bookmarks: &[BridgedBookmark]) {
    if bookmarks.is_empty() {
        lib.remove(BOOKMARKS_LIB_KEY);
        return;
    }
    let array = bookmarks
        .iter()
        .map(|bookmark| {
            let mut loc_dict = plist::Dictionary::new();
            for (tag, &val) in &bookmark.location {
                if val.is_finite() {
                    loc_dict.insert(tag.clone(), plist::Value::Real(clean_f64(val)));
                }
            }
            let mut dict = plist::Dictionary::new();
            dict.insert("name".into(), plist::Value::String(bookmark.name.clone()));
            dict.insert("location".into(), plist::Value::Dictionary(loc_dict));
            dict.insert(
                "coverage".into(),
                plist::Value::String(bookmark.coverage.clone()),
            );
            plist::Value::Dictionary(dict)
        })
        .collect();
    lib.insert(BOOKMARKS_LIB_KEY.into(), plist::Value::Array(array));
}

/// Read per-glyph workflow statuses from a UFO or `DesignSpace` `lib` dictionary.
pub fn read_glyph_statuses_from_lib(lib: &plist::Dictionary) -> BTreeMap<String, String> {
    let Some(dict) = lib
        .get(GLYPH_STATUS_LIB_KEY)
        .and_then(plist::Value::as_dictionary)
    else {
        return BTreeMap::new();
    };
    let mut statuses = BTreeMap::new();
    for (glyph_name, value) in dict {
        if let Some(status) = value
            .as_string()
            .map(str::trim)
            .filter(|status| !status.is_empty())
        {
            statuses.insert(glyph_name.clone(), status.to_owned());
        }
    }
    statuses
}

/// Write per-glyph workflow statuses to a UFO or `DesignSpace` `lib` dictionary.
pub fn write_glyph_statuses_to_lib(
    lib: &mut plist::Dictionary,
    statuses: &BTreeMap<String, String>,
) {
    if statuses.is_empty() {
        lib.remove(GLYPH_STATUS_LIB_KEY);
        return;
    }
    let mut dict = plist::Dictionary::new();
    for (glyph_name, status) in statuses {
        dict.insert(glyph_name.clone(), plist::Value::String(status.clone()));
    }
    lib.insert(GLYPH_STATUS_LIB_KEY.into(), plist::Value::Dictionary(dict));
}

/// Read calibrated proof specimens from a `DesignSpace` or UFO `lib` dictionary.
pub fn read_specimens_from_lib(lib: &plist::Dictionary) -> Vec<BridgedSpecimen> {
    let Some(entries) = lib.get(SPECIMENS_LIB_KEY).and_then(plist::Value::as_array) else {
        return Vec::new();
    };
    let mut specimens = Vec::new();
    for entry in entries {
        let Some(dict) = entry.as_dictionary() else {
            continue;
        };
        let Some(name) = dict
            .get("name")
            .and_then(plist::Value::as_string)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let Some(text) = dict
            .get("text")
            .and_then(plist::Value::as_string)
            .filter(|text| !text.trim().is_empty())
        else {
            continue;
        };
        let size = dict
            .get("size")
            .and_then(plist_f64)
            .filter(|size| *size > 0.0)
            .unwrap_or(32.0);
        specimens.push(BridgedSpecimen {
            name: name.to_owned(),
            text: text.to_owned(),
            size,
        });
    }
    specimens
}

/// Write calibrated proof specimens to a `DesignSpace` or UFO `lib` dictionary.
pub fn write_specimens_to_lib(lib: &mut plist::Dictionary, specimens: &[BridgedSpecimen]) {
    if specimens.is_empty() {
        lib.remove(SPECIMENS_LIB_KEY);
        return;
    }
    let array = specimens
        .iter()
        .map(|specimen| {
            let mut dict = plist::Dictionary::new();
            dict.insert("name".into(), plist::Value::String(specimen.name.clone()));
            dict.insert("text".into(), plist::Value::String(specimen.text.clone()));
            dict.insert("size".into(), plist::Value::Real(clean_f64(specimen.size)));
            plist::Value::Dictionary(dict)
        })
        .collect();
    lib.insert(SPECIMENS_LIB_KEY.into(), plist::Value::Array(array));
}

fn bookmark_coverage_str(coverage: BookmarkCoverage) -> &'static str {
    match coverage {
        BookmarkCoverage::Full => "full",
        BookmarkCoverage::Sparse => "sparse",
    }
}

fn parse_bookmark_coverage(raw: &str) -> BookmarkCoverage {
    if raw.trim().eq_ignore_ascii_case("sparse") {
        BookmarkCoverage::Sparse
    } else {
        BookmarkCoverage::Full
    }
}

fn glyph_status_str(status: GlyphStatus) -> &'static str {
    match status {
        GlyphStatus::Draft => "draft",
        GlyphStatus::NeedsReview => "needs_review",
        GlyphStatus::NeedsRevision => "needs_revision",
        GlyphStatus::Approved => "approved",
        GlyphStatus::Locked => "locked",
    }
}

fn parse_glyph_status(raw: &str) -> Option<GlyphStatus> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "draft" => Some(GlyphStatus::Draft),
        "needs_review" | "review" => Some(GlyphStatus::NeedsReview),
        "needs_revision" | "revision" => Some(GlyphStatus::NeedsRevision),
        "approved" | "final" => Some(GlyphStatus::Approved),
        "locked" => Some(GlyphStatus::Locked),
        _ => None,
    }
}

/// Resolve a user-selected `lilufo` path into its `(package_root, explicit_style_key)`.
///
/// Recognizes `<root>.lilufo`, `<file>.lilufo.json`, `<file>.lilufo.jsonl`,
/// `<root>.lilufo/styles/<style_key>`, and `<root>.lilufo/styles/<style_key>/style.json`.
pub(crate) fn resolve_lilufo_target(path: &Path) -> Option<(PathBuf, Option<String>)> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase);
    if let Some(name) = file_name.as_deref()
        && (name.ends_with(".lilufo.json") || name.ends_with(".lilufo.jsonl"))
    {
        return Some((path.to_path_buf(), None));
    }
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lilufo"))
    {
        return Some((path.to_path_buf(), None));
    }
    let style_dir = if file_name.as_deref() == Some("style.json") {
        path.parent()?
    } else {
        path
    };
    let style_key = style_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))?;
    let styles_parent = style_dir.parent()?;
    if !styles_parent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("styles"))
    {
        return None;
    }
    let package_root = styles_parent.parent()?;
    if package_root
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lilufo"))
    {
        return Some((package_root.to_path_buf(), Some(style_key.to_owned())));
    }
    None
}

/// Pick the primary style key for a multi-style `lilufo` document.
///
/// Prefers `"upright"`, `"default"`, or `"roman"` (case-insensitive) when present before
/// falling back to the first alphabetical style key; returns `None` for single-style root
/// shorthand documents.
fn preferred_style_key(doc: &lilufo::Document) -> Option<&str> {
    if doc.styles.is_empty() {
        return None;
    }
    for preferred in ["upright", "default", "roman"] {
        if let Some(key) = doc
            .styles
            .keys()
            .find(|key| key.eq_ignore_ascii_case(preferred))
        {
            return Some(key.as_str());
        }
    }
    doc.styles.keys().next().map(String::as_str)
}

fn preferred_style_entry(doc: &lilufo::Document) -> Option<lilufo::model::StyleEntry<'_>> {
    let entries = doc.style_entries();
    match preferred_style_key(doc) {
        Some(want) => entries.into_iter().find(|(key, _, _, _)| *key == want),
        None => entries.into_iter().next(),
    }
}

pub(super) fn style_entry_for<'a>(
    doc: &'a lilufo::Document,
    style_key: Option<&str>,
) -> Option<lilufo::model::StyleEntry<'a>> {
    let entries = doc.style_entries();
    match style_key {
        Some(want) => entries.into_iter().find(|(key, _, _, _)| *key == want),
        None => preferred_style_entry(doc),
    }
}

fn active_axes_for_style<'a>(
    doc: &'a lilufo::Document,
    style_key: Option<&str>,
) -> Option<&'a AxesDocument> {
    let style_axes = match style_key {
        Some(key) => doc
            .styles
            .get(key)
            .and_then(|style_doc| style_doc.style.axes.as_ref()),
        None => doc.style.as_ref().and_then(|style| style.axes.as_ref()),
    };
    style_axes.or(doc.axes.as_ref())
}

fn collect_doc_bookmarks(axes: Option<&AxesDocument>) -> Vec<BridgedBookmark> {
    let Some(axes) = axes else {
        return Vec::new();
    };
    axes.bookmarks
        .iter()
        .map(|(name, bookmark)| BridgedBookmark {
            name: name.clone(),
            location: bookmark.at.clone(),
            coverage: bookmark_coverage_str(bookmark.coverage).to_owned(),
        })
        .collect()
}

fn collect_doc_glyph_statuses(
    doc: &lilufo::Document,
    style_key: Option<&str>,
) -> BTreeMap<String, String> {
    let Some((_, _, _, glyphs)) = style_entry_for(doc, style_key) else {
        return BTreeMap::new();
    };
    glyphs
        .iter()
        .map(|(glyph_name, glyph)| {
            (
                glyph_name.clone(),
                glyph_status_str(glyph.status).to_owned(),
            )
        })
        .collect()
}

fn collect_doc_specimens(doc: &lilufo::Document) -> Vec<BridgedSpecimen> {
    let mut out = Vec::new();
    let mut seen_names = BTreeSet::new();
    let upm = f64::from(doc.font.upm);
    if let Some(specimens) = &doc.specimens {
        for (sheet_name, sheet) in &specimens.sheets {
            for line in &sheet.lines {
                if line.text.trim().is_empty() {
                    continue;
                }
                let base_name = if line.id.trim().is_empty() || line.id == *sheet_name {
                    sheet_name.clone()
                } else {
                    format!("{sheet_name} · {}", line.id)
                };
                let mut name = base_name.clone();
                let mut suffix = 1_usize;
                while !seen_names.insert(name.clone()) {
                    name = format!("{base_name} ({suffix})");
                    suffix += 1;
                }
                let size = line
                    .at
                    .get("opsz")
                    .copied()
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .or_else(|| {
                        (line.px_per_upm.is_finite() && line.px_per_upm > 0.0)
                            .then(|| (line.px_per_upm * upm).clamp(8.0, 160.0))
                    })
                    .unwrap_or(32.0);
                out.push(BridgedSpecimen {
                    name,
                    text: line.text.clone(),
                    size: clean_f64(size),
                });
            }
        }
    }
    if let Some(proofs) = &doc.proofs {
        for specimen in &proofs.specimens {
            if specimen.text.trim().is_empty() {
                continue;
            }
            let base_name = if specimen.id.trim().is_empty() {
                "Specimen".to_owned()
            } else {
                specimen.id.clone()
            };
            let mut name = base_name.clone();
            let mut suffix = 1_usize;
            while !seen_names.insert(name.clone()) {
                name = format!("{base_name} ({suffix})");
                suffix += 1;
            }
            let size = specimen
                .at
                .get("opsz")
                .copied()
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(32.0);
            out.push(BridgedSpecimen {
                name,
                text: specimen.text.clone(),
                size: clean_f64(size),
            });
        }
    }
    out
}

fn read_project_bookmarks(project: &Project) -> Vec<BridgedBookmark> {
    if let Some(lib) = project.document_designspace_lib() {
        let bookmarks = read_bookmarks_from_lib(&lib);
        if !bookmarks.is_empty() {
            return bookmarks;
        }
    }
    project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        .and_then(|source| project.document_source_lib(source))
        .map(|lib| read_bookmarks_from_lib(&lib))
        .unwrap_or_default()
}

fn read_project_glyph_statuses(project: &Project) -> BTreeMap<String, String> {
    if let Some(source) = project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        && let Some(lib) = project.document_source_lib(source)
    {
        let statuses = read_glyph_statuses_from_lib(&lib);
        if !statuses.is_empty() {
            return statuses;
        }
    }
    project
        .document_designspace_lib()
        .map(|lib| read_glyph_statuses_from_lib(&lib))
        .unwrap_or_default()
}

/// Lower a parsed [`lilufo::Document`] directly into an in-memory [`Project`] with zero disk I/O.
///
/// When `source_path` is provided, calibrated specimen evidence images referenced by local asset
/// URIs are also cropped and bridged into matching glyph layers.
pub fn open_document_in_memory(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    source_path: Option<&Path>,
) -> Result<(Project, Vec<String>), String> {
    let resolved_style_key = match style_key {
        Some(want) => {
            if style_entry_for(doc, Some(want)).is_none() {
                return Err(format!("lilufo style {want:?} not found"));
            }
            Some(want)
        }
        None => preferred_style_key(doc),
    };
    let active_axes = active_axes_for_style(doc, resolved_style_key);
    let has_axes = active_axes.is_some_and(|axes| !axes.axes.is_empty());

    let bridged = BridgedOpenMetadata {
        bookmarks: collect_doc_bookmarks(active_axes),
        glyph_statuses: collect_doc_glyph_statuses(doc, resolved_style_key),
        specimens: collect_doc_specimens(doc),
        default_stroke: style_entry_for(doc, resolved_style_key)
            .and_then(|(_, style_info, _, _)| style_info.default_stroke.as_ref())
            .and_then(lilufo_default_stroke_to_model),
    };

    let (mut project, mut warnings) = build_project_in_memory(doc, resolved_style_key, &bridged)?;
    project.set_bundled_feature_includes(collect_bundled_features(doc));
    bridge_lilufo_strokes_into_project(doc, resolved_style_key, &mut project)?;

    if has_axes || project.document_sources().count() > 1 {
        let bridged_hoi = bridge_lilufo_trajectories_into_project(
            doc,
            resolved_style_key,
            &mut project,
            &mut warnings,
        )?;
        if bridged_hoi > 0 {
            warnings.push(format!(
                "Loaded {bridged_hoi} native Higher-Order Interpolation (HOI) node trajectories (press I in the glyph editor to inspect and edit)."
            ));
        }
    }

    if let Some(specimens) = &doc.specimens
        && !specimens.sheets.is_empty()
    {
        warnings.push(format!(
            "Source includes {} calibrated specimen sheet(s) in specimens.json.",
            specimens.sheets.len()
        ));
    }

    if let Some(root) = source_path {
        bridge_lilufo_evidence_images_into_project(root, doc, resolved_style_key, &mut project);
    }
    let bridged_proposals =
        bridge_lilufo_proposals_into_project(doc, resolved_style_key, &mut project, &mut warnings)?;
    if bridged_proposals > 0 {
        warnings.push(format!(
            "Loaded {bridged_proposals} staged lilufo proposal glyph(s) into Runebender proposal layers."
        ));
    }

    project.compute_compat();
    project.mark_saved();
    Ok((project, warnings))
}

/// Parse a `.lilufo.json` string and open it directly into an in-memory [`Project`].
pub fn open_lilufo_json_str(json: &str) -> Result<(Project, Vec<String>), String> {
    let doc: lilufo::Document =
        serde_json::from_str(json).map_err(|error| format!("invalid lilufo JSON: {error}"))?;
    open_document_in_memory(&doc, None, None)
}

/// Parse a `.lilufo.jsonl` stream string and open it directly into an in-memory [`Project`].
pub fn open_lilufo_jsonl_str(jsonl: &str) -> Result<(Project, Vec<String>), String> {
    #[derive(serde::Deserialize)]
    struct StreamRecord {
        path: String,
        data: serde_json::Value,
    }
    let mut entries = BTreeMap::new();
    for (idx, line) in jsonl.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let rec: StreamRecord = serde_json::from_str(line)
            .map_err(|error| format!("invalid lilufo JSONL line {}: {error}", idx + 1))?;
        entries.insert(rec.path, rec.data);
    }
    let doc = document_from_lilufo_entries(&entries)?;
    open_document_in_memory(&doc, None, None)
}

/// Parse an in-memory `.lilufo/` directory bundle (paths relative to the `.lilufo/` root)
/// and open it directly into an in-memory [`Project`] with zero filesystem access.
pub fn open_lilufo_dir_in_memory(
    files: &[(&str, &[u8])],
) -> Result<(Project, Vec<String>), String> {
    let mut entries = BTreeMap::new();
    let mut memory_assets: std::collections::HashMap<String, Vec<u8>> =
        std::collections::HashMap::new();

    for &(raw_path, bytes) in files {
        let path = raw_path.trim_start_matches("./");
        if path.ends_with(".json") {
            let value: serde_json::Value = serde_json::from_slice(bytes)
                .map_err(|error| format!("{path}: invalid lilufo JSON: {error}"))?;
            entries.insert(path.to_owned(), value);
        } else if path == "DESIGN.md"
            || path == "features/main.fea"
            || path.starts_with("features/generated/")
            || path.starts_with("features/includes/")
        {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| format!("{path}: invalid UTF-8: {error}"))?;
            entries.insert(path.to_owned(), serde_json::Value::String(text.to_owned()));
        } else {
            memory_assets.insert(path.to_owned(), bytes.to_vec());
        }
    }

    let doc = document_from_lilufo_entries(&entries)?;
    let style_key = preferred_style_key(&doc);
    let (mut project, warnings) = open_document_in_memory(&doc, style_key, None)?;
    if !memory_assets.is_empty() {
        bridge_lilufo_evidence_images_with_loader(&doc, style_key, &mut project, |uri| {
            let rel = uri
                .trim()
                .strip_prefix("local://")
                .unwrap_or(uri.trim())
                .trim_start_matches('/');
            memory_assets.get(rel).cloned()
        });
        project.mark_saved();
    }
    Ok((project, warnings))
}

/// Detect and open an in-memory `.lilufo/`, `.lilufo.json`, or `.lilufo.jsonl` bundle, returning
/// `Ok(None)` when the bundle does not name a `lilufo` source.
pub(crate) fn try_open_memory_bundle(
    root_name: Option<&str>,
    files: &[(String, Vec<u8>)],
) -> Result<Option<(Project, PathBuf)>, String> {
    if let Some(name) = root_name {
        if !name.to_ascii_lowercase().ends_with(".lilufo") {
            return Ok(None);
        }
        let entries: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect();
        let (project, _warnings) = open_lilufo_dir_in_memory(&entries)?;
        return Ok(Some((project, PathBuf::from(name))));
    }

    let mut lilufo_files: Vec<&str> = files
        .iter()
        .map(|(path, _)| path.as_str())
        .filter(|path| {
            let lower = path.to_ascii_lowercase();
            !path.contains('/')
                && (lower.ends_with(".lilufo.json") || lower.ends_with(".lilufo.jsonl"))
        })
        .collect();
    lilufo_files.sort_unstable();
    if let [lilufo_file] = lilufo_files.as_slice() {
        let bytes = files
            .iter()
            .find(|(path, _)| path == lilufo_file)
            .map(|(_, bytes)| bytes)
            .ok_or("lilufo file vanished")?;
        let text = std::str::from_utf8(bytes)
            .map_err(|error| format!("{lilufo_file}: invalid UTF-8: {error}"))?;
        let (project, _warnings) = if lilufo_file.to_ascii_lowercase().ends_with(".lilufo.jsonl") {
            open_lilufo_jsonl_str(text)?
        } else {
            open_lilufo_json_str(text)?
        };
        return Ok(Some((project, PathBuf::from(*lilufo_file))));
    }

    let mut lilufo_dirs: Vec<&str> = files
        .iter()
        .map(|(path, _)| path.split('/').next().unwrap_or(path.as_str()))
        .filter(|name| name.to_ascii_lowercase().ends_with(".lilufo"))
        .collect();
    lilufo_dirs.sort_unstable();
    lilufo_dirs.dedup();
    if let [dir_name] = lilufo_dirs.as_slice() {
        let prefix = format!("{dir_name}/");
        let entries: Vec<(&str, &[u8])> = files
            .iter()
            .filter_map(|(path, bytes)| {
                path.strip_prefix(&prefix)
                    .map(|rest| (rest, bytes.as_slice()))
            })
            .collect();
        let (project, _warnings) = open_lilufo_dir_in_memory(&entries)?;
        return Ok(Some((project, PathBuf::from(*dir_name))));
    }

    Ok(None)
}

fn document_from_lilufo_entries(
    entries: &BTreeMap<String, serde_json::Value>,
) -> Result<lilufo::Document, String> {
    #[derive(serde::Deserialize)]
    struct GlyphShardFile {
        glyphs: BTreeMap<String, Glyph>,
    }
    #[derive(serde::Deserialize)]
    struct ProposalFile {
        glyph: String,
        id: String,
        proposal: Proposal,
    }

    let style_from_entries = |prefix: &str| -> Result<StyleDocument, String> {
        let style_key = format!("{prefix}style.json");
        let style: StyleInfo = serde_json::from_value(
            entries
                .get(&style_key)
                .ok_or_else(|| format!("lilufo bundle missing {style_key}"))?
                .clone(),
        )
        .map_err(|error| format!("{style_key}: {error}"))?;
        let mut kerning = BTreeMap::new();
        let mut glyphs = BTreeMap::new();
        let mut staged_proposals = Vec::new();
        let kern_prefix = format!("{prefix}kerning/");
        let glyph_prefix = format!("{prefix}glyphs/");
        let proposal_prefix = format!("{prefix}proposals/");
        for (path, value) in entries {
            if let Some(rest) = path.strip_prefix(&kern_prefix)
                && let Some(stem) = rest.strip_suffix(".json")
            {
                let table: KerningTable = serde_json::from_value(value.clone())
                    .map_err(|error| format!("{path}: {error}"))?;
                kerning.insert(stem.to_owned(), table);
            } else if path.starts_with(&glyph_prefix) && path.ends_with(".json") {
                let shard: GlyphShardFile = serde_json::from_value(value.clone())
                    .map_err(|error| format!("{path}: {error}"))?;
                for (glyph_name, glyph) in shard.glyphs {
                    if glyphs.insert(glyph_name.clone(), glyph).is_some() {
                        return Err(format!(
                            "duplicate glyph {glyph_name:?} across lilufo shards"
                        ));
                    }
                }
            } else if path.starts_with(&proposal_prefix) && path.ends_with(".json") {
                let pf: ProposalFile = serde_json::from_value(value.clone())
                    .map_err(|error| format!("{path}: {error}"))?;
                staged_proposals.push(pf);
            }
        }
        for pf in staged_proposals {
            if let Some(glyph) = glyphs.get_mut(&pf.glyph) {
                glyph.proposals.insert(pf.id, pf.proposal);
            }
        }
        Ok(StyleDocument {
            style,
            kerning,
            glyphs,
        })
    };

    let font: FontInfo = serde_json::from_value(
        entries
            .get("font.json")
            .ok_or("lilufo bundle missing font.json")?
            .clone(),
    )
    .map_err(|error| format!("font.json: {error}"))?;
    let axes: Option<AxesDocument> = entries
        .get("axes.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|error| format!("axes.json: {error}"))?;
    let design: Option<DesignSystem> = entries
        .get("design.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|error| format!("design.json: {error}"))?;
    let design_md = entries
        .get("DESIGN.md")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let specimens: Option<SpecimensDocument> = entries
        .get("specimens.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|error| format!("specimens.json: {error}"))?;
    let color: Option<ColorDocument> = entries
        .get("color.json")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|error| format!("color.json: {error}"))?;

    let mut features = FeaturesDocument::default();
    if let Some(text) = entries
        .get("features/main.fea")
        .and_then(serde_json::Value::as_str)
    {
        features.main_fea = Some(text.to_owned());
    }
    if let Some(val) = entries.get("features/recipes.json") {
        features.recipes = serde_json::from_value(val.clone())
            .map_err(|error| format!("features/recipes.json: {error}"))?;
    }
    for (path, val) in entries {
        if let Some(name) = path.strip_prefix("features/generated/")
            && let Some(text) = val.as_str()
        {
            features.generated.insert(name.to_owned(), text.to_owned());
        } else if let Some(name) = path.strip_prefix("features/includes/")
            && let Some(text) = val.as_str()
        {
            features.includes.insert(name.to_owned(), text.to_owned());
        }
    }
    let features = (!features.recipes.is_empty()
        || features.main_fea.is_some()
        || !features.generated.is_empty()
        || !features.includes.is_empty())
    .then_some(features);

    let mut proofs = ProofsDocument::default();
    if let Some(val) = entries.get("proofs/production-baseline.json") {
        proofs.production_baseline = Some(
            serde_json::from_value(val.clone())
                .map_err(|error| format!("proofs/production-baseline.json: {error}"))?,
        );
    }
    if let Some(val) = entries.get("proofs/shaping.json") {
        proofs.shaping = serde_json::from_value(val.clone())
            .map_err(|error| format!("proofs/shaping.json: {error}"))?;
    }
    if let Some(val) = entries.get("proofs/specimens.json") {
        proofs.specimens = serde_json::from_value(val.clone())
            .map_err(|error| format!("proofs/specimens.json: {error}"))?;
    }
    let proofs = (proofs.production_baseline.is_some()
        || !proofs.shaping.is_empty()
        || !proofs.specimens.is_empty())
    .then_some(proofs);

    let has_styles = entries.keys().any(|path| path.starts_with("styles/"));
    let mut styles = BTreeMap::new();
    let mut root_style = None;
    let mut root_kerning = BTreeMap::new();
    let mut root_glyphs = BTreeMap::new();
    if has_styles {
        let mut style_names = BTreeSet::new();
        for path in entries.keys() {
            if let Some(rest) = path.strip_prefix("styles/")
                && let Some((name, _)) = rest.split_once('/')
            {
                style_names.insert(name.to_owned());
            }
        }
        for name in style_names {
            let style_doc = style_from_entries(&format!("styles/{name}/"))?;
            styles.insert(name, style_doc);
        }
    } else {
        let style_doc = style_from_entries("")?;
        root_style = Some(style_doc.style);
        root_kerning = style_doc.kerning;
        root_glyphs = style_doc.glyphs;
    }

    Ok(lilufo::Document {
        font,
        axes,
        design,
        design_md,
        specimens,
        color,
        features,
        proofs,
        styles,
        style: root_style,
        kerning: root_kerning,
        glyphs: root_glyphs,
    })
}

/// Open a `.lilufo/` directory, `.lilufo/styles/<style>`, `.lilufo.json`, or `.lilufo.jsonl`
/// source directly into an in-memory [`Project`] without creating temporary UFO files on disk.
pub(crate) fn open_project(path: &Path) -> Result<(Project, Vec<String>), String> {
    let (package_root, explicit_style) =
        resolve_lilufo_target(path).unwrap_or_else(|| (path.to_path_buf(), None));
    let doc = lilufo::load_path(&package_root)?;
    if let Some(want) = explicit_style.as_deref()
        && !doc.styles.contains_key(want)
    {
        return Err(format!(
            "lilufo style {want:?} not found in {}",
            package_root.display()
        ));
    }
    let style_key = explicit_style
        .as_deref()
        .or_else(|| preferred_style_key(&doc));
    let (project, mut warnings) = open_document_in_memory(&doc, style_key, Some(&package_root))?;

    if explicit_style.is_none() && doc.styles.len() > 1 {
        let other_styles: Vec<String> = doc
            .styles
            .keys()
            .filter(|key| Some(key.as_str()) != style_key)
            .map(|key| format!("styles/{key}"))
            .collect();
        if !other_styles.is_empty() {
            warnings.push(format!(
                "Opened style {:?}; this .lilufo package also contains {} (open a styles/<name> path directly to edit another style).",
                style_key.unwrap_or("default"),
                other_styles.join(", ")
            ));
        }
    }

    Ok((project, warnings))
}

fn resolve_lilufo_asset_path(source_path: &Path, uri: &str) -> Option<PathBuf> {
    let uri = uri.trim();
    if uri.is_empty() {
        return None;
    }
    if let Some(rest) = uri.strip_prefix("file://") {
        let stripped = rest.strip_prefix("localhost").unwrap_or(rest);
        let candidate = PathBuf::from(stripped);
        return candidate.is_file().then_some(candidate);
    }
    let rel_str = if let Some(rest) = uri.strip_prefix("local://") {
        let direct = Path::new(rest);
        if direct.is_absolute() && direct.is_file() {
            return Some(direct.to_path_buf());
        }
        rest.trim_start_matches('/')
    } else if uri.contains("://") {
        return None;
    } else {
        let direct = Path::new(uri);
        if direct.is_absolute() {
            return direct.is_file().then(|| direct.to_path_buf());
        }
        uri
    };
    let rel = Path::new(rel_str);
    let abs = std::path::absolute(source_path).unwrap_or_else(|_| source_path.to_path_buf());
    let mut roots: Vec<&Path> = Vec::with_capacity(3);
    if abs.is_dir() {
        roots.push(abs.as_path());
    }
    if let Some(parent) = abs.parent() {
        roots.push(parent);
        if let Some(grandparent) = parent.parent() {
            roots.push(grandparent);
        }
    }
    for root in roots {
        let candidate = root.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn evidence_image_filename(glyph_name: &str, index: usize) -> PathBuf {
    let sanitized: String = glyph_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    PathBuf::from(format!("lilufo-evidence-{index}-{sanitized}.png"))
}

fn bridge_lilufo_evidence_images_into_project(
    source_path: &Path,
    doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &mut Project,
) -> usize {
    bridge_lilufo_evidence_images_with_loader(doc, style_key, project, |uri| {
        let resolved = resolve_lilufo_asset_path(source_path, uri)?;
        std::fs::read(resolved).ok()
    })
}

fn bridge_lilufo_evidence_images_with_loader(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &mut Project,
    mut load_asset_bytes: impl FnMut(&str) -> Option<Vec<u8>>,
) -> usize {
    let Some(specimens) = doc.specimens.as_ref() else {
        return 0;
    };
    if specimens.sheets.is_empty() {
        return 0;
    }
    let Some((_, _, _, glyphs)) = style_entry_for(doc, style_key) else {
        return 0;
    };
    let axes_doc = active_axes_for_style(doc, style_key);
    let Ok(working_masters) = collect_working_masters(project, axes_doc) else {
        return 0;
    };
    if working_masters.is_empty() {
        return 0;
    }

    struct LoadedSheet {
        raw_bytes: Vec<u8>,
        width: u32,
        height: u32,
        decoded: Option<image::DynamicImage>,
    }

    let mut loaded_sheets: std::collections::HashMap<String, Option<LoadedSheet>> =
        std::collections::HashMap::new();
    let mut bridged = 0_usize;

    for (glyph_index, (glyph_name, glyph)) in glyphs.iter().enumerate() {
        let Some(evidence) = glyph.evidence.first() else {
            continue;
        };
        let Some(sheet) = specimens.sheets.get(&evidence.sheet) else {
            continue;
        };
        let Some(line) = sheet.lines.iter().find(|line| line.id == evidence.line) else {
            continue;
        };
        if !line.px_per_upm.is_finite() || line.px_per_upm <= 0.0 {
            continue;
        }
        let [cx, cy, cw, ch] = evidence.crop_px;
        let [ox, oy] = evidence.origin_px;
        if ![cx, cy, cw, ch, ox, oy]
            .iter()
            .all(|value| value.is_finite())
            || cw <= 0.0
            || ch <= 0.0
        {
            continue;
        }

        let sheet_entry = loaded_sheets
            .entry(evidence.sheet.clone())
            .or_insert_with(|| {
                let asset = doc.font.assets.get(&sheet.asset)?;
                let raw_bytes = load_asset_bytes(&asset.uri)?;
                let (width, height) = image::ImageReader::new(std::io::Cursor::new(&raw_bytes))
                    .with_guessed_format()
                    .ok()?
                    .into_dimensions()
                    .ok()?;
                Some(LoadedSheet {
                    raw_bytes,
                    width,
                    height,
                    decoded: None,
                })
            });
        let Some(sheet_entry) = sheet_entry.as_mut() else {
            continue;
        };

        let img_w = sheet_entry.width;
        let img_h = sheet_entry.height;
        let x0 = (cx.floor().max(0.0) as u32).min(img_w);
        let y0 = (cy.floor().max(0.0) as u32).min(img_h);
        let x1 = ((cx + cw).ceil().max(0.0) as u32).min(img_w);
        let y1 = ((cy + ch).ceil().max(0.0) as u32).min(img_h);
        let crop_w = x1.saturating_sub(x0);
        let crop_h = y1.saturating_sub(y0);
        if crop_w == 0 || crop_h == 0 {
            continue;
        }

        let origin_master = glyph
            .origin
            .at
            .resolve(axes_doc)
            .ok()
            .and_then(|loc| {
                let origin_key = coord_key(&fill_defaults(axes_doc, &loc));
                working_masters
                    .iter()
                    .find(|master| coord_key(&master.user_loc) == origin_key)
            })
            .or_else(|| working_masters.first());
        let Some(origin_master) = origin_master else {
            continue;
        };
        if project
            .document_layer(glyph_name, &origin_master.layer_id)
            .is_none()
        {
            continue;
        }

        let is_full_png = x0 == 0
            && y0 == 0
            && crop_w == img_w
            && crop_h == img_h
            && sheet_entry.raw_bytes.starts_with(b"\x89PNG\r\n\x1a\n");
        let png_bytes = if is_full_png {
            sheet_entry.raw_bytes.clone()
        } else {
            if sheet_entry.decoded.is_none() {
                sheet_entry.decoded = image::load_from_memory(&sheet_entry.raw_bytes).ok();
            }
            let Some(sheet_img) = sheet_entry.decoded.as_ref() else {
                continue;
            };
            let cropped = sheet_img.crop_imm(x0, y0, crop_w, crop_h);
            let mut encoded = Vec::new();
            if cropped
                .write_to(
                    &mut std::io::Cursor::new(&mut encoded),
                    image::ImageFormat::Png,
                )
                .is_err()
            {
                continue;
            }
            encoded
        };

        let scale = 1.0 / line.px_per_upm;
        let tx = (f64::from(x0) - ox) * scale;
        let ty = -((f64::from(y0 + crop_h) - oy) * scale);
        let (affine, color) = glyph
            .extensions
            .get("runebender_layer_image")
            .and_then(|ext| {
                let matrix = ext
                    .get("transform")
                    .and_then(serde_json::Value::as_array)
                    .filter(|arr| arr.len() == 6)
                    .and_then(|arr| {
                        let mut m = [0.0_f64; 6];
                        for (slot, val) in m.iter_mut().zip(arr) {
                            *slot = val.as_f64().filter(|v| v.is_finite())?;
                        }
                        Some(kurbo::Affine::new(m))
                    });
                let color = ext
                    .get("color")
                    .and_then(serde_json::Value::as_array)
                    .filter(|arr| arr.len() == 4)
                    .and_then(|arr| {
                        let mut c = [0.0_f64; 4];
                        for (slot, val) in c.iter_mut().zip(arr) {
                            *slot = val.as_f64().filter(|v| v.is_finite())?;
                        }
                        Some(c)
                    });
                matrix.map(|m| (m, color))
            })
            .unwrap_or_else(|| (kurbo::Affine::new([scale, 0.0, 0.0, scale, tx, ty]), None));

        let file_name = evidence_image_filename(glyph_name, glyph_index);
        let Ok(layer_image) = crate::font::LayerImage::new(file_name.clone(), color, affine) else {
            continue;
        };

        if project
            .install_document_source_image(origin_master.source_id, file_name, png_bytes)
            .is_err()
        {
            continue;
        }
        if project
            .edit_document_layer(glyph_name, &origin_master.layer_id, |draft| {
                draft.set_image(Some(layer_image));
                Ok(())
            })
            .is_ok()
        {
            bridged += 1;
        }
    }

    bridged
}

fn sanitize_proposal_task(proposal_id: &str) -> String {
    if crate::font::proposal::is_task_name(proposal_id) {
        return proposal_id.to_owned();
    }
    let cleaned: String = proposal_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "proposal".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn drawing_contours_from_evaluated(
    origin_contours: &[Contour],
    eval: &lilufo::EvaluatedGlyph,
) -> Option<Vec<crate::outline::drawing::DrawingContour>> {
    use crate::outline::drawing::{DrawingContour, DrawingPoint, DrawingPointType};

    let mut contours = Vec::new();
    for contour in origin_contours {
        if is_open_helper_contour(contour) {
            continue;
        }
        let rows = eval.contour_rows.get(&contour.id)?;
        let (_, expected_points) = expected_ufo_points_for_contour(contour, rows)?;
        if expected_points.len() < 2 {
            continue;
        }
        let points = expected_points
            .into_iter()
            .map(|(xy, point_type, smooth)| DrawingPoint {
                x: clean_f64(xy[0]),
                y: clean_f64(xy[1]),
                kind: match point_type {
                    LayerPointType::Move => DrawingPointType::Move,
                    LayerPointType::Line => DrawingPointType::Line,
                    LayerPointType::Curve => DrawingPointType::Curve,
                    LayerPointType::QCurve => DrawingPointType::Qcurve,
                    LayerPointType::OffCurve => DrawingPointType::Offcurve,
                },
                smooth: point_type != LayerPointType::OffCurve && smooth,
            })
            .collect();
        contours.push(DrawingContour { points });
    }
    crate::outline::drawing::validate(&contours).ok()?;
    Some(contours)
}

fn apply_lilufo_proposal_to_clone(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    glyph_name: &str,
    proposal: &Proposal,
) -> Result<lilufo::Document, String> {
    let mut proposed_doc = doc.clone();
    let apply_opts = lilufo::ApplyOptions {
        as_proposal: None,
        author: proposal.author.clone(),
        rationale: proposal.rationale.clone(),
        user_approved: true,
    };

    if proposal.target == "origin"
        && let Some(proposed_origin) = &proposal.origin
    {
        let glyph = proposed_doc
            .glyph_mut(style_key, glyph_name)
            .ok_or_else(|| format!("glyph {glyph_name:?} not found"))?;
        glyph.origin = proposed_origin.clone();
        if !proposal.ops.is_empty() {
            let base_sha256 = lilufo::sha256_short(&glyph.origin)?;
            let batch = lilufo::EditBatch {
                style: style_key.map(str::to_owned),
                glyph: glyph_name.to_owned(),
                target: "origin".to_owned(),
                base_sha256,
                ops: proposal.ops.clone(),
            };
            lilufo::apply_ops(&mut proposed_doc, &batch, &apply_opts)?;
        }
        return Ok(proposed_doc);
    }

    if let Some(proposed_sample) = &proposal.sample {
        let glyph = proposed_doc
            .glyph_mut(style_key, glyph_name)
            .ok_or_else(|| format!("glyph {glyph_name:?} not found"))?;
        let target_id = if let Some(existing) = glyph
            .samples
            .iter_mut()
            .find(|sample| sample.id == proposal.target || sample.id == proposed_sample.id)
        {
            *existing = proposed_sample.clone();
            existing.id.clone()
        } else {
            glyph.samples.push(proposed_sample.clone());
            proposed_sample.id.clone()
        };
        if !proposal.ops.is_empty() {
            let sample_ref = glyph
                .samples
                .iter()
                .find(|sample| sample.id == target_id)
                .ok_or_else(|| format!("sample {target_id:?} not found"))?;
            let base_sha256 = lilufo::sha256_short(sample_ref)?;
            let batch = lilufo::EditBatch {
                style: style_key.map(str::to_owned),
                glyph: glyph_name.to_owned(),
                target: target_id,
                base_sha256,
                ops: proposal.ops.clone(),
            };
            lilufo::apply_ops(&mut proposed_doc, &batch, &apply_opts)?;
        }
        return Ok(proposed_doc);
    }

    if !proposal.ops.is_empty() {
        let batch = lilufo::EditBatch {
            style: style_key.map(str::to_owned),
            glyph: glyph_name.to_owned(),
            target: proposal.target.clone(),
            base_sha256: proposal.base_sha256.clone(),
            ops: proposal.ops.clone(),
        };
        lilufo::apply_ops(&mut proposed_doc, &batch, &apply_opts)?;
        return Ok(proposed_doc);
    }

    Err("proposal carries neither ops, origin, nor sample payload".to_owned())
}

fn resolve_named_on_curve(layer: LayerView<'_>, selector: &str) -> Option<(usize, usize)> {
    let ((ci, pi), _) = crate::font::edit_batch::resolve_named_point(layer, selector).ok()?;
    let point = layer.contours().nth(ci)?.points().nth(pi)?;
    (point.point_type() != LayerPointType::OffCurve).then_some((ci, pi))
}

fn layer_node_has_handles(layer: LayerView<'_>, ci: usize, pi: usize) -> (bool, bool) {
    let Some(contour) = layer.contours().nth(ci) else {
        return (false, false);
    };
    let points: Vec<_> = contour.points().collect();
    let len = points.len();
    if len < 2 {
        return (false, false);
    }
    let closed = contour.is_closed();
    let prev_idx = if pi > 0 {
        Some(pi - 1)
    } else if closed {
        Some(len - 1)
    } else {
        None
    };
    let next_idx = if pi + 1 < len {
        Some(pi + 1)
    } else if closed {
        Some(0)
    } else {
        None
    };
    let has_in = prev_idx.is_some_and(|idx| points[idx].point_type() == LayerPointType::OffCurve);
    let has_out = next_idx.is_some_and(|idx| {
        points[idx].point_type() == LayerPointType::OffCurve && Some(idx) != prev_idx
    });
    (has_in, has_out)
}

fn try_translate_lilufo_proposal_ops(
    glyph: &Glyph,
    proposal: &Proposal,
    fg_layer: LayerView<'_>,
) -> Result<Option<Vec<crate::font::edit_batch::Operation>>, String> {
    use crate::font::edit_batch::{HandleSide, Operation, TangentSpec};

    if proposal.origin.is_some() || proposal.sample.is_some() || proposal.ops.is_empty() {
        return Ok(None);
    }

    let target_sample = if proposal.target == "origin" {
        let current_hash = lilufo::sha256_short(&glyph.origin)?;
        if current_hash != proposal.base_sha256 {
            return Err(format!(
                "stale base_sha256 for origin: expected {}, current is {current_hash}",
                proposal.base_sha256
            ));
        }
        None
    } else {
        let sample = glyph
            .samples
            .iter()
            .find(|sample| sample.id == proposal.target)
            .ok_or_else(|| format!("sample {:?} not found", proposal.target))?;
        let current_hash = lilufo::sha256_short(sample)?;
        if current_hash != proposal.base_sha256 {
            return Err(format!(
                "stale base_sha256 for {}: expected {}, current is {current_hash}",
                proposal.target, proposal.base_sha256
            ));
        }
        Some(sample)
    };

    let mut operations = Vec::new();
    for op in &proposal.ops {
        match op {
            EditOp::MoveNode {
                contour,
                node,
                dx,
                dy,
                carry_handles,
            } => {
                if !dx.is_finite() || !dy.is_finite() {
                    return Ok(None);
                }
                let selector = format!("{contour}.{node}");
                if resolve_named_on_curve(fg_layer, &selector).is_none() {
                    return Ok(None);
                }
                operations.push(Operation::MoveNode {
                    node: selector,
                    dx: clean_f64(*dx),
                    dy: clean_f64(*dy),
                    carry_handles: *carry_handles,
                });
            }
            EditOp::ScaleHandle {
                contour,
                node,
                side,
                ratio,
            } => {
                if proposal.target != "origin" || !ratio.is_finite() || *ratio < 0.0 {
                    return Ok(None);
                }
                let selector = format!("{contour}.{node}");
                let Some((ci, pi)) = resolve_named_on_curve(fg_layer, &selector) else {
                    return Ok(None);
                };
                let (has_in, has_out) = layer_node_has_handles(fg_layer, ci, pi);
                let (mapped_side, has_target) = match side {
                    LilufoHandleSide::In => (HandleSide::In, has_in),
                    LilufoHandleSide::Out => (HandleSide::Out, has_out),
                    LilufoHandleSide::Both => (HandleSide::Both, has_in || has_out),
                };
                if has_target {
                    operations.push(Operation::ScaleHandle {
                        node: selector,
                        side: mapped_side,
                        ratio: clean_f64(*ratio),
                    });
                }
            }
            EditOp::SetMetrics {
                lsb_delta,
                rsb_delta,
                width,
            } => {
                if !lsb_delta.is_finite()
                    || !rsb_delta.is_finite()
                    || width.is_some_and(|w| !w.is_finite() || w < 0.0)
                {
                    return Ok(None);
                }
                if lsb_delta.abs() > 1e-9 && fg_layer.components().next().is_some() {
                    return Ok(None);
                }
                if let Some(sample) = target_sample
                    && sample.width.is_none()
                    && width.is_none()
                {
                    return Ok(None);
                }
                if lsb_delta.abs() > 1e-9 {
                    operations.push(Operation::Translate {
                        dx: clean_f64(*lsb_delta),
                        dy: 0.0,
                    });
                }
                if let Some(w) = width {
                    operations.push(Operation::SetWidth {
                        width: clean_f64(*w),
                    });
                } else {
                    let delta = lsb_delta + rsb_delta;
                    if delta.abs() > 1e-9 {
                        operations.push(Operation::AdjustWidth {
                            delta: clean_f64(delta),
                        });
                    }
                }
            }
            EditOp::SetAnchor { name, x, y } => {
                if name.is_empty() || !x.is_finite() || !y.is_finite() {
                    return Ok(None);
                }
                operations.push(Operation::SetAnchor {
                    name: name.clone(),
                    x: clean_f64(*x),
                    y: clean_f64(*y),
                });
            }
            EditOp::EnforceConstraints { contour } => {
                if proposal.target != "origin" {
                    return Ok(None);
                }
                let Some(origin_contour) = glyph.origin.contours.iter().find(|c| &c.id == contour)
                else {
                    return Ok(None);
                };
                for seg in &origin_contour.segments {
                    let Some((node_id, _)) = seg.on_curve() else {
                        continue;
                    };
                    let Some(tangent) = seg.attrs().and_then(|attrs| attrs.tangent) else {
                        continue;
                    };
                    let selector = format!("{contour}.{node_id}");
                    let Some((ci, pi)) = resolve_named_on_curve(fg_layer, &selector) else {
                        return Ok(None);
                    };
                    let (has_in, has_out) = layer_node_has_handles(fg_layer, ci, pi);
                    if !has_in && !has_out {
                        continue;
                    }
                    let mapped_tangent = match tangent {
                        TangentConstraint::Axis(TangentAxis::Horizontal) => TangentSpec::Horizontal,
                        TangentConstraint::Axis(TangentAxis::Vertical) => TangentSpec::Vertical,
                        TangentConstraint::Degrees(deg) => {
                            if !deg.is_finite() {
                                return Ok(None);
                            }
                            TangentSpec::Degrees(clean_f64(deg))
                        }
                    };
                    operations.push(Operation::EnforceTangent {
                        node: selector,
                        tangent: mapped_tangent,
                    });
                }
            }
            EditOp::SetComponent { .. } | EditOp::SetTrajectory { .. } => {
                return Ok(None);
            }
        }
    }

    Ok(Some(operations))
}

fn bridge_lilufo_proposals_into_project(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &mut Project,
    warnings: &mut Vec<String>,
) -> Result<usize, String> {
    use crate::font::edit_batch::{
        EditBatch, GlyphEdit, Operation, canonical_glyph_revision, propose_project,
    };

    let Some((_, _, _, glyphs)) = style_entry_for(doc, style_key) else {
        return Ok(0);
    };
    if glyphs.values().all(|glyph| glyph.proposals.is_empty()) {
        return Ok(0);
    }

    let axes_doc = active_axes_for_style(doc, style_key);
    let working_masters = collect_working_masters(project, axes_doc)?;
    if working_masters.is_empty() {
        return Ok(0);
    }

    let mut grouped: BTreeMap<(SourceId, String), (Vec<String>, Vec<GlyphEdit>)> = BTreeMap::new();

    for (glyph_name, glyph) in glyphs {
        for (proposal_id, proposal) in &glyph.proposals {
            let target_loc = if proposal.target == "origin" {
                match glyph.origin.at.resolve(axes_doc) {
                    Ok(loc) => fill_defaults(axes_doc, &loc),
                    Err(error) => {
                        warnings.push(format!(
                            "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: {error}"
                        ));
                        continue;
                    }
                }
            } else if let Some(sample) = glyph
                .samples
                .iter()
                .find(|sample| sample.id == proposal.target)
                .or(proposal.sample.as_ref())
            {
                match sample.at.resolve(axes_doc) {
                    Ok(loc) => fill_defaults(axes_doc, &loc),
                    Err(error) => {
                        warnings.push(format!(
                            "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: {error}"
                        ));
                        continue;
                    }
                }
            } else {
                warnings.push(format!(
                    "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: target {:?} not found",
                    proposal.target
                ));
                continue;
            };

            let target_key = coord_key(&target_loc);
            let target_master = working_masters
                .iter()
                .find(|master| coord_key(&master.user_loc) == target_key)
                .or_else(|| {
                    (proposal.target == "origin" && working_masters.len() == 1)
                        .then(|| &working_masters[0])
                });
            let Some(target_master) = target_master else {
                warnings.push(format!(
                    "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: target {:?} has no matching master",
                    proposal.target
                ));
                continue;
            };

            let Some(fg_layer) = project.document_layer(glyph_name, &target_master.layer_id) else {
                continue;
            };

            let operations = match try_translate_lilufo_proposal_ops(glyph, proposal, fg_layer) {
                Ok(Some(semantic_ops)) => semantic_ops,
                Err(error) => {
                    warnings.push(format!(
                        "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: {error}"
                    ));
                    continue;
                }
                Ok(None) => {
                    let proposed_doc = match apply_lilufo_proposal_to_clone(
                        doc, style_key, glyph_name, proposal,
                    ) {
                        Ok(cloned) => cloned,
                        Err(error) => {
                            warnings.push(format!(
                                "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: {error}"
                            ));
                            continue;
                        }
                    };

                    let eval = match lilufo::evaluate_glyph(
                        &proposed_doc,
                        style_key,
                        glyph_name,
                        &target_loc,
                    ) {
                        Ok(eval) => eval,
                        Err(error) => {
                            warnings.push(format!(
                                "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: {error}"
                            ));
                            continue;
                        }
                    };

                    let proposed_origin_contours = style_entry_for(&proposed_doc, style_key)
                        .and_then(|(_, _, _, map)| map.get(glyph_name))
                        .map_or(glyph.origin.contours.as_slice(), |g| {
                            g.origin.contours.as_slice()
                        });

                    let mut ops = Vec::new();
                    if !contours_match_evaluated(fg_layer, proposed_origin_contours, &eval) {
                        let Some(drawing_contours) =
                            drawing_contours_from_evaluated(proposed_origin_contours, &eval)
                        else {
                            warnings.push(format!(
                                "Skipped lilufo proposal {proposal_id:?} on {glyph_name}: contours could not be lowered to Runebender drawing grammar"
                            ));
                            continue;
                        };
                        let clear_components =
                            eval.components.is_empty() && fg_layer.components().next().is_some();
                        ops.push(Operation::SetOutline {
                            contours: drawing_contours,
                            clear_components,
                        });
                    }

                    if eval.width.is_finite()
                        && eval.width >= 0.0
                        && !close_f64(fg_layer.width(), eval.width, 1e-5)
                    {
                        ops.push(Operation::SetWidth {
                            width: clean_f64(eval.width),
                        });
                    }

                    let fg_anchors = anchors_from_layer(fg_layer);
                    for (anchor_name, [ax, ay]) in &eval.anchors {
                        if anchor_name.is_empty() || !ax.is_finite() || !ay.is_finite() {
                            continue;
                        }
                        let unchanged = fg_anchors.get(anchor_name).is_some_and(|fg_pos| {
                            close_f64(fg_pos[0], *ax, 1e-5) && close_f64(fg_pos[1], *ay, 1e-5)
                        });
                        if !unchanged {
                            ops.push(Operation::SetAnchor {
                                name: anchor_name.clone(),
                                x: clean_f64(*ax),
                                y: clean_f64(*ay),
                            });
                        }
                    }
                    ops
                }
            };

            if operations.is_empty() {
                continue;
            }

            let Ok(expected_revision) = canonical_glyph_revision(fg_layer) else {
                continue;
            };

            let task_name = sanitize_proposal_task(proposal_id);
            let entry = grouped
                .entry((target_master.source_id, task_name))
                .or_insert_with(|| (Vec::new(), Vec::new()));
            let rationale = proposal.rationale.trim();
            if !rationale.is_empty() && !entry.0.iter().any(|existing| existing == rationale) {
                entry.0.push(rationale.to_owned());
            }
            if !entry.1.iter().any(|edit| edit.glyph == *glyph_name) {
                entry.1.push(GlyphEdit {
                    glyph: glyph_name.clone(),
                    expected_revision,
                    operations,
                });
            }
        }
    }

    let mut bridged = 0_usize;
    for ((source_id, task_name), (rationales, edits)) in grouped {
        if edits.is_empty() {
            continue;
        }
        let reason = if rationales.is_empty() {
            format!("Staged lilufo proposal {task_name}")
        } else {
            rationales.join("; ")
        };
        let batch = EditBatch {
            task: task_name.clone(),
            reason,
            edits,
        };
        match propose_project(project, source_id, &batch) {
            Ok(summary) => bridged += summary.glyphs.len(),
            Err(error) => warnings.push(format!("Skipped lilufo proposal {task_name:?}: {error}")),
        }
    }

    Ok(bridged)
}

fn collect_bundled_features(doc: &lilufo::Document) -> BTreeMap<PathBuf, std::sync::Arc<str>> {
    let mut out: BTreeMap<PathBuf, std::sync::Arc<str>> = BTreeMap::new();
    if let Some(feat) = doc.features.as_ref() {
        for (name, text) in &feat.generated {
            let rel = Path::new("generated").join(name);
            let text: std::sync::Arc<str> = text.as_str().into();
            out.insert(Path::new("features").join(&rel), text.clone());
            out.insert(rel, text);
        }
        for (name, text) in &feat.includes {
            let direct = PathBuf::from(name);
            let rel = Path::new("includes").join(name);
            let text: std::sync::Arc<str> = text.as_str().into();
            out.insert(Path::new("features").join(&rel), text.clone());
            out.insert(rel, text.clone());
            out.insert(direct, text);
        }
    }
    out
}

fn pass_through_location_keys(
    glyph: &Glyph,
    axes_doc: Option<&AxesDocument>,
) -> BTreeSet<Vec<(String, i64)>> {
    let mut keys = BTreeSet::new();
    for sample in &glyph.samples {
        if sample.interpolation != SampleInterpolation::HoiPassThrough {
            continue;
        }
        let is_sparse_only = sample.deltas.is_some()
            && sample.contours.is_empty()
            && sample.width.is_none()
            && sample.anchors.is_empty()
            && sample.components.is_empty();
        if is_sparse_only {
            continue;
        }
        if let Ok(loc) = sample.at.resolve(axes_doc) {
            keys.insert(coord_key(&fill_defaults(axes_doc, &loc)));
        }
    }
    keys
}

type IntervalSliceKey = (AxisId, Vec<(String, i64)>);

fn group_interval_chains<'a>(
    intervals: &'a [HoiInterval],
    project: &Project,
) -> Result<Vec<(AxisId, Vec<&'a HoiInterval>)>, String> {
    let mut grouped: BTreeMap<IntervalSliceKey, Vec<&'a HoiInterval>> = BTreeMap::new();
    for interval in intervals {
        let orth_coords = project.hoi_interval_orthogonal_user_coords(interval)?;
        let orth_key: Vec<(String, i64)> = orth_coords
            .into_iter()
            .map(|(tag, val)| (tag, (val * 10_000.0).round() as i64))
            .collect();
        grouped
            .entry((interval.axis, orth_key))
            .or_default()
            .push(interval);
    }

    let mut chains = Vec::new();
    for ((axis_id, _), mut slice_intervals) in grouped {
        slice_intervals.sort_by(|left, right| {
            left.lower_location
                .total_cmp(&right.lower_location)
                .then_with(|| left.upper_location.total_cmp(&right.upper_location))
        });
        let mut current: Vec<&'a HoiInterval> = Vec::new();
        for interval in slice_intervals {
            let continues = current.last().is_some_and(|prev| {
                prev.upper == interval.lower
                    && (prev.upper_location - interval.lower_location).abs() <= 1e-4
            });
            if !continues && !current.is_empty() {
                chains.push((axis_id, std::mem::take(&mut current)));
            }
            current.push(interval);
        }
        if !current.is_empty() {
            chains.push((axis_id, current));
        }
    }
    Ok(chains)
}

fn bridge_lilufo_trajectories_into_project(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &mut Project,
    warnings: &mut Vec<String>,
) -> Result<usize, String> {
    let records = collect_bridged_lilufo_trajectories(doc, style_key, project, warnings)?;
    if !records.is_empty() {
        project.install_initial_hoi_trajectories(&records)?;
    }
    Ok(records.len())
}

fn collect_bridged_lilufo_trajectories(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &Project,
    warnings: &mut Vec<String>,
) -> Result<Vec<HoiTrajectory>, String> {
    let Some((_, style_info, _, glyphs)) = style_entry_for(doc, style_key) else {
        return Ok(Vec::new());
    };

    let has_pass_through = glyphs.values().any(|glyph| {
        glyph
            .samples
            .iter()
            .any(|sample| sample.interpolation == SampleInterpolation::HoiPassThrough)
    });
    let has_trajectories = glyphs
        .values()
        .any(|glyph| glyph.trajectories.iter().any(|t| t.suspended.is_none()));
    if !has_trajectories && !has_pass_through {
        return Ok(Vec::new());
    }

    let ds = project
        .document_designspace()
        .ok_or("staged lilufo DesignSpace is missing")?;
    let axes_doc = style_info.axes.as_ref().or(doc.axes.as_ref());

    let mut records: Vec<HoiTrajectory> = Vec::new();
    let mut pass_through_bridged = 0_usize;
    let mut skipped_non_neighbor = 0_usize;
    let mut skipped_large_arc = 0_usize;
    let mut approx_cubic_timing = 0_usize;
    let mut approx_handle_policy = 0_usize;

    for (glyph_name, glyph) in glyphs {
        let has_glyph_traj = glyph.trajectories.iter().any(|t| t.suspended.is_none());
        let pt_keys = pass_through_location_keys(glyph, axes_doc);
        if !has_glyph_traj && pt_keys.is_empty() {
            continue;
        }
        let Ok(intervals) = project.hoi_intervals(glyph_name) else {
            continue;
        };

        for traj in &glyph.trajectories {
            if traj.suspended.is_some() {
                continue;
            }
            if traj.handle_policy != HandlePolicy::FollowNode {
                approx_handle_policy += 1;
            }
            let Some(ds_axis) = ds
                .axes()
                .iter()
                .find(|axis| axis.coordinates.tag == traj.axis)
            else {
                continue;
            };
            let l0 = traj.span[0].resolve(axes_doc)?;
            let l1 = traj.span[1].resolve(axes_doc)?;
            let u0 = l0
                .get(&traj.axis)
                .copied()
                .unwrap_or(ds_axis.coordinates.default);
            let u1 = l1
                .get(&traj.axis)
                .copied()
                .unwrap_or(ds_axis.coordinates.default);
            let d0 = ds_axis.coordinates.user_to_design(u0);
            let d1 = ds_axis.coordinates.user_to_design(u1);
            if (d1 - d0).abs() < 1e-6 {
                continue;
            }
            let (lo_d, hi_d, reversed) = if d0 <= d1 {
                (d0, d1, false)
            } else {
                (d1, d0, true)
            };
            let easing = map_timing(&traj.timing, reversed, &mut approx_cubic_timing);

            let matching_intervals: Vec<_> = intervals
                .iter()
                .filter(|interval| {
                    interval.axis == ds_axis.id()
                        && (interval.lower_location - lo_d).abs() <= 1e-4
                        && (interval.upper_location - hi_d).abs() <= 1e-4
                })
                .collect();
            if matching_intervals.is_empty() {
                skipped_non_neighbor += 1;
                continue;
            }

            for interval in matching_intervals {
                let orth_coords = project.hoi_interval_orthogonal_user_coords(interval)?;
                let mut s_perp = 1.0;
                for (orth_tag, &[min, peak, max]) in &traj.support {
                    if let Some((_, val)) = orth_coords.iter().find(|(tag, _)| tag == orth_tag) {
                        s_perp *= tent_scalar(min, peak, max, *val);
                    }
                }
                if s_perp <= 1e-6 {
                    continue;
                }

                let (Some(lower_layer), Some(upper_layer)) = (
                    project.document_layer(glyph_name, &interval.lower),
                    project.document_layer(glyph_name, &interval.upper),
                ) else {
                    continue;
                };

                // Collect every on-curve node with its UFO identifier and endpoint coordinates.
                let mut nodes = Vec::new();
                for (lower_contour, upper_contour) in
                    lower_layer.contours().zip(upper_layer.contours())
                {
                    for (lower_pt, upper_pt) in lower_contour.points().zip(upper_contour.points()) {
                        if lower_pt.point_type() == LayerPointType::OffCurve {
                            continue;
                        }
                        if let Some(ident) = lower_pt.source_identifier() {
                            let p0 = [lower_pt.position().x, lower_pt.position().y];
                            let p1 = [upper_pt.position().x, upper_pt.position().y];
                            nodes.push((ident.to_owned(), lower_pt.id(), p0, p1));
                        }
                    }
                }

                struct BridgedControl {
                    point_id: PointId,
                    p0: [f64; 2],
                    p1: [f64; 2],
                    c1: [f64; 2],
                    c2: [f64; 2],
                }

                let mut target_controls: Vec<BridgedControl> = Vec::new();
                match &traj.curve {
                    TrajectoryCurve::CubicBezier { controls } => {
                        for (pattern, [ctrl1, ctrl2]) in controls {
                            for (ident, point_id, p0, p1) in &nodes {
                                if !matches_pattern(ident, pattern) {
                                    continue;
                                }
                                let (p_start, p_end) =
                                    if reversed { (*p1, *p0) } else { (*p0, *p1) };
                                let (c1_src, c2_src) = match traj.frame {
                                    TrajectoryFrame::World => (*ctrl1, *ctrl2),
                                    TrajectoryFrame::Chord => (
                                        chord_to_world(p_start, p_end, *ctrl1),
                                        chord_to_world(p_start, p_end, *ctrl2),
                                    ),
                                };
                                let (c1_w, c2_w) = if reversed {
                                    (c2_src, c1_src)
                                } else {
                                    (c1_src, c2_src)
                                };
                                target_controls.push(BridgedControl {
                                    point_id: *point_id,
                                    p0: *p0,
                                    p1: *p1,
                                    c1: c1_w,
                                    c2: c2_w,
                                });
                            }
                        }
                    }
                    TrajectoryCurve::QuadraticBezier { controls } => {
                        for (pattern, ctrl) in controls {
                            for (ident, point_id, p0, p1) in &nodes {
                                if !matches_pattern(ident, pattern) {
                                    continue;
                                }
                                let (p_start, p_end) =
                                    if reversed { (*p1, *p0) } else { (*p0, *p1) };
                                let q_w = match traj.frame {
                                    TrajectoryFrame::World => *ctrl,
                                    TrajectoryFrame::Chord => chord_to_world(p_start, p_end, *ctrl),
                                };
                                let (c1_src, c2_src) = quad_to_cubic_controls(p_start, q_w, p_end);
                                let (c1_w, c2_w) = if reversed {
                                    (c2_src, c1_src)
                                } else {
                                    (c1_src, c2_src)
                                };
                                target_controls.push(BridgedControl {
                                    point_id: *point_id,
                                    p0: *p0,
                                    p1: *p1,
                                    c1: c1_w,
                                    c2: c2_w,
                                });
                            }
                        }
                    }
                    TrajectoryCurve::CircularArc {
                        center,
                        direction,
                        sweep_deg,
                    } => {
                        let cw = direction == "cw";
                        for (ident, point_id, p0, p1) in &nodes {
                            if !traj.targets.iter().any(|pat| matches_pattern(ident, pat)) {
                                continue;
                            }
                            let (p_start, p_end) = if reversed { (*p1, *p0) } else { (*p0, *p1) };
                            let sweep = circular_arc_sweep(p_start, p_end, *center, cw, *sweep_deg);
                            if sweep.abs() > std::f64::consts::FRAC_PI_2 + 1e-3
                                || sweep_deg.is_some_and(|deg| deg.abs() > 90.5)
                            {
                                skipped_large_arc += 1;
                                continue;
                            }
                            let (c1_src, c2_src, _) =
                                circular_arc_to_cubic(p_start, p_end, *center, cw, *sweep_deg);
                            let (c1_w, c2_w) = if reversed {
                                (c2_src, c1_src)
                            } else {
                                (c1_src, c2_src)
                            };
                            target_controls.push(BridgedControl {
                                point_id: *point_id,
                                p0: *p0,
                                p1: *p1,
                                c1: c1_w,
                                c2: c2_w,
                            });
                        }
                    }
                }

                for BridgedControl {
                    point_id,
                    p0,
                    p1,
                    c1: c1_w,
                    c2: c2_w,
                } in target_controls
                {
                    let (dc1, dc2) = nonlinear_deviations(p0, c1_w, c2_w, p1);
                    let t1 = [
                        (2.0 / 3.0) * p0[0] + (1.0 / 3.0) * p1[0],
                        (2.0 / 3.0) * p0[1] + (1.0 / 3.0) * p1[1],
                    ];
                    let t2 = [
                        (1.0 / 3.0) * p0[0] + (2.0 / 3.0) * p1[0],
                        (1.0 / 3.0) * p0[1] + (2.0 / 3.0) * p1[1],
                    ];
                    let c1 = [t1[0] + s_perp * dc1[0], t1[1] + s_perp * dc1[1]];
                    let c2 = [t2[0] + s_perp * dc2[0], t2[1] + s_perp * dc2[1]];
                    let Ok(mut record) = project.prepare_hoi_trajectory(
                        glyph_name,
                        interval.axis,
                        &interval.lower,
                        &interval.upper,
                        point_id,
                    ) else {
                        continue;
                    };
                    record.controls = [c1, c2];
                    record.easing = easing;
                    if record.validate().is_err() {
                        continue;
                    }
                    if let Some(existing) = records.iter_mut().find(|old| old.same_scope(&record)) {
                        existing.controls[0][0] += s_perp * dc1[0];
                        existing.controls[0][1] += s_perp * dc1[1];
                        existing.controls[1][0] += s_perp * dc2[0];
                        existing.controls[1][1] += s_perp * dc2[1];
                    } else {
                        records.push(record);
                    }
                }
            }
        }

        if !pt_keys.is_empty() {
            for (axis_id, chain) in group_interval_chains(&intervals, project)? {
                if chain.len() < 2 {
                    continue;
                }
                let Some(ds_axis) = ds.axes().iter().find(|axis| axis.id() == axis_id) else {
                    continue;
                };
                let mut chain_layers: Vec<(&LayerId, f64)> = Vec::with_capacity(chain.len() + 1);
                chain_layers.push((&chain[0].lower, chain[0].lower_location));
                for interval in &chain {
                    chain_layers.push((&interval.upper, interval.upper_location));
                }

                let chain_has_pass_through = chain_layers.iter().any(|(layer_id, _)| {
                    layer_canonical_location(ds, layer_id).is_some_and(|loc| {
                        let user = canonical_location_to_user_map(loc, ds, axes_doc);
                        pt_keys.contains(&coord_key(&fill_defaults(axes_doc, &user)))
                    })
                });
                if !chain_has_pass_through {
                    continue;
                }

                let u_coords: Vec<f64> = chain_layers
                    .iter()
                    .map(|(_, design_x)| {
                        normalize_value(
                            *design_x,
                            ds_axis.design_minimum(),
                            ds_axis.design_default(),
                            ds_axis.design_maximum(),
                        )
                    })
                    .collect();

                type LayerContourPoints = Vec<Vec<(PointId, LayerPointType, [f64; 2])>>;
                let mut layer_points: Vec<LayerContourPoints> =
                    Vec::with_capacity(chain_layers.len());
                let mut missing_layer = false;
                for (layer_id, _) in &chain_layers {
                    let Some(layer) = project.document_layer(glyph_name, layer_id) else {
                        missing_layer = true;
                        break;
                    };
                    let contours: LayerContourPoints = layer
                        .contours()
                        .map(|contour| {
                            contour
                                .points()
                                .map(|pt| {
                                    (pt.id(), pt.point_type(), [pt.position().x, pt.position().y])
                                })
                                .collect()
                        })
                        .collect();
                    layer_points.push(contours);
                }
                if missing_layer {
                    continue;
                }

                let contour_count = layer_points[0].len();
                if layer_points
                    .iter()
                    .any(|contours| contours.len() != contour_count)
                {
                    continue;
                }

                let k = chain_layers.len();
                for ci in 0..contour_count {
                    let point_count = layer_points[0][ci].len();
                    if layer_points
                        .iter()
                        .any(|contours| contours[ci].len() != point_count)
                    {
                        continue;
                    }
                    for pi in 0..point_count {
                        if layer_points
                            .iter()
                            .any(|contours| contours[ci][pi].1 == LayerPointType::OffCurve)
                        {
                            continue;
                        }
                        let positions: Vec<[f64; 2]> = layer_points
                            .iter()
                            .map(|contours| contours[ci][pi].2)
                            .collect();

                        for (i, interval) in chain.iter().enumerate() {
                            let prev = i.checked_sub(1).map(|idx| (u_coords[idx], positions[idx]));
                            let next = (i + 2 < k).then(|| (u_coords[i + 2], positions[i + 2]));
                            let (c1, c2) = catmull_rom_hermite_controls(
                                prev,
                                u_coords[i],
                                positions[i],
                                u_coords[i + 1],
                                positions[i + 1],
                                next,
                            );
                            let (dc1, dc2) =
                                nonlinear_deviations(positions[i], c1, c2, positions[i + 1]);
                            if dc1[0].hypot(dc1[1]) <= 1e-3 && dc2[0].hypot(dc2[1]) <= 1e-3 {
                                continue;
                            }
                            let lower_point_id = layer_points[i][ci][pi].0;
                            let Ok(mut record) = project.prepare_hoi_trajectory(
                                glyph_name,
                                interval.axis,
                                &interval.lower,
                                &interval.upper,
                                lower_point_id,
                            ) else {
                                continue;
                            };
                            if records.iter().any(|old| old.same_scope(&record)) {
                                continue;
                            }
                            record.controls = [c1, c2];
                            record.easing = HoiEasing::Linear;
                            if record.validate().is_err() {
                                continue;
                            }
                            records.push(record);
                            pass_through_bridged += 1;
                        }
                    }
                }
            }
        }
    }

    if pass_through_bridged > 0 {
        warnings.push(format!(
            "Bridged {pass_through_bridged} Catmull-Rom hoi_pass_through trajectories for live curved preview and HOI export."
        ));
    }
    if skipped_non_neighbor > 0 {
        warnings.push(format!(
            "{skipped_non_neighbor} lilufo HOI trajectory span(s) do not match a single neighboring master interval and were skipped."
        ));
    }
    if skipped_large_arc > 0 {
        warnings.push(format!(
            "{skipped_large_arc} circular-arc node target(s) sweep >90 deg and cannot be represented by a single cubic HOI curve in the editor."
        ));
    }
    if approx_cubic_timing > 0 {
        warnings.push(format!(
            "{approx_cubic_timing} custom cubic_1d timing curve(s) approximated as ease-in-out in Runebender."
        ));
    }
    if approx_handle_policy > 0 {
        warnings.push(format!(
            "{approx_handle_policy} trajectory record(s) use non-default handle_policy; Runebender applies follow_node handle movement."
        ));
    }

    Ok(records)
}

fn map_timing(
    timing: &TrajectoryTiming,
    reversed: bool,
    approx_cubic_timing: &mut usize,
) -> HoiEasing {
    let base = match timing {
        TrajectoryTiming::Linear => HoiEasing::Linear,
        TrajectoryTiming::Preset(name) => match name.as_str() {
            "ease_in" => HoiEasing::EaseIn,
            "ease_out" => HoiEasing::EaseOut,
            "ease_in_out" => HoiEasing::EaseInOut,
            _ => HoiEasing::Linear,
        },
        TrajectoryTiming::Cubic1d { .. } => {
            *approx_cubic_timing += 1;
            HoiEasing::EaseInOut
        }
    };
    if !reversed {
        return base;
    }
    match base {
        HoiEasing::EaseIn => HoiEasing::EaseOut,
        HoiEasing::EaseOut => HoiEasing::EaseIn,
        other => other,
    }
}

fn matches_pattern(ident: &str, pattern: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        ident.starts_with(prefix)
    } else {
        ident == pattern
    }
}

fn tent_scalar(min: f64, peak: f64, max: f64, value: f64) -> f64 {
    if (value - peak).abs() < 1e-9 {
        return 1.0;
    }
    if value <= min || value >= max {
        return 0.0;
    }
    if value < peak {
        if (peak - min).abs() < 1e-9 {
            1.0
        } else {
            ((value - min) / (peak - min)).clamp(0.0, 1.0)
        }
    } else if (max - peak).abs() < 1e-9 {
        1.0
    } else {
        ((max - value) / (max - peak)).clamp(0.0, 1.0)
    }
}

/// Merge edits from a saved UFO or `DesignSpace` working copy back into a `.lilufo/` directory,
/// `.lilufo/styles/<style>`, `.lilufo.json` single file, or `.lilufo.jsonl` stream, replacing
/// `source` atomically.
///
/// Non-outline metadata such as `specimens`, extra styles, `DESIGN.md`, and custom extensions are
/// preserved from `source` while edited glyph geometry, widths, anchors, components, kerning, and
/// `com.runebender.hoiTrajectories` records are merged in place.
pub fn write_back(source: &Path, working_designspace_or_ufo: &Path) -> Result<(), String> {
    let (package_root, explicit_style) =
        resolve_lilufo_target(source).unwrap_or_else(|| (source.to_path_buf(), None));
    let identity = package_root
        .canonicalize()
        .map_err(|error| format!("{}: {error}", package_root.display()))?;
    let stage_dir = fresh_sibling(&identity, "lilufo-stage")?;
    std::fs::create_dir(&stage_dir).map_err(|error| format!("{}: {error}", stage_dir.display()))?;
    let stage = stage_dir.join(staged_name(&identity));
    let result = (|| {
        let project =
            Project::load(working_designspace_or_ufo).map_err(|error| error.to_string())?;
        write_back_project_for_style(&identity, explicit_style.as_deref(), &project, &stage)?;
        let aside = fresh_sibling(&identity, "lilufo-previous")?;
        move_to_vacant_path(&identity, &aside)?;
        if let Err(error) = move_to_vacant_path(&stage, &identity) {
            let _ = move_to_vacant_path(&aside, &identity);
            return Err(error);
        }
        let _ = remove_path(&aside);
        Ok(())
    })();
    let _ = remove_path(&stage_dir);
    result
}

/// Write a merged `lilufo` document to `destination` directly from an in-memory [`Project`].
#[cfg(test)]
fn write_back_project(source: &Path, project: &Project, destination: &Path) -> Result<(), String> {
    let (package_root, explicit_style) =
        resolve_lilufo_target(source).unwrap_or_else(|| (source.to_path_buf(), None));
    write_back_project_for_style(
        &package_root,
        explicit_style.as_deref(),
        project,
        destination,
    )
}

/// Write a merged `lilufo` document for a specific style key to `destination` directly from an
/// in-memory [`Project`], preserving all untouched sibling style subdirectories verbatim.
pub(super) fn write_back_project_for_style(
    package_root: &Path,
    explicit_style: Option<&str>,
    project: &Project,
    destination: &Path,
) -> Result<(), String> {
    let mut doc = lilufo::load_path(package_root)?;
    let original_doc = doc.clone();

    let style_key: Option<String> = if let Some(want) = explicit_style {
        if !doc.styles.contains_key(want) {
            return Err(format!(
                "lilufo style {want:?} is missing from {}",
                package_root.display()
            ));
        }
        Some(want.to_owned())
    } else if !doc.styles.is_empty() {
        preferred_style_key(&doc).map(str::to_owned)
    } else if doc.style.is_some() {
        None
    } else {
        return Err("lilufo document defines no styles".into());
    };

    let eval_base_doc = strip_base_variants(&original_doc, style_key.as_deref());
    let initial_axes = active_axes_for_style(&original_doc, style_key.as_deref());
    let working_masters = collect_working_masters(project, initial_axes)?;
    let working_glyph_names: BTreeSet<String> = project.glyph_names().map(str::to_owned).collect();
    let working_bookmarks = read_project_bookmarks(project);
    let working_glyph_statuses = read_project_glyph_statuses(project);
    let working_default_stroke = project.document_default_stroke();
    let default_source_id = project
        .source_id(project.default_source_index())
        .or_else(|| working_masters.first().map(|m| m.source_id));

    // Sync edited style-wide features, font info, style metrics, default stroke, and axes.
    merge_features_from_project(&original_doc, style_key.as_deref(), project, &mut doc);
    merge_font_and_style_info_from_project(
        &original_doc,
        style_key.as_deref(),
        default_source_id,
        working_default_stroke.as_ref(),
        project,
        &mut doc,
    );

    let (axes_mut, kerning_mut, glyphs_mut, glyph_order_mut) = match style_key.as_deref() {
        Some(key) => {
            let style_doc = doc
                .styles
                .get_mut(key)
                .ok_or_else(|| format!("lilufo style {key:?} is missing"))?;
            let axes_slot = if style_doc.style.axes.is_some() {
                &mut style_doc.style.axes
            } else {
                &mut doc.axes
            };
            (
                axes_slot,
                &mut style_doc.kerning,
                &mut style_doc.glyphs,
                &mut doc.font.glyph_order,
            )
        }
        None => {
            let axes_slot = if doc.style.as_ref().is_some_and(|style| style.axes.is_some()) {
                &mut doc.style.as_mut().expect("checked root style").axes
            } else {
                &mut doc.axes
            };
            (
                axes_slot,
                &mut doc.kerning,
                &mut doc.glyphs,
                &mut doc.font.glyph_order,
            )
        }
    };

    merge_axes_from_project(&original_doc, style_key.as_deref(), axes_mut, project);

    // Synthetic variant alternate glyphs exported to UFO as `<base>.<variant_id>` should not be
    // treated as newly created root glyphs; edits to them are written back into `glyph.variants`.
    let mut variant_aliases: BTreeSet<String> = BTreeSet::new();
    for (base_name, glyph) in glyphs_mut.iter() {
        for variant in &glyph.variants {
            let alt_name = format!("{base_name}.{}", variant.id);
            if !glyphs_mut.contains_key(&alt_name) {
                variant_aliases.insert(alt_name);
            }
        }
    }

    let removed: Vec<String> = glyphs_mut
        .keys()
        .filter(|name| !working_glyph_names.contains(*name))
        .cloned()
        .collect();
    for name in &removed {
        glyphs_mut.remove(name);
    }
    if !removed.is_empty() {
        glyph_order_mut.retain(|name| !removed.contains(name));
    }

    for (glyph_name, glyph) in glyphs_mut.iter_mut() {
        merge_glyph_from_project(
            &eval_base_doc,
            style_key.as_deref(),
            axes_mut.as_ref(),
            working_default_stroke.as_ref(),
            project,
            &working_masters,
            glyph_name,
            glyph,
        )?;
        for variant in &mut glyph.variants {
            let alt_name = format!("{glyph_name}.{}", variant.id);
            if !variant_aliases.contains(&alt_name) || !working_glyph_names.contains(&alt_name) {
                continue;
            }
            let mut alt_glyph = Glyph {
                unicodes: Vec::new(),
                variation_sequences: Vec::new(),
                production_name: None,
                script: glyph.script.clone(),
                category: glyph.category.clone(),
                opentype_category: glyph.opentype_category.clone(),
                export: glyph.export,
                sort_key: None,
                status: glyph.status,
                mark_color: glyph.mark_color.clone(),
                note: None,
                local_axes: glyph.local_axes.clone(),
                origin: variant.origin.clone(),
                samples: variant.samples.clone(),
                trajectories: variant.trajectories.clone(),
                variants: Vec::new(),
                evidence: Vec::new(),
                proposals: BTreeMap::new(),
                extensions: BTreeMap::new(),
            };
            merge_glyph_from_project(
                &eval_base_doc,
                style_key.as_deref(),
                axes_mut.as_ref(),
                working_default_stroke.as_ref(),
                project,
                &working_masters,
                &alt_name,
                &mut alt_glyph,
            )?;
            variant.origin = alt_glyph.origin;
            variant.samples = alt_glyph.samples;
            variant.trajectories = alt_glyph.trajectories;
        }
        prune_resolved_proposals(
            glyph_name,
            glyph,
            axes_mut.as_ref(),
            project,
            &working_masters,
        );
    }

    for glyph_name in &working_glyph_names {
        if glyphs_mut.contains_key(glyph_name) || variant_aliases.contains(glyph_name) {
            continue;
        }
        let new_glyph = build_new_glyph_from_project(
            axes_mut.as_ref(),
            working_default_stroke.as_ref(),
            project,
            &working_masters,
            glyph_name,
        )?;
        glyphs_mut.insert(glyph_name.clone(), new_glyph);
        if !glyph_order_mut.is_empty() && !glyph_order_mut.iter().any(|name| name == glyph_name) {
            glyph_order_mut.push(glyph_name.clone());
        }
    }

    if !working_glyph_statuses.is_empty() {
        for (glyph_name, glyph) in glyphs_mut.iter_mut() {
            if let Some(raw_status) = working_glyph_statuses.get(glyph_name)
                && let Some(parsed) = parse_glyph_status(raw_status)
            {
                glyph.status = parsed;
            }
        }
    }

    if !working_bookmarks.is_empty() {
        let axes = axes_mut.get_or_insert_with(AxesDocument::default);
        for bookmark in working_bookmarks {
            axes.bookmarks.insert(
                bookmark.name,
                Bookmark {
                    at: bookmark.location,
                    coverage: parse_bookmark_coverage(&bookmark.coverage),
                },
            );
        }
    }

    merge_kerning_from_project(
        &original_doc,
        style_key.as_deref(),
        axes_mut,
        kerning_mut,
        project,
        &working_masters,
    )?;

    merge_hoi_trajectories_from_project(
        &eval_base_doc,
        &original_doc,
        style_key.as_deref(),
        axes_mut.as_ref(),
        glyphs_mut,
        project,
    )?;

    let new_specimen_assets = sync_layer_images_into_lilufo_doc(
        &mut doc,
        style_key.as_deref(),
        project,
        &working_masters,
        false,
    )?;

    lilufo::stamp_hashes(&mut doc)?;
    save_document_matching_format(&doc, package_root, destination, style_key.as_deref())?;
    if destination.is_dir() && !new_specimen_assets.is_empty() {
        write_lilufo_assets_to_dir(destination, &new_specimen_assets)?;
    }
    Ok(())
}

struct WorkingMaster {
    source_id: SourceId,
    layer_id: LayerId,
    user_loc: CoordMap,
    label: String,
}

fn staged_name(source: &Path) -> &'static str {
    if source.is_dir() {
        "font.lilufo"
    } else if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
    {
        "font.lilufo.jsonl"
    } else {
        "font.lilufo.json"
    }
}

fn remove_path(path: &Path) -> Result<(), String> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    result.map_err(|error| format!("{}: {error}", path.display()))
}

fn save_document_matching_format(
    doc: &lilufo::Document,
    source: &Path,
    destination: &Path,
    edited_style_key: Option<&str>,
) -> Result<(), String> {
    if source.is_dir() {
        lilufo::save_dir(doc, destination)?;
        if let Some(edited_style) = edited_style_key {
            preserve_untouched_sibling_styles(source, destination, edited_style)?;
        }
        copy_unmanaged_directory_entries(source, destination)
    } else if source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
    {
        lilufo::save_jsonl(doc, destination)
    } else {
        lilufo::save_single_file(doc, destination)
    }
}

fn preserve_untouched_sibling_styles(
    source: &Path,
    destination: &Path,
    edited_style_key: &str,
) -> Result<(), String> {
    let source_styles = source.join("styles");
    let dest_styles = destination.join("styles");
    if !source_styles.is_dir() || !dest_styles.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(&source_styles)
        .map_err(|error| format!("{}: {error}", source_styles.display()))?
    {
        let entry = entry.map_err(|error| format!("{}: {error}", source_styles.display()))?;
        let file_name = entry.file_name();
        if file_name.to_string_lossy() == edited_style_key {
            continue;
        }
        let src_dir = entry.path();
        if !src_dir.is_dir() {
            continue;
        }
        let dst_dir = dest_styles.join(&file_name);
        if dst_dir.exists() {
            remove_path(&dst_dir)?;
        }
        copy_unmanaged_tree(&src_dir, &dst_dir)?;
    }
    Ok(())
}

fn is_managed_root_entry(name: &str) -> bool {
    matches!(
        name,
        "font.json"
            | "axes.json"
            | "design.json"
            | "DESIGN.md"
            | "specimens.json"
            | "color.json"
            | "style.json"
            | "features"
            | "proofs"
            | "styles"
            | "glyphs"
            | "kerning"
            | "proposals"
    )
}

fn is_managed_style_entry(name: &str) -> bool {
    matches!(name, "style.json" | "glyphs" | "kerning" | "proposals")
}

fn copy_unmanaged_tree(from: &Path, to: &Path) -> Result<(), String> {
    let meta =
        std::fs::symlink_metadata(from).map_err(|error| format!("{}: {error}", from.display()))?;
    let kind = meta.file_type();
    if kind.is_dir() {
        std::fs::create_dir_all(to).map_err(|error| format!("{}: {error}", to.display()))?;
        for entry in
            std::fs::read_dir(from).map_err(|error| format!("{}: {error}", from.display()))?
        {
            let entry = entry.map_err(|error| format!("{}: {error}", from.display()))?;
            copy_unmanaged_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else if kind.is_file() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        std::fs::copy(from, to).map_err(|error| format!("{}: {error}", from.display()))?;
        Ok(())
    } else {
        Err(format!(
            "unsupported symlink or special file inside lilufo directory: {}",
            from.display()
        ))
    }
}

fn copy_unmanaged_directory_entries(source: &Path, destination: &Path) -> Result<(), String> {
    for entry in
        std::fs::read_dir(source).map_err(|error| format!("{}: {error}", source.display()))?
    {
        let entry = entry.map_err(|error| format!("{}: {error}", source.display()))?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if is_managed_root_entry(&name) {
            continue;
        }
        let target = destination.join(&file_name);
        if std::fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        copy_unmanaged_tree(&entry.path(), &target)?;
    }

    let source_styles = source.join("styles");
    let dest_styles = destination.join("styles");
    if source_styles.is_dir() && dest_styles.is_dir() {
        for style_entry in std::fs::read_dir(&source_styles)
            .map_err(|error| format!("{}: {error}", source_styles.display()))?
        {
            let style_entry =
                style_entry.map_err(|error| format!("{}: {error}", source_styles.display()))?;
            let src_style_dir = style_entry.path();
            let dst_style_dir = dest_styles.join(style_entry.file_name());
            if !src_style_dir.is_dir() || !dst_style_dir.is_dir() {
                continue;
            }
            for entry in std::fs::read_dir(&src_style_dir)
                .map_err(|error| format!("{}: {error}", src_style_dir.display()))?
            {
                let entry =
                    entry.map_err(|error| format!("{}: {error}", src_style_dir.display()))?;
                let file_name = entry.file_name();
                let name = file_name.to_string_lossy();
                if is_managed_style_entry(&name) {
                    continue;
                }
                let target = dst_style_dir.join(&file_name);
                if std::fs::symlink_metadata(&target).is_ok() {
                    continue;
                }
                copy_unmanaged_tree(&entry.path(), &target)?;
            }
        }
    }
    Ok(())
}

fn strip_base_variants(doc: &lilufo::Document, style_key: Option<&str>) -> lilufo::Document {
    let mut copy = doc.clone();
    // Clear `avar2` symmetrically with `lilufo_codec::build_project_in_memory` so master
    // comparisons evaluate in pre-coupling coordinates and never fabricate diffs on untouched
    // masters (while keeping `avar2` intact in the saved document).
    if let Some(axes) = copy.axes.as_mut() {
        axes.avar2.clear();
    }
    let expand_variants = |glyphs: &mut BTreeMap<String, Glyph>| {
        let mut extra = BTreeMap::new();
        for (base_name, glyph) in glyphs.iter_mut() {
            for variant in &glyph.variants {
                let alt_name = format!("{base_name}.{}", variant.id);
                extra.entry(alt_name).or_insert_with(|| {
                    let mut alt = glyph.clone();
                    alt.unicodes.clear();
                    alt.production_name = None;
                    alt.origin = variant.origin.clone();
                    alt.samples = variant.samples.clone();
                    alt.trajectories = variant.trajectories.clone();
                    alt.variants.clear();
                    alt
                });
            }
            glyph.variants.clear();
        }
        for (alt_name, alt) in extra {
            glyphs.entry(alt_name).or_insert(alt);
        }
    };
    match style_key {
        Some(key) => {
            if let Some(style_doc) = copy.styles.get_mut(key) {
                if let Some(axes) = style_doc.style.axes.as_mut() {
                    axes.avar2.clear();
                }
                expand_variants(&mut style_doc.glyphs);
            }
        }
        None => {
            if let Some(style) = copy.style.as_mut()
                && let Some(axes) = style.axes.as_mut()
            {
                axes.avar2.clear();
            }
            expand_variants(&mut copy.glyphs);
        }
    }
    copy
}

fn merge_features_from_project(
    original_doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &Project,
    doc: &mut lilufo::Document,
) {
    let Some(default_source_id) = project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
    else {
        return;
    };
    let working_fea = project
        .document_feature_text(default_source_id)
        .unwrap_or("")
        .to_owned();
    let orig_main = original_doc
        .features
        .as_ref()
        .and_then(|features| features.main_fea.as_deref())
        .unwrap_or("");
    let has_vkrn = style_entry_for(original_doc, style_key).is_some_and(|(_, _, kern, _)| {
        kern.values()
            .any(|table| table.direction == KerningDirection::Ttb && !table.pairs.is_empty())
    });
    let working_main = if has_vkrn {
        if let Some(idx) = working_fea.find("\nfeature vkrn {") {
            working_fea[..idx].to_owned()
        } else if working_fea.starts_with("feature vkrn {") && orig_main.is_empty() {
            String::new()
        } else {
            working_fea
        }
    } else {
        working_fea
    };

    if working_main == orig_main {
        return;
    }
    if working_main.trim().is_empty() {
        if let Some(features) = doc.features.as_mut() {
            features.main_fea = None;
            if features.recipes.is_empty()
                && features.generated.is_empty()
                && features.includes.is_empty()
            {
                doc.features = None;
            }
        }
    } else {
        doc.features
            .get_or_insert_with(FeaturesDocument::default)
            .main_fea = Some(working_main);
    }
}

fn merge_font_and_style_info_from_project(
    original_doc: &lilufo::Document,
    style_key: Option<&str>,
    default_source_id: Option<SourceId>,
    working_default_stroke: Option<&DefaultStrokeSpec>,
    project: &Project,
    doc: &mut lilufo::Document,
) {
    let Some(source_id) = default_source_id else {
        return;
    };
    let Some(fi) = project.document_font_info(source_id) else {
        return;
    };
    let Some((_, orig_style, _, _)) = style_entry_for(original_doc, style_key) else {
        return;
    };
    let style_mut = match style_key {
        Some(key) => doc.styles.get_mut(key).map(|s| &mut s.style),
        None => doc.style.as_mut(),
    };
    let Some(style_mut) = style_mut else {
        return;
    };

    let orig_default_stroke = orig_style
        .default_stroke
        .as_ref()
        .and_then(lilufo_default_stroke_to_model);
    if working_default_stroke != orig_default_stroke.as_ref() {
        style_mut.default_stroke = working_default_stroke.map(model_default_stroke_to_lilufo);
    }

    if let Some(family) = fi
        .names
        .family_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && family != original_doc.font.family_name.primary()
    {
        match &mut doc.font.family_name {
            LocalizedText::Plain(text) => *text = family.to_owned(),
            LocalizedText::Localized(map) => {
                if let Some(en) = map.get_mut("en") {
                    *en = family.to_owned();
                } else if let Some(first) = map.values_mut().next() {
                    *first = family.to_owned();
                } else {
                    map.insert("en".to_owned(), family.to_owned());
                }
            }
        }
    }
    if let Some(upm_f) = fi.metrics.units_per_em {
        let upm = (upm_f.round() as i64).clamp(1, i64::from(u16::MAX)) as u16;
        if upm != original_doc.font.upm {
            doc.font.upm = upm;
        }
    }
    if let Some(major) = fi.version_major {
        let v = major.clamp(0, i32::from(u16::MAX)) as u16;
        if v != original_doc.font.version[0] {
            doc.font.version[0] = v;
        }
    }
    if let Some(minor) = fi.version_minor {
        let v = minor.min(u32::from(u16::MAX)) as u16;
        if v != original_doc.font.version[1] {
            doc.font.version[1] = v;
        }
    }
    if fi.open_type.vendor_id != original_doc.font.vendor_id {
        doc.font.vendor_id = fi
            .open_type
            .vendor_id
            .clone()
            .filter(|s| !s.trim().is_empty());
    }
    if fi.open_type_head_created != original_doc.font.created {
        doc.font.created = fi
            .open_type_head_created
            .clone()
            .filter(|s| !s.trim().is_empty());
    }
    if fi.names.copyright != original_doc.font.license.copyright {
        doc.font.license.copyright = fi.names.copyright.clone().filter(|s| !s.trim().is_empty());
    }
    let orig_extra = original_doc.font.names.clone().unwrap_or_default();
    let working_extra = ExtraNames {
        trademark: fi.names.trademark.clone().filter(|s| !s.trim().is_empty()),
        designer: fi.names.designer.clone().filter(|s| !s.trim().is_empty()),
        designer_url: fi
            .names
            .designer_url
            .clone()
            .filter(|s| !s.trim().is_empty()),
        manufacturer: fi
            .names
            .manufacturer
            .clone()
            .filter(|s| !s.trim().is_empty()),
        manufacturer_url: fi
            .names
            .manufacturer_url
            .clone()
            .filter(|s| !s.trim().is_empty()),
        description: fi
            .names
            .description
            .clone()
            .filter(|s| !s.trim().is_empty()),
        sample_text: fi
            .names
            .sample_text
            .clone()
            .filter(|s| !s.trim().is_empty()),
    };
    if working_extra != orig_extra {
        doc.font.names = (working_extra != ExtraNames::default()).then_some(working_extra);
    }

    let to_i16 = |value: f64| -> i16 {
        (value.round() as i64).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    };
    let to_i16_i32 =
        |value: i32| -> i16 { value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16 };
    let to_u16_u32 = |value: u32| -> u16 { value.min(u32::from(u16::MAX)) as u16 };

    if let Some(italic) = fi.metrics.italic_angle
        && !close_f64(italic, orig_style.italic_angle, 1e-6)
    {
        style_mut.italic_angle = clean_f64(italic);
    }
    let orig_asc = orig_style
        .ascender
        .unwrap_or(orig_style.vertical_metrics.typo_ascender);
    if let Some(asc) = fi.metrics.ascender.map(to_i16)
        && asc != orig_asc
    {
        style_mut.ascender = Some(asc);
    }
    let orig_desc = orig_style
        .descender
        .unwrap_or(orig_style.vertical_metrics.typo_descender);
    if let Some(desc) = fi.metrics.descender.map(to_i16)
        && desc != orig_desc
    {
        style_mut.descender = Some(desc);
    }
    if fi.metrics.cap_height.map(to_i16) != orig_style.cap_height {
        style_mut.cap_height = fi.metrics.cap_height.map(to_i16);
    }
    if fi.metrics.x_height.map(to_i16) != orig_style.x_height {
        style_mut.x_height = fi.metrics.x_height.map(to_i16);
    }
    if fi.metrics.underline_position.map(to_i16) != orig_style.underline_position {
        style_mut.underline_position = fi.metrics.underline_position.map(to_i16);
    }
    if fi.metrics.underline_thickness.map(to_i16) != orig_style.underline_thickness {
        style_mut.underline_thickness = fi.metrics.underline_thickness.map(to_i16);
    }
    if fi.open_type_metrics.strikeout_position.map(to_i16_i32) != orig_style.strikeout_position {
        style_mut.strikeout_position = fi.open_type_metrics.strikeout_position.map(to_i16_i32);
    }
    if fi.open_type_metrics.strikeout_size.map(to_i16_i32) != orig_style.strikeout_size {
        style_mut.strikeout_size = fi.open_type_metrics.strikeout_size.map(to_i16_i32);
    }
    if fi.open_type_metrics.hhea_caret_offset.map(to_i16_i32) != orig_style.caret_offset {
        style_mut.caret_offset = fi.open_type_metrics.hhea_caret_offset.map(to_i16_i32);
    }
    if let Some(v) = fi.open_type_metrics.typo_ascender.map(to_i16_i32)
        && v != orig_style.vertical_metrics.typo_ascender
    {
        style_mut.vertical_metrics.typo_ascender = v;
    }
    if let Some(v) = fi.open_type_metrics.typo_descender.map(to_i16_i32)
        && v != orig_style.vertical_metrics.typo_descender
    {
        style_mut.vertical_metrics.typo_descender = v;
    }
    if let Some(v) = fi.open_type_metrics.typo_line_gap.map(to_i16_i32)
        && v != orig_style.vertical_metrics.typo_line_gap
    {
        style_mut.vertical_metrics.typo_line_gap = v;
    }
    if let Some(v) = fi.open_type_metrics.win_ascent.map(to_u16_u32)
        && v != orig_style.vertical_metrics.win_ascent
    {
        style_mut.vertical_metrics.win_ascent = v;
    }
    if let Some(v) = fi.open_type_metrics.win_descent.map(to_u16_u32)
        && v != orig_style.vertical_metrics.win_descent
    {
        style_mut.vertical_metrics.win_descent = v;
    }
    if let Some(v) = fi.open_type_metrics.hhea_ascender.map(to_i16_i32)
        && v != orig_style.vertical_metrics.hhea_ascender
    {
        style_mut.vertical_metrics.hhea_ascender = v;
    }
    if let Some(v) = fi.open_type_metrics.hhea_descender.map(to_i16_i32)
        && v != orig_style.vertical_metrics.hhea_descender
    {
        style_mut.vertical_metrics.hhea_descender = v;
    }
    if let Some(v) = fi.open_type_metrics.hhea_line_gap.map(to_i16_i32)
        && v != orig_style.vertical_metrics.hhea_line_gap
    {
        style_mut.vertical_metrics.hhea_line_gap = v;
    }
    if let Some(w) = fi.open_type.weight_class.map(to_u16_u32)
        && Some(w) != orig_style.os2_weight_class
    {
        style_mut.os2_weight_class = Some(w);
    }
    if let Some(w) = fi.open_type.width_class.map(|c| u16::from(c as u8))
        && Some(w) != orig_style.os2_width_class
    {
        style_mut.os2_width_class = Some(w);
    }
    if let Some(fixed) = fi.open_type.is_fixed_pitch
        && fixed != orig_style.is_fixed_pitch
    {
        style_mut.is_fixed_pitch = fixed;
    }
    if project.document_designspace().is_none()
        && let Some(style_name) = fi
            .names
            .style_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && style_name != orig_style.name
    {
        style_mut.name = style_name.to_owned();
    }
}

fn merge_axes_from_project(
    original_doc: &lilufo::Document,
    style_key: Option<&str>,
    axes_mut: &mut Option<AxesDocument>,
    project: &Project,
) {
    let Some(ds) = project.document_designspace() else {
        return;
    };
    if ds.axes().is_empty() {
        return;
    }
    let orig_axes = active_axes_for_style(original_doc, style_key);
    let axes_doc = axes_mut.get_or_insert_with(AxesDocument::default);

    let mut next_axes = Vec::with_capacity(ds.axes().len());
    for ds_axis in ds.axes() {
        let existing = axes_doc
            .axes
            .iter()
            .find(|axis| axis.tag == ds_axis.coordinates.tag);
        let map: Vec<[f64; 2]> = ds_axis
            .coordinates
            .map
            .iter()
            .map(|&(user, design)| [clean_f64(user), clean_f64(design)])
            .collect();
        next_axes.push(LilufoAxis {
            tag: ds_axis.coordinates.tag.clone(),
            name: ds_axis.coordinates.name.clone(),
            kind: existing.map_or(AxisKind::Continuous, |axis| axis.kind),
            hidden: ds_axis.hidden,
            min: clean_f64(ds_axis.coordinates.min),
            default: clean_f64(ds_axis.coordinates.default),
            max: clean_f64(ds_axis.coordinates.max),
            values: existing.map_or_else(Vec::new, |axis| axis.values.clone()),
            map,
        });
    }
    if next_axes != axes_doc.axes {
        axes_doc.axes = next_axes;
    }

    type InstanceSignature = (String, Option<String>, Vec<(String, i64)>);

    let orig_instance_sigs: Vec<InstanceSignature> = orig_axes
        .map(|orig| {
            orig.instances
                .iter()
                .map(|inst| {
                    let loc = inst
                        .at
                        .resolve(Some(orig))
                        .map(|m| coord_key(&fill_defaults(Some(orig), &m)))
                        .unwrap_or_default();
                    (inst.name.clone(), inst.family_name.clone(), loc)
                })
                .collect()
        })
        .unwrap_or_default();
    let working_instances: Vec<(String, Option<String>, CoordMap)> = ds
        .instances()
        .iter()
        .map(|inst| {
            let user_loc = canonical_location_to_user_map(&inst.location, ds, Some(axes_doc));
            let family = inst
                .family_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .filter(|name| name != original_doc.font.family_name.primary());
            (inst.display_name().to_owned(), family, user_loc)
        })
        .collect();
    let working_instance_sigs: Vec<InstanceSignature> = working_instances
        .iter()
        .map(|(name, family, loc)| {
            (
                name.clone(),
                family.clone(),
                coord_key(&fill_defaults(Some(axes_doc), loc)),
            )
        })
        .collect();

    if working_instance_sigs != orig_instance_sigs {
        let old_by_name: BTreeMap<String, NamedInstance> = axes_doc
            .instances
            .drain(..)
            .map(|inst| (inst.name.clone(), inst))
            .collect();
        axes_doc.instances = working_instances
            .into_iter()
            .map(|(name, family_name, user_loc)| {
                let glyph_swaps = old_by_name
                    .get(&name)
                    .map_or_else(BTreeMap::new, |prev| prev.glyph_swaps.clone());
                NamedInstance {
                    name,
                    family_name,
                    at: location_spec_for(&user_loc, Some(axes_doc)),
                    glyph_swaps,
                }
            })
            .collect();
    }
}

fn prune_resolved_proposals(
    glyph_name: &str,
    glyph: &mut Glyph,
    axes_doc: Option<&AxesDocument>,
    project: &Project,
    working_masters: &[WorkingMaster],
) {
    if glyph.proposals.is_empty() {
        return;
    }
    glyph.proposals.retain(|proposal_id, proposal| {
        let target_loc = if proposal.target == "origin" {
            glyph
                .origin
                .at
                .resolve(axes_doc)
                .ok()
                .map(|loc| fill_defaults(axes_doc, &loc))
        } else {
            glyph
                .samples
                .iter()
                .find(|sample| sample.id == proposal.target)
                .or(proposal.sample.as_ref())
                .and_then(|sample| sample.at.resolve(axes_doc).ok())
                .map(|loc| fill_defaults(axes_doc, &loc))
        };
        let Some(target_loc) = target_loc else {
            return true;
        };
        let target_key = coord_key(&target_loc);
        let target_master = working_masters
            .iter()
            .find(|master| coord_key(&master.user_loc) == target_key)
            .or_else(|| {
                (proposal.target == "origin" && working_masters.len() == 1)
                    .then(|| &working_masters[0])
            });
        let Some(target_master) = target_master else {
            return true;
        };
        let task_name = sanitize_proposal_task(proposal_id);
        let proposal_layer = LayerId {
            source: target_master.source_id,
            name: crate::font::proposal::layer_name(&task_name),
        };
        project
            .document_layer(glyph_name, &proposal_layer)
            .is_some()
    });
}

fn collect_working_masters(
    project: &Project,
    axes_doc: Option<&AxesDocument>,
) -> Result<Vec<WorkingMaster>, String> {
    let mut masters = Vec::new();
    if let Some(ds) = project.document_designspace() {
        for source in ds.sources() {
            let user_loc = canonical_location_to_user_map(&source.location, ds, axes_doc);
            masters.push(WorkingMaster {
                source_id: source.id(),
                layer_id: source.default_layer.clone(),
                user_loc,
                label: source.display_name().to_owned(),
            });
        }
    } else {
        let source = project
            .document_sources()
            .next()
            .ok_or("working copy has no UFO sources")?;
        let user_loc = axes_doc
            .map(AxesDocument::default_location)
            .unwrap_or_default();
        masters.push(WorkingMaster {
            source_id: source.id(),
            layer_id: source.default_layer(),
            user_loc,
            label: source.name().to_owned(),
        });
    }
    Ok(masters)
}

fn canonical_location_to_user_map(
    location: &CanonicalLocation,
    ds: &CanonicalDesignspace,
    axes_doc: Option<&AxesDocument>,
) -> CoordMap {
    let mut user_loc = axes_doc
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    for axis in ds.axes() {
        let design_val = location.design(axis);
        let user_val = axis.coordinates.design_to_user(design_val);
        user_loc.insert(axis.coordinates.tag.clone(), clean_f64(user_val));
    }
    user_loc
}

pub(super) fn fill_defaults(axes: Option<&AxesDocument>, loc: &CoordMap) -> CoordMap {
    let mut out = axes.map(AxesDocument::default_location).unwrap_or_default();
    for (tag, value) in loc {
        out.insert(tag.clone(), *value);
    }
    out
}

pub(super) fn coord_key(loc: &CoordMap) -> Vec<(String, i64)> {
    loc.iter()
        .map(|(tag, value)| (tag.clone(), (value * 10_000.0).round() as i64))
        .collect()
}

pub(super) fn clean_f64(value: f64) -> f64 {
    let rounded = (value * 10_000.0).round() / 10_000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn clean_pt(point: [f64; 2]) -> [f64; 2] {
    [clean_f64(point[0]), clean_f64(point[1])]
}

fn pt_xy(point: PointView<'_>) -> [f64; 2] {
    let position = point.position();
    [clean_f64(position.x), clean_f64(position.y)]
}

fn close_f64(left: f64, right: f64, tolerance: f64) -> bool {
    (left - right).abs() <= tolerance
}

fn location_spec_for(user_loc: &CoordMap, axes: Option<&AxesDocument>) -> LocationSpec {
    if let Some(axes_doc) = axes {
        let target_key = coord_key(&fill_defaults(Some(axes_doc), user_loc));
        for (name, bookmark) in &axes_doc.bookmarks {
            let bookmark_key = coord_key(&fill_defaults(Some(axes_doc), &bookmark.at));
            if bookmark_key == target_key {
                return LocationSpec::Bookmark(format!("@{name}"));
            }
        }
    }
    LocationSpec::Coords(
        user_loc
            .iter()
            .map(|(tag, value)| (tag.clone(), clean_f64(*value)))
            .collect(),
    )
}

fn sanitize_identifier(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn anchors_from_layer(layer: LayerView<'_>) -> BTreeMap<String, [f64; 2]> {
    let mut anchors = BTreeMap::new();
    for anchor in layer.anchors() {
        if anchor.name().is_empty() {
            continue;
        }
        let pos = anchor.position();
        anchors.insert(
            anchor.name().to_owned(),
            [clean_f64(pos.x), clean_f64(pos.y)],
        );
    }
    anchors
}

fn anchors_close(left: &BTreeMap<String, [f64; 2]>, right: &BTreeMap<String, [f64; 2]>) -> bool {
    left.len() == right.len()
        && left.iter().all(|(name, pos)| {
            right.get(name).is_some_and(|other| {
                close_f64(pos[0], other[0], 1e-4) && close_f64(pos[1], other[1], 1e-4)
            })
        })
}

fn components_close(layer: LayerView<'_>, expected: &[VarcComponent]) -> bool {
    let actual: Vec<_> = layer.components().collect();
    if actual.len() != expected.len() {
        return false;
    }
    actual.iter().zip(expected).all(|(comp, orig)| {
        let a = comp.transform().as_coeffs();
        let b = orig.to_affine();
        comp.reference() == orig.base
            && a.iter().zip(b.iter()).all(|(x, y)| close_f64(*x, *y, 1e-5))
    })
}

fn varc_component_from_coeffs(
    id: String,
    base: String,
    coeffs: [f64; 6],
    location: CoordMap,
    glyf_flags: Vec<String>,
) -> VarcComponent {
    let cleaned = [
        clean_f64(coeffs[0]),
        clean_f64(coeffs[1]),
        clean_f64(coeffs[2]),
        clean_f64(coeffs[3]),
        clean_f64(coeffs[4]),
        clean_f64(coeffs[5]),
    ];
    let is_pure_translate = close_f64(cleaned[0], 1.0, 1e-6)
        && close_f64(cleaned[1], 0.0, 1e-6)
        && close_f64(cleaned[2], 0.0, 1e-6)
        && close_f64(cleaned[3], 1.0, 1e-6);
    VarcComponent {
        id,
        base,
        translate: [cleaned[4], cleaned[5]],
        rotate: 0.0,
        scale: [1.0, 1.0],
        skew: [0.0, 0.0],
        center: [0.0, 0.0],
        affine: (!is_pure_translate).then_some(cleaned),
        location,
        glyf_flags,
    }
}

fn update_origin_components(
    layer: LayerView<'_>,
    existing: &[VarcComponent],
) -> Vec<VarcComponent> {
    let mut used_ids = BTreeSet::new();
    layer
        .components()
        .enumerate()
        .map(|(idx, comp)| {
            let matched = existing
                .get(idx)
                .filter(|orig| orig.base == comp.reference());
            let base_id = matched.map_or_else(|| format!("comp{idx}"), |orig| orig.id.clone());
            let mut id = base_id.clone();
            let mut counter = 1_usize;
            while !used_ids.insert(id.clone()) {
                id = format!("{base_id}_{counter}");
                counter += 1;
            }
            let location = matched.map_or_else(BTreeMap::new, |orig| orig.location.clone());
            let glyf_flags = matched.map_or_else(Vec::new, |orig| orig.glyf_flags.clone());
            varc_component_from_coeffs(
                id,
                comp.reference().to_owned(),
                comp.transform().as_coeffs(),
                location,
                glyf_flags,
            )
        })
        .collect()
}

fn sample_components_from_layer(
    layer: LayerView<'_>,
    origin_components: &[VarcComponent],
    existing_overrides: Option<&BTreeMap<String, VarcComponent>>,
) -> BTreeMap<String, VarcComponent> {
    let mut overrides = BTreeMap::new();
    for (comp_view, orig) in layer.components().zip(origin_components) {
        if comp_view.reference() != orig.base {
            continue;
        }
        let coeffs = comp_view.transform().as_coeffs();
        let orig_coeffs = orig.to_affine();
        if coeffs
            .iter()
            .zip(orig_coeffs.iter())
            .any(|(left, right)| !close_f64(*left, *right, 1e-5))
        {
            let existing = existing_overrides.and_then(|map| map.get(&orig.id));
            let location = existing
                .filter(|comp| !comp.location.is_empty())
                .map_or_else(|| orig.location.clone(), |comp| comp.location.clone());
            let glyf_flags = existing
                .filter(|comp| !comp.glyf_flags.is_empty())
                .map_or_else(|| orig.glyf_flags.clone(), |comp| comp.glyf_flags.clone());
            overrides.insert(
                orig.id.clone(),
                varc_component_from_coeffs(
                    orig.id.clone(),
                    orig.base.clone(),
                    coeffs,
                    location,
                    glyf_flags,
                ),
            );
        }
    }
    overrides
}

fn lilufo_cap_to_effects(cap: LilufoStrokeCap) -> StrokeCap {
    match cap {
        LilufoStrokeCap::Butt => StrokeCap::Butt,
        LilufoStrokeCap::Round => StrokeCap::Round,
        LilufoStrokeCap::Square => StrokeCap::Square,
    }
}

fn effects_cap_to_lilufo(cap: StrokeCap) -> LilufoStrokeCap {
    match cap {
        StrokeCap::Butt => LilufoStrokeCap::Butt,
        StrokeCap::Round => LilufoStrokeCap::Round,
        StrokeCap::Square => LilufoStrokeCap::Square,
    }
}

fn lilufo_join_to_effects(join: LilufoStrokeJoin) -> StrokeJoin {
    match join {
        LilufoStrokeJoin::Round => StrokeJoin::Round,
        LilufoStrokeJoin::Miter => StrokeJoin::Miter,
        LilufoStrokeJoin::Bevel => StrokeJoin::Bevel,
    }
}

fn effects_join_to_lilufo(join: StrokeJoin) -> LilufoStrokeJoin {
    match join {
        StrokeJoin::Round => LilufoStrokeJoin::Round,
        StrokeJoin::Miter => LilufoStrokeJoin::Miter,
        StrokeJoin::Bevel => LilufoStrokeJoin::Bevel,
    }
}

fn lilufo_default_stroke_to_model(spec: &LilufoStrokeSpec) -> Option<DefaultStrokeSpec> {
    let resolved = spec.resolve(None)?;
    Some(DefaultStrokeSpec {
        width: resolved.width,
        height: ((resolved.height - resolved.width).abs() > 1e-6).then_some(resolved.height),
        angle: resolved.angle,
        position: resolved.position,
        start_cap: lilufo_cap_to_effects(resolved.start_cap),
        end_cap: lilufo_cap_to_effects(resolved.end_cap),
        join: lilufo_join_to_effects(resolved.join),
        miter_limit: resolved.miter_limit,
        remove_overlap: resolved.remove_overlap,
    })
}

fn model_default_stroke_to_lilufo(spec: &DefaultStrokeSpec) -> LilufoStrokeSpec {
    let same_cap = spec.start_cap == spec.end_cap;
    LilufoStrokeSpec {
        inherit: false,
        width: Some(clean_f64(spec.width)),
        height: spec
            .height
            .filter(|&h| (h - spec.width).abs() > 1e-6)
            .map(clean_f64),
        angle: (spec.angle.abs() > 1e-6).then(|| clean_f64(spec.angle)),
        position: (spec.position.abs() > 1e-6).then(|| clean_f64(spec.position)),
        start_cap: (!same_cap).then(|| effects_cap_to_lilufo(spec.start_cap)),
        end_cap: (!same_cap).then(|| effects_cap_to_lilufo(spec.end_cap)),
        cap: same_cap.then(|| effects_cap_to_lilufo(spec.start_cap)),
        join: Some(effects_join_to_lilufo(spec.join)),
        miter_limit: ((spec.miter_limit - 4.0).abs() > 1e-6).then(|| clean_f64(spec.miter_limit)),
        remove_overlap: Some(spec.remove_overlap),
    }
}

fn lilufo_contour_stroke_to_model(contour_index: usize, spec: &LilufoStrokeSpec) -> ContourStroke {
    let fallback_cap = spec.cap.map(lilufo_cap_to_effects);
    ContourStroke {
        contour_index,
        inherit: spec.inherit,
        width: spec.width,
        height: spec.height,
        angle: spec.angle,
        position: spec.position,
        start_cap: spec.start_cap.map(lilufo_cap_to_effects).or(fallback_cap),
        end_cap: spec.end_cap.map(lilufo_cap_to_effects).or(fallback_cap),
        join: spec.join.map(lilufo_join_to_effects),
        miter_limit: spec.miter_limit,
        remove_overlap: spec.remove_overlap,
    }
}

fn model_contour_stroke_to_lilufo(item: &ContourStroke) -> LilufoStrokeSpec {
    let same_cap = item.start_cap == item.end_cap;
    LilufoStrokeSpec {
        inherit: item.inherit,
        width: item.width.map(clean_f64),
        height: item.height.map(clean_f64),
        angle: item.angle.map(clean_f64),
        position: item.position.map(clean_f64),
        start_cap: (!same_cap)
            .then_some(item.start_cap)
            .flatten()
            .map(effects_cap_to_lilufo),
        end_cap: (!same_cap)
            .then_some(item.end_cap)
            .flatten()
            .map(effects_cap_to_lilufo),
        cap: if same_cap {
            item.start_cap.map(effects_cap_to_lilufo)
        } else {
            None
        },
        join: item.join.map(effects_join_to_lilufo),
        miter_limit: item.miter_limit.map(clean_f64),
        remove_overlap: item.remove_overlap,
    }
}

fn bridge_lilufo_strokes_into_project(
    doc: &lilufo::Document,
    style_key: Option<&str>,
    project: &mut Project,
) -> Result<(), String> {
    let eval_doc = strip_base_variants(doc, style_key);
    let Some((_, _, _, glyphs)) = style_entry_for(&eval_doc, style_key) else {
        return Ok(());
    };
    let axes_doc = active_axes_for_style(&eval_doc, style_key);
    let working_masters = collect_working_masters(project, axes_doc)?;
    let default_loc = axes_doc
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let default_key = coord_key(&fill_defaults(axes_doc, &default_loc));

    for (glyph_name, glyph) in glyphs {
        let exported_contours: Vec<&Contour> = glyph
            .origin
            .contours
            .iter()
            .filter(|contour| !is_open_helper_contour(contour))
            .collect();
        if !exported_contours
            .iter()
            .any(|contour| contour.stroke.is_some())
        {
            continue;
        }
        for master in &working_masters {
            let master_key = coord_key(&fill_defaults(axes_doc, &master.user_loc));
            let is_origin = master_key == default_key;
            let eval = if is_origin {
                None
            } else {
                lilufo::evaluate_glyph(&eval_doc, style_key, glyph_name, &master.user_loc).ok()
            };
            let mut items = Vec::new();
            for (c_idx, contour) in exported_contours.iter().enumerate() {
                let Some(spec) = &contour.stroke else {
                    continue;
                };
                if is_origin {
                    items.push(lilufo_contour_stroke_to_model(c_idx, spec));
                } else if let Some(resolved) = eval.as_ref().and_then(|e| {
                    e.contours
                        .iter()
                        .find(|ec| ec.id == contour.id)
                        .and_then(|ec| ec.stroke)
                }) {
                    items.push(ContourStroke {
                        contour_index: c_idx,
                        inherit: false,
                        width: Some(resolved.width),
                        height: ((resolved.height - resolved.width).abs() > 1e-6)
                            .then_some(resolved.height),
                        angle: (resolved.angle.abs() > 1e-6).then_some(resolved.angle),
                        position: (resolved.position.abs() > 1e-6).then_some(resolved.position),
                        start_cap: Some(lilufo_cap_to_effects(resolved.start_cap)),
                        end_cap: Some(lilufo_cap_to_effects(resolved.end_cap)),
                        join: Some(lilufo_join_to_effects(resolved.join)),
                        miter_limit: ((resolved.miter_limit - 4.0).abs() > 1e-6)
                            .then_some(resolved.miter_limit),
                        remove_overlap: Some(resolved.remove_overlap),
                    });
                } else {
                    items.push(lilufo_contour_stroke_to_model(c_idx, spec));
                }
            }
            if !items.is_empty() {
                project.install_initial_contour_strokes(glyph_name, &master.layer_id, &items);
            }
        }
    }
    Ok(())
}

pub(super) fn is_open_helper_contour(contour: &Contour) -> bool {
    contour.stroke.is_none()
        && (contour.role == ContourRole::Open || contour.winding == Winding::Open)
}

fn is_reserved_node_id(id: &str) -> bool {
    matches!(id, "Z" | "ZC" | "ZQ")
}

type ExpectedUfoPoints = (bool, Vec<([f64; 2], LayerPointType, bool)>);

fn expected_ufo_points_for_contour(
    contour: &Contour,
    rows: &BTreeMap<String, Vec<[f64; 2]>>,
) -> Option<ExpectedUfoPoints> {
    if contour.segments.is_empty() {
        return Some((true, Vec::new()));
    }
    let is_closed = matches!(
        contour.segments.last(),
        Some(
            Segment::Close
                | Segment::CloseCubic { .. }
                | Segment::CloseQuad { .. }
                | Segment::QuadRing { .. }
        )
    );
    let close_type = match contour.segments.last() {
        Some(Segment::Close) => LayerPointType::Line,
        Some(Segment::CloseCubic { .. }) => LayerPointType::Curve,
        Some(Segment::CloseQuad { .. }) => LayerPointType::QCurve,
        _ => LayerPointType::Move,
    };

    let mut points = Vec::new();
    for seg in &contour.segments {
        let smooth = seg
            .attrs()
            .and_then(|attrs| attrs.smooth)
            .is_some_and(|kind| matches!(kind, SmoothKind::G1 | SmoothKind::G2));
        match seg {
            Segment::Move { id, .. } => {
                let pt = *rows.get(id)?.first()?;
                points.push((pt, close_type, smooth));
            }
            Segment::Line { id, .. } | Segment::Hyper { id, .. } => {
                let pt = *rows.get(id)?.first()?;
                points.push((pt, LayerPointType::Line, smooth));
            }
            Segment::Cubic { id, .. } => {
                let pts = rows.get(id)?;
                if pts.len() != 3 {
                    return None;
                }
                points.push((pts[0], LayerPointType::OffCurve, false));
                points.push((pts[1], LayerPointType::OffCurve, false));
                points.push((pts[2], LayerPointType::Curve, smooth));
            }
            Segment::Quad { id, .. } => {
                let pts = rows.get(id)?;
                let (&end, controls) = pts.split_last()?;
                for &ctrl in controls {
                    points.push((ctrl, LayerPointType::OffCurve, false));
                }
                points.push((end, LayerPointType::QCurve, smooth));
            }
            Segment::Close => {}
            Segment::CloseCubic { .. } | Segment::CloseQuad { .. } => {
                if let Some(pts) = rows.get("Z") {
                    for &ctrl in pts {
                        points.push((ctrl, LayerPointType::OffCurve, false));
                    }
                }
            }
            Segment::QuadRing { id, .. } => {
                for &ctrl in rows.get(id)? {
                    points.push((ctrl, LayerPointType::OffCurve, false));
                }
            }
        }
    }
    Some((is_closed, points))
}

fn contours_match_evaluated(
    layer: LayerView<'_>,
    origin_contours: &[Contour],
    eval: &lilufo::EvaluatedGlyph,
) -> bool {
    let actual_contours: Vec<_> = layer.contours().collect();
    let exported_origin: Vec<&Contour> = origin_contours
        .iter()
        .filter(|contour| !is_open_helper_contour(contour))
        .collect();
    if actual_contours.len() != exported_origin.len() {
        return false;
    }
    for (actual, orig) in actual_contours.iter().zip(exported_origin) {
        let Some(rows) = eval.contour_rows.get(&orig.id) else {
            return false;
        };
        let Some((expected_closed, expected_points)) = expected_ufo_points_for_contour(orig, rows)
        else {
            return false;
        };
        if actual.is_closed() != expected_closed {
            return false;
        }
        let actual_points: Vec<_> = actual.points().collect();
        if actual_points.len() != expected_points.len() {
            return false;
        }
        for (pt, (exp_xy, exp_type, exp_smooth)) in actual_points.iter().zip(&expected_points) {
            let pos = pt.position();
            if !close_f64(pos.x, exp_xy[0], 1e-4)
                || !close_f64(pos.y, exp_xy[1], 1e-4)
                || pt.point_type() != *exp_type
            {
                return false;
            }
            if *exp_type != LayerPointType::OffCurve && pt.is_smooth() != *exp_smooth {
                return false;
            }
        }
    }
    true
}

fn opt_f64_close(a: Option<f64>, b: Option<f64>, tol: f64) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => close_f64(x, y, tol),
        (None, None) => true,
        _ => false,
    }
}

fn contour_stroke_matches_model(a: &ContourStroke, b: &ContourStroke) -> bool {
    a.inherit == b.inherit
        && opt_f64_close(a.width, b.width, 1e-4)
        && opt_f64_close(a.height, b.height, 1e-4)
        && opt_f64_close(a.angle, b.angle, 1e-4)
        && opt_f64_close(a.position, b.position, 1e-4)
        && a.start_cap == b.start_cap
        && a.end_cap == b.end_cap
        && a.join == b.join
        && opt_f64_close(a.miter_limit, b.miter_limit, 1e-4)
        && a.remove_overlap == b.remove_overlap
}

fn strokes_match_evaluated(
    layer: LayerView<'_>,
    default_stroke: Option<&DefaultStrokeSpec>,
    origin_contours: &[Contour],
    eval: &lilufo::EvaluatedGlyph,
    is_origin: bool,
) -> bool {
    let actual_strokes: BTreeMap<usize, ContourStroke> = layer
        .contour_strokes()
        .into_iter()
        .map(|item| (item.contour_index, item))
        .collect();
    let exported_origin: Vec<&Contour> = origin_contours
        .iter()
        .filter(|contour| !is_open_helper_contour(contour))
        .collect();
    if actual_strokes
        .keys()
        .any(|&idx| idx >= exported_origin.len())
    {
        return false;
    }
    for (c_idx, orig) in exported_origin.iter().enumerate() {
        let actual = actual_strokes.get(&c_idx);
        if is_origin {
            let expected = orig
                .stroke
                .as_ref()
                .map(|spec| lilufo_contour_stroke_to_model(c_idx, spec));
            match (actual, expected.as_ref()) {
                (None, None) => {}
                (Some(a), Some(e)) if contour_stroke_matches_model(a, e) => {}
                _ => return false,
            }
        } else {
            let actual_resolved = actual.and_then(|item| item.resolve(default_stroke));
            let expected_resolved = eval
                .contours
                .iter()
                .find(|ec| ec.id == orig.id)
                .and_then(|ec| ec.stroke);
            match (actual_resolved, expected_resolved) {
                (None, None) => {}
                (Some(a), Some(e)) => {
                    if !close_f64(a.width, e.width, 1e-4)
                        || !close_f64(a.height, e.height, 1e-4)
                        || !close_f64(a.angle, e.angle, 1e-4)
                        || !close_f64(a.position, e.position, 1e-4)
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
    true
}

fn extract_sample_stroke_overrides(
    layer: LayerView<'_>,
    default_stroke: Option<&DefaultStrokeSpec>,
    origin_contours: &[Contour],
) -> BTreeMap<String, ContourStrokeOverride> {
    let mut out = BTreeMap::new();
    let layer_strokes: BTreeMap<usize, ContourStroke> = layer
        .contour_strokes()
        .into_iter()
        .map(|item| (item.contour_index, item))
        .collect();
    if layer_strokes.is_empty() {
        return out;
    }
    let style_resolved =
        default_stroke.and_then(|spec| model_default_stroke_to_lilufo(spec).resolve(None));
    let exported_origin: Vec<&Contour> = origin_contours
        .iter()
        .filter(|contour| !is_open_helper_contour(contour))
        .collect();
    for (c_idx, orig) in exported_origin.iter().enumerate() {
        let Some(actual) = layer_strokes
            .get(&c_idx)
            .and_then(|item| item.resolve(default_stroke))
        else {
            continue;
        };
        let orig_resolved = orig
            .stroke
            .as_ref()
            .and_then(|spec| spec.resolve(style_resolved.as_ref()));
        let differs = match orig_resolved {
            Some(base) => {
                !close_f64(actual.width, base.width, 1e-4)
                    || !close_f64(actual.height, base.height, 1e-4)
                    || !close_f64(actual.angle, base.angle, 1e-4)
                    || !close_f64(actual.position, base.position, 1e-4)
            }
            None => true,
        };
        if differs {
            let width = clean_f64(actual.width);
            let height = ((actual.height - actual.width).abs() > 1e-4
                || orig_resolved.is_some_and(|b| (b.height - b.width).abs() > 1e-4))
            .then(|| clean_f64(actual.height));
            let angle = (actual.angle.abs() > 1e-4
                || orig_resolved.is_some_and(|b| b.angle.abs() > 1e-4))
            .then(|| clean_f64(actual.angle));
            let position = (actual.position.abs() > 1e-4
                || orig_resolved.is_some_and(|b| b.position.abs() > 1e-4))
            .then(|| clean_f64(actual.position));
            out.insert(
                orig.id.clone(),
                ContourStrokeOverride {
                    width: Some(width),
                    height,
                    angle,
                    position,
                },
            );
        }
    }
    out
}

fn layer_matches_evaluated(
    layer: LayerView<'_>,
    default_stroke: Option<&DefaultStrokeSpec>,
    origin_contours: &[Contour],
    eval: &lilufo::EvaluatedGlyph,
    is_origin: bool,
) -> bool {
    close_f64(layer.width(), eval.width, 1e-5)
        && anchors_close(&anchors_from_layer(layer), &eval.anchors)
        && components_close(layer, &eval.components)
        && contours_match_evaluated(layer, origin_contours, eval)
        && strokes_match_evaluated(layer, default_stroke, origin_contours, eval, is_origin)
}

fn inferred_winding(contour: ContourView<'_>) -> Winding {
    if !contour.is_closed() {
        return Winding::Open;
    }
    let pts: Vec<_> = contour.points().map(|pt| pt.position()).collect();
    if pts.len() < 3 {
        return Winding::Ccw;
    }
    let mut area2 = 0.0_f64;
    for index in 0..pts.len() {
        let a = pts[index];
        let b = pts[(index + 1) % pts.len()];
        area2 += a.x * b.y - b.x * a.y;
    }
    if area2 < -1e-6 {
        Winding::Cw
    } else {
        Winding::Ccw
    }
}

fn segments_from_contour(
    ufo_contour: ContourView<'_>,
    contour_id: &str,
    matched_existing: Option<&Contour>,
) -> Vec<Segment> {
    let mut pts: Vec<PointView<'_>> = ufo_contour.points().collect();
    if pts.is_empty() {
        return Vec::new();
    }
    if pts
        .iter()
        .all(|pt| pt.point_type() == LayerPointType::OffCurve)
    {
        let ring_id = matched_existing
            .and_then(|orig| orig.segments.first())
            .and_then(|seg| match seg {
                Segment::QuadRing { id, .. } => Some(id.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "ring0".to_owned());
        return vec![Segment::QuadRing {
            id: ring_id,
            controls: pts.iter().map(|pt| pt_xy(*pt)).collect(),
        }];
    }

    if ufo_contour.is_closed() {
        let first_on = pts
            .iter()
            .position(|pt| pt.point_type() != LayerPointType::OffCurve)
            .unwrap_or(0);
        pts.rotate_left(first_on);
    }

    let orig_on_curve: Vec<&Segment> = matched_existing
        .map(|orig| {
            orig.segments
                .iter()
                .filter(|seg| seg.on_curve().is_some())
                .collect()
        })
        .unwrap_or_default();
    let prefix = format!("{contour_id}.");
    let mut used_ids = BTreeSet::new();

    let mut resolve_node = |pt: PointView<'_>, rank: usize| -> (String, Option<NodeAttrs>, bool) {
        let raw_id = pt
            .source_identifier()
            .and_then(|ident| {
                ident
                    .strip_prefix(&prefix)
                    .or_else(|| ident.rsplit_once('.').map(|(_, suffix)| suffix))
                    .or(Some(ident))
            })
            .filter(|candidate| !candidate.is_empty() && !is_reserved_node_id(candidate))
            .map(str::to_owned)
            .or_else(|| {
                orig_on_curve
                    .get(rank)
                    .and_then(|seg| seg.on_curve())
                    .filter(|(id, _)| !is_reserved_node_id(id))
                    .map(|(id, _)| id.to_owned())
            })
            .unwrap_or_else(|| format!("p{rank}"));

        let mut node_id = raw_id.clone();
        let mut suffix = 1_usize;
        while is_reserved_node_id(&node_id) || !used_ids.insert(node_id.clone()) {
            node_id = format!("{raw_id}_{suffix}");
            suffix += 1;
        }

        let orig_seg = matched_existing.and_then(|orig| {
            orig.segments
                .iter()
                .find(|seg| seg.on_curve().is_some_and(|(id, _)| id == node_id))
        });
        let was_hyper = matches!(orig_seg, Some(Segment::Hyper { .. }));
        let orig_attrs = orig_seg.and_then(Segment::attrs);
        let smooth = if pt.is_smooth() {
            Some(
                orig_attrs
                    .and_then(|attrs| attrs.smooth)
                    .filter(|kind| matches!(kind, SmoothKind::G1 | SmoothKind::G2))
                    .unwrap_or(SmoothKind::G1),
            )
        } else {
            None
        };
        let tangent = orig_attrs.and_then(|attrs| attrs.tangent);
        let attrs =
            (smooth.is_some() || tangent.is_some()).then_some(NodeAttrs { smooth, tangent });
        (node_id, attrs, was_hyper)
    };

    let mut segments = Vec::new();
    let (first_id, first_attrs, _) = resolve_node(pts[0], 0);
    segments.push(Segment::Move {
        id: first_id,
        to: pt_xy(pts[0]),
        attrs: first_attrs,
    });

    let mut on_curve_rank = 1_usize;
    let mut pending_off: Vec<[f64; 2]> = Vec::new();
    for &pt in &pts[1..] {
        if pt.point_type() == LayerPointType::OffCurve {
            pending_off.push(pt_xy(pt));
            continue;
        }
        let (node_id, attrs, was_hyper) = resolve_node(pt, on_curve_rank);
        on_curve_rank += 1;
        let to = pt_xy(pt);
        match pt.point_type() {
            LayerPointType::Line | LayerPointType::Move => {
                pending_off.clear();
                if ufo_contour.is_hyper() || was_hyper {
                    segments.push(Segment::Hyper {
                        id: node_id,
                        to,
                        attrs,
                    });
                } else {
                    segments.push(Segment::Line {
                        id: node_id,
                        to,
                        attrs,
                    });
                }
            }
            LayerPointType::Curve => {
                if pending_off.len() == 2 {
                    segments.push(Segment::Cubic {
                        id: node_id,
                        c1: pending_off[0],
                        c2: pending_off[1],
                        to,
                        attrs,
                    });
                } else if pending_off.is_empty() {
                    segments.push(Segment::Line {
                        id: node_id,
                        to,
                        attrs,
                    });
                } else {
                    segments.push(Segment::Quad {
                        id: node_id,
                        controls: std::mem::take(&mut pending_off),
                        to,
                        attrs,
                    });
                }
                pending_off.clear();
            }
            LayerPointType::QCurve => {
                if pending_off.is_empty() {
                    segments.push(Segment::Line {
                        id: node_id,
                        to,
                        attrs,
                    });
                } else {
                    segments.push(Segment::Quad {
                        id: node_id,
                        controls: std::mem::take(&mut pending_off),
                        to,
                        attrs,
                    });
                }
                pending_off.clear();
            }
            LayerPointType::OffCurve => {}
        }
    }

    if ufo_contour.is_closed() {
        let close = if pending_off.is_empty() {
            Segment::Close
        } else if pts[0].point_type() == LayerPointType::Curve && pending_off.len() == 2 {
            Segment::CloseCubic {
                c1: pending_off[0],
                c2: pending_off[1],
            }
        } else {
            Segment::CloseQuad {
                controls: pending_off,
            }
        };
        segments.push(close);
    }
    segments
}

fn contours_from_layer(layer: LayerView<'_>, existing: &[Contour]) -> Vec<Contour> {
    let existing_exported: Vec<&Contour> = existing
        .iter()
        .filter(|contour| !is_open_helper_contour(contour))
        .collect();
    let preserved_open: Vec<Contour> = existing
        .iter()
        .filter(|contour| is_open_helper_contour(contour))
        .cloned()
        .collect();
    let mut used_ids: BTreeSet<String> = preserved_open
        .iter()
        .map(|contour| contour.id.clone())
        .collect();
    let layer_strokes: BTreeMap<usize, ContourStroke> = layer
        .contour_strokes()
        .into_iter()
        .map(|item| (item.contour_index, item))
        .collect();
    let mut out: Vec<Contour> = layer
        .contours()
        .enumerate()
        .map(|(c_idx, ufo_contour)| {
            let matched = ufo_contour
                .source_identifier()
                .and_then(|ident| {
                    existing_exported
                        .iter()
                        .copied()
                        .find(|orig| orig.id == ident)
                })
                .or_else(|| existing_exported.get(c_idx).copied());
            let base_id = matched
                .map(|orig| orig.id.as_str())
                .or_else(|| ufo_contour.source_identifier())
                .filter(|candidate| !candidate.is_empty())
                .map_or_else(|| format!("c{c_idx}"), str::to_owned);
            let mut contour_id = base_id.clone();
            let mut suffix = 1_usize;
            while !used_ids.insert(contour_id.clone()) {
                contour_id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            let segments = segments_from_contour(ufo_contour, &contour_id, matched);
            let winding = inferred_winding(ufo_contour);
            let (role, parent) = match matched {
                Some(orig) if ufo_contour.is_closed() == (orig.role != ContourRole::Open) => {
                    (orig.role, orig.parent.clone())
                }
                _ if ufo_contour.is_closed() => (ContourRole::Outer, None),
                _ => (ContourRole::Open, None),
            };
            let stroke = layer_strokes
                .get(&c_idx)
                .map(model_contour_stroke_to_lilufo);
            Contour {
                id: contour_id,
                role,
                parent,
                winding,
                stroke,
                segments,
            }
        })
        .collect();
    out.extend(preserved_open);
    out
}

type SampleContourRows = BTreeMap<String, BTreeMap<String, Vec<[f64; 2]>>>;
type ContourTopologySignature = Vec<(String, Vec<(Option<String>, usize)>)>;

fn origin_rows_for_contour(contour: &Contour) -> BTreeMap<String, Vec<[f64; 2]>> {
    let mut rows = BTreeMap::new();
    for seg in &contour.segments {
        if let Some(key) = seg.sample_key() {
            rows.insert(key.to_owned(), seg.coords());
        }
    }
    rows
}

fn extract_sample_contour_rows(
    glyph_name: &str,
    layer: LayerView<'_>,
    origin_contours: &[Contour],
    existing_sample_contours: Option<&SampleContourRows>,
) -> Result<SampleContourRows, String> {
    let ufo_contours: Vec<_> = layer.contours().collect();
    let exported_origin: Vec<&Contour> = origin_contours
        .iter()
        .filter(|contour| !is_open_helper_contour(contour))
        .collect();
    if ufo_contours.len() != exported_origin.len() {
        return Err(format!(
            "glyph {glyph_name:?} has {} contour(s) in variation master, expected {}",
            ufo_contours.len(),
            exported_origin.len()
        ));
    }
    let mut result = BTreeMap::new();
    for (orig_contour, ufo_contour) in exported_origin.into_iter().zip(ufo_contours) {
        let sample_segments =
            segments_from_contour(ufo_contour, &orig_contour.id, Some(orig_contour));
        if sample_segments.len() != orig_contour.segments.len() {
            return Err(format!(
                "glyph {glyph_name:?} contour {:?} has incompatible segment count ({} vs {})",
                orig_contour.id,
                sample_segments.len(),
                orig_contour.segments.len()
            ));
        }
        let mut rows = BTreeMap::new();
        for (orig_seg, sample_seg) in orig_contour.segments.iter().zip(&sample_segments) {
            let Some(key) = orig_seg.sample_key() else {
                continue;
            };
            let coords = sample_seg.coords();
            if coords.len() != orig_seg.sample_arity() {
                return Err(format!(
                    "glyph {glyph_name:?} contour {:?} segment {key:?} has {} coordinate(s), expected {}",
                    orig_contour.id,
                    coords.len(),
                    orig_seg.sample_arity()
                ));
            }
            rows.insert(key.to_owned(), coords);
        }
        result.insert(orig_contour.id.clone(), rows);
    }
    for open_contour in origin_contours
        .iter()
        .filter(|contour| is_open_helper_contour(contour))
    {
        let rows = existing_sample_contours
            .and_then(|existing| existing.get(&open_contour.id))
            .cloned()
            .unwrap_or_else(|| origin_rows_for_contour(open_contour));
        result.insert(open_contour.id.clone(), rows);
    }
    Ok(result)
}

fn contour_topology_signature(contours: &[Contour]) -> ContourTopologySignature {
    contours
        .iter()
        .map(|contour| {
            let segs = contour
                .segments
                .iter()
                .map(|seg| (seg.sample_key().map(str::to_owned), seg.sample_arity()))
                .collect();
            (contour.id.clone(), segs)
        })
        .collect()
}

fn update_glyph_unicodes(layer: LayerView<'_>, existing: &mut Vec<String>) {
    let working_cps: Vec<u32> = layer.codepoints().map(u32::from).collect();
    let existing_cps: Vec<u32> = existing
        .iter()
        .filter_map(|text| {
            let hex = text
                .trim()
                .strip_prefix("U+")
                .or_else(|| text.trim().strip_prefix("u+"))
                .unwrap_or(text.trim());
            u32::from_str_radix(hex, 16).ok()
        })
        .collect();
    if working_cps != existing_cps {
        *existing = working_cps
            .into_iter()
            .map(|cp| format!("U+{cp:04X}"))
            .collect();
    }
}

fn merge_glyph_from_project(
    eval_base_doc: &lilufo::Document,
    style_key: Option<&str>,
    axes_doc: Option<&AxesDocument>,
    default_stroke: Option<&DefaultStrokeSpec>,
    project: &Project,
    working_masters: &[WorkingMaster],
    glyph_name: &str,
    glyph: &mut Glyph,
) -> Result<(), String> {
    let origin_loc = fill_defaults(axes_doc, &glyph.origin.at.resolve(axes_doc)?);
    let origin_key = coord_key(&origin_loc);
    let orig_contours_before = glyph.origin.contours.clone();
    let old_topology = contour_topology_signature(&orig_contours_before);
    let mut origin_topology_changed = false;

    if let Some(origin_master) = working_masters
        .iter()
        .find(|master| coord_key(&master.user_loc) == origin_key)
        && let Some(layer) = project.document_layer(glyph_name, &origin_master.layer_id)
    {
        update_glyph_unicodes(layer, &mut glyph.unicodes);
        glyph.mark_color = layer.mark_color().ok().flatten().map(mark_color_to_hex);
        let orig_eval = lilufo::evaluate_glyph(eval_base_doc, style_key, glyph_name, &origin_loc);
        let needs_update = match &orig_eval {
            Ok(eval) => {
                !layer_matches_evaluated(layer, default_stroke, &orig_contours_before, eval, true)
            }
            Err(_) => true,
        };
        if needs_update {
            if !close_f64(layer.width(), glyph.origin.width, 1e-6) {
                glyph.origin.width = clean_f64(layer.width());
            }
            let new_anchors = anchors_from_layer(layer);
            if !anchors_close(&new_anchors, &glyph.origin.anchors) {
                glyph.origin.anchors = new_anchors;
            }
            if !components_close(layer, &glyph.origin.components) {
                glyph.origin.components = update_origin_components(layer, &glyph.origin.components);
            }
            let contours_or_strokes_changed = match &orig_eval {
                Ok(eval) => {
                    !contours_match_evaluated(layer, &orig_contours_before, eval)
                        || !strokes_match_evaluated(
                            layer,
                            default_stroke,
                            &orig_contours_before,
                            eval,
                            true,
                        )
                }
                Err(_) => true,
            };
            if contours_or_strokes_changed {
                let updated_contours = contours_from_layer(layer, &orig_contours_before);
                origin_topology_changed =
                    contour_topology_signature(&updated_contours) != old_topology;
                glyph.origin.contours = updated_contours;
            }
        }
    }

    for master in working_masters {
        let master_key = coord_key(&master.user_loc);
        if master_key == origin_key {
            continue;
        }
        let Some(layer) = project.document_layer(glyph_name, &master.layer_id) else {
            continue;
        };
        let orig_eval =
            lilufo::evaluate_glyph(eval_base_doc, style_key, glyph_name, &master.user_loc);
        let layer_changed = match &orig_eval {
            Ok(eval) => {
                !layer_matches_evaluated(layer, default_stroke, &orig_contours_before, eval, false)
            }
            Err(_) => true,
        };

        let matching_idx = glyph.samples.iter().position(|sample| {
            sample
                .at
                .resolve(axes_doc)
                .map(|loc| coord_key(&fill_defaults(axes_doc, &loc)) == master_key)
                .unwrap_or(false)
        });

        let sample_mark_override = sample_mark_color_override(
            layer.mark_color().ok().flatten().map(mark_color_to_hex),
            glyph.mark_color.as_deref(),
        );

        if let Some(sample_idx) = matching_idx {
            let mark_color_changed = glyph.samples[sample_idx].mark_color != sample_mark_override;
            if !layer_changed && !origin_topology_changed && !mark_color_changed {
                continue;
            }
            let sample = &mut glyph.samples[sample_idx];
            sample.mark_color = sample_mark_override;
            if !layer_changed && !origin_topology_changed {
                continue;
            }
            let had_deltas = sample.deltas.is_some();
            if had_deltas {
                sample.deltas = None;
            }
            if had_deltas
                || !orig_eval
                    .as_ref()
                    .is_ok_and(|eval| close_f64(layer.width(), eval.width, 1e-6))
            {
                sample.width = Some(clean_f64(layer.width()));
            }
            let new_anchors = anchors_from_layer(layer);
            if had_deltas
                || !orig_eval
                    .as_ref()
                    .is_ok_and(|eval| anchors_close(&new_anchors, &eval.anchors))
            {
                sample.anchors = new_anchors;
            }
            if had_deltas
                || !orig_eval
                    .as_ref()
                    .is_ok_and(|eval| components_close(layer, &eval.components))
            {
                sample.components = sample_components_from_layer(
                    layer,
                    &glyph.origin.components,
                    Some(&sample.components),
                );
            }
            if had_deltas
                || origin_topology_changed
                || !orig_eval
                    .as_ref()
                    .is_ok_and(|eval| contours_match_evaluated(layer, &orig_contours_before, eval))
            {
                sample.contours = extract_sample_contour_rows(
                    glyph_name,
                    layer,
                    &glyph.origin.contours,
                    Some(&sample.contours),
                )?;
            }
            if !orig_eval.as_ref().is_ok_and(|eval| {
                strokes_match_evaluated(layer, default_stroke, &orig_contours_before, eval, false)
            }) {
                sample.strokes =
                    extract_sample_stroke_overrides(layer, default_stroke, &glyph.origin.contours);
            }
        } else if layer_changed || sample_mark_override.is_some() {
            let base_id = sanitize_identifier(&master.label, "sample");
            let mut sample_id = base_id.clone();
            let mut suffix = 1_usize;
            while glyph.samples.iter().any(|sample| sample.id == sample_id) {
                sample_id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            let contours =
                extract_sample_contour_rows(glyph_name, layer, &glyph.origin.contours, None)?;
            let strokes =
                extract_sample_stroke_overrides(layer, default_stroke, &glyph.origin.contours);
            glyph.samples.push(Sample {
                id: sample_id,
                at: location_spec_for(&master.user_loc, axes_doc),
                sha256: None,
                interpolation: SampleInterpolation::LinearPeak,
                support: BTreeMap::new(),
                width: Some(clean_f64(layer.width())),
                v_advance: None,
                anchors: anchors_from_layer(layer),
                components: sample_components_from_layer(layer, &glyph.origin.components, None),
                contours,
                strokes,
                mark_color: sample_mark_override,
                deltas: None,
                extensions: BTreeMap::new(),
            });
        }
    }

    Ok(())
}

fn build_new_glyph_from_project(
    axes_doc: Option<&AxesDocument>,
    default_stroke: Option<&DefaultStrokeSpec>,
    project: &Project,
    working_masters: &[WorkingMaster],
    glyph_name: &str,
) -> Result<Glyph, String> {
    let default_loc = axes_doc
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let default_key = coord_key(&default_loc);
    let origin_master = working_masters
        .iter()
        .find(|master| coord_key(&master.user_loc) == default_key)
        .or_else(|| working_masters.first())
        .ok_or_else(|| format!("no source layer available for new glyph {glyph_name:?}"))?;
    let origin_layer = project
        .document_layer(glyph_name, &origin_master.layer_id)
        .ok_or_else(|| format!("missing origin layer for new glyph {glyph_name:?}"))?;

    let unicodes: Vec<String> = origin_layer
        .codepoints()
        .map(|ch| format!("U+{:04X}", u32::from(ch)))
        .collect();
    let origin_contours = contours_from_layer(origin_layer, &[]);
    let origin_components = update_origin_components(origin_layer, &[]);
    let origin = OriginSample {
        at: location_spec_for(&origin_master.user_loc, axes_doc),
        sha256: None,
        width: clean_f64(origin_layer.width()),
        lsb_expr: None,
        rsb_expr: None,
        v_advance: None,
        v_origin: None,
        tsb_expr: None,
        bsb_expr: None,
        anchors: anchors_from_layer(origin_layer),
        components: origin_components,
        construction: None,
        contours: origin_contours,
        extensions: BTreeMap::new(),
    };

    let mut samples = Vec::new();
    let origin_key = coord_key(&origin_master.user_loc);
    for master in working_masters {
        if coord_key(&master.user_loc) == origin_key {
            continue;
        }
        let Some(layer) = project.document_layer(glyph_name, &master.layer_id) else {
            continue;
        };
        let contours = extract_sample_contour_rows(glyph_name, layer, &origin.contours, None)?;
        let base_id = sanitize_identifier(&master.label, "sample");
        let mut sample_id = base_id.clone();
        let mut suffix = 1_usize;
        while samples.iter().any(|sample: &Sample| sample.id == sample_id) {
            sample_id = format!("{base_id}_{suffix}");
            suffix += 1;
        }
        let origin_mark_color = origin_layer
            .mark_color()
            .ok()
            .flatten()
            .map(mark_color_to_hex);
        let sample_mark_color = sample_mark_color_override(
            layer.mark_color().ok().flatten().map(mark_color_to_hex),
            origin_mark_color.as_deref(),
        );
        samples.push(Sample {
            id: sample_id,
            at: location_spec_for(&master.user_loc, axes_doc),
            sha256: None,
            interpolation: SampleInterpolation::LinearPeak,
            support: BTreeMap::new(),
            width: Some(clean_f64(layer.width())),
            v_advance: None,
            anchors: anchors_from_layer(layer),
            components: sample_components_from_layer(layer, &origin.components, None),
            contours,
            strokes: extract_sample_stroke_overrides(layer, default_stroke, &origin.contours),
            mark_color: sample_mark_color,
            deltas: None,
            extensions: BTreeMap::new(),
        });
    }

    let production_name = project
        .document_glyph_production_name(origin_master.source_id, glyph_name)
        .map(str::to_owned);
    let opentype_category = project
        .document_source_glyph_metadata(origin_master.source_id, glyph_name)
        .and_then(|metadata| metadata.category())
        .map(|category| category.as_source().to_owned());
    let variation_sequences = project
        .document_source_lib(origin_master.source_id)
        .map(|lib| variation_sequences_for_glyph(&lib, glyph_name))
        .unwrap_or_default();

    Ok(Glyph {
        unicodes,
        variation_sequences,
        production_name,
        script: None,
        category: None,
        opentype_category,
        export: true,
        sort_key: None,
        status: GlyphStatus::Draft,
        mark_color: origin_layer
            .mark_color()
            .ok()
            .flatten()
            .map(mark_color_to_hex),
        note: None,
        local_axes: Vec::new(),
        origin,
        samples,
        trajectories: Vec::new(),
        variants: Vec::new(),
        evidence: Vec::new(),
        proposals: BTreeMap::new(),
        extensions: BTreeMap::new(),
    })
}

fn mark_color_to_hex(color: crate::font::model::glyph_metadata::MarkColor) -> String {
    let ch = |v: f64| -> u8 { (v.clamp(0.0, 1.0) * 255.0).round() as u8 };
    let r = ch(color.red);
    let g = ch(color.green);
    let b = ch(color.blue);
    let a = ch(color.alpha);
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

fn sample_mark_color_override(
    sample_color: Option<String>,
    origin_color: Option<&str>,
) -> Option<String> {
    match (sample_color.as_deref(), origin_color) {
        (Some(s), Some(o)) if s.eq_ignore_ascii_case(o) => None,
        (None, None) => None,
        (Some(s), _) => Some(s.to_owned()),
        (None, Some(_)) => Some(String::new()),
    }
}

fn variation_sequences_for_glyph(lib: &plist::Dictionary, glyph_name: &str) -> Vec<[String; 2]> {
    let Some(uvs) = lib
        .get("public.unicodeVariationSequences")
        .and_then(plist::Value::as_dictionary)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (selector_hex, bases) in uvs {
        let Some(base_dict) = bases.as_dictionary() else {
            continue;
        };
        for (base_hex, target) in base_dict {
            if target.as_string() == Some(glyph_name) {
                let format_cp = |raw: &str| {
                    let trimmed = raw.trim();
                    let hex = trimmed
                        .strip_prefix("U+")
                        .or_else(|| trimmed.strip_prefix("u+"))
                        .unwrap_or(trimmed);
                    format!("U+{}", hex.to_ascii_uppercase())
                };
                out.push([format_cp(base_hex), format_cp(selector_hex)]);
            }
        }
    }
    out.sort();
    out
}

fn normalize_ufo_kern_key(raw: &str, side: u8) -> String {
    if let Some(stripped) = raw.strip_prefix('@') {
        if stripped.starts_with("public.kern") {
            stripped.to_owned()
        } else {
            format!("public.kern{side}.{stripped}")
        }
    } else {
        raw.to_owned()
    }
}

fn ufo_participant_to_lilufo(raw: &str) -> String {
    if let Some(group) = raw.strip_prefix(FIRST_KERN_GROUP_PREFIX) {
        format!("@{group}")
    } else if let Some(group) = raw.strip_prefix(SECOND_KERN_GROUP_PREFIX) {
        format!("@{group}")
    } else {
        raw.to_owned()
    }
}

fn is_kerning_exception(first: &str, second: &str) -> bool {
    let first_is_group = first.starts_with('@') || first.starts_with(FIRST_KERN_GROUP_PREFIX);
    let second_is_group = second.starts_with('@') || second.starts_with(SECOND_KERN_GROUP_PREFIX);
    !(first_is_group && second_is_group)
}

fn merge_original_kerning_tables(tables: &BTreeMap<String, KerningTable>) -> KerningTable {
    let mut out = KerningTable::default();
    for table in tables.values() {
        if !matches!(
            table.direction,
            KerningDirection::Ltr | KerningDirection::Rtl
        ) {
            continue;
        }
        for (group, members) in &table.groups_first {
            out.groups_first.insert(group.clone(), members.clone());
        }
        for (group, members) in &table.groups_second {
            out.groups_second.insert(group.clone(), members.clone());
        }
        out.pairs.extend(table.pairs.iter().cloned());
    }
    out
}

fn ensure_bookmark_for_kerning(
    axes_mut: &mut Option<AxesDocument>,
    user_loc: &CoordMap,
    fallback_label: &str,
) -> String {
    let axes = axes_mut.get_or_insert_with(AxesDocument::default);
    let target_key = coord_key(&fill_defaults(Some(axes), user_loc));
    for (name, bookmark) in &axes.bookmarks {
        let bm_key = coord_key(&fill_defaults(Some(axes), &bookmark.at));
        if bm_key == target_key {
            return format!("@{name}");
        }
    }
    let base = sanitize_identifier(fallback_label, "master");
    let mut candidate = base.clone();
    let mut counter = 1_usize;
    while axes.bookmarks.contains_key(&candidate) {
        candidate = format!("{base}_{counter}");
        counter += 1;
    }
    axes.bookmarks.insert(
        candidate.clone(),
        Bookmark {
            at: user_loc.clone(),
            coverage: BookmarkCoverage::Full,
        },
    );
    format!("@{candidate}")
}

fn merge_kerning_from_project(
    original_doc: &lilufo::Document,
    style_key: Option<&str>,
    axes_mut: &mut Option<AxesDocument>,
    kerning_mut: &mut BTreeMap<String, KerningTable>,
    project: &Project,
    working_masters: &[WorkingMaster],
) -> Result<(), String> {
    let orig_tables = match style_key {
        Some(key) => original_doc.styles.get(key).map(|style| &style.kerning),
        None => Some(&original_doc.kerning),
    };
    let orig_merged = orig_tables
        .map(merge_original_kerning_tables)
        .unwrap_or_default();

    let mut orig_ufo_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (group, members) in &orig_merged.groups_first {
        let key = if group.starts_with(FIRST_KERN_GROUP_PREFIX) {
            group.clone()
        } else {
            format!("{FIRST_KERN_GROUP_PREFIX}{}", group.trim_start_matches('@'))
        };
        orig_ufo_groups.insert(key, members.clone());
    }
    for (group, members) in &orig_merged.groups_second {
        let key = if group.starts_with(SECOND_KERN_GROUP_PREFIX) {
            group.clone()
        } else {
            format!(
                "{SECOND_KERN_GROUP_PREFIX}{}",
                group.trim_start_matches('@')
            )
        };
        orig_ufo_groups.insert(key, members.clone());
    }

    let mut changed = false;
    for master in working_masters {
        let Some(metadata) = project.document_font_metadata(master.source_id) else {
            continue;
        };
        let working_kern_groups: BTreeMap<String, Vec<String>> = metadata
            .groups()
            .iter()
            .filter(|(name, _)| {
                name.starts_with(FIRST_KERN_GROUP_PREFIX)
                    || name.starts_with(SECOND_KERN_GROUP_PREFIX)
            })
            .map(|(name, members)| (name.clone(), members.clone()))
            .collect();
        if working_kern_groups != orig_ufo_groups {
            changed = true;
            break;
        }
        let orig_eval = lilufo::evaluate::evaluate_kerning(
            active_axes_for_style(original_doc, style_key),
            &orig_merged,
            &master.user_loc,
        )?;
        let orig_pairs: BTreeMap<(String, String), f64> = orig_eval
            .into_iter()
            .filter(|((first, second), val)| {
                val.abs() > 1e-6 || is_kerning_exception(first, second)
            })
            .map(|((first, second), val)| {
                (
                    (
                        normalize_ufo_kern_key(&first, 1),
                        normalize_ufo_kern_key(&second, 2),
                    ),
                    val,
                )
            })
            .collect();
        let working_pairs: BTreeMap<(String, String), f64> = metadata
            .kerning_pairs()
            .filter(|(left, right, val)| {
                val.abs() > 1e-6 || is_kerning_exception(left.as_raw_name(), right.as_raw_name())
            })
            .map(|(left, right, val)| {
                (
                    (
                        left.as_raw_name().to_owned(),
                        right.as_raw_name().to_owned(),
                    ),
                    val,
                )
            })
            .collect();
        if working_pairs.len() != orig_pairs.len()
            || working_pairs.iter().any(|(pair, val)| {
                orig_pairs
                    .get(pair)
                    .is_none_or(|orig_val| !close_f64(*val, *orig_val, 1e-4))
            })
        {
            changed = true;
            break;
        }
    }

    if !changed {
        return Ok(());
    }

    let table_key = kerning_mut
        .iter()
        .find(|(_, table)| table.direction == KerningDirection::Ltr)
        .or_else(|| {
            kerning_mut
                .iter()
                .find(|(_, table)| table.direction == KerningDirection::Rtl)
        })
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| "ltr".to_owned());
    let table_direction = kerning_mut
        .get(&table_key)
        .map_or(KerningDirection::Ltr, |table| table.direction);

    let mut groups_first = BTreeMap::new();
    let mut groups_second = BTreeMap::new();
    if let Some(default_master) = working_masters.first()
        && let Some(metadata) = project.document_font_metadata(default_master.source_id)
    {
        for (name, members) in metadata.groups() {
            if let Some(group) = name.strip_prefix(FIRST_KERN_GROUP_PREFIX) {
                groups_first.insert(group.to_owned(), members.clone());
            } else if let Some(group) = name.strip_prefix(SECOND_KERN_GROUP_PREFIX) {
                groups_second.insert(group.to_owned(), members.clone());
            }
        }
    }

    let mut by_pair: BTreeMap<(String, String), BTreeMap<String, f64>> = BTreeMap::new();
    for master in working_masters {
        let Some(metadata) = project.document_font_metadata(master.source_id) else {
            continue;
        };
        let mut master_pairs = Vec::new();
        for (left, right, value) in metadata.kerning_pairs() {
            if value.abs() > 1e-6 || is_kerning_exception(left.as_raw_name(), right.as_raw_name()) {
                master_pairs.push((
                    ufo_participant_to_lilufo(left.as_raw_name()),
                    ufo_participant_to_lilufo(right.as_raw_name()),
                    clean_f64(value),
                ));
            }
        }
        if master_pairs.is_empty() {
            continue;
        }
        let bookmark = ensure_bookmark_for_kerning(axes_mut, &master.user_loc, &master.label);
        for (first, second, value) in master_pairs {
            by_pair
                .entry((first, second))
                .or_default()
                .insert(bookmark.clone(), value);
        }
    }

    let pairs: Vec<KerningPair> = by_pair
        .into_iter()
        .map(|((first, second), values)| KerningPair(first, second, values))
        .collect();

    // Clear secondary horizontal tables while keeping TTB vertical kerning tables untouched.
    let secondary_horizontal: Vec<String> = kerning_mut
        .iter()
        .filter(|(name, table)| {
            **name != table_key
                && matches!(
                    table.direction,
                    KerningDirection::Ltr | KerningDirection::Rtl
                )
        })
        .map(|(name, _)| name.clone())
        .collect();
    for name in secondary_horizontal {
        kerning_mut.remove(&name);
    }

    if groups_first.is_empty() && groups_second.is_empty() && pairs.is_empty() {
        kerning_mut.remove(&table_key);
    } else {
        kerning_mut.insert(
            table_key,
            KerningTable {
                direction: table_direction,
                groups_first,
                groups_second,
                pairs,
            },
        );
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct HoiRecordKey {
    axis_tag: String,
    lower_source: String,
    lower_layer: String,
    upper_source: String,
    upper_layer: String,
    node_ident: String,
}

struct ExpectedBridgedHoi {
    key: HoiRecordKey,
    controls: [[f64; 2]; 2],
    easing: HoiEasing,
    /// Indices into `orig_glyph.trajectories` that contributed to this bridged record.
    /// Empty when synthesized solely from `SampleInterpolation::HoiPassThrough`.
    contributors: Vec<usize>,
}

fn timing_matches_easing(timing: &TrajectoryTiming, easing: HoiEasing, reversed: bool) -> bool {
    let expected = if !reversed {
        easing
    } else {
        match easing {
            HoiEasing::EaseIn => HoiEasing::EaseOut,
            HoiEasing::EaseOut => HoiEasing::EaseIn,
            other => other,
        }
    };
    match timing {
        TrajectoryTiming::Linear => expected == HoiEasing::Linear,
        TrajectoryTiming::Preset(name) => match name.as_str() {
            "linear" => expected == HoiEasing::Linear,
            "ease_in" => expected == HoiEasing::EaseIn,
            "ease_out" => expected == HoiEasing::EaseOut,
            "ease_in_out" => expected == HoiEasing::EaseInOut,
            _ => false,
        },
        TrajectoryTiming::Cubic1d { .. } => false,
    }
}

fn handle_policy_discriminant(policy: HandlePolicy) -> u8 {
    match policy {
        HandlePolicy::FollowNode => 0,
        HandlePolicy::ProportionalChord => 1,
        HandlePolicy::RotateWithTangent => 2,
        HandlePolicy::Explicit => 3,
    }
}

fn world_to_chord(p0: [f64; 2], p1: [f64; 2], world: [f64; 2]) -> [f64; 2] {
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    let vx = world[0] - p0[0];
    let vy = world[1] - p0[1];
    if len < 1e-9 {
        return [0.0, vy];
    }
    let along = (vx * dx + vy * dy) / (len * len);
    let perp = (-vx * dy + vy * dx) / len;
    [along, perp]
}

fn unmap_timing(easing: HoiEasing) -> TrajectoryTiming {
    match easing {
        HoiEasing::Linear => TrajectoryTiming::Preset("linear".to_owned()),
        HoiEasing::EaseIn => TrajectoryTiming::Preset("ease_in".to_owned()),
        HoiEasing::EaseOut => TrajectoryTiming::Preset("ease_out".to_owned()),
        HoiEasing::EaseInOut => TrajectoryTiming::Preset("ease_in_out".to_owned()),
    }
}

fn resolve_node_address(
    glyph: &Glyph,
    layer: LayerView<'_>,
    contour_idx: usize,
    point_idx: usize,
) -> Option<String> {
    let orig_contour = glyph
        .origin
        .contours
        .iter()
        .filter(|contour| !is_open_helper_contour(contour))
        .nth(contour_idx)?;
    let ufo_contour = layer.contours().nth(contour_idx)?;
    let pts: Vec<PointView<'_>> = ufo_contour.points().collect();
    let target_pt = *pts.get(point_idx)?;
    if let Some(ident) = target_pt.source_identifier()
        && let Some(node_id) = ident.strip_prefix(&format!("{}.", orig_contour.id))
        && orig_contour
            .segments
            .iter()
            .any(|seg| seg.on_curve().is_some_and(|(id, _)| id == node_id))
    {
        return Some(ident.to_owned());
    }
    let first_on = if ufo_contour.is_closed() {
        pts.iter()
            .position(|pt| pt.point_type() != LayerPointType::OffCurve)
            .unwrap_or(0)
    } else {
        0
    };
    let rotated_idx = (point_idx + pts.len() - first_on) % pts.len();
    let mut rank = 0_usize;
    for step in 0..rotated_idx {
        let idx = (first_on + step) % pts.len();
        if pts[idx].point_type() != LayerPointType::OffCurve {
            rank += 1;
        }
    }
    let (node_id, _) = orig_contour
        .segments
        .iter()
        .filter_map(Segment::on_curve)
        .nth(rank)?;
    Some(format!("{}.{node_id}", orig_contour.id))
}

fn layer_canonical_location<'a>(
    ds: &'a CanonicalDesignspace,
    layer: &LayerId,
) -> Option<&'a CanonicalLocation> {
    ds.sparse_sources()
        .iter()
        .find(|sparse| sparse.layer == *layer)
        .map(|sparse| &sparse.location)
        .or_else(|| {
            ds.sources()
                .iter()
                .find(|source| source.default_layer == *layer)
                .map(|source| &source.location)
        })
}

type ExpectedBridgedHoiResult = (Vec<ExpectedBridgedHoi>, BTreeMap<usize, BTreeSet<String>>);

fn expected_bridged_hoi_for_glyph(
    eval_base_doc: &lilufo::Document,
    style_key: Option<&str>,
    glyph_name: &str,
    orig_glyph: &Glyph,
    axes_doc: Option<&AxesDocument>,
    ds: &CanonicalDesignspace,
    project: &Project,
) -> Result<ExpectedBridgedHoiResult, String> {
    let mut expected: Vec<ExpectedBridgedHoi> = Vec::new();
    let mut matched_nodes_by_traj: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    let Ok(intervals) = project.hoi_intervals(glyph_name) else {
        return Ok((expected, matched_nodes_by_traj));
    };
    let open_contour_ids: BTreeSet<&str> = orig_glyph
        .origin
        .contours
        .iter()
        .filter(|contour| is_open_helper_contour(contour))
        .map(|contour| contour.id.as_str())
        .collect();

    for (traj_idx, traj) in orig_glyph.trajectories.iter().enumerate() {
        if traj.suspended.is_some() {
            continue;
        }
        let Some(ds_axis) = ds
            .axes()
            .iter()
            .find(|axis| axis.coordinates.tag == traj.axis)
        else {
            continue;
        };
        let l0 = traj.span[0].resolve(axes_doc)?;
        let l1 = traj.span[1].resolve(axes_doc)?;
        let u0 = l0
            .get(&traj.axis)
            .copied()
            .unwrap_or(ds_axis.coordinates.default);
        let u1 = l1
            .get(&traj.axis)
            .copied()
            .unwrap_or(ds_axis.coordinates.default);
        let d0 = ds_axis.coordinates.user_to_design(u0);
        let d1 = ds_axis.coordinates.user_to_design(u1);
        if (d1 - d0).abs() < 1e-6 {
            continue;
        }
        let (lo_d, hi_d, reversed) = if d0 <= d1 {
            (d0, d1, false)
        } else {
            (d1, d0, true)
        };
        let mut ignored_cubic = 0_usize;
        let easing = map_timing(&traj.timing, reversed, &mut ignored_cubic);

        let matching_intervals: Vec<_> = intervals
            .iter()
            .filter(|interval| {
                interval.axis == ds_axis.id()
                    && (interval.lower_location - lo_d).abs() <= 1e-4
                    && (interval.upper_location - hi_d).abs() <= 1e-4
            })
            .collect();
        if matching_intervals.is_empty() {
            continue;
        }

        for interval in matching_intervals {
            let orth_coords = project.hoi_interval_orthogonal_user_coords(interval)?;
            let mut s_perp = 1.0;
            for (orth_tag, &[min, peak, max]) in &traj.support {
                if let Some((_, val)) = orth_coords.iter().find(|(tag, _)| tag == orth_tag) {
                    s_perp *= tent_scalar(min, peak, max, *val);
                }
            }
            if s_perp <= 1e-6 {
                continue;
            }
            let (Some(lower_src), Some(upper_src)) = (
                ds.sources()
                    .iter()
                    .find(|src| src.id() == interval.lower.source),
                ds.sources()
                    .iter()
                    .find(|src| src.id() == interval.upper.source),
            ) else {
                continue;
            };
            let (Some(lower_loc), Some(upper_loc)) = (
                layer_canonical_location(ds, &interval.lower),
                layer_canonical_location(ds, &interval.upper),
            ) else {
                continue;
            };
            let lower_user = canonical_location_to_user_map(lower_loc, ds, axes_doc);
            let upper_user = canonical_location_to_user_map(upper_loc, ds, axes_doc);
            let e0 = lilufo::evaluate_glyph(eval_base_doc, style_key, glyph_name, &lower_user)?;
            let e1 = lilufo::evaluate_glyph(eval_base_doc, style_key, glyph_name, &upper_user)?;

            let mut nodes = Vec::new();
            for (c0, c1) in e0.contours.iter().zip(&e1.contours) {
                if open_contour_ids.contains(c0.id.as_str()) {
                    continue;
                }
                for (nid, &p0) in &c0.nodes {
                    if let Some(&p1) = c1.nodes.get(nid) {
                        nodes.push((format!("{}.{nid}", c0.id), p0, p1));
                    }
                }
            }

            type TrajectoryTarget = (String, [f64; 2], [f64; 2], [f64; 2], [f64; 2]);
            let mut targets: Vec<TrajectoryTarget> = Vec::new();
            match &traj.curve {
                TrajectoryCurve::CubicBezier { controls } => {
                    for (pattern, [ctrl1, ctrl2]) in controls {
                        for (ident, p0, p1) in &nodes {
                            if !matches_pattern(ident, pattern) {
                                continue;
                            }
                            let (p_start, p_end) = if reversed { (*p1, *p0) } else { (*p0, *p1) };
                            let (c1_src, c2_src) = match traj.frame {
                                TrajectoryFrame::World => (*ctrl1, *ctrl2),
                                TrajectoryFrame::Chord => (
                                    chord_to_world(p_start, p_end, *ctrl1),
                                    chord_to_world(p_start, p_end, *ctrl2),
                                ),
                            };
                            let (c1_w, c2_w) = if reversed {
                                (c2_src, c1_src)
                            } else {
                                (c1_src, c2_src)
                            };
                            targets.push((ident.clone(), *p0, *p1, c1_w, c2_w));
                        }
                    }
                }
                TrajectoryCurve::QuadraticBezier { controls } => {
                    for (pattern, ctrl) in controls {
                        for (ident, p0, p1) in &nodes {
                            if !matches_pattern(ident, pattern) {
                                continue;
                            }
                            let (p_start, p_end) = if reversed { (*p1, *p0) } else { (*p0, *p1) };
                            let q_w = match traj.frame {
                                TrajectoryFrame::World => *ctrl,
                                TrajectoryFrame::Chord => chord_to_world(p_start, p_end, *ctrl),
                            };
                            let (c1_src, c2_src) = quad_to_cubic_controls(p_start, q_w, p_end);
                            let (c1_w, c2_w) = if reversed {
                                (c2_src, c1_src)
                            } else {
                                (c1_src, c2_src)
                            };
                            targets.push((ident.clone(), *p0, *p1, c1_w, c2_w));
                        }
                    }
                }
                TrajectoryCurve::CircularArc {
                    center,
                    direction,
                    sweep_deg,
                } => {
                    let cw = direction == "cw";
                    for (ident, p0, p1) in &nodes {
                        if !traj.targets.iter().any(|pat| matches_pattern(ident, pat)) {
                            continue;
                        }
                        let (p_start, p_end) = if reversed { (*p1, *p0) } else { (*p0, *p1) };
                        let sweep = circular_arc_sweep(p_start, p_end, *center, cw, *sweep_deg);
                        if sweep.abs() > std::f64::consts::FRAC_PI_2 + 1e-3
                            || sweep_deg.is_some_and(|deg| deg.abs() > 90.5)
                        {
                            continue;
                        }
                        let (c1_src, c2_src, _) =
                            circular_arc_to_cubic(p_start, p_end, *center, cw, *sweep_deg);
                        let (c1_w, c2_w) = if reversed {
                            (c2_src, c1_src)
                        } else {
                            (c1_src, c2_src)
                        };
                        targets.push((ident.clone(), *p0, *p1, c1_w, c2_w));
                    }
                }
            }

            for (ident, p0, p1, c1_w, c2_w) in targets {
                matched_nodes_by_traj
                    .entry(traj_idx)
                    .or_default()
                    .insert(ident.clone());
                let (dc1, dc2) = nonlinear_deviations(p0, c1_w, c2_w, p1);
                let t1 = [
                    (2.0 / 3.0) * p0[0] + (1.0 / 3.0) * p1[0],
                    (2.0 / 3.0) * p0[1] + (1.0 / 3.0) * p1[1],
                ];
                let t2 = [
                    (1.0 / 3.0) * p0[0] + (2.0 / 3.0) * p1[0],
                    (1.0 / 3.0) * p0[1] + (2.0 / 3.0) * p1[1],
                ];
                let c1 = [t1[0] + s_perp * dc1[0], t1[1] + s_perp * dc1[1]];
                let c2 = [t2[0] + s_perp * dc2[0], t2[1] + s_perp * dc2[1]];
                let key = HoiRecordKey {
                    axis_tag: traj.axis.clone(),
                    lower_source: lower_src.filename.clone(),
                    lower_layer: interval.lower.name.clone(),
                    upper_source: upper_src.filename.clone(),
                    upper_layer: interval.upper.name.clone(),
                    node_ident: ident,
                };
                if let Some(existing) = expected.iter_mut().find(|old| old.key == key) {
                    existing.controls[0][0] += s_perp * dc1[0];
                    existing.controls[0][1] += s_perp * dc1[1];
                    existing.controls[1][0] += s_perp * dc2[0];
                    existing.controls[1][1] += s_perp * dc2[1];
                    if !existing.contributors.contains(&traj_idx) {
                        existing.contributors.push(traj_idx);
                    }
                } else {
                    expected.push(ExpectedBridgedHoi {
                        key,
                        controls: [c1, c2],
                        easing,
                        contributors: vec![traj_idx],
                    });
                }
            }
        }
    }

    let pt_keys = pass_through_location_keys(orig_glyph, axes_doc);
    if !pt_keys.is_empty() {
        for (axis_id, chain) in group_interval_chains(&intervals, project)? {
            if chain.len() < 2 {
                continue;
            }
            let Some(ds_axis) = ds.axes().iter().find(|axis| axis.id() == axis_id) else {
                continue;
            };
            let mut chain_layers: Vec<(&LayerId, f64)> = Vec::with_capacity(chain.len() + 1);
            chain_layers.push((&chain[0].lower, chain[0].lower_location));
            for interval in &chain {
                chain_layers.push((&interval.upper, interval.upper_location));
            }

            let chain_has_pass_through = chain_layers.iter().any(|(layer_id, _)| {
                layer_canonical_location(ds, layer_id).is_some_and(|loc| {
                    let user = canonical_location_to_user_map(loc, ds, axes_doc);
                    pt_keys.contains(&coord_key(&fill_defaults(axes_doc, &user)))
                })
            });
            if !chain_has_pass_through {
                continue;
            }

            let u_coords: Vec<f64> = chain_layers
                .iter()
                .map(|(_, design_x)| {
                    normalize_value(
                        *design_x,
                        ds_axis.design_minimum(),
                        ds_axis.design_default(),
                        ds_axis.design_maximum(),
                    )
                })
                .collect();

            let mut evals = Vec::with_capacity(chain_layers.len());
            let mut eval_missing = false;
            for (layer_id, _) in &chain_layers {
                let Some(loc) = layer_canonical_location(ds, layer_id) else {
                    eval_missing = true;
                    break;
                };
                let user = canonical_location_to_user_map(loc, ds, axes_doc);
                let evaluated =
                    lilufo::evaluate_glyph(eval_base_doc, style_key, glyph_name, &user)?;
                evals.push(evaluated);
            }
            if eval_missing {
                continue;
            }

            let k = chain_layers.len();
            for (ci, c0) in evals[0].contours.iter().enumerate() {
                if open_contour_ids.contains(c0.id.as_str()) {
                    continue;
                }
                for nid in c0.nodes.keys() {
                    let mut positions = Vec::with_capacity(k);
                    let mut node_missing = false;
                    for ev in &evals {
                        if let Some(&pos) = ev.contours.get(ci).and_then(|c| c.nodes.get(nid)) {
                            positions.push(pos);
                        } else {
                            node_missing = true;
                            break;
                        }
                    }
                    if node_missing {
                        continue;
                    }
                    let ident = format!("{}.{nid}", c0.id);
                    for (i, interval) in chain.iter().enumerate() {
                        let (Some(lower_src), Some(upper_src)) = (
                            ds.sources()
                                .iter()
                                .find(|src| src.id() == interval.lower.source),
                            ds.sources()
                                .iter()
                                .find(|src| src.id() == interval.upper.source),
                        ) else {
                            continue;
                        };
                        let prev = i.checked_sub(1).map(|idx| (u_coords[idx], positions[idx]));
                        let next = (i + 2 < k).then(|| (u_coords[i + 2], positions[i + 2]));
                        let (c1, c2) = catmull_rom_hermite_controls(
                            prev,
                            u_coords[i],
                            positions[i],
                            u_coords[i + 1],
                            positions[i + 1],
                            next,
                        );
                        let (dc1, dc2) =
                            nonlinear_deviations(positions[i], c1, c2, positions[i + 1]);
                        if dc1[0].hypot(dc1[1]) <= 1e-3 && dc2[0].hypot(dc2[1]) <= 1e-3 {
                            continue;
                        }
                        let key = HoiRecordKey {
                            axis_tag: ds_axis.coordinates.tag.clone(),
                            lower_source: lower_src.filename.clone(),
                            lower_layer: interval.lower.name.clone(),
                            upper_source: upper_src.filename.clone(),
                            upper_layer: interval.upper.name.clone(),
                            node_ident: ident.clone(),
                        };
                        if expected.iter().any(|old| old.key == key) {
                            continue;
                        }
                        expected.push(ExpectedBridgedHoi {
                            key,
                            controls: [c1, c2],
                            easing: HoiEasing::Linear,
                            contributors: Vec::new(),
                        });
                    }
                }
            }
        }
    }

    Ok((expected, matched_nodes_by_traj))
}

fn hoi_record_matches_expected(rec: &HoiTrajectory, exp: &ExpectedBridgedHoi) -> bool {
    exp.easing == rec.easing
        && close_f64(exp.controls[0][0], rec.controls[0][0], 1e-3)
        && close_f64(exp.controls[0][1], rec.controls[0][1], 1e-3)
        && close_f64(exp.controls[1][0], rec.controls[1][0], 1e-3)
        && close_f64(exp.controls[1][1], rec.controls[1][1], 1e-3)
}

fn resolve_working_hoi_endpoints(
    glyph_name: &str,
    glyph: &Glyph,
    rec: &HoiTrajectory,
    ds: &CanonicalDesignspace,
    project: &Project,
) -> Option<(HoiRecordKey, [f64; 2], [f64; 2])> {
    let lower_src = ds
        .sources()
        .iter()
        .find(|src| src.filename == rec.lower.source)?;
    let upper_src = ds
        .sources()
        .iter()
        .find(|src| src.filename == rec.upper.source)?;
    let lower_layer_id = LayerId {
        source: lower_src.id(),
        name: rec.lower.layer.clone(),
    };
    let upper_layer_id = LayerId {
        source: upper_src.id(),
        name: rec.upper.layer.clone(),
    };
    let lower_layer = project.document_layer(glyph_name, &lower_layer_id)?;
    let upper_layer = project.document_layer(glyph_name, &upper_layer_id)?;
    let lower_pt = lower_layer
        .contours()
        .nth(rec.lower.contour)?
        .points()
        .nth(rec.lower.point)?;
    let upper_pt = upper_layer
        .contours()
        .nth(rec.upper.contour)?
        .points()
        .nth(rec.upper.point)?;
    let node_ident = resolve_node_address(glyph, lower_layer, rec.lower.contour, rec.lower.point)?;
    let key = HoiRecordKey {
        axis_tag: rec.axis.tag.clone(),
        lower_source: rec.lower.source.clone(),
        lower_layer: rec.lower.layer.clone(),
        upper_source: rec.upper.source.clone(),
        upper_layer: rec.upper.layer.clone(),
        node_ident,
    };
    Some((
        key,
        [lower_pt.position().x, lower_pt.position().y],
        [upper_pt.position().x, upper_pt.position().y],
    ))
}

fn trajectory_is_reversed(
    traj: &Trajectory,
    axes_doc: Option<&AxesDocument>,
    ds: &CanonicalDesignspace,
) -> Option<bool> {
    let ds_axis = ds
        .axes()
        .iter()
        .find(|axis| axis.coordinates.tag == traj.axis)?;
    let l0 = traj.span[0].resolve(axes_doc).ok()?;
    let l1 = traj.span[1].resolve(axes_doc).ok()?;
    let u0 = l0
        .get(&traj.axis)
        .copied()
        .unwrap_or(ds_axis.coordinates.default);
    let u1 = l1
        .get(&traj.axis)
        .copied()
        .unwrap_or(ds_axis.coordinates.default);
    let d0 = ds_axis.coordinates.user_to_design(u0);
    let d1 = ds_axis.coordinates.user_to_design(u1);
    Some(d0 > d1)
}

fn convert_controls_for_frame(
    frame: TrajectoryFrame,
    reversed: bool,
    p0: [f64; 2],
    p1: [f64; 2],
    controls: [[f64; 2]; 2],
) -> Option<[[f64; 2]; 2]> {
    let (p_start, p_end) = if reversed { (p1, p0) } else { (p0, p1) };
    let (c1_w, c2_w) = if reversed {
        (controls[1], controls[0])
    } else {
        (controls[0], controls[1])
    };
    match frame {
        TrajectoryFrame::World => Some([clean_pt(c1_w), clean_pt(c2_w)]),
        TrajectoryFrame::Chord => {
            let chord_len = (p_end[0] - p_start[0]).hypot(p_end[1] - p_start[1]);
            (chord_len >= 1e-6).then(|| {
                [
                    clean_pt(world_to_chord(p_start, p_end, c1_w)),
                    clean_pt(world_to_chord(p_start, p_end, c2_w)),
                ]
            })
        }
    }
}

fn remove_node_from_controls_map<T: Clone>(
    controls: &mut BTreeMap<String, T>,
    node_ident: &str,
    matched_nodes: Option<&BTreeSet<String>>,
    dirty_nodes: &BTreeSet<String>,
) {
    controls.remove(node_ident);
    let matching_wildcards: Vec<String> = controls
        .keys()
        .filter(|key| key.ends_with('*') && matches_pattern(node_ident, key))
        .cloned()
        .collect();
    for wildcard in matching_wildcards {
        if let Some(value) = controls.remove(&wildcard)
            && let Some(nodes) = matched_nodes
        {
            for candidate in nodes {
                if !dirty_nodes.contains(candidate) && matches_pattern(candidate, &wildcard) {
                    controls
                        .entry(candidate.clone())
                        .or_insert_with(|| value.clone());
                }
            }
        }
    }
}

fn merge_hoi_trajectories_from_project(
    eval_base_doc: &lilufo::Document,
    original_doc: &lilufo::Document,
    style_key: Option<&str>,
    axes_doc: Option<&AxesDocument>,
    glyphs_mut: &mut BTreeMap<String, Glyph>,
    project: &Project,
) -> Result<(), String> {
    let Some(ds) = project.document_designspace() else {
        return Ok(());
    };
    let working_records = project.hoi_trajectories()?;
    let mut working_by_glyph: BTreeMap<&str, Vec<&HoiTrajectory>> = BTreeMap::new();
    for record in &working_records {
        working_by_glyph
            .entry(record.glyph.as_str())
            .or_default()
            .push(record);
    }

    for (glyph_name, glyph) in glyphs_mut.iter_mut() {
        let working_for_glyph = working_by_glyph
            .get(glyph_name.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let orig_glyph = original_doc.glyph(style_key, glyph_name);
        if working_for_glyph.is_empty()
            && orig_glyph.is_none_or(|orig| {
                orig.trajectories
                    .iter()
                    .all(|traj| traj.suspended.is_some())
            })
        {
            continue;
        }

        let (expected_vec, matched_nodes_by_traj) = match orig_glyph {
            Some(orig) => expected_bridged_hoi_for_glyph(
                eval_base_doc,
                style_key,
                glyph_name,
                orig,
                axes_doc,
                ds,
                project,
            )?,
            None => (Vec::new(), BTreeMap::new()),
        };

        let expected_by_key: BTreeMap<HoiRecordKey, ExpectedBridgedHoi> = expected_vec
            .into_iter()
            .map(|entry| (entry.key.clone(), entry))
            .collect();

        let mut working_by_key: BTreeMap<HoiRecordKey, (&HoiTrajectory, [f64; 2], [f64; 2])> =
            BTreeMap::new();
        for &rec in working_for_glyph {
            if let Some((key, p0, p1)) =
                resolve_working_hoi_endpoints(glyph_name, glyph, rec, ds, project)
            {
                working_by_key.insert(key, (rec, p0, p1));
            }
        }

        if working_by_key.len() == expected_by_key.len()
            && working_by_key.iter().all(|(key, (rec, _, _))| {
                expected_by_key
                    .get(key)
                    .is_some_and(|exp| hoi_record_matches_expected(rec, exp))
            })
        {
            continue;
        }

        let mut dirty_nodes_by_traj: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        let mut dirty_pass_through_axes: BTreeSet<String> = BTreeSet::new();
        for (key, exp) in &expected_by_key {
            let unchanged = working_by_key
                .get(key)
                .is_some_and(|(rec, _, _)| hoi_record_matches_expected(rec, exp));
            if !unchanged {
                if exp.contributors.is_empty() {
                    dirty_pass_through_axes.insert(key.axis_tag.clone());
                } else {
                    for &traj_idx in &exp.contributors {
                        dirty_nodes_by_traj
                            .entry(traj_idx)
                            .or_default()
                            .insert(key.node_ident.clone());
                    }
                }
            }
        }

        let mut emit_keys: BTreeSet<HoiRecordKey> = BTreeSet::new();
        let mut inherited_policy: BTreeMap<HoiRecordKey, HandlePolicy> = BTreeMap::new();
        for (key, (rec, _, _)) in &working_by_key {
            let unchanged = expected_by_key
                .get(key)
                .is_some_and(|exp| hoi_record_matches_expected(rec, exp));
            if !unchanged {
                emit_keys.insert(key.clone());
                if expected_by_key
                    .get(key)
                    .is_some_and(|exp| exp.contributors.is_empty())
                {
                    dirty_pass_through_axes.insert(key.axis_tag.clone());
                }
                if let Some(orig) = orig_glyph
                    && let Some(exp) = expected_by_key.get(key)
                    && exp
                        .contributors
                        .iter()
                        .any(|&idx| orig.trajectories[idx].handle_policy == HandlePolicy::Explicit)
                {
                    inherited_policy.insert(key.clone(), HandlePolicy::Explicit);
                }
            }
        }

        if !dirty_pass_through_axes.is_empty() {
            for sample in &mut glyph.samples {
                if sample.interpolation == SampleInterpolation::HoiPassThrough {
                    sample.interpolation = SampleInterpolation::LinearPeak;
                }
            }
            for (key, exp) in &expected_by_key {
                if exp.contributors.is_empty()
                    && dirty_pass_through_axes.contains(&key.axis_tag)
                    && working_by_key.contains_key(key)
                {
                    emit_keys.insert(key.clone());
                }
            }
        }

        let mut new_trajectories: Vec<Trajectory> = Vec::new();
        let mut used_ids: BTreeSet<String> = BTreeSet::new();
        if let Some(orig) = orig_glyph {
            for (traj_idx, orig_traj) in orig.trajectories.iter().enumerate() {
                let Some(dirty_nodes) = dirty_nodes_by_traj.get(&traj_idx) else {
                    used_ids.insert(orig_traj.id.clone());
                    new_trajectories.push(orig_traj.clone());
                    continue;
                };

                let mut updated = orig_traj.clone();
                let reversed = trajectory_is_reversed(orig_traj, axes_doc, ds).unwrap_or(false);

                for node_ident in dirty_nodes {
                    let node_expected: Vec<&ExpectedBridgedHoi> = expected_by_key
                        .values()
                        .filter(|exp| {
                            exp.key.node_ident == *node_ident
                                && exp.contributors.contains(&traj_idx)
                        })
                        .collect();

                    // Try updating this node's control pair directly in place on `updated` when
                    // it is a CubicBezier entry and every slice agrees on timing and frame controls.
                    let in_place_pair = if let TrajectoryCurve::CubicBezier { controls } =
                        &updated.curve
                        && controls.contains_key(node_ident)
                        && !node_expected.is_empty()
                        && node_expected
                            .iter()
                            .all(|exp| exp.contributors.as_slice() == [traj_idx])
                    {
                        let mut agreed: Option<[[f64; 2]; 2]> = None;
                        let mut ok = true;
                        for exp in &node_expected {
                            let Some(&(rec, p0, p1)) = working_by_key.get(&exp.key) else {
                                ok = false;
                                break;
                            };
                            if !timing_matches_easing(&updated.timing, rec.easing, reversed) {
                                ok = false;
                                break;
                            }
                            let Some(pair) = convert_controls_for_frame(
                                updated.frame,
                                reversed,
                                p0,
                                p1,
                                rec.controls,
                            ) else {
                                ok = false;
                                break;
                            };
                            if let Some(prev) = agreed {
                                if !close_f64(prev[0][0], pair[0][0], 1e-3)
                                    || !close_f64(prev[0][1], pair[0][1], 1e-3)
                                    || !close_f64(prev[1][0], pair[1][0], 1e-3)
                                    || !close_f64(prev[1][1], pair[1][1], 1e-3)
                                {
                                    ok = false;
                                    break;
                                }
                            } else {
                                agreed = Some(pair);
                            }
                        }
                        ok.then_some(agreed).flatten()
                    } else {
                        None
                    };

                    if let Some(pair) = in_place_pair
                        && let TrajectoryCurve::CubicBezier { controls } = &mut updated.curve
                    {
                        controls.insert(node_ident.clone(), pair);
                        for exp in &node_expected {
                            emit_keys.remove(&exp.key);
                        }
                        continue;
                    }

                    // Otherwise remove only this edited/removed on-curve node from `updated`,
                    // preserving `.in`/`.out` handle curves, untouched nodes, `handle_policy`,
                    // and trajectory ID, and emit per-slice records for all remaining working slices.
                    let matched_nodes = matched_nodes_by_traj.get(&traj_idx);
                    match &mut updated.curve {
                        TrajectoryCurve::CubicBezier { controls } => {
                            remove_node_from_controls_map(
                                controls,
                                node_ident,
                                matched_nodes,
                                dirty_nodes,
                            );
                        }
                        TrajectoryCurve::QuadraticBezier { controls } => {
                            remove_node_from_controls_map(
                                controls,
                                node_ident,
                                matched_nodes,
                                dirty_nodes,
                            );
                        }
                        TrajectoryCurve::CircularArc { .. } => {
                            let mut next_targets = Vec::new();
                            let mut seen_targets = BTreeSet::new();
                            for pat in &updated.targets {
                                if matches_pattern(node_ident, pat) {
                                    if pat.ends_with('*')
                                        && let Some(nodes) = matched_nodes
                                    {
                                        for candidate in nodes {
                                            if !dirty_nodes.contains(candidate)
                                                && matches_pattern(candidate, pat)
                                                && seen_targets.insert(candidate.clone())
                                            {
                                                next_targets.push(candidate.clone());
                                            }
                                        }
                                    }
                                } else if seen_targets.insert(pat.clone()) {
                                    next_targets.push(pat.clone());
                                }
                            }
                            updated.targets = next_targets;
                        }
                    }

                    for exp in &node_expected {
                        if working_by_key.contains_key(&exp.key) {
                            emit_keys.insert(exp.key.clone());
                            if orig_traj.handle_policy == HandlePolicy::Explicit {
                                inherited_policy.insert(exp.key.clone(), HandlePolicy::Explicit);
                            }
                        }
                    }
                }

                let still_has_targets = match &updated.curve {
                    TrajectoryCurve::CubicBezier { controls } => !controls.is_empty(),
                    TrajectoryCurve::QuadraticBezier { controls } => !controls.is_empty(),
                    TrajectoryCurve::CircularArc { .. } => !updated.targets.is_empty(),
                };
                if still_has_targets {
                    used_ids.insert(updated.id.clone());
                    new_trajectories.push(updated);
                }
            }
        }

        let glyph_sources = project
            .glyph_sources(glyph_name)
            .map_err(|error| error.to_string())?;

        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        struct GroupKey {
            axis_tag: String,
            lower_key: Vec<(String, i64)>,
            upper_key: Vec<(String, i64)>,
            support_key: Vec<(String, [i64; 3])>,
            chord_frame: bool,
            easing: u8,
            handle_policy: u8,
        }

        struct GroupPayload {
            axis_tag: String,
            span: [LocationSpec; 2],
            support: BTreeMap<String, [f64; 3]>,
            frame: TrajectoryFrame,
            handle_policy: HandlePolicy,
            easing: HoiEasing,
            controls: BTreeMap<String, [[f64; 2]; 2]>,
        }

        let mut grouped: BTreeMap<GroupKey, GroupPayload> = BTreeMap::new();

        for key in &emit_keys {
            let Some(&(rec, p0, p1)) = working_by_key.get(key) else {
                continue;
            };
            let Some(ds_axis) = ds
                .axes()
                .iter()
                .find(|axis| axis.coordinates.tag == rec.axis.tag)
            else {
                continue;
            };
            let (Some(lower_src), Some(upper_src)) = (
                ds.sources()
                    .iter()
                    .find(|src| src.filename == rec.lower.source),
                ds.sources()
                    .iter()
                    .find(|src| src.filename == rec.upper.source),
            ) else {
                continue;
            };
            let lower_layer_id = LayerId {
                source: lower_src.id(),
                name: rec.lower.layer.clone(),
            };
            let upper_layer_id = LayerId {
                source: upper_src.id(),
                name: rec.upper.layer.clone(),
            };
            let node_ident = key.node_ident.clone();

            let lower_loc =
                layer_canonical_location(ds, &lower_layer_id).unwrap_or(&lower_src.location);
            let upper_loc =
                layer_canonical_location(ds, &upper_layer_id).unwrap_or(&upper_src.location);
            let mut lower_user = canonical_location_to_user_map(lower_loc, ds, axes_doc);
            let mut upper_user = canonical_location_to_user_map(upper_loc, ds, axes_doc);
            lower_user.insert(
                rec.axis.tag.clone(),
                clean_f64(ds_axis.coordinates.design_to_user(rec.lower.location)),
            );
            upper_user.insert(
                rec.axis.tag.clone(),
                clean_f64(ds_axis.coordinates.design_to_user(rec.upper.location)),
            );

            let mut support: BTreeMap<String, [f64; 3]> = BTreeMap::new();
            for other_axis in ds.axes() {
                if other_axis.id() == ds_axis.id() {
                    continue;
                }
                let mut distinct: Vec<f64> = Vec::new();
                for gs in &glyph_sources {
                    if let Some(loc) = layer_canonical_location(ds, &gs.layer) {
                        let val = clean_f64(
                            other_axis
                                .coordinates
                                .design_to_user(loc.design(other_axis)),
                        );
                        if !distinct.iter().any(|&d| (d - val).abs() <= 1e-4) {
                            distinct.push(val);
                        }
                    }
                }
                distinct.sort_by(f64::total_cmp);
                if distinct.len() <= 1 {
                    continue;
                }
                let slice_val = clean_f64(
                    other_axis
                        .coordinates
                        .design_to_user(lower_loc.design(other_axis)),
                );
                let min_val = distinct
                    .iter()
                    .copied()
                    .rfind(|&val| val < slice_val - 1e-4)
                    .unwrap_or(slice_val);
                let max_val = distinct
                    .iter()
                    .copied()
                    .find(|&val| val > slice_val + 1e-4)
                    .unwrap_or(slice_val);
                support.insert(
                    other_axis.coordinates.tag.clone(),
                    [clean_f64(min_val), slice_val, clean_f64(max_val)],
                );
            }

            let chord_len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
            let (frame, controls_pair) = if chord_len >= 1e-6 {
                (
                    TrajectoryFrame::Chord,
                    [
                        clean_pt(world_to_chord(p0, p1, rec.controls[0])),
                        clean_pt(world_to_chord(p0, p1, rec.controls[1])),
                    ],
                )
            } else {
                (
                    TrajectoryFrame::World,
                    [clean_pt(rec.controls[0]), clean_pt(rec.controls[1])],
                )
            };

            let handle_policy = inherited_policy
                .get(key)
                .copied()
                .unwrap_or(HandlePolicy::FollowNode);
            let support_key: Vec<(String, [i64; 3])> = support
                .iter()
                .map(|(tag, vals)| {
                    (
                        tag.clone(),
                        [
                            (vals[0] * 10_000.0).round() as i64,
                            (vals[1] * 10_000.0).round() as i64,
                            (vals[2] * 10_000.0).round() as i64,
                        ],
                    )
                })
                .collect();
            let easing_disc = match rec.easing {
                HoiEasing::Linear => 0_u8,
                HoiEasing::EaseIn => 1_u8,
                HoiEasing::EaseOut => 2_u8,
                HoiEasing::EaseInOut => 3_u8,
            };
            let group_key = GroupKey {
                axis_tag: rec.axis.tag.clone(),
                lower_key: coord_key(&lower_user),
                upper_key: coord_key(&upper_user),
                support_key,
                chord_frame: frame == TrajectoryFrame::Chord,
                easing: easing_disc,
                handle_policy: handle_policy_discriminant(handle_policy),
            };

            let entry = grouped.entry(group_key).or_insert_with(|| GroupPayload {
                axis_tag: rec.axis.tag.clone(),
                span: [
                    location_spec_for(&lower_user, axes_doc),
                    location_spec_for(&upper_user, axes_doc),
                ],
                support,
                frame,
                handle_policy,
                easing: rec.easing,
                controls: BTreeMap::new(),
            });
            entry.controls.insert(node_ident, controls_pair);
        }

        for (index, payload) in grouped.into_values().enumerate() {
            let base_id = format!(
                "hoi_{}_{}",
                sanitize_identifier(&payload.axis_tag, "axis"),
                index
            );
            let mut traj_id = base_id.clone();
            let mut suffix = 1_usize;
            while !used_ids.insert(traj_id.clone()) {
                traj_id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            new_trajectories.push(Trajectory {
                id: traj_id,
                axis: payload.axis_tag,
                span: payload.span,
                support: payload.support,
                targets: Vec::new(),
                frame: payload.frame,
                handle_policy: payload.handle_policy,
                curve: TrajectoryCurve::CubicBezier {
                    controls: payload.controls,
                },
                timing: unmap_timing(payload.easing),
                join_lower: None,
                join_upper: None,
                suspended: None,
            });
        }

        glyph.trajectories = new_trajectories;
    }

    Ok(())
}

/// Export an in-memory [`Project`] to a `.lilufo/`, `.lilufo.json`, or `.lilufo.jsonl`
/// destination atomically, safely replacing an existing `.lilufo` package or file when confirmed
/// by a native Save As dialog.
pub(super) fn save_project_as(project: &Project, destination: &Path) -> Result<(), String> {
    if let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
        && !parent.is_dir()
    {
        return Err(format!(
            "Save As parent directory does not exist: {}",
            parent.display()
        ));
    }
    let name_lower = destination
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let is_single_file =
        name_lower.ends_with(".lilufo.json") || name_lower.ends_with(".lilufo.jsonl");

    if let Ok(meta) = std::fs::symlink_metadata(destination) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "Refusing to overwrite symbolic link at {}",
                destination.display()
            ));
        }
        if is_single_file && meta.is_dir() {
            return Err(format!(
                "Refusing to overwrite directory {} with a single lilufo file",
                destination.display()
            ));
        }
        if !is_single_file && meta.is_dir() {
            let looks_like_lilufo =
                name_lower.ends_with(".lilufo") || destination.join("font.json").is_file();
            if !looks_like_lilufo {
                return Err(format!(
                    "Refusing to overwrite non-lilufo directory {}",
                    destination.display()
                ));
            }
        }
    }

    let (mut doc, assets) = export_project_lilufo_assets(project)?;
    lilufo::stamp_hashes(&mut doc)?;
    let report = lilufo::validate(&doc);
    if !report.ok {
        let detail = report
            .diagnostics
            .iter()
            .filter(|diag| diag.severity == lilufo::Severity::Error)
            .map(|diag| format!("{} ({}): {}", diag.path, diag.code, diag.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!(
            "exported lilufo document failed validation: {detail}"
        ));
    }

    let stage = fresh_sibling(destination, "lilufo-save-as")?;
    let write_result = if name_lower.ends_with(".lilufo.json") {
        lilufo::save_single_file(&doc, &stage)
    } else if name_lower.ends_with(".lilufo.jsonl") {
        lilufo::save_jsonl(&doc, &stage)
    } else {
        lilufo::save_dir(&doc, &stage).and_then(|()| write_lilufo_assets_to_dir(&stage, &assets))
    };
    if let Err(error) = write_result {
        let _ = remove_path(&stage);
        return Err(error);
    }

    if crate::font::persistence::path_entry_exists(destination)? {
        let aside = fresh_sibling(destination, "lilufo-replace")?;
        move_to_vacant_path(destination, &aside)?;
        if let Err(error) = move_to_vacant_path(&stage, destination) {
            let _ = move_to_vacant_path(&aside, destination);
            let _ = remove_path(&stage);
            return Err(error);
        }
        let _ = remove_path(&aside);
    } else if let Err(error) = move_to_vacant_path(&stage, destination) {
        let _ = remove_path(&stage);
        return Err(error);
    }
    Ok(())
}

struct ExportMaster {
    source_id: SourceId,
    layer_id: LayerId,
    user_loc: CoordMap,
    label: String,
    full: bool,
}

fn write_lilufo_assets_to_dir(
    dir: &Path,
    assets: &BTreeMap<PathBuf, Vec<u8>>,
) -> Result<(), String> {
    for (rel_path, bytes) in assets {
        let target = dir.join(rel_path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        std::fs::write(&target, bytes).map_err(|error| format!("{}: {error}", target.display()))?;
    }
    Ok(())
}

fn lookup_layer_image_bytes(
    project: &Project,
    source_id: SourceId,
    file_name: &Path,
) -> Option<Vec<u8>> {
    if let Some(bytes) = project.document_source_image(source_id, file_name) {
        return Some(bytes.to_vec());
    }
    if let Some(source_path) = project.document_source_path(source_id) {
        let candidate = source_path.join("images").join(file_name);
        if candidate.is_file() {
            return std::fs::read(candidate).ok();
        }
    }
    None
}

fn sync_layer_images_into_lilufo_doc(
    doc: &mut lilufo::Document,
    style_key: Option<&str>,
    project: &Project,
    working_masters: &[WorkingMaster],
    replace_existing: bool,
) -> Result<BTreeMap<PathBuf, Vec<u8>>, String> {
    let mut exported_assets: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    let mut asset_key_by_sha: BTreeMap<String, (String, String, u32, u32)> = BTreeMap::new();

    for (asset_key, ptr) in &doc.font.assets {
        if let Some(specimens) = doc.specimens.as_ref()
            && let Some((sheet_id, sheet)) = specimens
                .sheets
                .iter()
                .find(|(_, sheet)| sheet.asset == *asset_key)
        {
            asset_key_by_sha.insert(
                ptr.sha256.clone(),
                (
                    asset_key.clone(),
                    sheet_id.clone(),
                    sheet.width_px,
                    sheet.height_px,
                ),
            );
        }
    }

    let axes_clone = active_axes_for_style(doc, style_key).cloned();
    let default_loc = axes_clone
        .as_ref()
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let default_key = coord_key(&default_loc);

    let glyphs_mut = match style_key {
        Some(key) => doc.styles.get_mut(key).map(|s| &mut s.glyphs),
        None => Some(&mut doc.glyphs),
    };
    let Some(glyphs_mut) = glyphs_mut else {
        return Ok(exported_assets);
    };

    for (glyph_name, glyph) in glyphs_mut.iter_mut() {
        let origin_loc = glyph
            .origin
            .at
            .resolve(axes_clone.as_ref())
            .ok()
            .map(|loc| fill_defaults(axes_clone.as_ref(), &loc))
            .unwrap_or_else(|| default_loc.clone());
        let origin_key = coord_key(&origin_loc);
        let preferred_master = working_masters
            .iter()
            .find(|m| coord_key(&m.user_loc) == origin_key)
            .or_else(|| {
                working_masters
                    .iter()
                    .find(|m| coord_key(&m.user_loc) == default_key)
            })
            .or_else(|| working_masters.first());
        let Some(master) = preferred_master else {
            continue;
        };
        let Some(layer) = project.document_layer(glyph_name, &master.layer_id) else {
            continue;
        };
        let Some(layer_image) = layer.image() else {
            if !replace_existing && !glyph.evidence.is_empty() {
                glyph.evidence.clear();
                glyph.extensions.remove("runebender_layer_image");
            }
            continue;
        };
        let Some(raw_bytes) =
            lookup_layer_image_bytes(project, master.source_id, layer_image.file_name())
        else {
            continue;
        };
        let Ok((img_w, img_h)) = image::ImageReader::new(std::io::Cursor::new(&raw_bytes))
            .with_guessed_format()
            .and_then(|reader| reader.into_dimensions().map_err(std::io::Error::other))
        else {
            continue;
        };
        if img_w == 0 || img_h == 0 {
            continue;
        }

        let sha256 = format!("{:x}", Sha256::digest(&raw_bytes));
        let (sheet_id, sheet_w, sheet_h) =
            if let Some((_, existing_sheet, w, h)) = asset_key_by_sha.get(&sha256) {
                (existing_sheet.clone(), *w, *h)
            } else {
                let stem = layer_image
                    .file_name()
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(glyph_name);
                let safe_stem = sanitize_identifier(stem, "specimen");
                let short_sha = &sha256[..12];
                let safe_file = format!("{safe_stem}-{short_sha}.png");
                let asset_key = format!("specimen_{short_sha}");
                let sheet_id = format!("sheet_{short_sha}");
                let rel_path = PathBuf::from("assets").join("specimens").join(&safe_file);
                doc.font.assets.insert(
                    asset_key.clone(),
                    AssetPointer {
                        sha256: sha256.clone(),
                        size: raw_bytes.len() as u64,
                        media_type: "image/png".to_owned(),
                        uri: format!("local://assets/specimens/{safe_file}"),
                    },
                );
                let specimens = doc.specimens.get_or_insert_with(SpecimensDocument::default);
                specimens.sheets.insert(
                    sheet_id.clone(),
                    SpecimenSheet {
                        asset: asset_key.clone(),
                        provenance: SpecimenProvenance::DesignerScan,
                        width_px: img_w,
                        height_px: img_h,
                        source_note: None,
                        prompt_note: None,
                        lines: Vec::new(),
                    },
                );
                exported_assets.insert(rel_path, raw_bytes);
                asset_key_by_sha.insert(sha256, (asset_key, sheet_id.clone(), img_w, img_h));
                (sheet_id, img_w, img_h)
            };

        let [xx, xy, yx, yy, tx, ty] = layer_image.transform().as_coeffs();
        let uniform = xy.abs() <= 1e-9 && yx.abs() <= 1e-9 && (xx - yy).abs() <= 1e-9 && xx > 1e-9;
        let scale = if uniform { xx } else { xx.hypot(xy).max(1e-6) };
        let px_per_upm = 1.0 / scale;
        let ox = -tx / scale;
        let oy = f64::from(sheet_h) + ty / scale;

        let line_id = format!("glyph_{}", sanitize_identifier(glyph_name, "g"));
        if let Some(sheet) = doc
            .specimens
            .as_mut()
            .and_then(|s| s.sheets.get_mut(&sheet_id))
        {
            let new_line = SpecimenLine {
                id: line_id.clone(),
                text: String::new(),
                at: origin_loc.clone(),
                baseline_px: [
                    [0.0, clean_f64(oy)],
                    [f64::from(sheet_w.max(1)), clean_f64(oy)],
                ],
                cap_height_px: None,
                x_height_px: None,
                px_per_upm,
            };
            if let Some(existing) = sheet.lines.iter_mut().find(|line| line.id == line_id) {
                *existing = new_line;
            } else {
                sheet.lines.push(new_line);
            }
        }

        glyph.evidence = vec![EvidenceRef {
            sheet: sheet_id,
            line: line_id,
            crop_px: [0.0, 0.0, f64::from(sheet_w), f64::from(sheet_h)],
            origin_px: [ox, oy],
            weight: 1.0,
            target_iou: None,
            measured_iou: None,
        }];
        if !uniform || layer_image.color().is_some() {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "transform".into(),
                serde_json::json!([xx, xy, yx, yy, tx, ty]),
            );
            if let Some(color) = layer_image.color() {
                obj.insert("color".into(), serde_json::json!(color));
            }
            glyph.extensions.insert(
                "runebender_layer_image".into(),
                serde_json::Value::Object(obj),
            );
        } else {
            glyph.extensions.remove("runebender_layer_image");
        }
    }

    Ok(exported_assets)
}

/// Export an in-memory [`Project`] into a [`lilufo::Document`] plus any binary asset files
/// (such as calibrated specimen background images under `assets/specimens/*.png`).
pub fn export_project_lilufo_assets(
    project: &Project,
) -> Result<(lilufo::Document, BTreeMap<PathBuf, Vec<u8>>), String> {
    let default_source_id = project
        .source_id(project.default_source_index())
        .or_else(|| project.source_id(0))
        .ok_or("project has no sources")?;
    let font_info = project.document_font_info(default_source_id);

    let (mut axes_doc, masters) = build_export_axes_and_masters(project, default_source_id)?;
    let kerning = build_export_kerning(project, default_source_id, &mut axes_doc, &masters);
    let glyph_statuses = read_project_glyph_statuses(project);
    let features = project
        .document_feature_text(default_source_id)
        .filter(|text| !text.trim().is_empty())
        .map(|text| FeaturesDocument {
            main_fea: Some(text.to_owned()),
            recipes: Vec::new(),
            generated: BTreeMap::new(),
            includes: BTreeMap::new(),
        });

    let default_stroke = project.document_default_stroke();
    let mut glyphs = BTreeMap::new();
    for glyph_name in project.glyph_names() {
        let status = glyph_statuses
            .get(glyph_name)
            .and_then(|raw| parse_glyph_status(raw))
            .unwrap_or(GlyphStatus::Draft);
        let glyph = build_export_glyph(
            project,
            default_source_id,
            axes_doc.as_ref(),
            default_stroke.as_ref(),
            &masters,
            glyph_name,
            status,
        )?;
        glyphs.insert(glyph_name.to_owned(), glyph);
    }

    if let Some(ds) = project.document_designspace() {
        attach_export_hoi_trajectories(project, ds, axes_doc.as_ref(), &mut glyphs)?;
    }

    let mut font = build_export_font_info(project, default_source_id, font_info);
    let style_info = build_export_style_info(font_info, default_stroke.as_ref());

    let mut design = None;
    let mut design_md = None;
    let mut specimens = None;
    let mut color = None;
    let mut proofs = None;
    let mut assets: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();

    if let Some(foreign) = project.foreign_source()
        && foreign.format == super::foreign::ForeignFormat::Lilufo
        && let Some((prev_root, _)) = resolve_lilufo_target(&foreign.path)
        && let Ok(prev_doc) = lilufo::load_path(&prev_root)
    {
        design = prev_doc.design;
        design_md = prev_doc.design_md;
        specimens = prev_doc.specimens;
        color = prev_doc.color;
        proofs = prev_doc.proofs;
        if font.lineage.is_none() {
            font.lineage = prev_doc.font.lineage;
        }
        if font.stat.is_none() {
            font.stat = prev_doc.font.stat;
        }
        if font.compile_policy.is_none() {
            font.compile_policy = prev_doc.font.compile_policy;
        }
        if font.sharding.is_none() {
            font.sharding = prev_doc.font.sharding;
        }
        font.migrated_vendor_data = prev_doc.font.migrated_vendor_data;
        font.extensions = prev_doc.font.extensions;
        for (asset_key, ptr) in prev_doc.font.assets {
            if let Some(resolved) = resolve_lilufo_asset_path(&prev_root, &ptr.uri)
                && let Ok(bytes) = std::fs::read(&resolved)
                && let Some(rel) = ptr.uri.strip_prefix("local://")
            {
                let rel_clean = rel.trim_start_matches('/');
                if !rel_clean.is_empty() && !rel_clean.contains("..") {
                    assets.insert(PathBuf::from(rel_clean), bytes);
                }
            }
            font.assets.insert(asset_key, ptr);
        }
    }

    let standard = crate::font::standard::DesignStandard::detect_for_project(project);
    if design.is_none() {
        design = Some(standard.to_lilufo_design_system(font_info));
    }
    if design_md.is_none() {
        design_md = Some(standard.context_markdown().to_owned());
    }
    if font.vendor_id.is_none()
        && let Some(vendor) = &standard.spec().open_type_line_box.vendor_id
    {
        font.vendor_id = Some(vendor.clone());
    }

    let mut doc = lilufo::Document {
        font,
        axes: axes_doc,
        design,
        design_md,
        specimens,
        color,
        features,
        proofs,
        styles: BTreeMap::new(),
        style: Some(style_info),
        kerning,
        glyphs,
    };

    let working_masters: Vec<WorkingMaster> = masters
        .iter()
        .map(|m| WorkingMaster {
            source_id: m.source_id,
            layer_id: m.layer_id.clone(),
            user_loc: m.user_loc.clone(),
            label: m.label.clone(),
        })
        .collect();
    let new_assets =
        sync_layer_images_into_lilufo_doc(&mut doc, None, project, &working_masters, true)?;
    assets.extend(new_assets);

    Ok((doc, assets))
}

fn ensure_export_bookmark(
    axes: &mut AxesDocument,
    user_loc: &CoordMap,
    preferred_name: &str,
    coverage: BookmarkCoverage,
) -> String {
    let target = coord_key(&fill_defaults(Some(axes), user_loc));
    if let Some((name, _)) = axes
        .bookmarks
        .iter()
        .find(|(_, bm)| coord_key(&fill_defaults(Some(axes), &bm.at)) == target)
    {
        return name.clone();
    }
    let base = sanitize_identifier(preferred_name, "master");
    let mut name = base.clone();
    let mut suffix = 1_usize;
    while axes.bookmarks.contains_key(&name) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    axes.bookmarks.insert(
        name.clone(),
        Bookmark {
            at: user_loc
                .iter()
                .map(|(tag, &val)| (tag.clone(), clean_f64(val)))
                .collect(),
            coverage,
        },
    );
    name
}

fn build_export_axes_and_masters(
    project: &Project,
    default_source_id: SourceId,
) -> Result<(Option<AxesDocument>, Vec<ExportMaster>), String> {
    let stored_bookmarks: BTreeMap<String, Bookmark> = read_project_bookmarks(project)
        .into_iter()
        .map(|bookmark| {
            (
                bookmark.name,
                Bookmark {
                    at: bookmark.location,
                    coverage: parse_bookmark_coverage(&bookmark.coverage),
                },
            )
        })
        .collect();
    if let Some(ds) = project.document_designspace()
        && !ds.axes().is_empty()
    {
        let axes = ds
            .axes()
            .iter()
            .map(|axis| LilufoAxis {
                tag: axis.coordinates.tag.clone(),
                name: axis.coordinates.name.clone(),
                kind: AxisKind::Continuous,
                hidden: axis.hidden,
                min: clean_f64(axis.coordinates.min),
                default: clean_f64(axis.coordinates.default),
                max: clean_f64(axis.coordinates.max),
                values: Vec::new(),
                map: axis
                    .coordinates
                    .map
                    .iter()
                    .map(|&(user, design)| [clean_f64(user), clean_f64(design)])
                    .collect(),
            })
            .collect();
        let mut axes_doc = AxesDocument {
            axes,
            avar2: Vec::new(),
            bookmarks: stored_bookmarks,
            instances: Vec::new(),
        };
        let mut masters = Vec::new();
        for source in ds.sources() {
            let user_loc = canonical_location_to_user_map(&source.location, ds, Some(&axes_doc));
            let label = source.display_name().to_owned();
            ensure_export_bookmark(&mut axes_doc, &user_loc, &label, BookmarkCoverage::Full);
            masters.push(ExportMaster {
                source_id: source.id(),
                layer_id: source.default_layer.clone(),
                user_loc,
                label,
                full: true,
            });
        }
        for sparse in ds.sparse_sources() {
            let user_loc = canonical_location_to_user_map(&sparse.location, ds, Some(&axes_doc));
            let label = sparse.layer.name.clone();
            ensure_export_bookmark(&mut axes_doc, &user_loc, &label, BookmarkCoverage::Sparse);
            masters.push(ExportMaster {
                source_id: sparse.layer.source,
                layer_id: sparse.layer.clone(),
                user_loc,
                label,
                full: false,
            });
        }
        for instance in ds.instances() {
            let user_loc = canonical_location_to_user_map(&instance.location, ds, Some(&axes_doc));
            axes_doc.instances.push(NamedInstance {
                name: instance.display_name().to_owned(),
                family_name: instance
                    .family_name
                    .clone()
                    .filter(|name| !name.trim().is_empty()),
                at: location_spec_for(&user_loc, Some(&axes_doc)),
                glyph_swaps: BTreeMap::new(),
            });
        }
        return Ok((Some(axes_doc), masters));
    }

    let source = project
        .document_source(default_source_id)
        .ok_or("missing default source")?;
    let axes_doc = (!stored_bookmarks.is_empty()).then_some(AxesDocument {
        axes: Vec::new(),
        avar2: Vec::new(),
        bookmarks: stored_bookmarks,
        instances: Vec::new(),
    });
    Ok((
        axes_doc,
        vec![ExportMaster {
            source_id: source.id(),
            layer_id: source.default_layer(),
            user_loc: BTreeMap::new(),
            label: source.name().to_owned(),
            full: true,
        }],
    ))
}

fn build_export_font_info(
    project: &Project,
    default_source_id: SourceId,
    font_info: Option<&CanonicalFontInfo>,
) -> FontInfo {
    let family_name = font_info
        .and_then(|fi| fi.names.family_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Untitled")
        .to_owned();
    let upm_f64 = font_info
        .and_then(|fi| fi.metrics.units_per_em)
        .unwrap_or(1000.0);
    let upm = (upm_f64.round() as i64).clamp(1, i64::from(u16::MAX)) as u16;
    let version_major = font_info
        .and_then(|fi| fi.version_major)
        .unwrap_or(1)
        .clamp(0, i32::from(u16::MAX)) as u16;
    let version_minor = font_info
        .and_then(|fi| fi.version_minor)
        .unwrap_or(0)
        .min(u32::from(u16::MAX)) as u16;
    let vendor_id = font_info
        .and_then(|fi| fi.open_type.vendor_id.clone())
        .filter(|value| !value.trim().is_empty());
    let created = font_info
        .and_then(|fi| fi.open_type_head_created.clone())
        .filter(|value| !value.trim().is_empty());
    let copyright = font_info
        .and_then(|fi| fi.names.copyright.clone())
        .filter(|value| !value.trim().is_empty());
    let extra_names = font_info.and_then(|fi| {
        let extra = ExtraNames {
            trademark: fi.names.trademark.clone().filter(|s| !s.trim().is_empty()),
            designer: fi.names.designer.clone().filter(|s| !s.trim().is_empty()),
            designer_url: fi
                .names
                .designer_url
                .clone()
                .filter(|s| !s.trim().is_empty()),
            manufacturer: fi
                .names
                .manufacturer
                .clone()
                .filter(|s| !s.trim().is_empty()),
            manufacturer_url: fi
                .names
                .manufacturer_url
                .clone()
                .filter(|s| !s.trim().is_empty()),
            description: fi
                .names
                .description
                .clone()
                .filter(|s| !s.trim().is_empty()),
            sample_text: fi
                .names
                .sample_text
                .clone()
                .filter(|s| !s.trim().is_empty()),
        };
        (extra != ExtraNames::default()).then_some(extra)
    });
    let glyph_order = project
        .document_glyph_order(default_source_id)
        .filter(|order| !order.is_empty())
        .unwrap_or_else(|| project.glyph_names().map(str::to_owned).collect());

    FontInfo {
        format: FORMAT_NAME.to_owned(),
        format_version: FORMAT_VERSION.to_owned(),
        family_name: LocalizedText::Plain(family_name),
        upm,
        version: [version_major, version_minor],
        vendor_id,
        created,
        license: LicenseInfo {
            spdx: infer_spdx_license(font_info),
            reserved_names: Vec::new(),
            copyright,
            text: font_info
                .and_then(|fi| fi.names.license.clone())
                .filter(|s| !s.trim().is_empty()),
            url: font_info
                .and_then(|fi| fi.names.license_url.clone())
                .filter(|s| !s.trim().is_empty()),
        },
        lineage: None,
        names: extra_names,
        meta_languages: BTreeMap::new(),
        glyph_order,
        sharding: None,
        stat: None,
        compile_policy: None,
        assets: BTreeMap::new(),
        migrated_vendor_data: BTreeMap::new(),
        extensions: BTreeMap::new(),
    }
}

fn infer_spdx_license(font_info: Option<&CanonicalFontInfo>) -> String {
    let Some(raw) = font_info
        .and_then(|fi| fi.names.license.as_deref())
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return "NOASSERTION".to_owned();
    };
    if !raw.contains('\n') && raw.len() <= 64 {
        raw.to_owned()
    } else if raw.contains("SIL Open Font License") || raw.contains("OFL") {
        "OFL-1.1".to_owned()
    } else {
        "NOASSERTION".to_owned()
    }
}

fn build_export_style_info(
    font_info: Option<&CanonicalFontInfo>,
    default_stroke: Option<&DefaultStrokeSpec>,
) -> StyleInfo {
    let resolved = font_info.map_or_else(
        || CanonicalFontMetrics::default().resolved(),
        |fi| fi.metrics.resolved(),
    );
    let to_i16 = |value: f64| -> i16 {
        (value.round() as i64).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16
    };
    let to_i16_i32 =
        |value: i32| -> i16 { value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16 };
    let to_u16_u32 = |value: u32| -> u16 { value.min(u32::from(u16::MAX)) as u16 };

    let mut typo_ascender = font_info
        .and_then(|fi| fi.open_type_metrics.typo_ascender)
        .map(to_i16_i32)
        .unwrap_or_else(|| to_i16(resolved.ascender));
    let typo_descender = font_info
        .and_then(|fi| fi.open_type_metrics.typo_descender)
        .map(to_i16_i32)
        .unwrap_or_else(|| to_i16(resolved.descender));
    if typo_ascender <= typo_descender {
        typo_ascender = typo_descender.saturating_add(1);
    }
    let typo_line_gap = font_info
        .and_then(|fi| fi.open_type_metrics.typo_line_gap)
        .map(to_i16_i32)
        .unwrap_or(0);
    let win_ascent = font_info
        .and_then(|fi| fi.open_type_metrics.win_ascent)
        .map(to_u16_u32)
        .unwrap_or_else(|| typo_ascender.max(0) as u16);
    let win_descent = font_info
        .and_then(|fi| fi.open_type_metrics.win_descent)
        .map(to_u16_u32)
        .unwrap_or_else(|| typo_descender.unsigned_abs());
    let mut hhea_ascender = font_info
        .and_then(|fi| fi.open_type_metrics.hhea_ascender)
        .map(to_i16_i32)
        .unwrap_or(typo_ascender);
    let hhea_descender = font_info
        .and_then(|fi| fi.open_type_metrics.hhea_descender)
        .map(to_i16_i32)
        .unwrap_or(typo_descender);
    if hhea_ascender <= hhea_descender {
        hhea_ascender = hhea_descender.saturating_add(1);
    }
    let hhea_line_gap = font_info
        .and_then(|fi| fi.open_type_metrics.hhea_line_gap)
        .map(to_i16_i32)
        .unwrap_or(typo_line_gap);
    let use_typo_metrics = font_info
        .and_then(|fi| fi.open_type.fs_selection.as_ref())
        .is_none_or(|bits| bits.contains(&7));

    let style_name = font_info
        .and_then(|fi| fi.names.style_name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Regular")
        .to_owned();
    let os2_fs_type = font_info
        .and_then(|fi| fi.open_type.fs_type.as_ref())
        .map(|bits| {
            bits.iter().fold(
                0_u16,
                |acc, &bit| {
                    if bit < 16 { acc | (1_u16 << bit) } else { acc }
                },
            )
        });
    let os2_panose = font_info
        .and_then(|fi| fi.open_type.panose)
        .map(|panose| panose.map(|value| value.min(u32::from(u8::MAX)) as u8));

    let os2_selection = font_info
        .and_then(|fi| fi.open_type.fs_selection.as_ref())
        .map(|bits| bits.iter().map(|&bit| u16::from(bit)).collect())
        .unwrap_or_default();

    StyleInfo {
        name: style_name,
        italic_angle: font_info
            .and_then(|fi| fi.metrics.italic_angle)
            .unwrap_or(0.0),
        axis_pins: BTreeMap::new(),
        axes: None,
        vertical_metrics: VerticalMetrics {
            locked: true,
            use_typo_metrics,
            typo_ascender,
            typo_descender,
            typo_line_gap,
            win_ascent,
            win_descent,
            hhea_ascender,
            hhea_descender,
            hhea_line_gap,
        },
        ascender: font_info.and_then(|fi| fi.metrics.ascender).map(to_i16),
        descender: font_info.and_then(|fi| fi.metrics.descender).map(to_i16),
        cap_height: font_info.and_then(|fi| fi.metrics.cap_height).map(to_i16),
        x_height: font_info.and_then(|fi| fi.metrics.x_height).map(to_i16),
        underline_position: font_info
            .and_then(|fi| fi.metrics.underline_position)
            .map(to_i16),
        underline_thickness: font_info
            .and_then(|fi| fi.metrics.underline_thickness)
            .map(to_i16),
        strikeout_position: font_info
            .and_then(|fi| fi.open_type_metrics.strikeout_position)
            .map(to_i16_i32),
        strikeout_size: font_info
            .and_then(|fi| fi.open_type_metrics.strikeout_size)
            .map(to_i16_i32),
        caret_offset: font_info
            .and_then(|fi| fi.open_type_metrics.hhea_caret_offset)
            .map(to_i16_i32),
        os2_fs_type,
        os2_selection,
        os2_weight_class: font_info
            .and_then(|fi| fi.open_type.weight_class)
            .map(to_u16_u32),
        os2_width_class: font_info
            .and_then(|fi| fi.open_type.width_class)
            .map(|width| u16::from(width as u8)),
        os2_panose,
        is_fixed_pitch: font_info
            .and_then(|fi| fi.open_type.is_fixed_pitch)
            .unwrap_or(false),
        metric_samples: Vec::new(),
        default_stroke: default_stroke.map(model_default_stroke_to_lilufo),
        stroke_samples: Vec::new(),
        hinting: None,
        extensions: BTreeMap::new(),
    }
}

fn build_export_kerning(
    project: &Project,
    default_source_id: SourceId,
    axes_doc: &mut Option<AxesDocument>,
    masters: &[ExportMaster],
) -> BTreeMap<String, KerningTable> {
    let mut groups_first = BTreeMap::new();
    let mut groups_second = BTreeMap::new();
    if let Some(metadata) = project.document_font_metadata(default_source_id) {
        for (name, members) in metadata.groups() {
            if let Some(group) = name.strip_prefix(FIRST_KERN_GROUP_PREFIX) {
                groups_first.insert(group.to_owned(), members.clone());
            } else if let Some(group) = name.strip_prefix(SECOND_KERN_GROUP_PREFIX) {
                groups_second.insert(group.to_owned(), members.clone());
            }
        }
    }

    let mut by_pair: BTreeMap<(String, String), BTreeMap<String, f64>> = BTreeMap::new();
    for master in masters.iter().filter(|master| master.full) {
        let Some(metadata) = project.document_font_metadata(master.source_id) else {
            continue;
        };
        let master_pairs: Vec<(String, String, f64)> = metadata
            .kerning_pairs()
            .filter(|(left, right, value)| {
                let first = left.as_raw_name();
                let second = right.as_raw_name();
                let is_exception = !(first.starts_with(FIRST_KERN_GROUP_PREFIX)
                    && second.starts_with(SECOND_KERN_GROUP_PREFIX));
                value.abs() > 1e-6 || is_exception
            })
            .map(|(left, right, value)| {
                (
                    ufo_participant_to_lilufo(left.as_raw_name()),
                    ufo_participant_to_lilufo(right.as_raw_name()),
                    clean_f64(value),
                )
            })
            .collect();
        if master_pairs.is_empty() {
            continue;
        }
        let axes = axes_doc.get_or_insert_with(AxesDocument::default);
        let bookmark = ensure_export_bookmark(
            axes,
            &master.user_loc,
            &master.label,
            BookmarkCoverage::Full,
        );
        for (first, second, value) in master_pairs {
            by_pair
                .entry((first, second))
                .or_default()
                .insert(bookmark.clone(), value);
        }
    }

    let pairs: Vec<KerningPair> = by_pair
        .into_iter()
        .map(|((first, second), values)| KerningPair(first, second, values))
        .collect();
    let mut tables = BTreeMap::new();
    if !groups_first.is_empty() || !groups_second.is_empty() || !pairs.is_empty() {
        tables.insert(
            "ltr".to_owned(),
            KerningTable {
                direction: KerningDirection::Ltr,
                groups_first,
                groups_second,
                pairs,
            },
        );
    }
    tables
}

fn build_export_glyph(
    project: &Project,
    default_source_id: SourceId,
    axes_doc: Option<&AxesDocument>,
    default_stroke: Option<&DefaultStrokeSpec>,
    masters: &[ExportMaster],
    glyph_name: &str,
    status: GlyphStatus,
) -> Result<Glyph, String> {
    let default_loc = axes_doc
        .map(AxesDocument::default_location)
        .unwrap_or_default();
    let default_key = coord_key(&default_loc);
    let origin_master = masters
        .iter()
        .find(|master| {
            master.full
                && coord_key(&fill_defaults(axes_doc, &master.user_loc)) == default_key
                && project
                    .document_layer(glyph_name, &master.layer_id)
                    .is_some()
        })
        .or_else(|| {
            masters.iter().find(|master| {
                project
                    .document_layer(glyph_name, &master.layer_id)
                    .is_some()
            })
        })
        .ok_or_else(|| format!("no source layer available for glyph {glyph_name:?}"))?;
    let origin_layer = project
        .document_layer(glyph_name, &origin_master.layer_id)
        .ok_or_else(|| format!("missing origin layer for glyph {glyph_name:?}"))?;

    let unicodes: Vec<String> = origin_layer
        .codepoints()
        .map(|ch| format!("U+{:04X}", u32::from(ch)))
        .collect();
    let production_name = project
        .document_glyph_production_name(default_source_id, glyph_name)
        .map(str::to_owned);
    let export = project
        .document_source_glyph_metadata(default_source_id, glyph_name)
        .is_none_or(|metadata| metadata.exported());

    let origin_contours = contours_from_layer(origin_layer, &[]);
    let origin_components: Vec<VarcComponent> = origin_layer
        .components()
        .enumerate()
        .map(|(index, component)| {
            varc_component_from_coeffs(
                format!("comp{index}"),
                component.reference().to_owned(),
                component.transform().as_coeffs(),
                BTreeMap::new(),
                Vec::new(),
            )
        })
        .collect();
    let origin = OriginSample {
        at: location_spec_for(&origin_master.user_loc, axes_doc),
        sha256: None,
        width: clean_f64(origin_layer.width()),
        lsb_expr: None,
        rsb_expr: None,
        v_advance: None,
        v_origin: None,
        tsb_expr: None,
        bsb_expr: None,
        anchors: anchors_from_layer(origin_layer),
        components: origin_components,
        construction: None,
        contours: origin_contours,
        extensions: BTreeMap::new(),
    };

    let mut samples: Vec<Sample> = Vec::new();
    let origin_key = coord_key(&fill_defaults(axes_doc, &origin_master.user_loc));
    for master in masters {
        if coord_key(&fill_defaults(axes_doc, &master.user_loc)) == origin_key {
            continue;
        }
        let Some(layer) = project.document_layer(glyph_name, &master.layer_id) else {
            continue;
        };
        let contours = extract_sample_contour_rows(glyph_name, layer, &origin.contours, None)?;
        let base_id = sanitize_identifier(&master.label, "sample");
        let mut sample_id = base_id.clone();
        let mut suffix = 1_usize;
        while samples.iter().any(|sample| sample.id == sample_id) {
            sample_id = format!("{base_id}_{suffix}");
            suffix += 1;
        }
        let origin_mark_color = origin_layer
            .mark_color()
            .ok()
            .flatten()
            .map(mark_color_to_hex);
        let sample_mark_color = sample_mark_color_override(
            layer.mark_color().ok().flatten().map(mark_color_to_hex),
            origin_mark_color.as_deref(),
        );
        samples.push(Sample {
            id: sample_id,
            at: location_spec_for(&master.user_loc, axes_doc),
            sha256: None,
            interpolation: SampleInterpolation::LinearPeak,
            support: BTreeMap::new(),
            width: Some(clean_f64(layer.width())),
            v_advance: None,
            anchors: anchors_from_layer(layer),
            components: sample_components_from_layer(layer, &origin.components, None),
            contours,
            strokes: extract_sample_stroke_overrides(layer, default_stroke, &origin.contours),
            mark_color: sample_mark_color,
            deltas: None,
            extensions: BTreeMap::new(),
        });
    }

    let opentype_category = project
        .document_source_glyph_metadata(default_source_id, glyph_name)
        .and_then(|metadata| metadata.category())
        .map(|category| category.as_source().to_owned());
    let variation_sequences = project
        .document_source_lib(default_source_id)
        .map(|lib| variation_sequences_for_glyph(&lib, glyph_name))
        .unwrap_or_default();

    Ok(Glyph {
        unicodes,
        variation_sequences,
        production_name,
        script: None,
        category: None,
        opentype_category,
        export,
        sort_key: None,
        status,
        mark_color: origin_layer
            .mark_color()
            .ok()
            .flatten()
            .map(mark_color_to_hex),
        note: None,
        local_axes: Vec::new(),
        origin,
        samples,
        trajectories: Vec::new(),
        variants: Vec::new(),
        evidence: Vec::new(),
        proposals: BTreeMap::new(),
        extensions: BTreeMap::new(),
    })
}

fn attach_export_hoi_trajectories(
    project: &Project,
    ds: &CanonicalDesignspace,
    axes_doc: Option<&AxesDocument>,
    glyphs: &mut BTreeMap<String, Glyph>,
) -> Result<(), String> {
    let records = project.hoi_trajectories()?;
    if records.is_empty() {
        return Ok(());
    }
    let mut by_glyph: BTreeMap<&str, Vec<&HoiTrajectory>> = BTreeMap::new();
    for record in &records {
        by_glyph
            .entry(record.glyph.as_str())
            .or_default()
            .push(record);
    }

    for (glyph_name, glyph_records) in by_glyph {
        let Some(glyph) = glyphs.get_mut(glyph_name) else {
            continue;
        };
        let glyph_sources = project
            .glyph_sources(glyph_name)
            .map_err(|error| error.to_string())?;

        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        struct GroupKey {
            axis_tag: String,
            lower_key: Vec<(String, i64)>,
            upper_key: Vec<(String, i64)>,
            support_key: Vec<(String, [i64; 3])>,
            chord_frame: bool,
            easing: u8,
        }

        struct GroupPayload {
            axis_tag: String,
            span: [LocationSpec; 2],
            support: BTreeMap<String, [f64; 3]>,
            frame: TrajectoryFrame,
            easing: HoiEasing,
            controls: BTreeMap<String, [[f64; 2]; 2]>,
        }

        let mut grouped: BTreeMap<GroupKey, GroupPayload> = BTreeMap::new();
        for rec in glyph_records {
            let Some(ds_axis) = ds
                .axes()
                .iter()
                .find(|axis| axis.coordinates.tag == rec.axis.tag)
            else {
                continue;
            };
            let (Some(lower_src), Some(upper_src)) = (
                ds.sources()
                    .iter()
                    .find(|src| src.filename == rec.lower.source),
                ds.sources()
                    .iter()
                    .find(|src| src.filename == rec.upper.source),
            ) else {
                continue;
            };
            let lower_layer_id = LayerId {
                source: lower_src.id(),
                name: rec.lower.layer.clone(),
            };
            let upper_layer_id = LayerId {
                source: upper_src.id(),
                name: rec.upper.layer.clone(),
            };
            let (Some(lower_layer), Some(upper_layer)) = (
                project.document_layer(glyph_name, &lower_layer_id),
                project.document_layer(glyph_name, &upper_layer_id),
            ) else {
                continue;
            };
            let (Some(lower_pt), Some(upper_pt)) = (
                lower_layer
                    .contours()
                    .nth(rec.lower.contour)
                    .and_then(|contour| contour.points().nth(rec.lower.point)),
                upper_layer
                    .contours()
                    .nth(rec.upper.contour)
                    .and_then(|contour| contour.points().nth(rec.upper.point)),
            ) else {
                continue;
            };
            let Some(node_ident) =
                resolve_node_address(glyph, lower_layer, rec.lower.contour, rec.lower.point)
            else {
                continue;
            };

            let lower_loc =
                layer_canonical_location(ds, &lower_layer_id).unwrap_or(&lower_src.location);
            let upper_loc =
                layer_canonical_location(ds, &upper_layer_id).unwrap_or(&upper_src.location);
            let mut lower_user = canonical_location_to_user_map(lower_loc, ds, axes_doc);
            let mut upper_user = canonical_location_to_user_map(upper_loc, ds, axes_doc);
            lower_user.insert(
                rec.axis.tag.clone(),
                clean_f64(ds_axis.coordinates.design_to_user(rec.lower.location)),
            );
            upper_user.insert(
                rec.axis.tag.clone(),
                clean_f64(ds_axis.coordinates.design_to_user(rec.upper.location)),
            );

            let mut support: BTreeMap<String, [f64; 3]> = BTreeMap::new();
            for other_axis in ds.axes() {
                if other_axis.id() == ds_axis.id() {
                    continue;
                }
                let mut distinct: Vec<f64> = Vec::new();
                for gs in &glyph_sources {
                    if let Some(loc) = layer_canonical_location(ds, &gs.layer) {
                        let val = clean_f64(
                            other_axis
                                .coordinates
                                .design_to_user(loc.design(other_axis)),
                        );
                        if !distinct.iter().any(|&d| (d - val).abs() <= 1e-4) {
                            distinct.push(val);
                        }
                    }
                }
                distinct.sort_by(f64::total_cmp);
                if distinct.len() <= 1 {
                    continue;
                }
                let slice_val = clean_f64(
                    other_axis
                        .coordinates
                        .design_to_user(lower_loc.design(other_axis)),
                );
                let min_val = distinct
                    .iter()
                    .copied()
                    .rfind(|&val| val < slice_val - 1e-4)
                    .unwrap_or(slice_val);
                let max_val = distinct
                    .iter()
                    .copied()
                    .find(|&val| val > slice_val + 1e-4)
                    .unwrap_or(slice_val);
                support.insert(
                    other_axis.coordinates.tag.clone(),
                    [clean_f64(min_val), slice_val, clean_f64(max_val)],
                );
            }

            let p0 = [lower_pt.position().x, lower_pt.position().y];
            let p1 = [upper_pt.position().x, upper_pt.position().y];
            let chord_len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]);
            let (frame, controls_pair) = if chord_len >= 1e-6 {
                (
                    TrajectoryFrame::Chord,
                    [
                        clean_pt(world_to_chord(p0, p1, rec.controls[0])),
                        clean_pt(world_to_chord(p0, p1, rec.controls[1])),
                    ],
                )
            } else {
                (
                    TrajectoryFrame::World,
                    [clean_pt(rec.controls[0]), clean_pt(rec.controls[1])],
                )
            };

            let support_key: Vec<(String, [i64; 3])> = support
                .iter()
                .map(|(tag, vals)| {
                    (
                        tag.clone(),
                        [
                            (vals[0] * 10_000.0).round() as i64,
                            (vals[1] * 10_000.0).round() as i64,
                            (vals[2] * 10_000.0).round() as i64,
                        ],
                    )
                })
                .collect();
            let easing_disc = match rec.easing {
                HoiEasing::Linear => 0_u8,
                HoiEasing::EaseIn => 1_u8,
                HoiEasing::EaseOut => 2_u8,
                HoiEasing::EaseInOut => 3_u8,
            };
            let group_key = GroupKey {
                axis_tag: rec.axis.tag.clone(),
                lower_key: coord_key(&lower_user),
                upper_key: coord_key(&upper_user),
                support_key,
                chord_frame: frame == TrajectoryFrame::Chord,
                easing: easing_disc,
            };

            let entry = grouped.entry(group_key).or_insert_with(|| GroupPayload {
                axis_tag: rec.axis.tag.clone(),
                span: [
                    location_spec_for(&lower_user, axes_doc),
                    location_spec_for(&upper_user, axes_doc),
                ],
                support,
                frame,
                easing: rec.easing,
                controls: BTreeMap::new(),
            });
            entry.controls.insert(node_ident, controls_pair);
        }

        let mut used_ids: BTreeSet<String> = BTreeSet::new();
        for (index, payload) in grouped.into_values().enumerate() {
            let base_id = format!(
                "hoi_{}_{}",
                sanitize_identifier(&payload.axis_tag, "axis"),
                index
            );
            let mut traj_id = base_id.clone();
            let mut suffix = 1_usize;
            while !used_ids.insert(traj_id.clone()) {
                traj_id = format!("{base_id}_{suffix}");
                suffix += 1;
            }
            glyph.trajectories.push(Trajectory {
                id: traj_id,
                axis: payload.axis_tag,
                span: payload.span,
                support: payload.support,
                targets: Vec::new(),
                frame: payload.frame,
                handle_policy: HandlePolicy::FollowNode,
                curve: TrajectoryCurve::CubicBezier {
                    controls: payload.controls,
                },
                timing: unmap_timing(payload.easing),
                join_lower: None,
                join_upper: None,
                suspended: None,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::font::compiler::HoiBakeOptions;
    use crate::font::project::Project;
    use crate::font::var_model::Location;

    fn minimal_lilufo_json() -> &'static str {
        r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Lilufo Test Sans",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [{"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700}],
    "bookmarks": {
      "regular": {"at": {"wght": 400}},
      "bold": {"at": {"wght": 700}}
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
}"#
    }

    fn multi_axis_hoi_lilufo_json() -> &'static str {
        r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Lilufo HOI Multi",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 900},
      {"tag": "opsz", "name": "Optical Size", "min": 14, "default": 14, "max": 144}
    ],
    "bookmarks": {
      "regular": {"at": {"wght": 400, "opsz": 14}},
      "black": {"at": {"wght": 900, "opsz": 14}},
      "regular_display": {"at": {"wght": 400, "opsz": 144}},
      "black_display": {"at": {"wght": 900, "opsz": 144}}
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
    "a": {
      "unicodes": ["U+0061"],
      "origin": {
        "at": "@regular",
        "width": 500,
        "contours": [
          {
            "id": "outer",
            "segments": [
              ["M", "bl", [100, 0]],
              ["L", "br", [300, 0]],
              ["L", "tr", [300, 500]],
              ["L", "tl", [100, 500]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "black",
          "at": "@black",
          "width": 600,
          "contours": {
            "outer": {
              "bl": [[60, 0]],
              "br": [[500, 0]],
              "tr": [[500, 500]],
              "tl": [[60, 500]]
            }
          }
        },
        {
          "id": "regular_display",
          "at": "@regular_display",
          "width": 520,
          "contours": {
            "outer": {
              "bl": [[110, 0]],
              "br": [[310, 0]],
              "tr": [[310, 520]],
              "tl": [[110, 520]]
            }
          }
        },
        {
          "id": "black_display",
          "at": "@black_display",
          "width": 620,
          "contours": {
            "outer": {
              "bl": [[70, 0]],
              "br": [[510, 0]],
              "tr": [[510, 520]],
              "tl": [[70, 520]]
            }
          }
        }
      ],
      "trajectories": [
        {
          "id": "tail_curve",
          "axis": "wght",
          "span": ["@regular", "@black"],
          "frame": "chord",
          "handle_policy": "follow_node",
          "curve": {
            "kind": "cubic_bezier",
            "controls": {
              "outer.br": [[0.2, 80], [0.5, 80]]
            }
          },
          "timing": "linear"
        }
      ]
    }
  }
}"#
    }

    #[test]
    fn open_single_file_and_directory_lilufo_in_project() {
        let temp = tempfile::tempdir().expect("tempdir");
        let single = temp.path().join("Test.lilufo.json");
        std::fs::write(&single, minimal_lilufo_json()).expect("write single file");

        let project = Project::load(&single).expect("load .lilufo.json");
        assert!(project.glyph_names().any(|name| name == "I"));
        let single_sources = project.glyph_sources("I").expect("glyph sources").len();
        assert_eq!(single_sources, 2, "expected 2 authored masters");

        let dir = temp.path().join("Test.lilufo");
        let doc = lilufo::load_path(&single).expect("load single");
        lilufo::save_dir(&doc, &dir).expect("save dir");

        let dir_project = Project::load(&dir).expect("load .lilufo directory");
        assert!(dir_project.glyph_names().any(|name| name == "I"));
        assert_eq!(
            dir_project
                .glyph_sources("I")
                .expect("dir glyph sources")
                .len(),
            single_sources
        );
    }

    #[test]
    fn multi_axis_lilufo_bridges_trajectories_natively_without_baking_extra_masters() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("HoiMulti.lilufo.json");
        std::fs::write(&path, multi_axis_hoi_lilufo_json()).expect("write lilufo");

        let project = Project::load(&path).expect("load multi-axis HOI lilufo");
        // Only the 4 authored masters exist — no intermediate HOI_* UFOs.
        assert_eq!(project.glyph_sources("a").expect("sources").len(), 4);

        // Both opsz=14 and opsz=144 Weight slices received native HOI trajectory records.
        let records = project.hoi_trajectories().expect("hoi trajectories");
        assert_eq!(records.len(), 2, "expected 1 record per opsz slice");
        for record in &records {
            project
                .bind_hoi_trajectory(record)
                .expect("bridged record must bind cleanly");
        }

        // Intervals cover both Weight slices and both Optical Size slices.
        let intervals = project.hoi_intervals("a").expect("hoi intervals");
        assert_eq!(intervals.len(), 4);
        assert_eq!(intervals[0].axis_name, "Weight");

        // Preview and variable compilation succeed with the bridged HOI curves.
        let mid_loc = Location::from([("Weight".into(), 0.5), ("Optical Size".into(), 0.0)]);
        let hoi_preview = project
            .preview_hoi_trajectories("a", &mid_loc, &records)
            .expect("hoi preview");
        let linear_preview = project
            .preview_hoi_trajectories("a", &mid_loc, &[])
            .expect("linear preview");
        assert_ne!(hoi_preview, linear_preview, "bridged HOI must bend preview");

        let (_, report) = project
            .babelfont_snapshot_with_hoi(HoiBakeOptions::default())
            .expect("bake multi-axis HOI");
        assert!(report.generated_layers > 0);
        let compiled = project.compile().expect("compile multi-axis HOI font");
        assert_eq!(compiled.axis_tags, ["wght", "opsz"]);
    }

    #[test]
    fn roundtrip_write_back_lilufo_json_edits_outline_width_and_preserves_hoi_and_metadata() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("HoiMeta.lilufo.json");
        let mut initial_doc: lilufo::Document =
            serde_json::from_str(multi_axis_hoi_lilufo_json()).expect("parse multi-axis fixture");
        initial_doc.design_md = Some("# Preserved Design Notes\n".into());
        initial_doc
            .font
            .extensions
            .insert("com.example.custom".into(), serde_json::json!("keep-me"));
        initial_doc.glyphs.get_mut("a").expect("glyph a").note = Some("keep glyph note".into());
        lilufo::save_single_file(&initial_doc, &path).expect("write initial .lilufo.json");

        let mut project = Project::load(&path).expect("load .lilufo.json");
        let regular_layer = project
            .document_sources()
            .next()
            .expect("default source")
            .default_layer();
        let tl_id = project
            .document_layer("a", &regular_layer)
            .expect("regular layer of a")
            .contours()
            .next()
            .expect("outer contour")
            .points()
            .nth(3)
            .expect("tl point")
            .id();

        project
            .edit_document_layer("a", &regular_layer, |draft| {
                draft.set_width(545.0)?;
                draft.set_point_position(tl_id, kurbo::Point::new(115.0, 510.0))?;
                Ok(())
            })
            .expect("edit glyph a");
        project.save().expect("save .lilufo.json via write-back");

        let saved_doc = lilufo::load_path(&path).expect("reload saved .lilufo.json");
        let validation = lilufo::validate(&saved_doc);
        assert!(
            validation.ok,
            "saved .lilufo.json must validate cleanly: {:?}",
            validation.diagnostics
        );
        assert_eq!(
            saved_doc.design_md.as_deref(),
            Some("# Preserved Design Notes\n"),
            "non-outline DESIGN.md must survive write-back"
        );
        assert_eq!(
            saved_doc.font.extensions.get("com.example.custom"),
            Some(&serde_json::json!("keep-me")),
            "custom font extensions must survive write-back"
        );
        let saved_a = saved_doc.glyphs.get("a").expect("saved glyph a");
        assert_eq!(
            saved_a.note.as_deref(),
            Some("keep glyph note"),
            "glyph note must survive write-back"
        );
        assert!(
            (saved_a.origin.width - 545.0).abs() < 1e-6,
            "edited origin width must persist: got {}",
            saved_a.origin.width
        );
        assert_eq!(
            saved_a.trajectories, initial_doc.glyphs["a"].trajectories,
            "untouched HOI trajectory must be preserved losslessly"
        );

        let reopened = Project::load(&path).expect("reopen saved .lilufo.json");
        let reopened_layer = reopened
            .document_sources()
            .next()
            .expect("reopened source")
            .default_layer();
        let reopened_a = reopened
            .document_layer("a", &reopened_layer)
            .expect("reopened glyph a");
        assert!(
            (reopened_a.width() - 545.0).abs() < 1e-6,
            "reopened width must match saved width"
        );
        let reopened_tl = reopened_a
            .contours()
            .next()
            .expect("reopened outer contour")
            .points()
            .nth(3)
            .expect("reopened tl point")
            .position();
        assert!(
            (reopened_tl.x - 115.0).abs() < 1e-4 && (reopened_tl.y - 510.0).abs() < 1e-4,
            "edited contour point must round-trip: got {reopened_tl:?}"
        );
        let reopened_hoi = reopened
            .hoi_trajectories()
            .expect("reopened HOI trajectories");
        assert_eq!(
            reopened_hoi.len(),
            2,
            "reopened multi-axis HOI must keep both opsz slices"
        );
    }

    #[test]
    fn roundtrip_write_back_lilufo_directory_updates_outline_width_kerning_and_hoi() {
        use crate::font::canonical_metadata::KerningParticipant;
        use crate::font::model::hoi_trajectories::HoiEasing;

        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("HoiDir.lilufo");
        let initial_doc: lilufo::Document =
            serde_json::from_str(multi_axis_hoi_lilufo_json()).expect("parse fixture");
        lilufo::save_dir(&initial_doc, &dir).expect("save initial .lilufo directory");

        let mut project = Project::load(&dir).expect("load .lilufo directory");
        let regular_source = project.document_sources().next().expect("regular source");
        let regular_source_id = regular_source.id();
        let regular_layer = regular_source.default_layer();
        let bl_id = project
            .document_layer("a", &regular_layer)
            .expect("regular layer")
            .contours()
            .next()
            .expect("outer contour")
            .points()
            .next()
            .expect("bl point")
            .id();

        project
            .edit_document_layer("a", &regular_layer, |draft| {
                draft.set_width(530.0)?;
                draft.set_point_position(bl_id, kurbo::Point::new(90.0, 12.0))?;
                Ok(())
            })
            .expect("edit outline and width");

        project
            .edit_document_source_metadata(regular_source_id, |draft| {
                let mut metadata = draft.font_metadata().clone();
                metadata
                    .set_kerning_pair(
                        KerningParticipant::glyph("a").expect("left glyph"),
                        KerningParticipant::glyph("a").expect("right glyph"),
                        Some(-24.0),
                    )
                    .expect("set kerning pair");
                draft.set_font_metadata(metadata);
                Ok(())
            })
            .expect("edit kerning");

        let mut records = project.hoi_trajectories().expect("read bridged HOI");
        assert_eq!(records.len(), 2, "expected 2 bridged HOI records");
        records[0].controls[0][1] = 140.0;
        records[0].controls[1][1] = 140.0;
        records[0].easing = HoiEasing::EaseInOut;
        project
            .set_hoi_trajectories(&records)
            .expect("install edited HOI");

        project
            .save()
            .expect("save .lilufo directory via write-back");

        let saved_doc = lilufo::load_path(&dir).expect("reload saved .lilufo directory");
        let validation = lilufo::validate(&saved_doc);
        assert!(
            validation.ok,
            "saved .lilufo directory must validate cleanly: {:?}",
            validation.diagnostics
        );
        let saved_a = saved_doc.glyphs.get("a").expect("saved glyph a");
        assert!(
            (saved_a.origin.width - 530.0).abs() < 1e-6,
            "saved directory width must be 530"
        );
        assert!(
            saved_a.trajectories.iter().any(|traj| {
                traj.frame == lilufo::model::hoi::TrajectoryFrame::Chord
                    && traj.timing
                        == lilufo::model::hoi::TrajectoryTiming::Preset("ease_in_out".into())
            }),
            "edited HOI trajectory must round-trip as Chord frame with ease_in_out timing: {:?}",
            saved_a.trajectories
        );
        assert!(
            saved_doc.kerning.values().any(|table| {
                table
                    .pairs
                    .iter()
                    .any(|pair| pair.0 == "a" && pair.1 == "a")
            }),
            "edited kerning pair must persist into .lilufo directory"
        );

        let reopened = Project::load(&dir).expect("reopen saved .lilufo directory");
        let reopened_source = reopened.document_sources().next().expect("reopened source");
        let reopened_a = reopened
            .document_layer("a", &reopened_source.default_layer())
            .expect("reopened glyph a");
        assert!(
            (reopened_a.width() - 530.0).abs() < 1e-6,
            "reopened directory width must match"
        );
        let reopened_bl = reopened_a
            .contours()
            .next()
            .expect("contour")
            .points()
            .next()
            .expect("bl point")
            .position();
        assert!(
            (reopened_bl.x - 90.0).abs() < 1e-4 && (reopened_bl.y - 12.0).abs() < 1e-4,
            "reopened directory point must match: got {reopened_bl:?}"
        );
        let reopened_records = reopened.hoi_trajectories().expect("reopened directory HOI");
        assert!(
            reopened_records.iter().any(|rec| {
                rec.easing == HoiEasing::EaseInOut
                    && (rec.controls[0][1] - 140.0).abs() < 1e-2
                    && (rec.controls[1][1] - 140.0).abs() < 1e-2
            }),
            "edited HOI controls and easing must survive directory round-trip: {reopened_records:?}"
        );

        // Also exercise the direct `write_back(source, working)` API on a `.lilufo/` directory.
        let direct_dir = temp.path().join("Direct.lilufo");
        lilufo::save_dir(&initial_doc, &direct_dir).expect("save direct target dir");
        let working_dir = temp.path().join("working");
        let report = lilufo::export_designspace_masters_only(&saved_doc, None, &working_dir)
            .expect("export working copy");
        super::write_back(&direct_dir, &report.designspace_path)
            .expect("direct write_back to .lilufo directory");
        let direct_reloaded = lilufo::load_path(&direct_dir).expect("reload direct target dir");
        assert!(
            (direct_reloaded.glyphs["a"].origin.width - 530.0).abs() < 1e-6,
            "direct write_back must persist edited width"
        );
    }

    fn three_master_pass_through_lilufo_json() -> &'static str {
        r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Lilufo PassThrough Sans",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [{"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 900}],
    "bookmarks": {
      "regular": {"at": {"wght": 400}, "coverage": "full"},
      "medium": {"at": {"wght": 650}, "coverage": "full"},
      "black": {"at": {"wght": 900}, "coverage": "full"}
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
    "a": {
      "unicodes": ["U+0061"],
      "origin": {
        "at": "@regular",
        "width": 500,
        "contours": [
          {
            "id": "outer",
            "segments": [
              ["M", "bl", [100, 0]],
              ["L", "br", [200, 0]],
              ["L", "tr", [200, 500]],
              ["L", "tl", [100, 500]],
              ["Z"]
            ]
          }
        ]
      },
      "samples": [
        {
          "id": "medium",
          "at": "@medium",
          "interpolation": "hoi_pass_through",
          "width": 550,
          "contours": {
            "outer": {
              "bl": [[100, 0]],
              "br": [[300, 80]],
              "tr": [[300, 500]],
              "tl": [[100, 500]]
            }
          }
        },
        {
          "id": "black",
          "at": "@black",
          "width": 600,
          "contours": {
            "outer": {
              "bl": [[100, 0]],
              "br": [[400, 0]],
              "tr": [[400, 500]],
              "tl": [[100, 500]]
            }
          }
        }
      ]
    }
  }
}"#
    }

    #[test]
    fn hoi_pass_through_three_master_bridges_catmull_rom_and_preserves_on_write_back() {
        use lilufo::model::glyph::SampleInterpolation;
        use lilufo::model::hoi::catmull_rom_hermite_controls;

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("PassThrough.lilufo.json");
        std::fs::write(&path, three_master_pass_through_lilufo_json())
            .expect("write pass-through lilufo");

        let (_, warnings) = super::open_project(&path).expect("open pass-through lilufo");
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("Bridged") && warning.contains("hoi_pass_through")),
            "expected informative Catmull-Rom bridge message, got {warnings:?}"
        );
        assert!(
            !warnings
                .iter()
                .any(|warning| warning.contains("linear knot interpolation")),
            "old fallback warning must be replaced: {warnings:?}"
        );

        let mut project = Project::load(&path).expect("load pass-through project");
        let records = project.hoi_trajectories().expect("read bridged HOI");
        // Only `outer.br` bends nonlinearly through (200,0) -> (300,80) -> (400,0):
        // 1 record on [400, 650] and 1 record on [650, 900].
        assert_eq!(
            records.len(),
            2,
            "expected 2 Catmull-Rom HOI records for outer.br across both spans, got {records:?}"
        );

        let (exp_c1_low, exp_c2_low) = catmull_rom_hermite_controls(
            None,
            0.0,
            [200.0, 0.0],
            0.5,
            [300.0, 80.0],
            Some((1.0, [400.0, 0.0])),
        );
        let (exp_c1_hi, exp_c2_hi) = catmull_rom_hermite_controls(
            Some((0.0, [200.0, 0.0])),
            0.5,
            [300.0, 80.0],
            1.0,
            [400.0, 0.0],
            None,
        );

        let low = records
            .iter()
            .find(|rec| (rec.lower.location - 400.0).abs() < 1e-3)
            .expect("lower span record");
        let hi = records
            .iter()
            .find(|rec| (rec.lower.location - 650.0).abs() < 1e-3)
            .expect("upper span record");
        assert!(
            (low.controls[0][0] - exp_c1_low[0]).abs() < 1e-3
                && (low.controls[0][1] - exp_c1_low[1]).abs() < 1e-3
                && (low.controls[1][0] - exp_c2_low[0]).abs() < 1e-3
                && (low.controls[1][1] - exp_c2_low[1]).abs() < 1e-3,
            "lower span controls must match exact Catmull-Rom Hermite tangents: got {:?}, expected [{exp_c1_low:?}, {exp_c2_low:?}]",
            low.controls
        );
        assert!(
            (hi.controls[0][0] - exp_c1_hi[0]).abs() < 1e-3
                && (hi.controls[0][1] - exp_c1_hi[1]).abs() < 1e-3
                && (hi.controls[1][0] - exp_c2_hi[0]).abs() < 1e-3
                && (hi.controls[1][1] - exp_c2_hi[1]).abs() < 1e-3,
            "upper span controls must match exact Catmull-Rom Hermite tangents: got {:?}, expected [{exp_c1_hi:?}, {exp_c2_hi:?}]",
            hi.controls
        );

        // Verify midpoint preview bends smoothly and matches lilufo::evaluate_glyph.
        let doc = lilufo::load_path(&path).expect("load doc");
        for (norm, user_wght) in [(0.25_f64, 525.0_f64), (0.75_f64, 775.0_f64)] {
            let loc = Location::from([("Weight".into(), norm)]);
            let curved = project
                .preview_hoi_trajectories("a", &loc, &records)
                .expect("curved midpoint preview");
            let linear = project
                .preview_hoi_trajectories("a", &loc, &[])
                .expect("linear midpoint preview");
            assert_ne!(
                curved, linear,
                "bridged Catmull-Rom preview at wght={user_wght} must deviate from linear"
            );
            let eval = lilufo::evaluate_glyph(
                &doc,
                None,
                "a",
                &std::collections::BTreeMap::from([("wght".into(), user_wght)]),
            )
            .expect("evaluate lilufo midpoint");
            let expected_br = eval.contours[0].nodes["br"];
            // Inspect `outer.br` (second path element: LineTo).
            let actual_br = match curved.elements()[1] {
                kurbo::PathEl::LineTo(pt) => [pt.x, pt.y],
                other => panic!("expected LineTo for outer.br, got {other:?}"),
            };
            assert!(
                (actual_br[0] - expected_br[0]).abs() < 1e-2
                    && (actual_br[1] - expected_br[1]).abs() < 1e-2,
                "midpoint at wght={user_wght} must match lilufo evaluator: got {actual_br:?}, expected {expected_br:?}"
            );
        }

        // Edit width and save via write-back: SampleInterpolation::HoiPassThrough must survive
        // and no duplicate explicit trajectories should be added.
        let regular_layer = project
            .document_sources()
            .next()
            .expect("regular source")
            .default_layer();
        project
            .edit_document_layer("a", &regular_layer, |draft| {
                draft.set_width(512.0)?;
                Ok(())
            })
            .expect("edit width");
        project.save().expect("save pass-through via write-back");

        let saved_doc = lilufo::load_path(&path).expect("reload saved pass-through");
        let validation = lilufo::validate(&saved_doc);
        assert!(
            validation.ok,
            "saved pass-through lilufo must validate cleanly: {:?}",
            validation.diagnostics
        );
        let saved_a = &saved_doc.glyphs["a"];
        assert!(
            (saved_a.origin.width - 512.0).abs() < 1e-6,
            "edited width must persist"
        );
        let medium = saved_a
            .samples
            .iter()
            .find(|sample| sample.id == "medium")
            .expect("medium sample");
        assert_eq!(
            medium.interpolation,
            SampleInterpolation::HoiPassThrough,
            "write_back must preserve SampleInterpolation::HoiPassThrough"
        );
        assert!(
            saved_a.trajectories.is_empty(),
            "untouched bridged pass-through curves must not duplicate into explicit trajectories: {:?}",
            saved_a.trajectories
        );
    }

    #[test]
    fn bookmarks_glyph_status_and_specimens_roundtrip_through_project_and_write_back() {
        use std::collections::BTreeMap;

        use lilufo::model::axes::{Bookmark, BookmarkCoverage};
        use lilufo::model::font::AssetPointer;
        use lilufo::model::glyph::GlyphStatus;
        use lilufo::model::specimen::{
            SpecimenLine, SpecimenProvenance, SpecimenSheet, SpecimensDocument,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("MetadataBridge.lilufo.json");
        let mut initial_doc: lilufo::Document =
            serde_json::from_str(minimal_lilufo_json()).expect("parse minimal fixture");
        initial_doc
            .axes
            .as_mut()
            .expect("axes present")
            .bookmarks
            .insert(
                "medium_pole".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 550.0)]),
                    coverage: BookmarkCoverage::Sparse,
                },
            );
        initial_doc.glyphs.get_mut("I").expect("glyph I").status = GlyphStatus::NeedsReview;
        initial_doc.font.assets.insert(
            "sheet_png".into(),
            AssetPointer {
                sha256: "0".repeat(64),
                size: 128,
                media_type: "image/png".into(),
                uri: "assets/sheet.png".into(),
            },
        );
        initial_doc.specimens = Some(SpecimensDocument {
            sheets: BTreeMap::from([(
                "revival".into(),
                SpecimenSheet {
                    asset: "sheet_png".into(),
                    provenance: SpecimenProvenance::PublicDomainScan,
                    width_px: 1200,
                    height_px: 400,
                    source_note: Some("Calibrated revival line".into()),
                    prompt_note: None,
                    lines: vec![SpecimenLine {
                        id: "display_72".into(),
                        text: "III".into(),
                        at: BTreeMap::from([("opsz".into(), 72.0)]),
                        baseline_px: [[0.0, 200.0], [1000.0, 200.0]],
                        cap_height_px: Some(150.0),
                        x_height_px: None,
                        px_per_upm: 0.072,
                    }],
                },
            )]),
        });
        lilufo::save_single_file(&initial_doc, &path).expect("save metadata fixture");

        let mut project = Project::load(&path).expect("load metadata fixture");
        let ds_lib = project
            .document_designspace_lib()
            .expect("designspace lib present");
        let bookmarks = super::read_bookmarks_from_lib(&ds_lib);
        assert_eq!(
            bookmarks.len(),
            3,
            "all 3 bookmarks should bridge into Designspace lib: {bookmarks:?}"
        );
        let medium_bm = bookmarks
            .iter()
            .find(|bm| bm.name == "medium_pole")
            .expect("medium_pole bookmark bridged");
        assert_eq!(medium_bm.coverage, "sparse", "coverage preserved");
        assert_eq!(
            medium_bm.location.get("wght"),
            Some(&550.0),
            "bookmark location preserved"
        );

        let specimens = super::read_specimens_from_lib(&ds_lib);
        assert_eq!(
            specimens.len(),
            1,
            "specimen line should bridge into Designspace lib: {specimens:?}"
        );
        assert_eq!(
            specimens[0].name, "revival · display_72",
            "specimen name preserved"
        );
        assert_eq!(specimens[0].text, "III", "specimen text preserved");
        assert!(
            (specimens[0].size - 72.0).abs() < 1e-6,
            "specimen opsz size preserved: got {}",
            specimens[0].size
        );

        let default_source = project
            .source_id(project.default_source_index())
            .expect("default source id");
        let src_lib = project
            .document_source_lib(default_source)
            .expect("default source lib");
        let statuses = super::read_glyph_statuses_from_lib(&src_lib);
        assert_eq!(
            statuses.get("I").map(String::as_str),
            Some("needs_review"),
            "glyph status bridged into default source lib"
        );

        // Edit width and save via write-back; bookmarks, status, and specimens survive intact.
        let layer = project
            .document_source(default_source)
            .expect("default source")
            .default_layer();
        project
            .edit_document_layer("I", &layer, |draft| {
                draft.set_width(275.0)?;
                Ok(())
            })
            .expect("edit width");
        project.save().expect("save via write-back");

        let saved_doc = lilufo::load_path(&path).expect("reload saved lilufo");
        let report = lilufo::validate(&saved_doc);
        assert!(
            report.ok,
            "saved document must validate cleanly: {:?}",
            report.diagnostics
        );
        let saved_bm = saved_doc
            .axes
            .as_ref()
            .expect("axes saved")
            .bookmarks
            .get("medium_pole")
            .expect("medium_pole bookmark persisted");
        assert_eq!(
            saved_bm.coverage,
            BookmarkCoverage::Sparse,
            "sparse bookmark coverage persisted"
        );
        assert_eq!(
            saved_bm.at.get("wght"),
            Some(&550.0),
            "bookmark coordinate persisted"
        );
        assert_eq!(
            saved_doc.glyphs["I"].status,
            GlyphStatus::NeedsReview,
            "glyph status persisted on write-back"
        );
        assert_eq!(
            saved_doc.specimens, initial_doc.specimens,
            "specimens document preserved on write-back"
        );
    }

    #[test]
    fn contour_grammar_zc_zq_q_ring_circular_arc_and_compile_roundtrip() {
        use lilufo::model::glyph::Segment;

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("Draft4Contours.lilufo.json");
        std::fs::write(
            &path,
            r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Draft4 Contours",
    "upm": 1024,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700},
      {"tag": "ROT1", "name": "Rotation", "min": 0, "default": 0, "max": 90}
    ],
    "bookmarks": {
      "regular": {"at": {"wght": 400, "ROT1": 0}, "coverage": "full"},
      "bold": {"at": {"wght": 700, "ROT1": 0}, "coverage": "full"},
      "rotated": {"at": {"wght": 400, "ROT1": 90}, "coverage": "sparse"}
    }
  },
  "style": {
    "name": "Upright",
    "vertical_metrics": {
      "typo_ascender": 816,
      "typo_descender": -208,
      "typo_line_gap": 0,
      "win_ascent": 1024,
      "win_descent": 256,
      "hhea_ascender": 816,
      "hhea_descender": -208,
      "hhea_line_gap": 0
    }
  },
  "glyphs": {
    "o": {
      "unicodes": ["U+006F"],
      "origin": {
        "at": "@regular",
        "width": 576,
        "contours": [{
          "id": "outer",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "bottom", [288, -12], {"smooth": "g2"}],
            ["C", "right", [452, -12], [536, 104], [536, 264], {"smooth": "g2"}],
            ["C", "top", [536, 424], [452, 540], [288, 540], {"smooth": "g2"}],
            ["C", "left", [124, 540], [40, 424], [40, 264], {"smooth": "g2"}],
            ["ZC", [40, 104], [124, -12]]
          ]
        }]
      },
      "samples": [{
        "id": "bold",
        "at": "@bold",
        "width": 608,
        "contours": {
          "outer": {
            "bottom": [[304, -12]],
            "right": [[484, -12], [576, 104], [576, 264]],
            "top": [[576, 424], [484, 540], [304, 540]],
            "left": [[124, 540], [32, 424], [32, 264]],
            "Z": [[32, 104], [124, -12]]
          }
        }
      }]
    },
    "qclose": {
      "unicodes": ["U+0071"],
      "origin": {
        "at": "@regular",
        "width": 500,
        "contours": [{
          "id": "quad2",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "p0", [250, 0]],
            ["Q", "p1", [450, 0], [450, 250]],
            ["Q", "p2", [450, 500], [250, 500]],
            ["ZQ", [50, 500], [50, 0]]
          ]
        }]
      },
      "samples": [{
        "id": "bold",
        "at": "@bold",
        "width": 540,
        "contours": {
          "quad2": {
            "p0": [[270, 0]],
            "p1": [[490, 0], [490, 250]],
            "p2": [[490, 500], [270, 500]],
            "Z": [[40, 500], [40, 0]]
          }
        }
      }]
    },
    "circle": {
      "unicodes": ["U+25CB"],
      "origin": {
        "at": "@regular",
        "width": 640,
        "contours": [{
          "id": "ring",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["Q_RING", "ring0", [[560, 80], [560, 560], [80, 560], [80, 80]]]
          ]
        }]
      }
    },
    "plus": {
      "unicodes": ["U+002B"],
      "origin": {
        "at": "@regular",
        "width": 640,
        "contours": [{
          "id": "bar",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "bl", [280, 80]],
            ["L", "br", [360, 80]],
            ["L", "tr", [360, 560]],
            ["L", "tl", [280, 560]],
            ["Z"]
          ]
        }]
      },
      "samples": [{
        "id": "rotated_90",
        "at": "@rotated",
        "width": 640,
        "contours": {
          "bar": {
            "bl": [[560, 280]],
            "br": [[560, 360]],
            "tr": [[80, 360]],
            "tl": [[80, 280]]
          }
        }
      }],
      "trajectories": [{
        "id": "bar_arc_rotate",
        "axis": "ROT1",
        "span": ["@regular", "@rotated"],
        "targets": ["bar.*"],
        "frame": "world",
        "handle_policy": "rotate_with_tangent",
        "curve": {"kind": "circular_arc", "center": [320, 320], "direction": "ccw", "sweep_deg": 90},
        "timing": "linear"
      }]
    }
  }
}"#,
        )
        .expect("write contour fixture");

        let mut project = Project::load(&path).expect("load draft.4 contour fixture");
        let records = project.hoi_trajectories().expect("read bridged arc HOI");
        assert_eq!(
            records.len(),
            4,
            "90-deg circular_arc with sweep_deg=90 must bridge all 4 bar nodes"
        );

        // Compile to a real OpenType variable TTF.
        let compiled = project.compile().expect("compile variable TTF");
        assert_eq!(
            compiled.axis_tags,
            ["wght", "ROT1"],
            "compiled TTF must include both axes"
        );
        assert!(
            compiled.bytes.len() > 512,
            "compiled variable TTF must be non-trivial"
        );

        // Edit a point on `qclose`, `o`, and `circle` so write-back re-encodes ZQ, ZC, and Q_RING.
        let default_layer = project
            .document_sources()
            .next()
            .expect("default source")
            .default_layer();
        let qclose_p0 = project
            .document_layer("qclose", &default_layer)
            .expect("qclose layer")
            .contours()
            .next()
            .expect("qclose contour")
            .points()
            .next()
            .expect("qclose p0")
            .id();
        project
            .edit_document_layer("qclose", &default_layer, |draft| {
                draft.set_point_position(qclose_p0, kurbo::Point::new(260.0, 0.0))?;
                Ok(())
            })
            .expect("edit qclose");
        let o_bottom = project
            .document_layer("o", &default_layer)
            .expect("o layer")
            .contours()
            .next()
            .expect("o contour")
            .points()
            .next()
            .expect("o bottom")
            .id();
        project
            .edit_document_layer("o", &default_layer, |draft| {
                draft.set_point_position(o_bottom, kurbo::Point::new(292.0, -12.0))?;
                Ok(())
            })
            .expect("edit o");
        let circle_pt0 = project
            .document_layer("circle", &default_layer)
            .expect("circle layer")
            .contours()
            .next()
            .expect("circle contour")
            .points()
            .next()
            .expect("circle pt0")
            .id();
        project
            .edit_document_layer("circle", &default_layer, |draft| {
                draft.set_point_position(circle_pt0, kurbo::Point::new(564.0, 80.0))?;
                Ok(())
            })
            .expect("edit circle");

        project.save().expect("save edited contours via write-back");

        let saved = lilufo::load_path(&path).expect("reload saved contours");
        let report = lilufo::validate(&saved);
        assert!(
            report.ok,
            "saved ZC/ZQ/Q_RING/CircularArc doc must validate cleanly: {:?}",
            report.diagnostics
        );
        assert!(
            matches!(
                saved.glyphs["qclose"].origin.contours[0].segments.last(),
                Some(Segment::CloseQuad { controls }) if controls.len() == 2
            ),
            "2-control quadratic close must round-trip as Segment::CloseQuad, not CloseCubic: {:?}",
            saved.glyphs["qclose"].origin.contours[0].segments
        );
        assert!(
            matches!(
                saved.glyphs["o"].origin.contours[0].segments.last(),
                Some(Segment::CloseCubic { .. })
            ),
            "cubic close must round-trip as Segment::CloseCubic: {:?}",
            saved.glyphs["o"].origin.contours[0].segments
        );
        assert!(
            matches!(
                saved.glyphs["circle"].origin.contours[0].segments.as_slice(),
                [Segment::QuadRing { id, controls }] if id == "ring0" && controls.len() == 4
            ),
            "Q_RING must round-trip intact: {:?}",
            saved.glyphs["circle"].origin.contours[0].segments
        );
    }

    #[test]
    fn directory_save_preserves_assets_stat_labels_preferred_upright_style_and_open_helpers() {
        use lilufo::model::glyph::{ContourRole, Winding};

        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("MultiStylePackage.lilufo");
        let doc_json = r##"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Dormant Package",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"},
    "stat": {
      "elidable_fallback_name": "Regular",
      "design_axes": [{"tag": "wght", "name": "Weight", "ordering": 0}],
      "axis_values": [
        {"axis": "wght", "name": "Regular", "value": 400, "linked_value": 700, "elidable": true},
        {"axis": "wght", "name": "Bold", "value": 700}
      ]
    },
    "assets": {
      "ref_png": {
        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "size": 4,
        "media_type": "image/png",
        "uri": "assets/ref.png"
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
  "features": {
    "main_fea": "include (generated/mark.fea);",
    "generated": {
      "mark.fea": "# Generated mark placeholder"
    }
  },
  "styles": {
    "italic": {
      "style": {
        "name": "Italic",
        "italic_angle": -12,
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
        "ItalicOnly": {
          "origin": {"at": "@regular", "width": 400, "contours": []}
        }
      }
    },
    "upright": {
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
        "H": {
          "unicodes": ["U+0048"],
          "variation_sequences": [["U+0048", "U+FE0E"]],
          "opentype_category": "base",
          "origin": {
            "at": "@regular",
            "width": 600,
            "components": [{
              "id": "serif0",
              "base": "Part",
              "translate": [10, 0],
              "glyf_flags": ["use_my_metrics", "round_xy_to_grid"]
            }],
            "contours": [
              {
                "id": "skeleton",
                "role": "open",
                "winding": "open",
                "segments": [
                  ["M", "s0", [100, 0]],
                  ["L", "s1", [100, 700]]
                ]
              },
              {
                "id": "stem",
                "role": "outer",
                "winding": "ccw",
                "segments": [
                  ["M", "bl", [80, 0]],
                  ["L", "br", [160, 0]],
                  ["L", "tr", [160, 700]],
                  ["L", "tl", [80, 700]],
                  ["Z"]
                ]
              }
            ]
          },
          "samples": [{
            "id": "bold",
            "at": "@bold",
            "width": 660,
            "contours": {
              "skeleton": {"s0": [[100, 0]], "s1": [[100, 700]]},
              "stem": {"bl": [[60, 0]], "br": [[200, 0]], "tr": [[200, 700]], "tl": [[60, 700]]}
            }
          }]
        },
        "Part": {
          "origin": {
            "at": "@regular",
            "width": 100,
            "contours": [{
              "id": "box",
              "segments": [
                ["M", "a", [0, 0]],
                ["L", "b", [50, 0]],
                ["L", "c", [50, 50]],
                ["L", "d", [0, 50]],
                ["Z"]
              ]
            }]
          },
          "samples": [{
            "id": "bold",
            "at": "@bold",
            "width": 100,
            "contours": {"box": {"a": [[0, 0]], "b": [[60, 0]], "c": [[60, 50]], "d": [[0, 50]]}}
          }]
        }
      }
    }
  }
}"##;
        let doc: lilufo::Document = serde_json::from_str(doc_json).expect("parse multi-style doc");
        lilufo::save_dir(&doc, &dir).expect("save dir");
        std::fs::create_dir_all(dir.join("assets")).expect("create assets dir");
        std::fs::write(dir.join("assets/ref.png"), [0x89, 0x50, 0x4E, 0x47])
            .expect("write specimen asset");
        std::fs::write(dir.join("NOTES.txt"), "keep unmanaged file").expect("write notes");

        let mut project = Project::load(&dir).expect("load multi-style package with STAT labels");
        assert!(
            project.glyph_names().any(|name| name == "H"),
            "preferred style order must open upright instead of alphabetical italic"
        );
        assert!(
            !project.glyph_names().any(|name| name == "ItalicOnly"),
            "italic-only glyphs must not appear when opening upright"
        );

        // Compile must resolve features/generated/mark.fea from the working copy.
        let compiled = project
            .compile()
            .expect("compile multi-style STAT + generated fea package");
        assert_eq!(compiled.axis_tags, ["wght"], "compiled axis tag");

        // Edit closed contour on H in both Regular and Bold, then save.
        let sources: Vec<_> = project
            .document_sources()
            .map(|src| src.default_layer())
            .collect();
        let regular_pt = project
            .document_layer("H", &sources[0])
            .expect("regular H")
            .contours()
            .next()
            .expect("stem contour")
            .points()
            .next()
            .expect("bl point")
            .id();
        project
            .edit_document_layer("H", &sources[0], |draft| {
                draft.set_width(615.0)?;
                draft.set_point_position(regular_pt, kurbo::Point::new(84.0, 0.0))?;
                Ok(())
            })
            .expect("edit regular H");
        let bold_pt = project
            .document_layer("H", &sources[1])
            .expect("bold H")
            .contours()
            .next()
            .expect("bold stem contour")
            .points()
            .next()
            .expect("bold bl point")
            .id();
        project
            .edit_document_layer("H", &sources[1], |draft| {
                draft.set_point_position(bold_pt, kurbo::Point::new(64.0, 0.0))?;
                Ok(())
            })
            .expect("edit bold H");
        project.save().expect("save multi-style directory");

        assert_eq!(
            std::fs::read(dir.join("assets/ref.png")).expect("assets/ref.png must survive save"),
            [0x89, 0x50, 0x4E, 0x47],
            "binary asset bytes must survive directory save"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("NOTES.txt")).expect("NOTES.txt must survive save"),
            "keep unmanaged file",
            "unmanaged top-level files must survive directory save"
        );

        let saved = lilufo::load_path(&dir).expect("reload saved directory");
        let report = lilufo::validate(&saved);
        assert!(
            report.ok,
            "saved directory with open helpers and multi-style must validate: {:?}",
            report.diagnostics
        );
        assert!(
            saved.styles.contains_key("italic")
                && saved.styles["italic"].glyphs.contains_key("ItalicOnly"),
            "non-active italic style must remain intact"
        );
        let saved_h = &saved.styles["upright"].glyphs["H"];
        assert!(
            (saved_h.origin.width - 615.0).abs() < 1e-6,
            "edited upright width must persist"
        );
        assert_eq!(
            saved_h.variation_sequences,
            vec![["U+0048".to_owned(), "U+FE0E".to_owned()]],
            "variation_sequences must survive write-back"
        );
        assert_eq!(
            saved_h.opentype_category.as_deref(),
            Some("base"),
            "opentype_category must survive write-back"
        );
        assert_eq!(
            saved_h.origin.components[0].glyf_flags,
            vec!["use_my_metrics".to_owned(), "round_xy_to_grid".to_owned()],
            "VarcComponent.glyf_flags must survive write-back"
        );
        assert!(
            saved_h.origin.contours.iter().any(|contour| {
                contour.id == "skeleton"
                    && contour.role == ContourRole::Open
                    && contour.winding == Winding::Open
            }),
            "open helper contour must survive outline edits: {:?}",
            saved_h.origin.contours
        );
        assert!(
            saved_h.samples[0].contours.contains_key("skeleton"),
            "open helper contour sample rows must survive variation master edits"
        );
    }

    #[test]
    fn hoi_write_back_preserves_explicit_handle_curves_handle_policy_and_untouched_trajectories() {
        use lilufo::model::hoi::{HandlePolicy, TrajectoryCurve};

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("ExplicitHandles.lilufo.json");
        std::fs::write(
            &path,
            r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Explicit Handles HOI",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 900},
      {"tag": "opsz", "name": "Optical Size", "min": 14, "default": 14, "max": 144}
    ],
    "bookmarks": {
      "regular": {"at": {"wght": 400, "opsz": 14}},
      "black": {"at": {"wght": 900, "opsz": 14}},
      "regular_display": {"at": {"wght": 400, "opsz": 144}},
      "black_display": {"at": {"wght": 900, "opsz": 144}}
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
    "a": {
      "unicodes": ["U+0061"],
      "origin": {
        "at": "@regular",
        "width": 500,
        "contours": [{
          "id": "outer",
          "segments": [
            ["M", "bottom", [250, 0]],
            ["C", "right", [380, 0], [450, 120], [450, 250]],
            ["C", "top", [450, 380], [380, 500], [250, 500]],
            ["C", "left", [120, 500], [50, 380], [50, 250]],
            ["ZC", [50, 120], [120, 0]]
          ]
        }]
      },
      "samples": [
        {
          "id": "black",
          "at": "@black",
          "width": 600,
          "contours": {"outer": {
            "bottom": [[290, 0]],
            "right": [[440, 0], [540, 120], [540, 250]],
            "top": [[540, 380], [440, 500], [290, 500]],
            "left": [[140, 500], [40, 380], [40, 250]],
            "Z": [[40, 120], [140, 0]]
          }}
        },
        {
          "id": "regular_display",
          "at": "@regular_display",
          "width": 520,
          "contours": {"outer": {
            "bottom": [[260, 0]],
            "right": [[390, 0], [460, 120], [460, 250]],
            "top": [[460, 380], [390, 500], [260, 500]],
            "left": [[130, 500], [60, 380], [60, 250]],
            "Z": [[60, 120], [130, 0]]
          }}
        },
        {
          "id": "black_display",
          "at": "@black_display",
          "width": 620,
          "contours": {"outer": {
            "bottom": [[300, 0]],
            "right": [[450, 0], [550, 120], [550, 250]],
            "top": [[550, 380], [450, 500], [300, 500]],
            "left": [[150, 500], [50, 380], [50, 250]],
            "Z": [[50, 120], [150, 0]]
          }}
        }
      ],
      "trajectories": [
        {
          "id": "tail_retraction_hoi",
          "axis": "wght",
          "span": ["@regular", "@black"],
          "frame": "chord",
          "handle_policy": "explicit",
          "curve": {
            "kind": "cubic_bezier",
            "controls": {
              "outer.right": [[0.2, 24], [0.6, 18]],
              "outer.right.in": [[0.25, 14], [0.65, 10]],
              "outer.right.out": [[0.3, -12], [0.7, -8]],
              "outer.top": [[0.25, 10], [0.55, 8]]
            }
          },
          "timing": "linear"
        },
        {
          "id": "untouched_left_hoi",
          "axis": "wght",
          "span": ["@regular", "@black"],
          "frame": "chord",
          "handle_policy": "follow_node",
          "curve": {
            "kind": "cubic_bezier",
            "controls": {
              "outer.left": [[0.3, -15], [0.7, -15]]
            }
          },
          "timing": "linear"
        }
      ]
    }
  }
}"#,
        )
        .expect("write explicit handles fixture");

        let mut project = Project::load(&path).expect("load explicit handles fixture");
        let mut records = project.hoi_trajectories().expect("read bridged HOI");
        // Drag ONLY `outer.right` on the Regular -> Black (opsz=14) slice.
        let edited = records
            .iter_mut()
            .find(|rec| {
                rec.lower.source.contains("Regular.ufo")
                    && rec.upper.source.contains("Black.ufo")
                    && rec.lower.point == 3
            })
            .expect("find outer.right on opsz=14");
        edited.controls[0][1] += 45.0;
        edited.controls[1][1] += 35.0;
        project
            .set_hoi_trajectories(&records)
            .expect("install edited HOI");
        project.save().expect("save edited explicit handles HOI");

        let saved = lilufo::load_path(&path).expect("reload saved explicit handles");
        let report = lilufo::validate(&saved);
        assert!(
            report.ok,
            "saved explicit-handle HOI must validate cleanly: {:?}",
            report.diagnostics
        );
        let trajs = &saved.glyphs["a"].trajectories;
        let tail = trajs
            .iter()
            .find(|traj| traj.id == "tail_retraction_hoi")
            .expect("tail_retraction_hoi trajectory ID must be preserved");
        assert_eq!(
            tail.handle_policy,
            HandlePolicy::Explicit,
            "handle_policy must remain Explicit on tail_retraction_hoi"
        );
        match &tail.curve {
            TrajectoryCurve::CubicBezier { controls } => {
                assert_eq!(
                    controls.get("outer.right.in"),
                    Some(&[[0.25, 14.0], [0.65, 10.0]]),
                    "explicit .in handle curve must survive on-curve edit"
                );
                assert_eq!(
                    controls.get("outer.right.out"),
                    Some(&[[0.3, -12.0], [0.7, -8.0]]),
                    "explicit .out handle curve must survive on-curve edit"
                );
                assert_eq!(
                    controls.get("outer.top"),
                    Some(&[[0.25, 10.0], [0.55, 8.0]]),
                    "untouched on-curve target on same trajectory must survive"
                );
            }
            other => panic!("expected CubicBezier on tail_retraction_hoi, got {other:?}"),
        }
        assert!(
            trajs
                .iter()
                .any(|traj| traj.id == "untouched_left_hoi" && traj.support.is_empty()),
            "untouched trajectory must remain verbatim: {trajs:?}"
        );
    }

    #[test]
    fn kerning_preserves_zero_exceptions_and_ttb_and_avar2_guard_strips_working_copy() {
        use crate::font::canonical_metadata::KerningParticipant;
        use lilufo::model::kerning::KerningDirection;

        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("KernAvar2.lilufo.json");
        std::fs::write(
            &path,
            r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Kern Avar2 Lab",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700},
      {"tag": "wdth", "name": "Width", "min": 75, "default": 100, "max": 125}
    ],
    "avar2": [
      {
        "when": {"wght": [400, 700, 700], "wdth": [100, 125, 125]},
        "set": {"wght": -50}
      }
    ],
    "bookmarks": {
      "regular": {"at": {"wght": 400, "wdth": 100}},
      "bold": {"at": {"wght": 700, "wdth": 100}},
      "wide": {"at": {"wght": 400, "wdth": 125}},
      "bold_wide": {"at": {"wght": 700, "wdth": 125}}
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
  "kerning": {
    "ltr": {
      "direction": "ltr",
      "groups_first": {"A": ["A"]},
      "groups_second": {"V": ["V"]},
      "pairs": [
        ["@A", "@V", {"@regular": -40, "@bold": -50}],
        ["A", "V", {"@regular": 0, "@bold": 0}]
      ]
    },
    "ttb": {
      "direction": "ttb",
      "pairs": [
        ["A", "A", {"@regular": -30}]
      ]
    }
  },
  "glyphs": {
    "A": {
      "unicodes": ["U+0041"],
      "origin": {
        "at": "@regular",
        "width": 600,
        "contours": [{
          "id": "c0",
          "segments": [
            ["M", "a", [50, 0]],
            ["L", "b", [550, 0]],
            ["L", "c", [300, 700]],
            ["Z"]
          ]
        }]
      },
      "samples": [
        {"id": "bold", "at": "@bold", "width": 640},
        {"id": "wide", "at": "@wide", "width": 700},
        {"id": "bold_wide", "at": "@bold_wide", "width": 740}
      ]
    },
    "V": {
      "unicodes": ["U+0056"],
      "origin": {
        "at": "@regular",
        "width": 600,
        "contours": [{
          "id": "c0",
          "segments": [
            ["M", "a", [50, 700]],
            ["L", "b", [300, 0]],
            ["L", "c", [550, 700]],
            ["Z"]
          ]
        }]
      },
      "samples": [
        {"id": "bold", "at": "@bold", "width": 640},
        {"id": "wide", "at": "@wide", "width": 700},
        {"id": "bold_wide", "at": "@bold_wide", "width": 740}
      ]
    }
  }
}"#,
        )
        .expect("write kern+avar2 fixture");

        let mut project = Project::load(&path).expect("load kern+avar2 lilufo");
        let ds = project
            .document_designspace()
            .expect("kern+avar2 lilufo keeps its Designspace");
        assert!(
            !ds.cross_axis_mappings().is_empty()
                || project
                    .import_warnings()
                    .iter()
                    .any(|warning| warning.contains("axes.avar2")),
            "expected either native avar2 cross-axis mappings or fallback warning, got {:?}",
            project.import_warnings()
        );
        let regular_source_id = project
            .document_sources()
            .next()
            .expect("regular source")
            .id();
        // Edit an additional pair while keeping the explicit 0.0 exception `("A", "V")`.
        project
            .edit_document_source_metadata(regular_source_id, |draft| {
                let mut metadata = draft.font_metadata().clone();
                metadata
                    .set_kerning_pair(
                        KerningParticipant::glyph("V").expect("V"),
                        KerningParticipant::glyph("A").expect("A"),
                        Some(-25.0),
                    )
                    .expect("set VA pair");
                draft.set_font_metadata(metadata);
                Ok(())
            })
            .expect("edit horizontal kerning");
        project.save().expect("save kern+avar2 lilufo");

        let saved = lilufo::load_path(&path).expect("reload saved kern+avar2");
        let report = lilufo::validate(&saved);
        assert!(
            report.ok,
            "saved kern+avar2 doc must validate cleanly: {:?}",
            report.diagnostics
        );
        assert_eq!(
            saved.axes.as_ref().expect("axes").avar2.len(),
            1,
            "doc.axes.avar2 must survive write-back untouched"
        );
        let ltr = saved.kerning.get("ltr").expect("ltr kerning table");
        assert!(
            ltr.pairs
                .iter()
                .any(|pair| pair.0 == "A" && pair.1 == "V" && pair.2.values().any(|&v| v == 0.0)),
            "explicit 0.0 kerning exception A/V must survive write-back: {:?}",
            ltr.pairs
        );
        assert!(
            ltr.pairs
                .iter()
                .any(|pair| pair.0 == "V" && pair.1 == "A" && pair.2.values().any(|&v| v == -25.0)),
            "edited V/A kerning pair must persist: {:?}",
            ltr.pairs
        );
        let ttb = saved
            .kerning
            .get("ttb")
            .expect("ttb vertical kerning table must survive horizontal kerning edits");
        assert_eq!(
            ttb.direction,
            KerningDirection::Ttb,
            "ttb table direction preserved"
        );
        assert_eq!(
            ttb.pairs.len(),
            1,
            "ttb vertical kerning pair preserved untouched"
        );
    }

    #[test]
    fn live_stroke_lilufo_opens_renders_compiles_and_round_trips() {
        use super::*;
        use kurbo::{Point, Shape as _};

        let dir = crate::helper_process::TemporaryDirectory::new("runebender-lilufo-live-stroke")
            .expect("temp dir");
        let path = dir.path().join("icons.lilufo");
        let raw = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Test Icons",
    "upm": 1024,
    "sharding": "per_glyph",
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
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
    }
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
        let doc: lilufo::Document = serde_json::from_str(raw).expect("parse live-stroke lilufo");
        lilufo::save_dir(&doc, &path).expect("save per-glyph lilufo");
        assert!(path.join("glyphs").join("plus.json").is_file());

        let (project, _warnings) = open_project(&path).expect("open live-stroke lilufo");
        assert_eq!(
            project.document_default_stroke().map(|s| s.width),
            Some(72.0),
            "default stroke bridged into project"
        );
        let source = project.source_id(0).expect("default source");
        let layer_id = project
            .document_source(source)
            .expect("source")
            .default_layer();
        let layer = project
            .document_layer("plus", &layer_id)
            .expect("plus layer");
        assert_eq!(
            layer.contours().count(),
            2,
            "both open stroked contours loaded"
        );
        assert_eq!(
            layer.contour_strokes().len(),
            2,
            "both live strokes attached"
        );

        let rendered = project
            .document_layer_path(&crate::font::variable::GlyphLayerAddress {
                glyph: "plus".to_owned(),
                layer: layer_id.clone(),
            })
            .expect("expanded path");
        assert_eq!(
            rendered.winding(Point::new(384.0, 384.0)).abs(),
            1,
            "crossing plus bars render as single-winding union"
        );

        let compiled = project
            .compiled_preview()
            .expect("live-stroke font compiles with fontc");
        assert!(!compiled.bytes.is_empty());

        let out_path = dir.path().join("icons-roundtrip.lilufo");
        write_back_project(&path, &project, &out_path).expect("round-trip save");
        let reloaded = lilufo::load_path(&out_path).expect("reload saved lilufo");
        let plus = reloaded.glyphs.get("plus").expect("plus glyph preserved");
        assert_eq!(plus.origin.contours.len(), 2);
        assert!(plus.origin.contours.iter().all(|c| c.stroke.is_some()));
    }

    #[test]
    fn staged_lilufo_proposals_bridge_into_project_proposals_on_open() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("Proposed.lilufo");
        let mut doc: lilufo::Document =
            serde_json::from_str(minimal_lilufo_json()).expect("parse minimal fixture");
        lilufo::stamp_hashes(&mut doc).expect("stamp hashes");

        let base_sha256 = doc.glyphs["I"]
            .origin
            .sha256
            .clone()
            .expect("origin hash stamped");
        let edit_batch = lilufo::EditBatch {
            style: None,
            glyph: "I".into(),
            target: "origin".into(),
            base_sha256,
            ops: vec![
                lilufo::EditOp::SetMetrics {
                    lsb_delta: 20.0,
                    rsb_delta: 30.0,
                    width: None,
                },
                lilufo::EditOp::SetAnchor {
                    name: "top".into(),
                    x: 150.0,
                    y: 720.0,
                },
            ],
        };
        lilufo::apply_ops(
            &mut doc,
            &edit_batch,
            &lilufo::ApplyOptions {
                as_proposal: Some("spacing-pass".into()),
                author: "spacing-agent".into(),
                rationale: "Open sidebearings on I".into(),
                user_approved: false,
            },
        )
        .expect("stage proposal");

        lilufo::save_dir(&doc, &path).expect("save lilufo dir with proposals/");
        let proposal_files: Vec<_> = std::fs::read_dir(path.join("proposals"))
            .expect("proposals/ dir created")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|entry| entry.extension().is_some_and(|ext| ext == "json"))
            .collect();
        assert_eq!(
            proposal_files.len(),
            1,
            "proposal file should be persisted under proposals/: {proposal_files:?}"
        );

        let project = Project::load(&path).expect("load lilufo with proposals");
        let default_source = project
            .source_id(project.default_source_index())
            .expect("default source");
        let proposals = crate::font::proposal::list_project(&project, default_source);
        assert_eq!(
            proposals.len(),
            1,
            "staged lilufo proposal should appear in Project proposals: {proposals:?}"
        );
        assert_eq!(
            proposals[0].task, "spacing-pass",
            "proposal ID should map to Runebender proposal task name"
        );
        assert_eq!(
            proposals[0].glyphs,
            vec!["I".to_owned()],
            "proposal should contain glyph I"
        );
        assert_eq!(
            proposals[0].compatible,
            vec!["I".to_owned()],
            "structure-preserving proposal should remain compatible with foreground"
        );

        let preview =
            crate::font::proposal::preview_project(&project, default_source, "spacing-pass", "I")
                .expect("preview bridged proposal");
        assert!(
            (preview.width() - 310.0).abs() < 1e-4,
            "proposed width should reflect +20 LSB and +30 RSB (260 -> 310), got {}",
            preview.width()
        );
        let top_anchor = preview
            .anchors()
            .find(|anchor| anchor.name() == "top")
            .expect("proposed anchor bridged");
        assert!(
            (top_anchor.position().x - 150.0).abs() < 1e-4
                && (top_anchor.position().y - 720.0).abs() < 1e-4,
            "proposed anchor position should match: {:?}",
            top_anchor.position()
        );
        let preview_glif = crate::formats::ufo::glyph_from_layer(preview);
        let base_reason = preview_glif
            .lib
            .get(crate::font::proposal::PROPOSAL_BASE_KEY)
            .and_then(plist::Value::as_dictionary)
            .and_then(|dict| dict.get("reason"))
            .and_then(plist::Value::as_string);
        assert_eq!(
            base_reason,
            Some("Open sidebearings on I"),
            "proposal rationale should be stored in proposalBase reason"
        );
        assert!(
            crate::font::proposal::validate_project_glyph_install(
                &project,
                default_source,
                "spacing-pass",
                "I",
                true,
            )
            .is_ok(),
            "bridged proposal should pass revision and structure validation for installation"
        );
    }

    #[test]
    fn calibrated_specimen_evidence_bridges_layer_image_and_roundtrips_write_back() {
        use std::collections::BTreeMap;

        use lilufo::model::font::AssetPointer;
        use lilufo::model::glyph::EvidenceRef;
        use lilufo::model::specimen::{
            SpecimenLine, SpecimenProvenance, SpecimenSheet, SpecimensDocument,
        };

        let temp = tempfile::tempdir().expect("tempdir");
        let scans_dir = temp.path().join("scans");
        std::fs::create_dir_all(&scans_dir).expect("create scans dir");
        let scan_path = scans_dir.join("sheet.png");
        let img = image::RgbaImage::from_fn(200, 120, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, 200, 255])
        });
        img.save(&scan_path).expect("write test specimen PNG");

        let lilufo_dir = temp.path().join("Evidence.lilufo");
        let mut doc: lilufo::Document =
            serde_json::from_str(minimal_lilufo_json()).expect("parse minimal fixture");
        doc.font.assets.insert(
            "sheet_png".into(),
            AssetPointer {
                sha256: "0".repeat(64),
                size: 128,
                media_type: "image/png".into(),
                uri: "local://scans/sheet.png".into(),
            },
        );
        doc.specimens = Some(SpecimensDocument {
            sheets: BTreeMap::from([(
                "plate_1".into(),
                SpecimenSheet {
                    asset: "sheet_png".into(),
                    provenance: SpecimenProvenance::PublicDomainScan,
                    width_px: 200,
                    height_px: 120,
                    source_note: None,
                    prompt_note: None,
                    lines: vec![SpecimenLine {
                        id: "line_1".into(),
                        text: "I".into(),
                        at: BTreeMap::new(),
                        baseline_px: [[0.0, 90.0], [200.0, 90.0]],
                        cap_height_px: Some(70.0),
                        x_height_px: None,
                        px_per_upm: 0.1,
                    }],
                },
            )]),
        });
        doc.glyphs
            .get_mut("I")
            .expect("glyph I")
            .evidence
            .push(EvidenceRef {
                sheet: "plate_1".into(),
                line: "line_1".into(),
                crop_px: [20.0, 10.0, 60.0, 100.0],
                origin_px: [25.0, 90.0],
                weight: 1.0,
                target_iou: None,
                measured_iou: None,
            });
        lilufo::save_dir(&doc, &lilufo_dir).expect("save lilufo dir with evidence");

        let mut project = Project::load(&lilufo_dir).expect("load lilufo with specimen evidence");
        let default_source = project
            .source_id(project.default_source_index())
            .expect("default source");
        let default_layer = project
            .document_source(default_source)
            .expect("source view")
            .default_layer();
        let layer = project
            .document_layer("I", &default_layer)
            .expect("glyph I layer");
        let placed = layer.image().expect("calibrated evidence image attached");
        let [sx, xy, yx, sy, tx, ty] = placed.transform().as_coeffs();
        // scale = 1 / 0.1 = 10.0; tx = (20 - 25) * 10 = -50.0; ty = -((10 + 100 - 90) * 10) = -200.0
        assert!((sx - 10.0).abs() < 1e-6, "expected x scale 10.0, got {sx}");
        assert!(
            xy.abs() < 1e-6 && yx.abs() < 1e-6,
            "expected axis-aligned transform"
        );
        assert!((sy - 10.0).abs() < 1e-6, "expected y scale 10.0, got {sy}");
        assert!((tx - (-50.0)).abs() < 1e-6, "expected tx -50.0, got {tx}");
        assert!((ty - (-200.0)).abs() < 1e-6, "expected ty -200.0, got {ty}");

        let bytes = project
            .document_source_image(default_source, placed.file_name())
            .expect("cropped PNG bytes installed on source");
        let decoded = image::load_from_memory(&bytes).expect("valid PNG bytes");
        assert_eq!(
            (decoded.width(), decoded.height()),
            (60, 100),
            "cropped PNG dimensions should match crop_px"
        );

        // Saving via write-back must succeed cleanly and never leak transient image files into .lilufo/.
        project
            .edit_document_layer("I", &default_layer, |draft| {
                draft.set_width(270.0)?;
                Ok(())
            })
            .expect("edit width");
        project.save().expect("save via write-back");
        assert!(
            !lilufo_dir.join("images").exists(),
            "write_back_project must not write transient bridged images into .lilufo/"
        );
        let reloaded = lilufo::load_path(&lilufo_dir).expect("reload saved lilufo");
        assert_eq!(
            reloaded.glyphs["I"].evidence.len(),
            1,
            "glyph evidence metadata preserved on write-back"
        );
        assert!(
            (reloaded.glyphs["I"].origin.width - 270.0).abs() < 1e-6,
            "width edit persisted on write-back"
        );
    }

    #[test]
    fn open_lilufo_json_str_loads_in_memory_clean_with_vertical_origin_and_node_identifiers() {
        use super::*;

        let json = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Zero Disk Sans",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "axes": {
    "axes": [
      {"tag": "wght", "name": "Weight", "min": 400, "default": 400, "max": 700}
    ],
    "bookmarks": {
      "regular": {"at": {"wght": 400}, "coverage": "full"},
      "bold": {"at": {"wght": 700}, "coverage": "full"}
    }
  },
  "style": {
    "name": "Regular",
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
    "o": {
      "unicodes": ["U+006F"],
      "status": "approved",
      "origin": {
        "at": "@regular",
        "width": 600,
        "v_advance": 1000,
        "v_origin": 880,
        "contours": [{
          "id": "outer",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "bottom", [300, 0], {"smooth": "g2", "tangent": "h"}],
            ["C", "right", [460, 0], [540, 110], [540, 260], {"smooth": "g2", "tangent": "v"}],
            ["C", "top", [540, 410], [460, 520], [300, 520], {"smooth": "g2", "tangent": "h"}],
            ["C", "left", [140, 520], [60, 410], [60, 260], {"smooth": "g2", "tangent": "v"}],
            ["ZC", [60, 110], [140, 0]]
          ]
        }]
      },
      "samples": [{
        "id": "bold",
        "at": "@bold",
        "width": 640,
        "contours": {
          "outer": {
            "bottom": [[320, 0]],
            "right": [[490, 0], [580, 110], [580, 260]],
            "top": [[580, 410], [490, 520], [320, 520]],
            "left": [[150, 520], [60, 410], [60, 260]],
            "Z": [[60, 110], [150, 0]]
          }
        }
      }],
      "trajectories": [{
        "id": "bowl_arc",
        "axis": "wght",
        "span": ["@regular", "@bold"],
        "frame": "chord",
        "curve": {
          "kind": "cubic_bezier",
          "controls": {
            "outer.right": [[0.33, 18], [0.67, 18]]
          }
        },
        "timing": "linear"
      }]
    }
  }
}"#;

        let (project, warnings) = open_lilufo_json_str(json).expect("open in memory");
        assert!(
            !project.is_modified(),
            "in-memory opened variable project must start clean"
        );
        for source in project.document_sources() {
            assert_eq!(
                project.document_source_is_modified(source.id()),
                Some(false),
                "each source must start clean"
            );
        }
        assert_eq!(project.document_sources().count(), 2);
        assert!(
            warnings.iter().any(|w| w.contains("HOI")),
            "expected bridged HOI notice, got {warnings:?}"
        );
        assert_eq!(
            project.hoi_trajectories().expect("hoi trajectories").len(),
            1
        );

        let default_source = project
            .source_id(project.default_source_index())
            .expect("default source");
        let default_layer = project
            .document_source(default_source)
            .expect("source")
            .default_layer();
        let layer = project
            .document_layer("o", &default_layer)
            .expect("o layer");
        assert!((layer.width() - 600.0).abs() < 1e-6);
        let ufo_glyph = crate::formats::ufo::glyph_from_layer(layer);
        assert!((ufo_glyph.height - 1000.0).abs() < 1e-6);
        assert_eq!(
            ufo_glyph
                .lib
                .get("public.verticalOrigin")
                .and_then(plist::Value::as_real),
            Some(880.0)
        );
        let contour = layer.contours().next().expect("outer contour");
        assert_eq!(contour.source_identifier(), Some("outer"));
        let idents: Vec<_> = contour
            .points()
            .filter_map(|pt| pt.source_identifier())
            .collect();
        assert_eq!(
            idents,
            vec!["outer.bottom", "outer.right", "outer.top", "outer.left"]
        );

        // Single-master static JSON string also opens clean in memory.
        let static_json = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Static Sans",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "style": {
    "name": "Regular",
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
        "at": {},
        "width": 260,
        "contours": [{
          "id": "stem",
          "segments": [
            ["M", "bl", [80, 0]],
            ["L", "br", [180, 0]],
            ["L", "tr", [180, 700]],
            ["L", "tl", [80, 700]],
            ["Z"]
          ]
        }]
      }
    }
  }
}"#;
        let (static_project, _) =
            open_lilufo_json_str(static_json).expect("open static json in memory");
        assert!(
            !static_project.is_modified(),
            "in-memory opened static project must start clean"
        );
        assert_eq!(static_project.document_sources().count(), 1);
    }

    #[test]
    fn multi_style_lilufo_opens_and_saves_italic_while_preserving_upright_bit_for_bit() {
        use super::*;
        use crate::formats::foreign::ForeignFormat;

        fn snapshot_tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut out = BTreeMap::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).expect("read_dir") {
                    let path = entry.expect("entry").path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        let rel = path.strip_prefix(root).expect("strip").to_path_buf();
                        out.insert(rel, std::fs::read(&path).expect("read file"));
                    }
                }
            }
            out
        }

        let temp = tempfile::tempdir().expect("tempdir");
        let pkg = temp.path().join("Family.lilufo");
        let raw = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "MultiStyle Family",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "styles": {
    "upright": {
      "style": {
        "name": "Regular",
        "italic_angle": 0,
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
            "at": {},
            "width": 260,
            "contours": [{
              "id": "stem",
              "segments": [
                ["M", "bl", [80, 0]],
                ["L", "br", [180, 0]],
                ["L", "tr", [180, 700]],
                ["L", "tl", [80, 700]],
                ["Z"]
              ]
            }]
          }
        }
      }
    },
    "italic": {
      "style": {
        "name": "Italic",
        "italic_angle": -12,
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
            "at": {},
            "width": 280,
            "contours": [{
              "id": "stem",
              "segments": [
                ["M", "bl", [60, 0]],
                ["L", "br", [160, 0]],
                ["L", "tr", [240, 700]],
                ["L", "tl", [140, 700]],
                ["Z"]
              ]
            }]
          }
        }
      }
    }
  }
}"#;
        let doc: lilufo::Document = serde_json::from_str(raw).expect("parse multi-style fixture");
        lilufo::save_dir(&doc, &pkg).expect("save multi-style .lilufo");
        // Add an unmanaged note inside styles/upright to verify bit-for-bit sibling preservation.
        std::fs::write(
            pkg.join("styles/upright/NOTES.txt"),
            b"keep-upright-exact\n",
        )
        .expect("write upright note");

        let italic_dir = pkg.join("styles/italic");
        let italic_style_json = italic_dir.join("style.json");
        assert_eq!(ForeignFormat::of(&pkg), Some(ForeignFormat::Lilufo));
        assert_eq!(ForeignFormat::of(&italic_dir), Some(ForeignFormat::Lilufo));
        assert_eq!(
            ForeignFormat::of(&italic_style_json),
            Some(ForeignFormat::Lilufo)
        );

        // Opening the package root opens upright and mentions styles/italic.
        let root_project = Project::load(&pkg).expect("load package root");
        assert!(
            root_project
                .import_warnings()
                .iter()
                .any(|warning| warning.contains("styles/italic")),
            "expected multi-style note listing styles/italic, got {:?}",
            root_project.import_warnings()
        );

        let upright_before = snapshot_tree(&pkg.join("styles/upright"));

        // 1. Open styles/italic directory, edit glyph I width, and save via Project::save().
        let mut italic_project = Project::load(&italic_dir).expect("load styles/italic dir");
        assert!(!italic_project.is_modified());
        let src = italic_project.source_id(0).expect("italic source");
        assert_eq!(
            italic_project
                .document_font_info(src)
                .and_then(|fi| fi.metrics.italic_angle),
            Some(-12.0)
        );
        let layer_id = italic_project
            .document_source(src)
            .expect("source")
            .default_layer();
        assert!(
            (italic_project
                .document_layer("I", &layer_id)
                .expect("I layer")
                .width()
                - 280.0)
                .abs()
                < 1e-6
        );
        italic_project
            .edit_document_layer("I", &layer_id, |draft| {
                draft.set_width(304.0)?;
                Ok(())
            })
            .expect("edit italic I width");
        italic_project.save().expect("save styles/italic edits");

        let reloaded = lilufo::load_path(&pkg).expect("reload package after italic dir save");
        assert!(
            (reloaded.styles["italic"].glyphs["I"].origin.width - 304.0).abs() < 1e-6,
            "italic width must be updated to 304"
        );
        assert!(
            (reloaded.styles["upright"].glyphs["I"].origin.width - 260.0).abs() < 1e-6,
            "upright width must remain 260"
        );
        assert_eq!(
            snapshot_tree(&pkg.join("styles/upright")),
            upright_before,
            "styles/upright must remain bit-for-bit identical after saving styles/italic"
        );

        // 2. Open styles/italic/style.json file directly, edit width again, and save.
        let mut italic_via_file =
            Project::load(&italic_style_json).expect("load styles/italic/style.json");
        let src2 = italic_via_file.source_id(0).expect("italic source");
        let layer2 = italic_via_file
            .document_source(src2)
            .expect("source")
            .default_layer();
        italic_via_file
            .edit_document_layer("I", &layer2, |draft| {
                draft.set_width(316.0)?;
                Ok(())
            })
            .expect("edit italic width via style.json");
        italic_via_file
            .save()
            .expect("save styles/italic via style.json");

        let reloaded2 = lilufo::load_path(&pkg).expect("reload package after style.json save");
        assert!(
            (reloaded2.styles["italic"].glyphs["I"].origin.width - 316.0).abs() < 1e-6,
            "italic width must be updated to 316"
        );
        assert_eq!(
            snapshot_tree(&pkg.join("styles/upright")),
            upright_before,
            "styles/upright must remain bit-for-bit identical after second italic save"
        );
    }

    #[test]
    fn semantic_lilufo_proposal_bridges_named_node_ops_without_set_outline() {
        use super::*;
        use crate::font::edit_batch::{HandleSide, Operation, TangentSpec};

        let raw = r#"{
  "font": {
    "format": "lilufo",
    "format_version": "0.1",
    "family_name": "Semantic Proposal Lab",
    "upm": 1000,
    "version": [1, 0],
    "license": {"spdx": "OFL-1.1"}
  },
  "style": {
    "name": "Regular",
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
    "o": {
      "unicodes": ["U+006F"],
      "origin": {
        "at": {},
        "width": 600,
        "contours": [{
          "id": "outer",
          "role": "outer",
          "winding": "ccw",
          "segments": [
            ["M", "bottom", [300, 0], {"smooth": "g2", "tangent": "h"}],
            ["C", "right", [460, 0], [540, 120], [540, 260], {"smooth": "g2", "tangent": "v"}],
            ["C", "top", [540, 400], [460, 520], [300, 520], {"smooth": "g2", "tangent": "h"}],
            ["C", "left", [140, 520], [60, 400], [60, 260], {"smooth": "g2", "tangent": "v"}],
            ["ZC", [60, 120], [140, 0]]
          ]
        }]
      }
    }
  }
}"#;

        let mut doc: lilufo::Document = serde_json::from_str(raw).expect("parse semantic fixture");
        lilufo::stamp_hashes(&mut doc).expect("stamp hashes");
        let base_sha256 = doc.glyphs["o"]
            .origin
            .sha256
            .clone()
            .expect("origin sha256");

        let semantic_batch = lilufo::EditBatch {
            style: None,
            glyph: "o".into(),
            target: "origin".into(),
            base_sha256: base_sha256.clone(),
            ops: vec![
                EditOp::MoveNode {
                    contour: "outer".into(),
                    node: "right".into(),
                    dx: 24.0,
                    dy: -10.0,
                    carry_handles: true,
                },
                EditOp::ScaleHandle {
                    contour: "outer".into(),
                    node: "right".into(),
                    side: LilufoHandleSide::Both,
                    ratio: 1.25,
                },
                EditOp::EnforceConstraints {
                    contour: "outer".into(),
                },
            ],
        };
        lilufo::apply_ops(
            &mut doc,
            &semantic_batch,
            &lilufo::ApplyOptions {
                as_proposal: Some("widen-bowl".into()),
                author: "curve-agent".into(),
                rationale: "Expand right bowl node semantically".into(),
                user_approved: false,
            },
        )
        .expect("stage semantic proposal");

        // Verify the translator emits exact named-node Operations (zero SetOutline).
        let (base_project, _) = open_document_in_memory(&doc, None, None).expect("open doc");
        let src = base_project.source_id(0).expect("source");
        let default_layer = base_project
            .document_source(src)
            .expect("source")
            .default_layer();
        let fg_layer = base_project
            .document_layer("o", &default_layer)
            .expect("fg o");
        let translated = try_translate_lilufo_proposal_ops(
            &doc.glyphs["o"],
            &doc.glyphs["o"].proposals["widen-bowl"],
            fg_layer,
        )
        .expect("translate semantic ops")
        .expect("must use semantic fast path, not fallback");
        assert!(
            !translated
                .iter()
                .any(|op| matches!(op, Operation::SetOutline { .. })),
            "semantic ops must not emit SetOutline: {translated:?}"
        );
        assert_eq!(
            translated[0],
            Operation::MoveNode {
                node: "outer.right".into(),
                dx: 24.0,
                dy: -10.0,
                carry_handles: true,
            }
        );
        assert_eq!(
            translated[1],
            Operation::ScaleHandle {
                node: "outer.right".into(),
                side: HandleSide::Both,
                ratio: 1.25,
            }
        );
        assert!(
            translated.contains(&Operation::EnforceTangent {
                node: "outer.right".into(),
                tangent: TangentSpec::Vertical,
            }),
            "expected EnforceTangent on outer.right in {translated:?}"
        );

        // Verify the bridged proposal layer moved outer.right, scaled its handles, and preserved IDs.
        let preview = crate::font::proposal::preview_project(&base_project, src, "widen-bowl", "o")
            .expect("preview widen-bowl proposal");
        let contour = preview.contours().next().expect("outer contour");
        assert_eq!(
            contour.source_identifier(),
            Some("outer"),
            "semantic bridging must preserve contour identifier"
        );
        let points: Vec<_> = contour.points().collect();
        let right_idx = points
            .iter()
            .position(|pt| pt.source_identifier() == Some("outer.right"))
            .expect("outer.right point identifier must be preserved");
        let right_pos = points[right_idx].position();
        assert!(
            (right_pos.x - 564.0).abs() < 1e-4 && (right_pos.y - 250.0).abs() < 1e-4,
            "outer.right should move (540,260) -> (564,250), got {right_pos:?}"
        );
        let in_handle = points[right_idx - 1].position();
        let out_handle = points[right_idx + 1].position();
        // Original handle length = 140; scaled by 1.25 = 175 vertically from y=250 -> 75 and 425.
        assert!(
            (in_handle.x - 564.0).abs() < 1e-4 && (in_handle.y - 75.0).abs() < 1e-4,
            "incoming handle should scale 1.25x vertically to (564,75), got {in_handle:?}"
        );
        assert!(
            (out_handle.x - 564.0).abs() < 1e-4 && (out_handle.y - 425.0).abs() < 1e-4,
            "outgoing handle should scale 1.25x vertically to (564,425), got {out_handle:?}"
        );
        assert!(
            crate::font::proposal::validate_project_glyph_install(
                &base_project,
                src,
                "widen-bowl",
                "o",
                true,
            )
            .is_ok(),
            "bridged semantic proposal must pass install validation"
        );

        // Also verify fallback path still works when proposal carries an explicit `origin` payload.
        let mut fallback_origin = doc.glyphs["o"].origin.clone();
        fallback_origin.width = 660.0;
        doc.glyphs.get_mut("o").expect("o").proposals.insert(
            "origin-override".into(),
            Proposal {
                target: "origin".into(),
                base_sha256,
                author: "agent".into(),
                rationale: "Full origin override".into(),
                ops: Vec::new(),
                sample: None,
                origin: Some(fallback_origin),
            },
        );
        let (fallback_project, _) =
            open_document_in_memory(&doc, None, None).expect("open doc with fallback proposal");
        let fallback_src = fallback_project.source_id(0).expect("source");
        let fallback_preview = crate::font::proposal::preview_project(
            &fallback_project,
            fallback_src,
            "origin-override",
            "o",
        )
        .expect("preview origin-override fallback proposal");
        assert!(
            (fallback_preview.width() - 660.0).abs() < 1e-4,
            "origin override fallback width should be 660"
        );
    }

    #[test]
    fn save_as_lilufo_roundtrips_specimen_layer_image_and_overwrites_existing() {
        use super::*;
        let scratch = tempfile::tempdir().expect("tempdir");
        let dest = scratch.path().join("Specimens.lilufo");

        // Create a deterministic 24x32 grayscale PNG.
        let mut png_bytes = Vec::new();
        let img =
            image::GrayImage::from_fn(24, 32, |x, y| image::Luma([((x * 7 + y * 5) % 256) as u8]));
        img.write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .expect("encode specimen PNG");

        let mut font = norad::Font::new();
        font.font_info.family_name = Some("Specimens".into());
        font.font_info.style_name = Some("Regular".into());
        font.font_info.units_per_em = Some(1000_u32.into());
        let mut glyph = norad::Glyph::new("A");
        glyph.width = 600.0;
        glyph.codepoints.insert('A');
        font.default_layer_mut().insert_glyph(glyph);

        let mut project = Project::from_source(crate::font::project::SourceInput::from_font(
            font,
            "Specimens.ufo".into(),
        ))
        .expect("project");
        let source_id = project.source_id(0).expect("source");
        let layer_id = project.document_sources().next().unwrap().default_layer();
        let file_name = PathBuf::from("crop-A.png");
        let transform = kurbo::Affine::new([0.5, 0.0, 0.0, 0.5, -12.0, -40.0]);
        let layer_image =
            crate::font::LayerImage::new(file_name.clone(), None, transform).expect("layer image");
        project
            .install_document_source_image(source_id, file_name, png_bytes.clone())
            .expect("install image");
        project
            .edit_document_layer("A", &layer_id, |draft| {
                draft.set_image(Some(layer_image));
                Ok(())
            })
            .expect("attach LayerImage");

        project.save_as(&dest).expect("Save As .lilufo directory");
        assert!(dest.is_dir(), "expected .lilufo directory");

        // Reopen and verify exact LayerImage transform and bit-for-bit PNG bytes.
        let reopened = Project::load(&dest).expect("reopen .lilufo");
        let r_source = reopened.source_id(0).expect("reopened source");
        let r_layer = reopened.document_sources().next().unwrap().default_layer();
        let r_img = reopened
            .document_layer("A", &r_layer)
            .expect("reopened A")
            .image()
            .expect("reopened A must retain specimen LayerImage");
        let coeffs = r_img.transform().as_coeffs();
        let expected = [0.5, 0.0, 0.0, 0.5, -12.0, -40.0];
        for (a, b) in coeffs.iter().zip(expected) {
            assert!(
                (a - b).abs() < 1e-6,
                "transform mismatch: {coeffs:?} vs {expected:?}"
            );
        }
        let r_bytes = reopened
            .document_source_image(r_source, r_img.file_name())
            .expect("reopened PNG bytes");
        assert_eq!(
            r_bytes.as_ref(),
            png_bytes.as_slice(),
            "PNG bytes must match bit-for-bit"
        );

        // Overwriting an existing .lilufo directory via Save As must succeed atomically.
        project
            .edit_document_layer("A", &layer_id, |draft| {
                draft.set_width(640.0)?;
                Ok(())
            })
            .expect("edit width");
        project
            .save_as(&dest)
            .expect("Save As overwriting existing .lilufo must succeed");
        let overwritten = Project::load(&dest).expect("reopen overwritten .lilufo");
        let o_layer = overwritten
            .document_sources()
            .next()
            .unwrap()
            .default_layer();
        assert_eq!(
            overwritten.document_layer("A", &o_layer).unwrap().width(),
            640.0
        );

        // Save As a single .lilufo.json file must refuse to overwrite an existing directory.
        let fake_dir = scratch.path().join("Dir.lilufo.json");
        std::fs::create_dir(&fake_dir).expect("create blocking dir");
        assert!(
            save_project_as(&project, &fake_dir).is_err(),
            "single-file Save As must refuse to overwrite a directory"
        );

        // Save As from an opened .lilufo preserves top-level DESIGN.md.
        std::fs::write(dest.join("DESIGN.md"), "# Kept Notes\n").expect("write DESIGN.md");
        let mut from_lilufo = Project::load(&dest).expect("load with DESIGN.md");
        let dest_copy = scratch.path().join("SpecimensCopy.lilufo");
        from_lilufo
            .save_as(&dest_copy)
            .expect("Save As copy from .lilufo");
        assert_eq!(
            std::fs::read_to_string(dest_copy.join("DESIGN.md")).expect("copied DESIGN.md"),
            "# Kept Notes\n"
        );
    }

    #[test]
    fn lilufo_avar2_untouched_masters_roundtrip_without_false_diffs() {
        use super::*;
        let scratch = tempfile::tempdir().expect("tempdir");
        let path = scratch.path().join("Avar2.lilufo.json");

        let mut doc = minimal_lilufo_doc_two_masters("Avar2");
        if let Some(axes) = doc.axes.as_mut() {
            axes.axes.push(LilufoAxis {
                tag: "opsz".into(),
                name: "Optical Size".into(),
                kind: AxisKind::Continuous,
                hidden: false,
                min: 8.0,
                default: 14.0,
                max: 72.0,
                values: Vec::new(),
                map: Vec::new(),
            });
            axes.avar2.push(lilufo::model::axes::Avar2Rule {
                when: BTreeMap::from([("wght".into(), [400.0, 700.0, 700.0])]),
                set: BTreeMap::from([("wght".into(), 620.0), ("opsz".into(), 24.0)]),
            });
        }
        // Add a second glyph B that stays untouched.
        let b_glyph = doc.glyphs["A"].clone();
        doc.glyphs.insert("B".into(), b_glyph);
        lilufo::stamp_hashes(&mut doc).expect("stamp hashes");
        lilufo::save_single_file(&doc, &path).expect("save avar2 doc");

        let mut project = Project::load(&path).expect("open avar2 doc");
        let reg_layer = project.document_sources().next().unwrap().default_layer();
        project
            .edit_document_layer("A", &reg_layer, |draft| {
                draft.set_width(615.0)?;
                Ok(())
            })
            .expect("edit A width");
        project.save().expect("save avar2 doc");

        let saved = lilufo::load_path(&path).expect("reload saved avar2 doc");
        assert_eq!(
            saved.axes.as_ref().unwrap().avar2.len(),
            1,
            "avar2 mapping must be preserved on save"
        );
        assert_eq!(saved.glyphs["A"].origin.width, 615.0);
        // Untouched glyph B's Bold sample must NOT be rewritten or distorted by avar2 coupling.
        assert_eq!(saved.glyphs["B"].samples, doc.glyphs["B"].samples);
    }

    #[test]
    fn lilufo_live_stroke_width_only_edit_roundtrips_on_origin_and_sample() {
        use super::*;
        let scratch = tempfile::tempdir().expect("tempdir");
        let path = scratch.path().join("StrokedEdit.lilufo.json");

        let mut doc = minimal_lilufo_doc_two_masters("StrokedEdit");
        let glyph = doc.glyphs.get_mut("A").expect("A");
        glyph.origin.contours[0].stroke = Some(LilufoStrokeSpec {
            inherit: false,
            width: Some(40.0),
            height: None,
            angle: None,
            position: None,
            start_cap: None,
            end_cap: None,
            cap: Some(LilufoStrokeCap::Round),
            join: Some(LilufoStrokeJoin::Round),
            miter_limit: None,
            remove_overlap: Some(true),
        });
        glyph.samples[0].strokes.insert(
            "outer".into(),
            ContourStrokeOverride {
                width: Some(100.0),
                height: None,
                angle: None,
                position: None,
            },
        );
        lilufo::save_single_file(&doc, &path).expect("save stroked doc");

        let mut project = Project::load(&path).expect("open stroked doc");
        let layers: Vec<LayerId> = project
            .document_sources()
            .map(|src| src.default_layer())
            .collect();
        assert_eq!(layers.len(), 2);

        // Edit ONLY stroke width on origin (40 -> 55) and Bold sample (100 -> 145) without moving points.
        let mut orig_strokes = project
            .document_layer("A", &layers[0])
            .expect("origin A")
            .contour_strokes();
        orig_strokes[0].width = Some(55.0);
        project
            .edit_document_layer("A", &layers[0], |draft| {
                draft.set_contour_strokes(&orig_strokes);
                Ok(())
            })
            .expect("edit origin stroke width");

        let mut bold_strokes = project
            .document_layer("A", &layers[1])
            .expect("bold A")
            .contour_strokes();
        bold_strokes[0].width = Some(145.0);
        project
            .edit_document_layer("A", &layers[1], |draft| {
                draft.set_contour_strokes(&bold_strokes);
                Ok(())
            })
            .expect("edit bold stroke width");

        project.save().expect("save stroked edits");

        let saved = lilufo::load_path(&path).expect("reload saved stroked doc");
        assert_eq!(
            saved.glyphs["A"].origin.contours[0]
                .stroke
                .as_ref()
                .and_then(|s| s.width),
            Some(55.0)
        );
        assert_eq!(
            saved.glyphs["A"].samples[0]
                .strokes
                .get("outer")
                .and_then(|s| s.width),
            Some(145.0)
        );
    }

    #[test]
    fn lilufo_variant_feature_metric_axes_and_proposal_edits_roundtrip() {
        use super::*;
        let scratch = tempfile::tempdir().expect("tempdir");
        let path = scratch.path().join("RichEdit.lilufo.json");

        let mut doc = minimal_lilufo_doc_two_masters("RichEdit");
        doc.features = Some(FeaturesDocument {
            main_fea: Some("feature ss01 { sub A by A; } ss01;\n".into()),
            recipes: Vec::new(),
            generated: BTreeMap::new(),
            includes: BTreeMap::new(),
        });
        let a_glyph = doc.glyphs.get_mut("A").expect("A");
        let mut variant_origin = a_glyph.origin.clone();
        variant_origin.width = 580.0;
        a_glyph.variants.push(lilufo::model::glyph::Variant {
            id: "rvrn".into(),
            when: BTreeMap::from([("wght".into(), [600.0, 700.0])]),
            origin: variant_origin,
            samples: a_glyph.samples.clone(),
            trajectories: Vec::new(),
        });
        let base_sha256 = lilufo::sha256_short(&a_glyph.origin).expect("sha");
        a_glyph.proposals.insert(
            "widen-a".into(),
            Proposal {
                target: "origin".into(),
                base_sha256,
                author: "agent".into(),
                rationale: "test proposal".into(),
                ops: vec![EditOp::SetMetrics {
                    lsb_delta: 0.0,
                    rsb_delta: 0.0,
                    width: Some(660.0),
                }],
                sample: None,
                origin: None,
            },
        );
        lilufo::save_single_file(&doc, &path).expect("save rich doc");

        let mut project = Project::load(&path).expect("open rich doc");
        let reg_source = project.source_id(0).expect("reg source");
        let reg_layer = project.document_sources().next().unwrap().default_layer();

        // 1. Edit variant glyph `A.rvrn` width.
        project
            .edit_document_layer("A.rvrn", &reg_layer, |draft| {
                draft.set_width(710.0)?;
                Ok(())
            })
            .expect("edit variant glyph width");

        // 2. Edit OpenType features.
        assert!(project.set_feature_text("feature ss02 { sub A by A; } ss02;\n".into()));

        // 3. Edit font info metric (cap_height).
        let mut fi = project
            .document_font_info(reg_source)
            .expect("font info")
            .clone();
        fi.metrics.cap_height = Some(735.0);
        project
            .edit_document_source_metadata(reg_source, |draft| {
                draft.set_font_info(fi);
                Ok(())
            })
            .expect("edit font info");

        // 4. Edit axis mapping (`avar` map) on `wght`.
        let axis_id = project.document_designspace().expect("designspace").axes()[0].id();
        project
            .set_axis_map(
                axis_id,
                vec![(400.0, 400.0), (550.0, 600.0), (700.0, 700.0)],
            )
            .expect("update axis map");

        // 5. Discard the bridged proposal.
        crate::font::proposal::discard_project(&mut project, reg_source, "widen-a")
            .expect("discard proposal");

        project.save().expect("save rich edits");

        let saved = lilufo::load_path(&path).expect("reload saved rich doc");
        assert_eq!(saved.glyphs["A"].variants[0].origin.width, 710.0);
        assert!(
            saved
                .features
                .as_ref()
                .and_then(|f| f.main_fea.as_deref())
                .is_some_and(|fea| fea.contains("feature ss02")),
            "edited main.fea must persist"
        );
        assert_eq!(saved.style.as_ref().unwrap().cap_height, Some(735));
        assert_eq!(
            saved.axes.as_ref().unwrap().axes[0].map,
            vec![[400.0, 400.0], [550.0, 600.0], [700.0, 700.0]]
        );
        assert!(
            saved.glyphs["A"].proposals.is_empty(),
            "discarded proposal must be removed from glyph.proposals"
        );
    }

    #[test]
    fn lilufo_deltas_sample_and_hoi_pass_through_edits_do_not_double_apply() {
        use super::*;
        let scratch = tempfile::tempdir().expect("tempdir");

        // Part A: Hybrid sample carrying both `contours` AND `deltas`.
        let delta_path = scratch.path().join("DeltasSample.lilufo.json");
        let mut doc = minimal_lilufo_doc_two_masters("DeltasSample");
        let bold_sample = &mut doc.glyphs.get_mut("A").expect("A").samples[0];
        bold_sample.deltas = Some(lilufo::model::glyph::SparseDeltas {
            width: None,
            v_advance: None,
            nodes: BTreeMap::from([("outer.p1".into(), [30.0, 0.0])]),
            anchors: BTreeMap::new(),
        });
        lilufo::save_single_file(&doc, &delta_path).expect("save deltas doc");

        let mut project = Project::load(&delta_path).expect("open deltas doc");
        let bold_layer = project.document_sources().nth(1).unwrap().default_layer();
        // On open, outer.p1 in Bold is 500 + 30 = 530. Move it by +10 to 540.
        let (p1_id, p1_pos) = {
            let pt = project
                .document_layer("A", &bold_layer)
                .expect("bold A")
                .contours()
                .next()
                .unwrap()
                .points()
                .find(|pt| pt.source_identifier() == Some("outer.p1"))
                .expect("outer.p1");
            (pt.id(), pt.position())
        };
        project
            .edit_document_layer("A", &bold_layer, |draft| {
                draft.translate_points(
                    &[p1_id],
                    &[(p1_id, p1_pos)],
                    kurbo::Vec2::new(10.0, 0.0),
                    false,
                )?;
                Ok(())
            })
            .expect("move p1 by +10");
        project.save().expect("save edited deltas sample");

        let saved = lilufo::load_path(&delta_path).expect("reload saved deltas doc");
        assert!(
            saved.glyphs["A"].samples[0].deltas.is_none(),
            "sample.deltas must be cleared when writing full contours back"
        );
        let eval_bold =
            lilufo::evaluate_glyph(&saved, None, "A", &BTreeMap::from([("wght".into(), 700.0)]))
                .expect("evaluate bold");
        let p1_x = eval_bold.contours[0].nodes["p1"][0];
        assert!(
            (p1_x - 540.0).abs() < 1e-4,
            "expected Bold p1.x == 540.0 without delta double-application, got {p1_x}"
        );

        // Part B: Editing a node bridged from `HoiPassThrough` demotes `HoiPassThrough` cleanly.
        let pt_path = scratch.path().join("PassThrough.lilufo.json");
        let mut pt_doc = minimal_lilufo_doc_two_masters("PassThrough");
        if let Some(axes) = pt_doc.axes.as_mut() {
            axes.axes[0].min = 200.0;
            axes.axes[0].default = 400.0;
            axes.axes[0].max = 700.0;
            axes.bookmarks.insert(
                "light".into(),
                Bookmark {
                    at: BTreeMap::from([("wght".into(), 200.0)]),
                    coverage: BookmarkCoverage::Full,
                },
            );
        }
        let g = pt_doc.glyphs.get_mut("A").expect("A");
        // Origin at Regular (400): p1 at (450, 120) — off the straight chord between Light and Bold!
        if let Segment::Line { to, .. } = &mut g.origin.contours[0].segments[1] {
            *to = [450.0, 120.0];
        }
        // Light (200) sample with HoiPassThrough at p1 = (400, 0), Bold (700) at p1 = (500, 0).
        let mut light_rows = BTreeMap::new();
        light_rows.insert("p0".into(), vec![[50.0, 0.0]]);
        light_rows.insert("p1".into(), vec![[400.0, 0.0]]);
        light_rows.insert("p2".into(), vec![[250.0, 700.0]]);
        g.samples.insert(
            0,
            Sample {
                id: "light".into(),
                at: LocationSpec::Bookmark("@light".into()),
                sha256: None,
                interpolation: SampleInterpolation::HoiPassThrough,
                support: BTreeMap::new(),
                width: Some(500.0),
                v_advance: None,
                anchors: BTreeMap::new(),
                components: BTreeMap::new(),
                contours: BTreeMap::from([("outer".into(), light_rows)]),
                strokes: BTreeMap::new(),
                mark_color: None,
                deltas: None,
                extensions: BTreeMap::new(),
            },
        );
        lilufo::save_single_file(&pt_doc, &pt_path).expect("save pass-through doc");

        let mut pt_project = Project::load(&pt_path).expect("open pass-through doc");
        let mut records = pt_project.hoi_trajectories().expect("bridged HOI records");
        assert!(
            !records.is_empty(),
            "HoiPassThrough must bridge Catmull-Rom HOI records on open"
        );
        // Edit the first bridged HOI trajectory's control point.
        records[0].controls[0][1] += 60.0;
        records[0].controls[1][1] += 60.0;
        let updated = records[0].clone();
        pt_project
            .set_hoi_trajectories(&records)
            .expect("edit bridged HOI trajectory");
        pt_project.save().expect("save edited pass-through HOI");

        let saved_pt = lilufo::load_path(&pt_path).expect("reload saved pass-through");
        assert!(
            saved_pt.glyphs["A"]
                .samples
                .iter()
                .all(|s| s.interpolation == SampleInterpolation::LinearPeak),
            "touched HoiPassThrough sample must demote to LinearPeak to prevent double application"
        );
        // Reopen and verify the bridged HOI curve matches our exact edit (zero double-application!).
        let reopened_pt = Project::load(&pt_path).expect("reopen saved pass-through");
        let reopened_records = reopened_pt.hoi_trajectories().expect("reopened HOI");
        let matched = reopened_records
            .iter()
            .find(|rec| rec.same_scope(&updated))
            .expect("edited HOI record must round-trip");
        assert!(
            (matched.controls[0][1] - updated.controls[0][1]).abs() < 0.5
                && (matched.controls[1][1] - updated.controls[1][1]).abs() < 0.5,
            "edited HOI controls drifted (possible double-application): got {:?}, expected {:?}",
            matched.controls,
            updated.controls
        );
    }

    fn minimal_lilufo_doc_two_masters(family: &str) -> lilufo::Document {
        use super::*;
        let mut origin_contours = vec![Contour {
            id: "outer".into(),
            role: ContourRole::Outer,
            parent: None,
            winding: Winding::Ccw,
            stroke: None,
            segments: vec![
                Segment::Move {
                    id: "p0".into(),
                    to: [50.0, 0.0],
                    attrs: None,
                },
                Segment::Line {
                    id: "p1".into(),
                    to: [450.0, 0.0],
                    attrs: None,
                },
                Segment::Line {
                    id: "p2".into(),
                    to: [250.0, 700.0],
                    attrs: None,
                },
                Segment::Close,
            ],
        }];
        let _ = &mut origin_contours;
        let bold_rows = BTreeMap::from([
            ("p0".into(), vec![[50.0, 0.0]]),
            ("p1".into(), vec![[500.0, 0.0]]),
            ("p2".into(), vec![[275.0, 700.0]]),
        ]);
        let glyph_a = Glyph {
            unicodes: vec!["U+0041".into()],
            variation_sequences: Vec::new(),
            production_name: None,
            script: None,
            category: None,
            opentype_category: None,
            export: true,
            sort_key: None,
            status: GlyphStatus::Draft,
            mark_color: None,
            note: None,
            local_axes: Vec::new(),
            origin: OriginSample {
                at: LocationSpec::Bookmark("@regular".into()),
                sha256: None,
                width: 550.0,
                lsb_expr: None,
                rsb_expr: None,
                v_advance: None,
                v_origin: None,
                tsb_expr: None,
                bsb_expr: None,
                anchors: BTreeMap::new(),
                components: Vec::new(),
                construction: None,
                contours: origin_contours,
                extensions: BTreeMap::new(),
            },
            samples: vec![Sample {
                id: "bold".into(),
                at: LocationSpec::Bookmark("@bold".into()),
                sha256: None,
                interpolation: SampleInterpolation::LinearPeak,
                support: BTreeMap::new(),
                width: Some(600.0),
                v_advance: None,
                anchors: BTreeMap::new(),
                components: BTreeMap::new(),
                contours: BTreeMap::from([("outer".into(), bold_rows)]),
                strokes: BTreeMap::new(),
                mark_color: None,
                deltas: None,
                extensions: BTreeMap::new(),
            }],
            trajectories: Vec::new(),
            variants: Vec::new(),
            evidence: Vec::new(),
            proposals: BTreeMap::new(),
            extensions: BTreeMap::new(),
        };
        lilufo::Document {
            font: FontInfo {
                format: FORMAT_NAME.into(),
                format_version: FORMAT_VERSION.into(),
                family_name: LocalizedText::Plain(family.into()),
                upm: 1000,
                version: [1, 0],
                vendor_id: None,
                created: None,
                license: LicenseInfo {
                    spdx: "OFL-1.1".into(),
                    reserved_names: Vec::new(),
                    copyright: None,
                    text: None,
                    url: None,
                },
                lineage: None,
                names: None,
                meta_languages: BTreeMap::new(),
                glyph_order: vec!["A".into()],
                sharding: None,
                stat: None,
                compile_policy: None,
                assets: BTreeMap::new(),
                migrated_vendor_data: BTreeMap::new(),
                extensions: BTreeMap::new(),
            },
            axes: Some(AxesDocument {
                axes: vec![LilufoAxis {
                    tag: "wght".into(),
                    name: "Weight".into(),
                    kind: AxisKind::Continuous,
                    hidden: false,
                    min: 400.0,
                    default: 400.0,
                    max: 700.0,
                    values: Vec::new(),
                    map: Vec::new(),
                }],
                avar2: Vec::new(),
                bookmarks: BTreeMap::from([
                    (
                        "regular".into(),
                        Bookmark {
                            at: BTreeMap::from([("wght".into(), 400.0)]),
                            coverage: BookmarkCoverage::Full,
                        },
                    ),
                    (
                        "bold".into(),
                        Bookmark {
                            at: BTreeMap::from([("wght".into(), 700.0)]),
                            coverage: BookmarkCoverage::Full,
                        },
                    ),
                ]),
                instances: Vec::new(),
            }),
            design: None,
            design_md: None,
            specimens: None,
            color: None,
            features: None,
            proofs: None,
            styles: BTreeMap::new(),
            style: Some(StyleInfo {
                name: "Regular".into(),
                italic_angle: 0.0,
                axis_pins: BTreeMap::new(),
                axes: None,
                vertical_metrics: VerticalMetrics {
                    locked: true,
                    use_typo_metrics: true,
                    typo_ascender: 800,
                    typo_descender: -200,
                    typo_line_gap: 0,
                    win_ascent: 800,
                    win_descent: 200,
                    hhea_ascender: 800,
                    hhea_descender: -200,
                    hhea_line_gap: 0,
                },
                ascender: Some(800),
                descender: Some(-200),
                cap_height: Some(700),
                x_height: Some(500),
                underline_position: None,
                underline_thickness: None,
                strikeout_position: None,
                strikeout_size: None,
                caret_offset: None,
                os2_fs_type: None,
                os2_selection: Vec::new(),
                os2_weight_class: None,
                os2_width_class: None,
                os2_panose: None,
                is_fixed_pitch: false,
                metric_samples: Vec::new(),
                default_stroke: None,
                stroke_samples: Vec::new(),
                hinting: None,
                extensions: BTreeMap::new(),
            }),
            kerning: BTreeMap::new(),
            glyphs: BTreeMap::from([("A".into(), glyph_a)]),
        }
    }

    #[test]
    fn save_as_lilufo_stamps_standard_design_system_and_markdown() {
        use crate::font::standard::DesignStandard;

        let scratch = tempfile::tempdir().unwrap();
        let fg_path = scratch.path().join("GardenTest.lilufo");
        let mut fg_project = Project::new_font_with_standard(
            scratch.path().join("GardenTest.ufo"),
            DesignStandard::FontGarden,
        );
        fg_project.save_as(&fg_path).unwrap();
        let fg_doc = lilufo::load_path(&fg_path).unwrap();
        assert_eq!(fg_doc.font.upm, 1024);
        assert_eq!(fg_doc.font.vendor_id.as_deref(), Some("FGDN"));
        let fg_design = fg_doc.design.as_ref().expect("design.json stamped");
        let fg_grid = fg_design.grid.as_ref().expect("grid stamped");
        assert_eq!(fg_grid.structure_step, Some(8));
        assert_eq!(fg_grid.optical_step, Some(2));
        assert_eq!(fg_grid.modulus, None);
        assert!(!fg_grid.allow_off_grid_handles);
        assert_eq!(fg_design.continuity_default.as_deref(), Some("g2"));
        let fg_latn = fg_design.scripts.get("latn").expect("latn zones stamped");
        assert_eq!(fg_latn.zones["cap_height"].y, 768.0);
        assert_eq!(fg_latn.zones["cap_height"].overshoot, 16.0);
        assert_eq!(fg_latn.zones["x_height"].y, 576.0);
        assert_eq!(fg_latn.zones["descender"].y, -256.0);
        assert!(
            fg_doc
                .design_md
                .as_deref()
                .is_some_and(|md| md.contains("Font.Garden"))
        );

        let gf_path = scratch.path().join("GoogleTest.lilufo");
        let mut gf_project = Project::new_font_with_standard(
            scratch.path().join("GoogleTest.ufo"),
            DesignStandard::GoogleFonts,
        );
        gf_project.save_as(&gf_path).unwrap();
        let gf_doc = lilufo::load_path(&gf_path).unwrap();
        assert_eq!(gf_doc.font.upm, 1000);
        let gf_design = gf_doc.design.as_ref().expect("design.json stamped");
        let gf_grid = gf_design.grid.as_ref().expect("grid stamped");
        assert_eq!(gf_grid.modulus, Some(1));
        assert_eq!(gf_grid.structure_step, None);
        assert_eq!(gf_grid.optical_step, None);
        let gf_latn = gf_design.scripts.get("latn").expect("latn zones stamped");
        assert_eq!(gf_latn.zones["cap_height"].y, 700.0);
        assert_eq!(gf_latn.zones["cap_height"].overshoot, 14.0);
        assert!(
            gf_doc
                .design_md
                .as_deref()
                .is_some_and(|md| md.contains("Google Fonts"))
        );
    }
}
