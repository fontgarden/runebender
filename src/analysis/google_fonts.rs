// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Offline Google Fonts preparation checks for editable sources and OpenType binaries.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use skrifa::{
    FontRef, GlyphId, MetadataProvider as _, Tag,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    raw::TableProvider as _,
    string::StringId,
};

use crate::font::compiler::{CompiledFont, ExportCompileOptions};
use crate::font::project::Project;
use crate::formats::foreign::ForeignDocument;
use crate::ui::sidebar::gf_glyphsets;

const EXAMPLE_LIMIT: usize = 12;

/// Read a source for QA without publishing a converted working copy.
pub fn load_source(path: &Path) -> Result<Project, String> {
    let Some((_, _, conversion)) = ForeignDocument::open(path)? else {
        return Project::load(path).map_err(Into::into);
    };
    let files = conversion
        .files
        .into_iter()
        .map(|file| (file.path, file.text.into_bytes()))
        .collect::<Vec<_>>();
    let mut project = crate::font::persistence::memory::open_memory_project(None, &files)?.project;
    project.extend_import_warnings(conversion.warnings);
    Ok(project)
}

/// Severity of a Google Fonts preparation check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The font met the check.
    Pass,
    /// Review the issue before submitting the font.
    Warn,
    /// Correct the issue before submitting the font.
    Fail,
    /// The input did not contain the information needed for this check.
    Skip,
}

/// A single result with a stable machine-readable identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Check identifier.
    pub id: String,
    /// How to interpret the result.
    pub severity: Severity,
    /// Human-readable finding.
    pub message: String,
}

/// A bounded offline report, with an optional external Fontspector report.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QaReport {
    /// Results in the order they were checked.
    pub findings: Vec<Finding>,
    /// The unmodified Google Fonts profile report when Fontspector was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fontspector: Option<serde_json::Value>,
}

impl QaReport {
    /// Whether any check reported a failure.
    pub fn failed(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.severity == Severity::Fail)
    }

    fn add(&mut self, id: &str, severity: Severity, message: impl Into<String>) {
        self.findings.push(Finding {
            id: id.into(),
            severity,
            message: message.into(),
        });
    }

    fn check(&mut self, id: &str, passed: bool, pass: &'static str, warning: &'static str) {
        if passed {
            self.add(id, Severity::Pass, pass);
        } else {
            self.add(id, Severity::Warn, warning);
        }
    }
}

/// A snapshot of editable source data, detached from the live editor.
#[derive(Serialize, Deserialize)]
pub struct QaInput {
    font: babelfont::Font,
    incompatible: Vec<String>,
    has_masters: bool,
    glyphset: Option<String>,
}

impl std::fmt::Debug for QaInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QaInput")
            .field("glyphs", &self.font.glyphs.len())
            .field("glyphset", &self.glyphset)
            .finish_non_exhaustive()
    }
}

impl QaInput {
    /// Capture the current project revision for a background or browser worker.
    pub fn capture(project: &Project, glyphset: Option<String>) -> Result<Self, String> {
        if let Some(id) = &glyphset
            && !gf_glyphsets().iter().any(|set| set.id == *id)
        {
            return Err(format!("unknown Google Fonts glyphset {id}"));
        }
        let mut incompatible: Vec<_> = project
            .glyph_names()
            .filter(|name| project.glyph_compatibility(name) == Some(false))
            .map(str::to_owned)
            .collect();
        incompatible.sort_unstable();
        Ok(Self {
            font: project.babelfont_snapshot()?,
            incompatible,
            has_masters: project.document_sources().count() > 1,
            glyphset,
        })
    }

    /// Compile a detached source snapshot and run preparation checks.
    ///
    /// A compile failure is reported as a finding and returns no binary for follow-up checks.
    pub fn run(self) -> (QaReport, Option<CompiledFont>) {
        let mut report = QaReport::default();
        if !self.has_masters {
            report.add("interpolation", Severity::Skip, "The source has one master");
        } else if self.incompatible.is_empty() {
            report.add(
                "interpolation",
                Severity::Pass,
                "Master outlines are compatible",
            );
        } else {
            report.add(
                "interpolation",
                Severity::Fail,
                format_examples("incompatible glyphs", &self.incompatible),
            );
        }
        let names = self
            .font
            .glyphs
            .iter()
            .map(|glyph| glyph.name.to_string())
            .collect();
        match CompiledFont::export(self.font, ExportCompileOptions::default()) {
            Ok(compiled) => {
                report.add(
                    "compile",
                    Severity::Pass,
                    "Compiled a production TrueType font",
                );
                match OfflineQa.inspect(&compiled.bytes, self.glyphset.as_deref(), &names) {
                    Ok(checks) => report.findings.extend(checks.findings),
                    Err(error) => report.add("opentype", Severity::Fail, error),
                }
                (report, Some(compiled))
            }
            Err(error) => {
                report.add("compile", Severity::Fail, error.message());
                (report, None)
            }
        }
    }
}

/// A runner for the checks that can operate on an immutable font binary.
pub trait QaRunner {
    /// Inspect an OpenType font, using source glyph names when available.
    fn inspect(
        &self,
        bytes: &[u8],
        glyphset: Option<&str>,
        source_names: &HashSet<String>,
    ) -> Result<QaReport, String>;
}

/// The offline Fontations backend used by native and browser clients.
#[derive(Debug)]
pub struct OfflineQa;

impl QaRunner for OfflineQa {
    fn inspect(
        &self,
        bytes: &[u8],
        glyphset: Option<&str>,
        source_names: &HashSet<String>,
    ) -> Result<QaReport, String> {
        let font = FontRef::new(bytes).map_err(|error| error.to_string())?;
        let count = font.maxp().map_err(|error| error.to_string())?.num_glyphs();
        let mut report = QaReport::default();
        check_coverage(&font, glyphset, source_names, &mut report)?;
        check_names(&font, &mut report);
        check_metrics(&font, &mut report);
        check_layout(&font, &mut report);
        check_outlines(&font, count, &mut report);
        Ok(report)
    }
}

fn format_examples(label: &str, examples: &[String]) -> String {
    let count = examples.len();
    let shown = examples
        .iter()
        .take(EXAMPLE_LIMIT)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    format!("{count} {label}: {shown}")
}

fn check_coverage(
    font: &FontRef<'_>,
    glyphset: Option<&str>,
    source_names: &HashSet<String>,
    report: &mut QaReport,
) -> Result<(), String> {
    let charmap = font.charmap();
    let id = glyphset.unwrap_or_else(|| {
        if charmap.map('ا').is_some() {
            "GF_Arabic_Core"
        } else {
            "GF_Latin_Core"
        }
    });
    let set = gf_glyphsets()
        .iter()
        .find(|set| set.id == id)
        .ok_or_else(|| format!("unknown Google Fonts glyphset {id}"))?;
    let names: HashSet<_> = font
        .glyph_names()
        .iter()
        .map(|(_, name)| name.to_string())
        .collect();
    let missing = set
        .glyph_names
        .iter()
        .filter(|name| !source_names.contains(*name) && !names.contains(*name))
        .cloned()
        .collect::<Vec<_>>();
    if missing.is_empty() {
        report.add("glyphset", Severity::Pass, format!("Covers {id}"));
    } else {
        report.add(
            "glyphset",
            Severity::Warn,
            format!("{id}: {}", format_examples("missing glyph names", &missing)),
        );
    }
    let notdef = charmap.mappings().find(|(_, glyph)| glyph.to_u32() == 0);
    report.check(
        "cmap",
        notdef.is_none(),
        "No character maps to .notdef",
        "A character maps to .notdef",
    );
    Ok(())
}

fn check_names(font: &FontRef<'_>, report: &mut QaReport) {
    let names = [
        (StringId::FAMILY_NAME, "family"),
        (StringId::SUBFAMILY_NAME, "style"),
        (StringId::FULL_NAME, "full name"),
        (StringId::VERSION_STRING, "version"),
        (StringId::POSTSCRIPT_NAME, "PostScript name"),
    ];
    let mut missing = Vec::new();
    for (id, description) in names {
        let value = font
            .localized_strings(id)
            .english_or_first()
            .map(|name| name.chars().collect::<String>());
        if value.as_ref().is_none_or(|name| name.trim().is_empty()) {
            missing.push(description.to_owned());
        }
        if id == StringId::POSTSCRIPT_NAME
            && let Some(name) = value
        {
            report.check(
                "postscript_name",
                !name.is_empty()
                    && name.len() <= 63
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_graphic() && !b"[](){}<>/%".contains(&byte)),
                "PostScript name has valid ASCII characters and length",
                "PostScript name has invalid characters or exceeds 63 bytes",
            );
        }
    }
    if missing.is_empty() {
        report.add(
            "name",
            Severity::Pass,
            "Required OpenType name entries are present",
        );
    } else {
        report.add(
            "name",
            Severity::Fail,
            format_examples("missing OpenType name entries", &missing),
        );
    }
}

fn check_metrics(font: &FontRef<'_>, report: &mut QaReport) {
    let Ok(os2) = font.os2() else {
        report.add(
            "os2",
            Severity::Fail,
            "The OS/2 table is missing or unreadable",
        );
        return;
    };
    let flags = os2.fs_selection().bits();
    report.check(
        "fs_selection",
        flags & 0x40 == 0 || flags & 0x21 == 0,
        "The OS/2 regular flag is consistent",
        "OS/2 sets regular alongside bold or italic",
    );
    report.check(
        "vertical_metrics",
        os2.s_typo_ascender() > 0
            && os2.s_typo_descender() <= 0
            && os2.s_typo_line_gap() >= 0
            && os2.us_win_ascent() > 0,
        "OS/2 vertical metrics have valid signs",
        "Review OS/2 ascender, descender and line gap signs",
    );
    report.check(
        "use_typo_metrics",
        flags & 0x80 != 0,
        "OS/2 selects typographic vertical metrics",
        "Consider setting OS/2 USE_TYPO_METRICS",
    );
}

fn check_layout(font: &FontRef<'_>, report: &mut QaReport) {
    for (tag, readable) in [
        (
            b"GDEF",
            font.gdef().is_ok_and(|table| {
                table
                    .glyph_class_def()
                    .is_none_or(|classes| classes.is_ok())
                    && table
                        .mark_attach_class_def()
                        .is_none_or(|classes| classes.is_ok())
            }),
        ),
        (
            b"GPOS",
            font.gpos().is_ok_and(|table| {
                table.script_list().is_ok()
                    && table.feature_list().is_ok()
                    && table.lookup_list().is_ok()
            }),
        ),
    ] {
        let tag = Tag::new(tag);
        let id = tag.to_string().to_ascii_lowercase();
        if font.table_data(tag).is_none() {
            report.add(&id, Severity::Skip, format!("No {tag} table"));
        } else if readable {
            report.add(&id, Severity::Pass, format!("{tag} lists are readable"));
        } else {
            report.add(
                &id,
                Severity::Fail,
                format!("{tag} contains an unreadable table or list"),
            );
        }
    }
}

#[derive(Default)]
struct ContourCheck {
    open: bool,
    invalid: bool,
}

impl ContourCheck {
    fn coordinate(&mut self, coordinates: &[f32]) {
        self.invalid |= !self.open || coordinates.iter().any(|coordinate| !coordinate.is_finite());
    }
}

impl OutlinePen for ContourCheck {
    fn move_to(&mut self, x: f32, y: f32) {
        self.invalid |= self.open;
        self.open = true;
        self.coordinate(&[x, y]);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.coordinate(&[x, y]);
    }

    fn quad_to(&mut self, x: f32, y: f32, x1: f32, y1: f32) {
        self.coordinate(&[x, y, x1, y1]);
    }

    fn curve_to(&mut self, x: f32, y: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
        self.coordinate(&[x, y, x1, y1, x2, y2]);
    }

    fn close(&mut self) {
        self.open = false;
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn checks_latin_and_arabic_source_families() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for (path, glyphset) in [
            ("core/Core.designspace", "GF_Latin_Core"),
            ("arabic/Arabic-Regular.ufo", "GF_Arabic_Core"),
        ] {
            let font = Project::load(&fixtures.join(path)).unwrap();
            let (report, compiled) = QaInput::capture(&font, Some(glyphset.into()))
                .unwrap()
                .run();
            assert!(compiled.is_some(), "{path}: {:?}", report.findings);
            for id in [
                "interpolation",
                "compile",
                "glyphset",
                "name",
                "vertical_metrics",
                "gdef",
                "gpos",
                "outlines",
            ] {
                assert!(
                    report.findings.iter().any(|finding| finding.id == id),
                    "{path}: missing {id}"
                );
            }
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.id == "glyphset" && finding.message.contains(glyphset))
            );
            if glyphset == "GF_Arabic_Core" {
                assert!(
                    report
                        .findings
                        .iter()
                        .any(|finding| finding.id == "gpos" && finding.severity == Severity::Pass)
                );
            }
        }
    }

    #[test]
    fn reports_compile_and_interpolation_failures_for_unfinished_arabic_family() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/arabic/Arabic.designspace");
        let font = Project::load(&path).unwrap();
        let (report, compiled) = QaInput::capture(&font, Some("GF_Arabic_Core".into()))
            .unwrap()
            .run();
        assert!(compiled.is_none());
        for id in ["interpolation", "compile"] {
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.id == id && finding.severity == Severity::Fail)
            );
        }
    }
}

fn check_outlines(font: &FontRef<'_>, count: u16, report: &mut QaReport) {
    let outlines = font.outline_glyphs();
    let mut invalid = Vec::new();
    for index in 0..count {
        if let Some(outline) = outlines.get(GlyphId::new(u32::from(index))) {
            let mut pen = ContourCheck::default();
            let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
            if outline.draw(settings, &mut pen).is_err() || pen.invalid || pen.open {
                invalid.push(index.to_string());
            }
        }
    }
    if invalid.is_empty() {
        report.add(
            "outlines",
            Severity::Pass,
            "Contours are readable at the default location",
        );
    } else {
        report.add(
            "outlines",
            Severity::Fail,
            format_examples("unreadable glyph outlines (GID)", &invalid),
        );
    }
}
