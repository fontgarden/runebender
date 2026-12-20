// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Fast, structured OpenType feature validation backed directly by `fea-rs`.
//!
//! Full font compilation rebuilds outlines, variations, and binary tables across every master,
//! which makes interactive feature checks slow and conflates outline issues with feature errors.
//! This module validates a feature draft directly against the project's exported glyph inventory,
//! axis variation model, and confined `include(...)` resolver, returning every diagnostic with
//! its source file, one-based line and column, severity, and message.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use fea_rs::{
    Diagnostic, DiagnosticSet, GlyphMap, Level, Opts, ParseTree, compile::NopFeatureProvider,
};

use crate::font::feature_includes::GENERATED_INCLUDE_LINE as INCLUDE_LINE;
use crate::font::project::Project;
use crate::font::variable::SourceId;
use crate::text::layout_variation::LocationVariationInfo;

/// Severity of a diagnostic returned while checking OpenType feature code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FeatureDiagnosticSeverity {
    /// A hard error that prevents compiling the feature tables.
    Error,
    /// A non-fatal warning reported by `fea-rs`.
    Warning,
    /// An informational note reported by `fea-rs`.
    Info,
}

impl From<Level> for FeatureDiagnosticSeverity {
    fn from(level: Level) -> Self {
        match level {
            Level::Error => Self::Error,
            Level::Warning => Self::Warning,
            Level::Info => Self::Info,
        }
    }
}

/// One structured diagnostic produced while checking OpenType feature source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureDiagnostic {
    /// Whether this diagnostic is an error, warning, or informational note.
    pub severity: FeatureDiagnosticSeverity,
    /// User-facing source file name, such as `"features.fea"` or an included path.
    pub file: Option<String>,
    /// One-based line number in `file`, when a source span is available.
    pub line: Option<usize>,
    /// One-based Unicode character column in `file`, when a source span is available.
    pub column: Option<usize>,
    /// Concise diagnostic message.
    pub message: String,
    /// Trimmed source line snippet where the diagnostic occurred, when available.
    pub source_line: Option<String>,
}

impl FeatureDiagnostic {
    fn root_error(message: impl Into<String>) -> Self {
        Self {
            severity: FeatureDiagnosticSeverity::Error,
            file: Some("features.fea".to_owned()),
            line: None,
            column: None,
            message: message.into(),
            source_line: None,
        }
    }

    /// Compact location prefix such as `"L12:5"` or `"shared.fea:4:1"`.
    pub fn location_label(&self) -> String {
        let is_root = self
            .file
            .as_deref()
            .is_none_or(|file| file == "features.fea");
        match (&self.file, self.line, self.column) {
            (_, Some(line), Some(column)) if is_root => format!("L{line}:{column}"),
            (Some(file), Some(line), Some(column)) => format!("{file}:{line}:{column}"),
            (_, Some(line), None) if is_root => format!("L{line}"),
            (Some(file), Some(line), None) => format!("{file}:{line}"),
            (Some(file), None, _) if !is_root => file.clone(),
            _ => String::new(),
        }
    }

    /// Single-line summary suitable for display in the Features inspector.
    pub fn summary_line(&self) -> String {
        let location = self.location_label();
        let prefix = match self.severity {
            FeatureDiagnosticSeverity::Error => "",
            FeatureDiagnosticSeverity::Warning => "Warning · ",
            FeatureDiagnosticSeverity::Info => "Note · ",
        };
        if location.is_empty() {
            format!("{prefix}{}", self.message)
        } else {
            format!("{prefix}{location} · {}", self.message)
        }
    }
}

/// Structured result of checking a feature draft with `fea-rs`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeatureCheckReport {
    /// Diagnostics ordered with errors first, preserving source order within each severity.
    pub diagnostics: Vec<FeatureDiagnostic>,
}

impl FeatureCheckReport {
    /// True when no error diagnostics were reported.
    pub fn is_clean(&self) -> bool {
        !self.has_errors()
    }

    /// True when at least one error diagnostic was reported.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|diag| diag.severity == FeatureDiagnosticSeverity::Error)
    }

    /// Number of error diagnostics in this report.
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|diag| diag.severity == FeatureDiagnosticSeverity::Error)
            .count()
    }

    /// Number of warning diagnostics in this report.
    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|diag| diag.severity == FeatureDiagnosticSeverity::Warning)
            .count()
    }
}

/// Validate and compile-check a feature draft directly with `fea-rs`.
///
/// Exported glyph names are drawn from `project` using the same export rules as compilation.
/// Relative `include(...)` statements are resolved under `project`'s confined feature resolver
/// relative to `source` (falling back to the default source when omitted).
pub fn check_project_features(
    project: &Project,
    source: Option<SourceId>,
    features: &str,
) -> FeatureCheckReport {
    let glyph_map = match exported_glyph_map(project) {
        Ok(map) => map,
        Err(error) => {
            return FeatureCheckReport {
                diagnostics: vec![FeatureDiagnostic::root_error(format!(
                    "glyph order: {error}"
                ))],
            };
        }
    };
    let variation = match project_variation_info(project) {
        Ok(variation) => variation,
        Err(error) => {
            return FeatureCheckReport {
                diagnostics: vec![FeatureDiagnostic::root_error(format!(
                    "variation axes: {error}"
                ))],
            };
        }
    };
    let source_path = source
        .or_else(|| project.source_id(project.default_source_index()))
        .and_then(|id| project.document_source(id))
        .map(|view| view.path().to_path_buf());
    let masked = mask_generated_include_preserving_lines(features);

    let parsed = match project.parse_feature_source(
        source_path.as_deref(),
        masked.as_ref(),
        Some(&glyph_map),
    ) {
        Ok(parsed) => parsed,
        Err(error) => {
            return FeatureCheckReport {
                diagnostics: vec![FeatureDiagnostic::root_error(error)],
            };
        }
    };

    let mut collected = Vec::new();
    let mut seen = HashSet::new();
    push_diagnostics(
        &parsed.diagnostics,
        &parsed.tree,
        &parsed.file_names,
        &mut collected,
        &mut seen,
    );
    if let Some(error) = parsed.include_error
        && !parsed.diagnostics.has_errors()
    {
        push_unique(
            FeatureDiagnostic::root_error(format!("could not resolve feature include: {error}")),
            &mut collected,
            &mut seen,
        );
    }
    if collected
        .iter()
        .any(|diag| diag.severity == FeatureDiagnosticSeverity::Error)
    {
        return finish_report(collected);
    }

    let validation = fea_rs::compile::validate(&parsed.tree, &glyph_map, variation.as_ref());
    push_diagnostics(
        &validation,
        &parsed.tree,
        &parsed.file_names,
        &mut collected,
        &mut seen,
    );
    if validation.has_errors() {
        return finish_report(collected);
    }

    match fea_rs::compile::compile::<_, NopFeatureProvider>(
        &parsed.tree,
        &glyph_map,
        variation.as_ref(),
        None,
        Opts::new(),
    ) {
        Ok((_, warnings)) => {
            push_diagnostics(
                &warnings,
                &parsed.tree,
                &parsed.file_names,
                &mut collected,
                &mut seen,
            );
        }
        Err(errors) => {
            push_diagnostics(
                &errors,
                &parsed.tree,
                &parsed.file_names,
                &mut collected,
                &mut seen,
            );
        }
    }

    finish_report(collected)
}

fn finish_report(mut diagnostics: Vec<FeatureDiagnostic>) -> FeatureCheckReport {
    diagnostics.sort_by_key(|diag| diag.severity);
    FeatureCheckReport { diagnostics }
}

fn exported_glyph_map(project: &Project) -> Result<GlyphMap, String> {
    let default_source = project.source_id(project.default_source_index());
    let mut source_layers: Vec<_> = project
        .document_sources()
        .map(|source| source.default_layer())
        .collect();
    if let Some(designspace) = project.document_designspace() {
        source_layers.extend(
            designspace
                .sparse_sources()
                .iter()
                .map(|sparse| sparse.layer.clone()),
        );
    }

    let mut names = vec![".notdef"];
    for name in project.glyph_names() {
        if name == ".notdef" {
            continue;
        }
        let exported = default_source.is_none_or(|source_id| {
            project
                .document_source_glyph_metadata(source_id, name)
                .is_none_or(|metadata| metadata.exported())
        });
        if !exported {
            continue;
        }
        let has_layer = source_layers.is_empty()
            || source_layers
                .iter()
                .any(|layer_id| project.document_layer(name, layer_id).is_some());
        if has_layer {
            names.push(name);
        }
    }
    GlyphMap::new(names).map_err(|error| error.to_string())
}

fn project_variation_info(project: &Project) -> Result<Option<LocationVariationInfo>, String> {
    if project.axes().is_empty() {
        return Ok(None);
    }
    let axes = project
        .axes()
        .iter()
        .map(|axis| axis.user.fontdrasil_axis())
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(LocationVariationInfo::at_default(axes)))
}

/// Replace `include(features.generated.fea);` with an empty line so line numbers stay exact.
fn mask_generated_include_preserving_lines(text: &str) -> Cow<'_, str> {
    if !text.contains(INCLUDE_LINE) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for segment in text.split_inclusive('\n') {
        let (body, ending) = if let Some(stripped) = segment.strip_suffix("\r\n") {
            (stripped, "\r\n")
        } else if let Some(stripped) = segment.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (segment, "")
        };
        if body.trim() == INCLUDE_LINE {
            out.push_str(ending);
        } else {
            out.push_str(segment);
        }
    }
    Cow::Owned(out)
}

type DiagnosticKey = (
    FeatureDiagnosticSeverity,
    Option<String>,
    Option<usize>,
    Option<usize>,
    String,
);

fn push_diagnostics(
    set: &DiagnosticSet,
    tree: &ParseTree,
    file_names: &BTreeMap<PathBuf, String>,
    out: &mut Vec<FeatureDiagnostic>,
    seen: &mut HashSet<DiagnosticKey>,
) {
    for diag in set.diagnostics() {
        push_unique(extract_diagnostic(diag, tree, file_names), out, seen);
    }
}

fn push_unique(
    diag: FeatureDiagnostic,
    out: &mut Vec<FeatureDiagnostic>,
    seen: &mut HashSet<DiagnosticKey>,
) {
    let key = (
        diag.severity,
        diag.file.clone(),
        diag.line,
        diag.column,
        diag.message.clone(),
    );
    if seen.insert(key) {
        out.push(diag);
    }
}

fn extract_diagnostic(
    diag: &Diagnostic,
    tree: &ParseTree,
    file_names: &BTreeMap<PathBuf, String>,
) -> FeatureDiagnostic {
    let severity = FeatureDiagnosticSeverity::from(diag.level);
    let message = diag
        .text()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let message = if message.is_empty() {
        "feature compilation error".to_owned()
    } else {
        message
    };

    let Some(source) = tree.get_source(diag.message.file) else {
        return FeatureDiagnostic {
            severity,
            file: Some("features.fea".to_owned()),
            line: None,
            column: None,
            message,
            source_line: None,
        };
    };

    let file = file_names
        .get(source.path())
        .cloned()
        .unwrap_or_else(|| source.path().to_string_lossy().into_owned());
    let offset = diag.span().start.min(source.text().len());
    let (line, line_text) = source.line_containing_offset(offset);
    let line_start = source.offset_for_line_number(line);
    let byte_col = offset.saturating_sub(line_start).min(line_text.len());
    let safe_col = line_text.floor_char_boundary(byte_col);
    let column = line_text[..safe_col].chars().count() + 1;
    let snippet = line_text.trim();

    FeatureDiagnostic {
        severity,
        file: Some(file),
        line: Some(line),
        column: Some(column),
        message,
        source_line: (!snippet.is_empty()).then(|| snippet.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "runebender-fea-diag-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn ufo_project(dir: &std::path::Path, glyph_names: &[&str]) -> (PathBuf, Project) {
        let ufo = dir.join("Test.ufo");
        let mut font = norad::Font::new();
        for name in glyph_names {
            font.default_layer_mut()
                .insert_glyph(norad::Glyph::new(*name));
        }
        font.save(&ufo).expect("save test UFO");
        let project = Project::load(&ufo).expect("open test project");
        (ufo, project)
    }

    #[test]
    fn clean_feature_code_reports_no_diagnostics() {
        let dir = temp_dir("clean");
        let (_ufo, project) = ufo_project(&dir, &["A", "V", "f", "i", "f_i"]);
        let report = check_project_features(
            &project,
            project.source_id(0),
            "languagesystem DFLT dflt;\nfeature liga {\n    sub f i by f_i;\n} liga;\n",
        );
        assert!(report.is_clean(), "{report:?}");
        assert!(report.diagnostics.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn syntax_error_reports_exact_line_and_column() {
        let dir = temp_dir("syntax");
        let (_ufo, project) = ufo_project(&dir, &["A"]);
        let fea = "languagesystem DFLT dflt;\nfeature liga {\n    nonsense ;\n} liga;\n";
        let report = check_project_features(&project, project.source_id(0), fea);
        assert!(report.has_errors());
        let first = &report.diagnostics[0];
        assert_eq!(first.severity, FeatureDiagnosticSeverity::Error);
        assert_eq!(first.file.as_deref(), Some("features.fea"));
        assert_eq!(first.line, Some(3));
        assert_eq!(first.column, Some(5));
        assert!(first.summary_line().starts_with("L3:5 · "), "{first:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn multiple_undefined_glyphs_all_appear_with_locations() {
        let dir = temp_dir("multi");
        let (_ufo, project) = ufo_project(&dir, &["A"]);
        let fea = "\
languagesystem DFLT dflt;
feature liga {
    sub A by missing_one;
    sub A by missing_two;
} liga;
";
        let report = check_project_features(&project, project.source_id(0), fea);
        assert_eq!(report.error_count(), 2, "{report:?}");
        assert_eq!(report.diagnostics[0].line, Some(3));
        assert_eq!(report.diagnostics[0].column, Some(14));
        assert_eq!(report.diagnostics[1].line, Some(4));
        assert_eq!(report.diagnostics[1].column, Some(14));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn masking_generated_include_preserves_line_numbers() {
        let dir = temp_dir("include-line");
        let (_ufo, project) = ufo_project(&dir, &["A"]);
        let fea = format!(
            "languagesystem DFLT dflt;\n{INCLUDE_LINE}\nfeature liga {{\n    sub A by missing_glyph;\n}} liga;\n"
        );
        let report = check_project_features(&project, project.source_id(0), &fea);
        assert_eq!(report.error_count(), 1, "{report:?}");
        assert_eq!(report.diagnostics[0].line, Some(4));
        assert_eq!(report.diagnostics[0].column, Some(14));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn confined_includes_report_included_file_and_reject_escapes() {
        let dir = temp_dir("includes");
        let (ufo, project) = ufo_project(&dir, &["A", "B"]);
        std::fs::write(
            ufo.join("liga.fea"),
            "feature liga {\n    sub A by missing_in_inc;\n} liga;\n",
        )
        .expect("write included fea");
        std::fs::write(dir.join("outside.fea"), "languagesystem DFLT dflt;\n")
            .expect("write outside fea");

        let included = check_project_features(
            &project,
            project.source_id(0),
            "languagesystem DFLT dflt;\ninclude(liga.fea);\n",
        );
        assert_eq!(included.error_count(), 1, "{included:?}");
        assert_eq!(included.diagnostics[0].file.as_deref(), Some("liga.fea"));
        assert_eq!(included.diagnostics[0].line, Some(2));
        assert!(
            included.diagnostics[0]
                .summary_line()
                .starts_with("liga.fea:2:"),
            "{:?}",
            included.diagnostics[0]
        );

        let escaped = check_project_features(
            &project,
            project.source_id(0),
            "languagesystem DFLT dflt;\ninclude(../outside.fea);\n",
        );
        assert!(escaped.has_errors(), "{escaped:?}");
        assert_eq!(escaped.diagnostics[0].line, Some(2));
        assert!(
            escaped.diagnostics[0]
                .message
                .contains("escapes the project root"),
            "{escaped:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn variable_font_feature_syntax_validates_against_axes() {
        let dir = temp_dir("variable");
        let light_ufo = dir.join("Light.ufo");
        let bold_ufo = dir.join("Bold.ufo");
        for path in [&light_ufo, &bold_ufo] {
            let mut font = norad::Font::new();
            font.default_layer_mut()
                .insert_glyph(norad::Glyph::new("A"));
            font.default_layer_mut()
                .insert_glyph(norad::Glyph::new("V"));
            font.save(path).expect("save master UFO");
        }
        let ds_path = dir.join("Var.designspace");
        std::fs::write(
            &ds_path,
            r#"<?xml version='1.0' encoding='UTF-8'?>
<designspace format="5.0">
  <axes>
    <axis tag="wght" name="Weight" minimum="400" maximum="700" default="400"/>
  </axes>
  <sources>
    <source filename="Light.ufo" name="Light">
      <location><dimension name="Weight" xvalue="400"/></location>
    </source>
    <source filename="Bold.ufo" name="Bold">
      <location><dimension name="Weight" xvalue="700"/></location>
    </source>
  </sources>
</designspace>
"#,
        )
        .expect("write designspace");
        let project = Project::load(&ds_path).expect("open designspace");

        let valid = "\
languagesystem DFLT dflt;
feature kern {
    pos A V (wght=400:-20 wght=700:-40);
} kern;
";
        let report = check_project_features(&project, project.source_id(0), valid);
        assert!(report.is_clean(), "{report:?}");

        let invalid_axis = "\
languagesystem DFLT dflt;
feature kern {
    pos A V (wdth=100:-20);
} kern;
";
        let report = check_project_features(&project, project.source_id(0), invalid_axis);
        assert!(report.has_errors(), "{report:?}");
        assert_eq!(report.diagnostics[0].line, Some(3));
        let _ = std::fs::remove_dir_all(dir);
    }
}
