// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Cross-source consistency and shared `STAT` validation for `gftools` families.
//!
//! Google Fonts families commonly pair separate upright (Roman) and italic sources in one
//! `sources/config.yaml`.
//! This module checks those sibling sources together for `unitsPerEm` parity, family naming,
//! shared variation-axis ranges, `axisOrder` coverage, paired upright/italic `STAT` definitions,
//! and exported glyph-set divergence.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::font::project::Project;
use crate::formats::gftools_config::FamilyBuild;

/// Severity of a family-level consistency diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FamilyIssueSeverity {
    /// A mismatch that will break variable family builds or Google Fonts QA.
    Error,
    /// A divergence or missing configuration entry that should be reviewed before release.
    Warning,
    /// Informational note about family structure.
    Info,
}

/// One diagnostic reported while checking a `gftools` family configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FamilyIssue {
    /// Severity level of the finding.
    pub severity: FamilyIssueSeverity,
    /// Stable short machine code for this check.
    pub code: &'static str,
    /// Human-readable description of the finding.
    pub message: String,
}

impl FamilyIssue {
    /// Compact single-line representation for inspector display.
    pub fn summary_line(&self) -> String {
        match self.severity {
            FamilyIssueSeverity::Error => format!("Error · {}", self.message),
            FamilyIssueSeverity::Warning => format!("Warning · {}", self.message),
            FamilyIssueSeverity::Info => self.message.clone(),
        }
    }
}

/// Summary of one variation axis in a family source.
#[derive(Clone, Debug, PartialEq)]
pub struct FamilyAxisSummary {
    /// Four-character OpenType axis tag (for example `"wght"`).
    pub tag: String,
    /// Display name of the axis.
    pub name: String,
    /// Minimum user-space coordinate.
    pub min: f64,
    /// Default user-space coordinate.
    pub default: f64,
    /// Maximum user-space coordinate.
    pub max: f64,
}

/// Metadata summary extracted from one source listed in `config.yaml`.
#[derive(Clone, Debug, PartialEq)]
pub struct FamilySourceSummary {
    /// Short source file name shown in diagnostics.
    pub label: String,
    /// Path to the source file or directory.
    pub path: PathBuf,
    /// Family name from the source's default master.
    pub family_name: String,
    /// Units per em from the source's default master.
    pub units_per_em: f64,
    /// Whether this source represents an italic or oblique cut.
    pub is_italic: bool,
    /// Number of exported glyphs in the source.
    pub glyph_count: usize,
    /// Variation axes declared by this source.
    pub axes: Vec<FamilyAxisSummary>,
}

/// Result of checking a `gftools` family across all declared sources.
#[derive(Clone, Debug, PartialEq)]
pub struct FamilyCheckReport {
    /// Path to the `config.yaml` that was checked.
    pub config_path: PathBuf,
    /// Metadata summaries for each loaded source in declaration order.
    pub sources: Vec<FamilySourceSummary>,
    /// Diagnostics sorted with errors first.
    pub issues: Vec<FamilyIssue>,
}

impl FamilyCheckReport {
    /// True when no error diagnostics were reported.
    pub fn is_clean(&self) -> bool {
        self.error_count() == 0
    }

    /// Number of error diagnostics in this report.
    pub fn error_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|issue| issue.severity == FamilyIssueSeverity::Error)
            .count()
    }

    /// Number of warning diagnostics in this report.
    pub fn warning_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|issue| issue.severity == FamilyIssueSeverity::Warning)
            .count()
    }

    /// One-line summary suitable for inspector status display.
    pub fn summary_line(&self) -> String {
        let count = self.sources.len();
        let errors = self.error_count();
        let warnings = self.warning_count();
        if errors == 0 && warnings == 0 {
            format!("Family OK · {count} sources checked")
        } else if errors == 0 {
            let noun = if warnings == 1 { "warning" } else { "warnings" };
            format!("{count} sources · {warnings} {noun}")
        } else if warnings == 0 {
            let noun = if errors == 1 { "error" } else { "errors" };
            format!("{count} sources · {errors} {noun}")
        } else {
            let err_noun = if errors == 1 { "error" } else { "errors" };
            let warn_noun = if warnings == 1 { "warning" } else { "warnings" };
            format!("{count} sources · {errors} {err_noun}, {warnings} {warn_noun}")
        }
    }
}

/// Load every source in `family` from disk and run cross-source and `STAT` consistency checks.
pub fn check_family_build(family: &FamilyBuild) -> Result<FamilyCheckReport, String> {
    let mut loaded: Vec<(PathBuf, Project)> = Vec::with_capacity(family.sources.len());
    for source in &family.sources {
        let project =
            Project::load(source).map_err(|error| format!("{}: {error}", source.display()))?;
        loaded.push((source.clone(), project));
    }
    let refs: Vec<(&Path, &Project)> = loaded
        .iter()
        .map(|(path, project)| (path.as_path(), project))
        .collect();
    Ok(check_family_projects(family, &refs))
}

/// Check `family`, using the live unsaved `open_project` for `open_path` and loading sibling
/// sources from disk.
pub fn check_family_build_with_open(
    family: &FamilyBuild,
    open_path: &Path,
    open_project: &Project,
) -> Result<FamilyCheckReport, String> {
    let open_canon = open_path.canonicalize().ok();
    let mut disk_loaded: Vec<(usize, PathBuf, Project)> = Vec::new();
    let mut open_slot: Option<usize> = None;

    for (index, source) in family.sources.iter().enumerate() {
        let matches_open = source == open_path
            || open_canon
                .as_deref()
                .is_some_and(|canon| source.canonicalize().ok().as_deref() == Some(canon));
        if matches_open && open_slot.is_none() {
            open_slot = Some(index);
        } else {
            let project =
                Project::load(source).map_err(|error| format!("{}: {error}", source.display()))?;
            disk_loaded.push((index, source.clone(), project));
        }
    }

    let mut ordered: Vec<(&Path, &Project)> = Vec::with_capacity(family.sources.len());
    for (index, source) in family.sources.iter().enumerate() {
        if open_slot == Some(index) {
            ordered.push((source.as_path(), open_project));
        } else if let Some((_, path, project)) = disk_loaded.iter().find(|(i, _, _)| *i == index) {
            ordered.push((path.as_path(), project));
        }
    }
    Ok(check_family_projects(family, &ordered))
}

/// Run cross-source consistency and `STAT` validation on already-loaded family projects.
pub fn check_family_projects(
    family: &FamilyBuild,
    projects: &[(&Path, &Project)],
) -> FamilyCheckReport {
    let mut summaries = Vec::with_capacity(projects.len());
    let mut glyph_sets: Vec<BTreeSet<String>> = Vec::with_capacity(projects.len());

    for &(path, project) in projects {
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("source")
            .to_owned();
        let default_id = project.source_id(project.default_source_index());
        let info = default_id.and_then(|id| project.document_font_info(id));
        let family_name = info
            .and_then(|info| info.names.family_name.clone())
            .unwrap_or_default();
        let style_name = info
            .and_then(|info| info.names.style_name.clone())
            .unwrap_or_default();
        let units_per_em = info
            .and_then(|info| info.metrics.units_per_em)
            .unwrap_or(1000.0);
        let italic_angle = info
            .and_then(|info| info.metrics.italic_angle)
            .unwrap_or(0.0);
        let is_italic = italic_angle.abs() > 0.1
            || label.to_ascii_lowercase().contains("italic")
            || label.to_ascii_lowercase().contains("oblique")
            || style_name.to_ascii_lowercase().contains("italic")
            || style_name.to_ascii_lowercase().contains("oblique");

        let axes: Vec<FamilyAxisSummary> = project
            .axes()
            .iter()
            .map(|axis| FamilyAxisSummary {
                tag: axis.tag.to_string(),
                name: axis.name.clone(),
                min: axis.user.min,
                default: axis.user.default,
                max: axis.user.max,
            })
            .collect();

        let exported: BTreeSet<String> = project
            .glyph_names()
            .filter(|name| {
                default_id.is_none_or(|id| {
                    project
                        .document_source_glyph_metadata(id, name)
                        .is_none_or(|meta| meta.exported())
                })
            })
            .map(str::to_owned)
            .collect();

        summaries.push(FamilySourceSummary {
            label,
            path: path.to_path_buf(),
            family_name,
            units_per_em,
            is_italic,
            glyph_count: exported.len(),
            axes,
        });
        glyph_sets.push(exported);
    }

    let mut issues = Vec::new();
    check_units_per_em(&summaries, &mut issues);
    check_family_names(family, &summaries, &mut issues);
    check_axis_parity(&summaries, &mut issues);
    check_axis_order(family, &summaries, &mut issues);
    check_stat_config(family, &summaries, &mut issues);
    check_glyph_set_parity(&summaries, &glyph_sets, &mut issues);

    issues.sort_by_key(|issue| issue.severity);
    FamilyCheckReport {
        config_path: family.path.clone(),
        sources: summaries,
        issues,
    }
}

/// Generate and write a Google Fonts-compatible `stat:` block (and `axisOrder`) into
/// `family.path`, preserving all existing keys in `config.yaml`.
///
/// Returns the number of font entries written under `stat:`.
pub fn write_paired_stat_to_config(
    family: &FamilyBuild,
    open: Option<(&Path, &Project)>,
) -> Result<usize, String> {
    use serde_yaml_ng::{Mapping, Value};

    let report = match open {
        Some((open_path, open_project)) => {
            check_family_build_with_open(family, open_path, open_project)?
        }
        None => check_family_build(family)?,
    };
    if report.sources.is_empty() {
        return Err("config.yaml lists no sources".into());
    }
    let has_upright = report.sources.iter().any(|s| !s.is_italic);
    let has_italic = report.sources.iter().any(|s| s.is_italic);
    let paired = has_upright && has_italic;

    let raw = std::fs::read_to_string(&family.path)
        .map_err(|error| format!("read {}: {error}", family.path.display()))?;
    let mut doc: Value = serde_yaml_ng::from_str(&raw)
        .map_err(|error| format!("parse {}: {error}", family.path.display()))?;
    let Some(root) = doc.as_mapping_mut() else {
        return Err("config.yaml root must be a YAML mapping".into());
    };

    let mut axis_tags: Vec<String> = Vec::new();
    for source in &report.sources {
        for axis in &source.axes {
            if !axis_tags.contains(&axis.tag) {
                axis_tags.push(axis.tag.clone());
            }
        }
    }
    if paired && !axis_tags.iter().any(|tag| tag == "ital") {
        axis_tags.push("ital".into());
    }
    if !axis_tags.is_empty() {
        root.insert(
            Value::String("axisOrder".into()),
            Value::Sequence(axis_tags.iter().cloned().map(Value::String).collect()),
        );
    }

    let mut stat_map = Mapping::new();
    for source in &report.sources {
        let stem = source
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Font");
        let font_key = if source.axes.is_empty() {
            format!("{stem}.ttf")
        } else {
            let mut tags: Vec<&str> = source.axes.iter().map(|a| a.tag.as_str()).collect();
            tags.sort_unstable();
            format!("{stem}[{}].ttf", tags.join(","))
        };

        let mut axes_seq = Vec::new();
        for axis in &source.axes {
            let mut entry = Mapping::new();
            entry.insert(
                Value::String("name".into()),
                Value::String(axis.name.clone()),
            );
            entry.insert(Value::String("tag".into()), Value::String(axis.tag.clone()));
            entry.insert(
                Value::String("values".into()),
                Value::Sequence(stat_values_for_axis(axis)),
            );
            axes_seq.push(Value::Mapping(entry));
        }
        if paired {
            let mut ital_entry = Mapping::new();
            ital_entry.insert(Value::String("name".into()), Value::String("Italic".into()));
            ital_entry.insert(Value::String("tag".into()), Value::String("ital".into()));
            let mut val = Mapping::new();
            if source.is_italic {
                val.insert(Value::String("name".into()), Value::String("Italic".into()));
                val.insert(Value::String("value".into()), Value::Number(1.into()));
            } else {
                val.insert(Value::String("name".into()), Value::String("Roman".into()));
                val.insert(Value::String("value".into()), Value::Number(0.into()));
                val.insert(Value::String("linkedValue".into()), Value::Number(1.into()));
                val.insert(Value::String("flags".into()), Value::Number(2.into()));
            }
            ital_entry.insert(
                Value::String("values".into()),
                Value::Sequence(vec![Value::Mapping(val)]),
            );
            axes_seq.push(Value::Mapping(ital_entry));
        }
        stat_map.insert(Value::String(font_key), Value::Sequence(axes_seq));
    }

    let written = stat_map.len();
    root.insert(Value::String("stat".into()), Value::Mapping(stat_map));
    let serialized = serde_yaml_ng::to_string(&doc)
        .map_err(|error| format!("serialize {}: {error}", family.path.display()))?;
    std::fs::write(&family.path, serialized)
        .map_err(|error| format!("write {}: {error}", family.path.display()))?;
    Ok(written)
}

fn stat_values_for_axis(axis: &FamilyAxisSummary) -> Vec<serde_yaml_ng::Value> {
    use serde_yaml_ng::{Mapping, Value};

    let make_val = |name: &str, coord: f64, linked: Option<f64>, elidable: bool| -> Value {
        let mut m = Mapping::new();
        m.insert(Value::String("name".into()), Value::String(name.into()));
        m.insert(Value::String("value".into()), yaml_coord(coord));
        if let Some(link) = linked {
            m.insert(Value::String("linkedValue".into()), yaml_coord(link));
        }
        if elidable {
            m.insert(Value::String("flags".into()), Value::Number(2.into()));
        }
        Value::Mapping(m)
    };

    if axis.tag == "wght" {
        const STOPS: &[(f64, &str)] = &[
            (100.0, "Thin"),
            (200.0, "ExtraLight"),
            (300.0, "Light"),
            (400.0, "Regular"),
            (500.0, "Medium"),
            (600.0, "SemiBold"),
            (700.0, "Bold"),
            (800.0, "ExtraBold"),
            (900.0, "Black"),
        ];
        let has_bold = axis.min <= 700.0 + 1e-6 && axis.max >= 700.0 - 1e-6;
        let mut out = Vec::new();
        for &(coord, label) in STOPS {
            if coord >= axis.min - 1e-6 && coord <= axis.max + 1e-6 {
                let is_regular = (coord - 400.0).abs() < 1e-6;
                let linked = (is_regular && has_bold).then_some(700.0);
                out.push(make_val(label, coord, linked, is_regular));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }

    let mut coords = vec![axis.min, axis.default, axis.max];
    coords.sort_by(f64::total_cmp);
    coords.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    coords
        .into_iter()
        .map(|coord| {
            let is_default = (coord - axis.default).abs() < 1e-6;
            let name = if is_default {
                "Regular".to_owned()
            } else {
                format!("{coord:.0}")
            };
            make_val(&name, coord, None, is_default)
        })
        .collect()
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "axis user coordinates are bounded designspace numbers"
)]
fn yaml_coord(value: f64) -> serde_yaml_ng::Value {
    if (value - value.round()).abs() < 1e-6 {
        serde_yaml_ng::Value::Number((value.round() as i64).into())
    } else {
        serde_yaml_ng::Value::Number(serde_yaml_ng::Number::from(value))
    }
}

fn check_units_per_em(sources: &[FamilySourceSummary], issues: &mut Vec<FamilyIssue>) {
    let Some(first) = sources.first() else {
        return;
    };
    for source in &sources[1..] {
        if (source.units_per_em - first.units_per_em).abs() > 1e-6 {
            issues.push(FamilyIssue {
                severity: FamilyIssueSeverity::Error,
                code: "upm-mismatch",
                message: format!(
                    "UPM mismatch: {} has {}, {} has {}",
                    first.label, first.units_per_em, source.label, source.units_per_em
                ),
            });
        }
    }
}

fn check_family_names(
    family: &FamilyBuild,
    sources: &[FamilySourceSummary],
    issues: &mut Vec<FamilyIssue>,
) {
    if family.config.family_name.is_some() {
        return;
    }
    let Some(first) = sources.first() else {
        return;
    };
    for source in &sources[1..] {
        if source.family_name != first.family_name {
            issues.push(FamilyIssue {
                severity: FamilyIssueSeverity::Warning,
                code: "family-name-mismatch",
                message: format!(
                    "Family name differs: {} is {:?}, {} is {:?}",
                    first.label, first.family_name, source.label, source.family_name
                ),
            });
        }
    }
}

fn check_axis_parity(sources: &[FamilySourceSummary], issues: &mut Vec<FamilyIssue>) {
    if sources.len() < 2 {
        return;
    }
    let mut reference_axes: BTreeMap<&str, (&str, &FamilyAxisSummary)> = BTreeMap::new();
    for source in sources {
        for axis in &source.axes {
            if matches!(axis.tag.as_str(), "ital" | "slnt") {
                continue;
            }
            reference_axes
                .entry(axis.tag.as_str())
                .or_insert((source.label.as_str(), axis));
        }
    }
    for (tag, (ref_label, ref_axis)) in reference_axes {
        for source in sources {
            let Some(found) = source.axes.iter().find(|axis| axis.tag == tag) else {
                issues.push(FamilyIssue {
                    severity: FamilyIssueSeverity::Error,
                    code: "axis-missing",
                    message: format!(
                        "{} is missing axis '{}' declared in {}",
                        source.label, tag, ref_label
                    ),
                });
                continue;
            };
            if (found.min - ref_axis.min).abs() > 1e-3
                || (found.default - ref_axis.default).abs() > 1e-3
                || (found.max - ref_axis.max).abs() > 1e-3
            {
                issues.push(FamilyIssue {
                    severity: FamilyIssueSeverity::Error,
                    code: "axis-range-mismatch",
                    message: format!(
                        "Axis '{}' range differs: {} has {}..{} (default {}), {} has {}..{} (default {})",
                        tag,
                        ref_label,
                        ref_axis.min,
                        ref_axis.max,
                        ref_axis.default,
                        source.label,
                        found.min,
                        found.max,
                        found.default
                    ),
                });
            }
        }
    }
}

fn check_axis_order(
    family: &FamilyBuild,
    sources: &[FamilySourceSummary],
    issues: &mut Vec<FamilyIssue>,
) {
    if family.config.axis_order.is_empty() {
        return;
    }
    let declared: BTreeSet<&str> = family
        .config
        .axis_order
        .iter()
        .map(String::as_str)
        .collect();
    let mut seen_missing = BTreeSet::new();
    for source in sources {
        for axis in &source.axes {
            if !declared.contains(axis.tag.as_str()) && seen_missing.insert(axis.tag.as_str()) {
                issues.push(FamilyIssue {
                    severity: FamilyIssueSeverity::Warning,
                    code: "axis-order-incomplete",
                    message: format!("config.yaml axisOrder omits source axis '{}'", axis.tag),
                });
            }
        }
    }
}

fn check_stat_config(
    family: &FamilyBuild,
    sources: &[FamilySourceSummary],
    issues: &mut Vec<FamilyIssue>,
) {
    let has_upright = sources.iter().any(|source| !source.is_italic);
    let has_italic = sources.iter().any(|source| source.is_italic);
    let paired_roman_italic = has_upright && has_italic;

    let Some(stat_value) = &family.config.stat else {
        if paired_roman_italic {
            issues.push(FamilyIssue {
                severity: FamilyIssueSeverity::Warning,
                code: "stat-missing",
                message:
                    "Paired Roman and Italic sources have no explicit stat block in config.yaml"
                        .into(),
            });
        }
        return;
    };

    let stat_entries = collect_stat_axis_entries(stat_value);
    let stat_tags: BTreeSet<String> = stat_entries
        .iter()
        .filter_map(|entry| entry.get("tag").and_then(serde_yaml_ng::Value::as_str))
        .map(str::to_owned)
        .collect();

    if paired_roman_italic && !stat_tags.contains("ital") {
        issues.push(FamilyIssue {
            severity: FamilyIssueSeverity::Error,
            code: "stat-missing-ital",
            message: "config.yaml stat block is missing an 'ital' axis for paired Roman/Italic"
                .into(),
        });
    }

    if paired_roman_italic {
        let mut saw_upright_ital = false;
        let mut upright_has_link = false;
        let mut upright_elidable = false;
        for entry in &stat_entries {
            if entry.get("tag").and_then(serde_yaml_ng::Value::as_str) != Some("ital") {
                continue;
            }
            for value in entry
                .get("values")
                .and_then(serde_yaml_ng::Value::as_sequence)
                .into_iter()
                .flatten()
            {
                let coord = value.get("value").and_then(yaml_number);
                if coord.is_some_and(|v| v.abs() < 1e-6) {
                    saw_upright_ital = true;
                    if value
                        .get("linkedValue")
                        .and_then(yaml_number)
                        .is_some_and(|v| (v - 1.0).abs() < 1e-6)
                    {
                        upright_has_link = true;
                    }
                    if value
                        .get("flags")
                        .and_then(serde_yaml_ng::Value::as_u64)
                        .is_some_and(|flags| flags & 2 != 0)
                    {
                        upright_elidable = true;
                    }
                }
            }
        }
        if saw_upright_ital && !upright_has_link {
            issues.push(FamilyIssue {
                severity: FamilyIssueSeverity::Warning,
                code: "stat-ital-linking",
                message: "STAT 'ital' value 0 is missing linkedValue: 1 for Italic style linking"
                    .into(),
            });
        }
        if saw_upright_ital && !upright_elidable {
            issues.push(FamilyIssue {
                severity: FamilyIssueSeverity::Warning,
                code: "stat-ital-elidable",
                message: "STAT 'ital' value 0 is missing elidable flag (flags: 2)".into(),
            });
        }
    }

    if !stat_tags.is_empty() {
        let mut reported = BTreeSet::new();
        for source in sources {
            for axis in &source.axes {
                if !stat_tags.contains(&axis.tag) && reported.insert(axis.tag.as_str()) {
                    issues.push(FamilyIssue {
                        severity: FamilyIssueSeverity::Warning,
                        code: "stat-missing-axis",
                        message: format!(
                            "config.yaml stat block does not define axis '{}'",
                            axis.tag
                        ),
                    });
                }
            }
        }
    }
}

fn collect_stat_axis_entries(stat: &serde_yaml_ng::Value) -> Vec<&serde_yaml_ng::Mapping> {
    let mut entries = Vec::new();
    match stat {
        serde_yaml_ng::Value::Sequence(items) => {
            for item in items {
                if let Some(map) = item.as_mapping() {
                    entries.push(map);
                }
            }
        }
        serde_yaml_ng::Value::Mapping(files) => {
            for value in files.values() {
                if let Some(items) = value.as_sequence() {
                    for item in items {
                        if let Some(map) = item.as_mapping() {
                            entries.push(map);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    entries
}

fn yaml_number(value: &serde_yaml_ng::Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|v| v as f64))
        .or_else(|| value.as_u64().map(|v| v as f64))
}

fn check_glyph_set_parity(
    sources: &[FamilySourceSummary],
    glyph_sets: &[BTreeSet<String>],
    issues: &mut Vec<FamilyIssue>,
) {
    if sources.len() < 2 {
        return;
    }
    let union: BTreeSet<&str> = glyph_sets
        .iter()
        .flat_map(|set| set.iter().map(String::as_str))
        .collect();
    for (source, glyphs) in sources.iter().zip(glyph_sets) {
        let missing: Vec<&str> = union
            .iter()
            .copied()
            .filter(|name| !glyphs.contains(*name))
            .collect();
        if missing.is_empty() {
            continue;
        }
        let sample = missing
            .iter()
            .take(6)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if missing.len() > 6 {
            format!(" (+{} more)", missing.len() - 6)
        } else {
            String::new()
        };
        issues.push(FamilyIssue {
            severity: FamilyIssueSeverity::Warning,
            code: "glyph-set-mismatch",
            message: format!(
                "{} is missing {} glyph(s) present in sibling sources: {sample}{suffix}",
                source.label,
                missing.len()
            ),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::helper_process::TemporaryDirectory;

    fn write_var_designspace(
        dir: &Path,
        ds_name: &str,
        family: &str,
        style_prefix: &str,
        italic_angle: Option<f64>,
        upm: f64,
        max_wght: f64,
        glyphs: &[&str],
    ) {
        let regular_ufo = dir.join(format!("{style_prefix}Light.ufo"));
        let bold_ufo = dir.join(format!("{style_prefix}Bold.ufo"));
        for (ufo_path, style) in [(&regular_ufo, "Light"), (&bold_ufo, "Bold")] {
            let mut font = norad::Font::new();
            font.font_info.family_name = Some(family.into());
            font.font_info.style_name = Some(format!("{style_prefix}{style}"));
            font.font_info.units_per_em = norad::fontinfo::NonNegativeIntegerOrFloat::new(upm);
            font.font_info.italic_angle = italic_angle;
            for name in glyphs {
                font.default_layer_mut()
                    .insert_glyph(norad::Glyph::new(*name));
            }
            font.save(ufo_path).expect("save master UFO");
        }
        let xml = format!(
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="5.0">
  <axes>
    <axis tag="wght" name="Weight" minimum="400" maximum="{max_wght}" default="400"/>
  </axes>
  <sources>
    <source filename="{style_prefix}Light.ufo" name="{style_prefix}Light">
      <location><dimension name="Weight" xvalue="400"/></location>
    </source>
    <source filename="{style_prefix}Bold.ufo" name="{style_prefix}Bold">
      <location><dimension name="Weight" xvalue="{max_wght}"/></location>
    </source>
  </sources>
</designspace>
"#
        );
        fs::write(dir.join(ds_name), xml).expect("write designspace");
    }

    #[test]
    fn paired_roman_italic_with_valid_stat_is_clean() {
        let dir = TemporaryDirectory::new("family-clean").unwrap();
        write_var_designspace(
            dir.path(),
            "Demo.designspace",
            "Demo",
            "Roman",
            None,
            1000.0,
            700.0,
            &[".notdef", "A", "B"],
        );
        write_var_designspace(
            dir.path(),
            "Demo-Italic.designspace",
            "Demo",
            "Italic",
            Some(-11.0),
            1000.0,
            700.0,
            &[".notdef", "A", "B"],
        );
        let config_path = dir.path().join("config.yaml");
        fs::write(
            &config_path,
            "\
sources:
  - Demo.designspace
  - Demo-Italic.designspace
axisOrder:
  - wght
  - ital
stat:
  Demo[wght].ttf:
    - name: Weight
      tag: wght
      values:
        - name: Regular
          value: 400
    - name: Italic
      tag: ital
      values:
        - name: Roman
          value: 0
          linkedValue: 1
          flags: 2
  Demo-Italic[wght].ttf:
    - name: Weight
      tag: wght
      values:
        - name: Regular
          value: 400
    - name: Italic
      tag: ital
      values:
        - name: Italic
          value: 1
",
        )
        .unwrap();

        let family = FamilyBuild::read(&config_path).unwrap();
        let report = check_family_build(&family).unwrap();
        assert!(report.is_clean(), "{:?}", report.issues);
        assert_eq!(report.warning_count(), 0, "{:?}", report.issues);
        assert_eq!(report.sources.len(), 2);
        assert!(!report.sources[0].is_italic);
        assert!(report.sources[1].is_italic);
    }

    #[test]
    fn detects_upm_axis_range_missing_ital_stat_and_missing_glyphs() {
        let dir = TemporaryDirectory::new("family-issues").unwrap();
        write_var_designspace(
            dir.path(),
            "Demo.designspace",
            "Demo",
            "Roman",
            None,
            1000.0,
            700.0,
            &[".notdef", "A", "B", "Aogonek"],
        );
        write_var_designspace(
            dir.path(),
            "Demo-Italic.designspace",
            "Demo",
            "Italic",
            Some(-10.0),
            2000.0,
            800.0,
            &[".notdef", "A", "B"],
        );
        let config_path = dir.path().join("config.yaml");
        fs::write(
            &config_path,
            "\
sources:
  - Demo.designspace
  - Demo-Italic.designspace
stat:
  - name: Weight
    tag: wght
    values:
      - name: Regular
        value: 400
",
        )
        .unwrap();

        let family = FamilyBuild::read(&config_path).unwrap();
        let report = check_family_build(&family).unwrap();
        let codes: BTreeSet<&str> = report.issues.iter().map(|i| i.code).collect();
        assert!(codes.contains("upm-mismatch"), "{:?}", report.issues);
        assert!(codes.contains("axis-range-mismatch"), "{:?}", report.issues);
        assert!(codes.contains("stat-missing-ital"), "{:?}", report.issues);
        assert!(codes.contains("glyph-set-mismatch"), "{:?}", report.issues);
    }

    #[test]
    fn write_paired_stat_fixes_missing_stat_and_axis_order() {
        let dir = tempfile::tempdir().unwrap();
        write_var_designspace(
            dir.path(),
            "Demo.designspace",
            "Demo",
            "Regular",
            None,
            1000.0,
            700.0,
            &[".notdef", "A", "B"],
        );
        write_var_designspace(
            dir.path(),
            "Demo-Italic.designspace",
            "Demo",
            "Italic",
            Some(-10.0),
            1000.0,
            700.0,
            &[".notdef", "A", "B"],
        );
        let config_path = dir.path().join("config.yaml");
        fs::write(
            &config_path,
            "sources:\n  - Demo.designspace\n  - Demo-Italic.designspace\nfamilyName: Demo\n",
        )
        .unwrap();

        let family = FamilyBuild::read(&config_path).unwrap();
        let before = check_family_build(&family).unwrap();
        assert!(
            before.issues.iter().any(|i| i.code == "stat-missing"),
            "{:?}",
            before.issues
        );

        let written = write_paired_stat_to_config(&family, None).unwrap();
        assert_eq!(written, 2);

        let reloaded = FamilyBuild::read(&config_path).unwrap();
        let after = check_family_build(&reloaded).unwrap();
        assert!(after.issues.is_empty(), "{:?}", after.issues);
    }
}
