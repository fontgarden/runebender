// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Offline Google Fonts preparation checks for editable sources and OpenType binaries.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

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
use crate::ui::sidebar::{GfGlyphset, gf_glyphsets};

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

/// The additional checks to run alongside source and binary preparation checks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "application", derive(clap::ValueEnum))]
pub enum QaProfile {
    /// Runebender's offline source and binary preparation checks.
    Preflight,
    /// Include the Fontspector Google Fonts profile and its inherited checks.
    #[default]
    #[cfg_attr(feature = "application", value(name = "googlefonts"))]
    GoogleFonts,
    /// Include the Fontspector Universal profile and its OpenType checks.
    Universal,
    /// Include the Fontspector OpenType specification profile.
    #[cfg_attr(feature = "application", value(name = "opentype"))]
    OpenType,
}

/// Severity of a Google Fonts preparation check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The font met the check.
    Pass,
    /// The check returned supporting information.
    Info,
    /// The check could not complete.
    Error,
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
    /// Glyph names that can be opened in the source document.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glyphs: Vec<String>,
    /// Unicode scalar values identified by the check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codepoints: Vec<u32>,
    /// The listed glyphs and Unicode values are samples of a longer list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub references_sampled: bool,
    /// Section within the selected specification profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Why the profile checks this aspect of a font.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    /// Input file or family inspected by Fontspector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Stable Fontspector subresult code, when provided by the check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Guarded edit operations worth inspecting for this finding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggested_operations: Vec<String>,
}

impl Finding {
    pub(super) fn new(id: &str, severity: Severity, message: impl Into<String>) -> Self {
        let short_id = id.rsplit('/').next().unwrap_or(id);
        let operation = match short_id {
            "outline_missing_extrema" | "outline_extrema" => Some("add_extrema"),
            "outline_direction" | "contour_order" => Some("correct_contour_direction"),
            "overlapping_path_segments" => Some("remove_overlaps"),
            "interpolation" | "interpolation_issues" => Some("fix_compatibility"),
            "interpolation_kinks" | "kink" | "kinks" => Some("fix_interpolation_kinks"),
            "outline_short_segments"
            | "outline_collinear_vectors"
            | "redundant_points"
            | "zero_length_segments" => Some("tidy_contours"),
            "fractional_coordinates"
            | "coordinates_not_integers"
            | "non_integer_coordinates"
            | "integer_ppem_if_hinted" => Some("round_coordinates"),
            "vertical_metrics" | "hhea_metrics" | "os2_metrics" => Some("sync_vertical_metrics"),
            "whitespace_widths" | "nbsp_width" | "space_nbsp_width" => Some("sync_nbsp_width"),
            _ => None,
        };
        Self {
            id: id.into(),
            severity,
            message: message.into(),
            glyphs: Vec::new(),
            codepoints: Vec::new(),
            references_sampled: false,
            section: None,
            rationale: None,
            file: None,
            code: None,
            suggested_operations: operation
                .filter(|_| matches!(severity, Severity::Warn | Severity::Fail))
                .map(str::to_owned)
                .into_iter()
                .collect(),
        }
    }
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

/// Changes in the actionable results of two runs with the same QA settings.
#[derive(Debug, Default, Serialize)]
pub struct QaDelta {
    /// Issues cleared or reduced in severity, represented by their baseline findings.
    pub fixed: Vec<Finding>,
    /// New issues or issues whose severity increased.
    pub regressed: Vec<Finding>,
    /// Issues that remain at the same severity.
    pub unchanged: Vec<Finding>,
}

impl QaReport {
    /// Whether any check reported a failure.
    pub fn failed(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| matches!(finding.severity, Severity::Fail | Severity::Error))
    }

    /// Compare warnings, failures and errors by check and affected glyph or scalar.
    ///
    /// An absent or skipped check cannot establish that a finding was fixed.
    pub fn delta_from(&self, baseline: &Self) -> QaDelta {
        let single_font = |report: &Self| {
            let mut files = report
                .findings
                .iter()
                .filter_map(|finding| finding.file.as_deref())
                .filter(|file| *file != "Family");
            files
                .next()
                .is_none_or(|first| files.all(|file| file == first))
        };
        let ignore_filenames = single_font(self) && single_font(baseline);
        let sampled = self
            .findings
            .iter()
            .chain(&baseline.findings)
            .filter(|finding| finding.references_sampled)
            .map(|finding| finding_scope(finding, ignore_filenames))
            .collect::<HashSet<_>>();
        let (before, _) = delta_index(baseline, ignore_filenames, &sampled);
        let (after, evaluated) = delta_index(self, ignore_filenames, &sampled);
        let mut delta = QaDelta::default();
        for (key, finding) in &before {
            let cleared = after.get(key).map_or_else(
                || evaluated.contains(&(key.file, key.id)),
                |after| issue_severity(after.severity) < issue_severity(finding.severity),
            );
            if cleared {
                delta.fixed.push(finding.clone());
            }
        }
        for (key, finding) in after {
            match before.get(&key) {
                Some(prior) if prior.severity == finding.severity => delta.unchanged.push(finding),
                Some(prior)
                    if issue_severity(prior.severity) > issue_severity(finding.severity) => {}
                _ => delta.regressed.push(finding),
            }
        }
        delta
    }

    fn add(&mut self, id: &str, severity: Severity, message: impl Into<String>) {
        self.findings.push(Finding::new(id, severity, message));
    }

    fn check(&mut self, id: &str, passed: bool, pass: &'static str, warning: &'static str) {
        if passed {
            self.add(id, Severity::Pass, pass);
        } else {
            self.add(id, Severity::Warn, warning);
        }
    }
}

fn issue_severity(severity: Severity) -> u8 {
    match severity {
        Severity::Warn => 1,
        Severity::Fail => 2,
        Severity::Error => 3,
        Severity::Pass | Severity::Info | Severity::Skip => 0,
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Subject<'a> {
    Check,
    Glyph(&'a str),
    Codepoint(u32),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct FindingKey<'a> {
    file: Option<&'a str>,
    id: &'a str,
    code: Option<&'a str>,
    subject: Subject<'a>,
}

type IssueIndex<'a> = BTreeMap<FindingKey<'a>, Finding>;
type EvaluatedChecks<'a> = HashSet<(Option<&'a str>, &'a str)>;

type FindingScope<'a> = (Option<&'a str>, &'a str, Option<&'a str>);

fn finding_scope(finding: &Finding, ignore_filenames: bool) -> FindingScope<'_> {
    let file = finding.file.as_deref().map(|file| {
        if ignore_filenames && file != "Family" {
            ""
        } else {
            file
        }
    });
    (file, finding.id.as_str(), finding.code.as_deref())
}

fn delta_index<'a>(
    report: &'a QaReport,
    ignore_filenames: bool,
    sampled: &HashSet<FindingScope<'_>>,
) -> (IssueIndex<'a>, EvaluatedChecks<'a>) {
    let mut issues = BTreeMap::<_, Finding>::new();
    let mut evaluated = HashSet::new();
    for finding in &report.findings {
        let scope = finding_scope(finding, ignore_filenames);
        let (file, id, code) = scope;
        if !matches!(finding.severity, Severity::Skip | Severity::Error) {
            evaluated.insert((file, id));
        }
        if issue_severity(finding.severity) == 0 {
            continue;
        }
        let mut record = |subject| {
            let mut issue = finding.clone();
            match subject {
                Subject::Check => {}
                Subject::Glyph(glyph) => issue.glyphs.retain(|candidate| candidate == glyph),
                Subject::Codepoint(codepoint) => {
                    issue.codepoints.retain(|candidate| *candidate == codepoint);
                }
            }
            let key = FindingKey {
                file,
                id,
                code,
                subject,
            };
            let entry = issues.entry(key).or_insert_with(|| issue.clone());
            if issue_severity(entry.severity) < issue_severity(issue.severity) {
                *entry = issue;
            }
        };
        if sampled.contains(&scope) {
            record(Subject::Check);
        } else if !finding.glyphs.is_empty() {
            for glyph in &finding.glyphs {
                record(Subject::Glyph(glyph));
            }
        } else if !finding.codepoints.is_empty() {
            for codepoint in &finding.codepoints {
                record(Subject::Codepoint(*codepoint));
            }
        } else {
            record(Subject::Check);
        }
    }
    (issues, evaluated)
}

/// A snapshot of editable source data, detached from the live editor.
#[derive(Serialize, Deserialize)]
pub struct QaInput {
    font: babelfont::Font,
    incompatible: Vec<String>,
    has_masters: bool,
    glyphset: Option<String>,
    #[serde(default)]
    profile: QaProfile,
}

impl std::fmt::Debug for QaInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QaInput")
            .field("glyphs", &self.font.glyphs.len())
            .field("glyphset", &self.glyphset)
            .field("profile", &self.profile)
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
            .filter(|name| {
                project.document_sources().any(|source| {
                    project
                        .document_source_glyph_metadata(source.id(), name)
                        .is_none_or(|metadata| metadata.exported())
                })
            })
            .map(str::to_owned)
            .collect();
        incompatible.sort_unstable();
        Ok(Self {
            font: project.babelfont_snapshot()?,
            incompatible,
            has_masters: project.document_sources().count() > 1,
            glyphset,
            profile: QaProfile::default(),
        })
    }

    /// Select the checks that should run on the compiled binary in the worker.
    pub fn with_profile(mut self, profile: QaProfile) -> Self {
        self.profile = profile;
        self
    }

    /// Compile a detached source snapshot and run preparation checks.
    ///
    /// A compile failure is reported as a finding and returns no binary for follow-up checks.
    pub fn run(self) -> (QaReport, Option<CompiledFont>) {
        let profile = self.profile;
        let (mut report, compiled, production_to_source) = self.run_preflight();
        if let Some(compiled) = &compiled
            && profile != QaProfile::Preflight
        {
            let filename = super::fontspector::compiled_filename(&compiled.bytes);
            match super::fontspector::inspect(
                profile,
                vec![(filename, compiled.bytes.as_ref().clone())],
            ) {
                Ok(mut findings) => {
                    for finding in &mut findings {
                        remap_finding_glyphs(finding, &production_to_source);
                    }
                    report.findings.extend(findings);
                }
                Err(error) => report.add("fontspector", Severity::Error, error),
            }
        }
        (report, compiled)
    }

    /// Run the shared preflight checks and prepare the optional browser Fontspector task.
    pub fn run_for_browser_worker(self) -> BrowserQaStage {
        let profile = self.profile;
        let (report, compiled, production_to_source) = self.run_preflight();
        let fontspector = compiled
            .filter(|_| profile != QaProfile::Preflight)
            .map(|compiled| BrowserFontspectorTask {
                profile,
                filename: super::fontspector::compiled_filename(&compiled.bytes)
                    .to_string_lossy()
                    .into_owned(),
                bytes: Arc::unwrap_or_clone(compiled.bytes),
                production_to_source,
            });
        BrowserQaStage {
            report,
            fontspector,
        }
    }

    fn run_preflight(self) -> (QaReport, Option<CompiledFont>, HashMap<String, String>) {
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
            let mut finding = Finding::new(
                "interpolation",
                Severity::Fail,
                format_examples("incompatible glyphs", &self.incompatible),
            );
            finding.references_sampled = self.incompatible.len() > EXAMPLE_LIMIT;
            finding.glyphs = self.incompatible.into_iter().take(EXAMPLE_LIMIT).collect();
            report.findings.push(finding);
        }
        let production_to_source: HashMap<_, _> = self
            .font
            .glyphs
            .iter()
            .filter_map(|glyph| {
                Some((
                    glyph.production_name.as_ref()?.to_string(),
                    glyph.name.to_string(),
                ))
            })
            .collect();
        let names = self
            .font
            .glyphs
            .iter()
            .map(|glyph| glyph.name.to_string())
            .chain(production_to_source.keys().cloned())
            .collect();
        let compiled = match CompiledFont::export(self.font, ExportCompileOptions::default()) {
            Ok(compiled) => {
                report.add(
                    "compile",
                    Severity::Pass,
                    "Compiled a production TrueType font",
                );
                match OfflineQa.inspect(&compiled.bytes, self.glyphset.as_deref(), &names) {
                    Ok(mut checks) => {
                        for finding in &mut checks.findings {
                            remap_finding_glyphs(finding, &production_to_source);
                        }
                        report.findings.extend(checks.findings);
                    }
                    Err(error) => report.add("opentype", Severity::Fail, error),
                }
                Some(compiled)
            }
            Err(error) => {
                report.add("compile", Severity::Fail, error.message());
                None
            }
        };
        (report, compiled, production_to_source)
    }
}

/// Output of the editor Wasm QA stage before the optional lazy-loaded Fontspector worker runs.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BrowserQaStage {
    /// Source + offline OpenType findings already computed.
    pub report: QaReport,
    /// Present when the selected profile also requires Fontspector checks.
    pub fontspector: Option<BrowserFontspectorTask>,
}

impl BrowserQaStage {
    /// Merge Fontspector findings into the report, using source glyph names.
    pub fn finish(mut self, result: Result<Option<Vec<Finding>>, String>) -> QaReport {
        match result {
            Ok(Some(mut findings)) => {
                if let Some(task) = &self.fontspector {
                    for finding in &mut findings {
                        remap_finding_glyphs(finding, &task.production_to_source);
                    }
                }
                self.report.findings.extend(findings);
            }
            Ok(None) => {}
            Err(error) => self.report.add("fontspector", Severity::Error, error),
        }
        self.report
    }
}

/// Payload handed from `export-worker.js` to the lazy-loaded `runebender_qa_worker.wasm`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BrowserFontspectorTask {
    /// Fontspector profile to run.
    pub profile: QaProfile,
    /// Production filename for Fontspector.
    pub filename: String,
    /// Compiled SFNT binary bytes.
    pub bytes: Vec<u8>,
    /// Map from production glyph names back to source glyph names.
    pub production_to_source: HashMap<String, String>,
}

/// Remap production glyph names in a finding back to source glyph names, deduplicated.
fn remap_finding_glyphs(finding: &mut Finding, production_to_source: &HashMap<String, String>) {
    for glyph in &mut finding.glyphs {
        if let Some(source) = production_to_source.get(glyph) {
            glyph.clone_from(source);
        }
    }
    let mut seen = HashSet::new();
    finding.glyphs.retain(|glyph| seen.insert(glyph.clone()));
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
        check_outlines(&font, count, source_names, &mut report);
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
    let sets = gf_glyphsets();
    let selected = if let Some(id) = glyphset {
        vec![
            sets.iter()
                .find(|set| set.id == id)
                .ok_or_else(|| format!("unknown Google Fonts glyphset {id}"))?,
        ]
    } else {
        inferred_glyphsets(font)
    };
    let names: HashSet<_> = font
        .glyph_names()
        .iter()
        .map(|(_, name)| name.to_string())
        .collect();
    let data = glyphs_reader::glyphdata::GlyphData::default();
    for set in selected {
        let mut missing = Vec::new();
        let mut codepoints = Vec::new();
        for name in &set.glyph_names {
            let info = data.query(name, None);
            if let Some(cp) = info.as_ref().and_then(|info| info.codepoint) {
                if charmap.map(cp).is_none_or(|gid| gid.to_u32() == 0) {
                    codepoints.push(cp);
                    missing.push(format!("{name} (U+{cp:04X})"));
                }
            } else if !names.contains(name)
                && !source_names.contains(name)
                && !info
                    .and_then(|info| info.production_name)
                    .is_some_and(|alias| names.contains(&alias.to_string()))
            {
                // Unencoded alternates and ligatures are named targets in the GF dataset.
                missing.push(name.clone());
            }
        }
        let id = &set.id;
        if missing.is_empty() {
            report.add("glyphset", Severity::Pass, format!("Covers {id}"));
        } else {
            let mut finding = Finding::new(
                "glyphset",
                Severity::Warn,
                format!("{id}: {}", format_examples("missing glyphs", &missing)),
            );
            finding.codepoints = codepoints.into_iter().take(EXAMPLE_LIMIT).collect();
            report.findings.push(finding);
        }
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

fn inferred_glyphsets(font: &FontRef<'_>) -> Vec<&'static GfGlyphset> {
    use icu_properties::{CodePointMapData, props::Script};

    let scripts = CodePointMapData::<Script>::new();
    let encoded: HashSet<_> = font
        .charmap()
        .mappings()
        .filter(|(_, gid)| gid.to_u32() != 0)
        .filter_map(|(cp, _)| char::from_u32(cp))
        .collect();
    let covered: HashSet<_> = encoded.iter().map(|&ch| scripts.get(ch)).collect();
    let mut sets: Vec<_> = gf_glyphsets()
        .iter()
        .filter(|set| {
            let script = match set.script.as_str() {
                "Arabic" => Script::Arabic,
                "Cyrillic" => Script::Cyrillic,
                "Greek" => Script::Greek,
                "Latin" => Script::Latin,
                _ => return false,
            };
            set.id.ends_with("_Core") && covered.contains(&script)
        })
        .collect();
    // Phonetics and transliteration are collections of characters from several Unicode scripts.
    // Infer a specialist set only from a character unique to that collection in the catalog.
    for set in gf_glyphsets()
        .iter()
        .filter(|set| matches!(set.script.as_str(), "Phonetics" | "TransLatin"))
    {
        let distinctive = set.glyph_names.iter().any(|name| {
            specialist_targets()
                .get(name.as_str())
                .is_some_and(|&(script, ch)| script == set.script && encoded.contains(&ch))
        });
        if distinctive {
            sets.push(set);
        }
    }
    if sets.is_empty()
        && let Some(latin) = gf_glyphsets().iter().find(|set| set.id == "GF_Latin_Core")
    {
        sets.push(latin);
    }
    sets
}

fn specialist_targets() -> &'static HashMap<&'static str, (&'static str, char)> {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    static TARGETS: OnceLock<HashMap<&str, (&str, char)>> = OnceLock::new();
    TARGETS.get_or_init(|| {
        let mut scripts = HashMap::new();
        for set in gf_glyphsets() {
            for name in &set.glyph_names {
                let script = scripts
                    .entry(name.as_str())
                    .or_insert(Some(set.script.as_str()));
                if *script != Some(set.script.as_str()) {
                    *script = None;
                }
            }
        }
        let data = glyphs_reader::glyphdata::GlyphData::default();
        scripts
            .into_iter()
            .filter_map(|(name, script)| {
                let script = script?;
                if !matches!(script, "Phonetics" | "TransLatin") {
                    return None;
                }
                let ch = char::from_u32(data.query(name, None)?.codepoint?)?;
                Some((name, (script, ch)))
            })
            .collect()
    })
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

fn check_outlines(
    font: &FontRef<'_>,
    count: u16,
    source_names: &HashSet<String>,
    report: &mut QaReport,
) {
    let outlines = font.outline_glyphs();
    let mut invalid = Vec::new();
    for index in 0..count {
        if let Some(outline) = outlines.get(GlyphId::new(u32::from(index))) {
            let mut pen = ContourCheck::default();
            let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
            if outline.draw(settings, &mut pen).is_err() || pen.invalid || pen.open {
                invalid.push(u32::from(index));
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
        let gids: Vec<_> = invalid.iter().map(ToString::to_string).collect();
        let mut finding = Finding::new(
            "outlines",
            Severity::Fail,
            format_examples("unreadable glyph outlines (GID)", &gids),
        );
        finding.glyphs = font
            .glyph_names()
            .iter()
            .filter(|(id, name)| {
                invalid.binary_search(&id.to_u32()).is_ok() && source_names.contains(name.as_str())
            })
            .take(EXAMPLE_LIMIT)
            .map(|(_, name)| name.to_string())
            .collect();
        report.findings.push(finding);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn delta_tracks_glyphs_severity_changes_and_incomplete_checks() {
        let mut before = QaReport::default();
        let mut outline = Finding::new("outline_direction", Severity::Warn, "Outline direction");
        outline.glyphs = vec!["A".into(), "B".into()];
        assert_eq!(outline.suggested_operations, ["correct_contour_direction"]);
        before.findings.push(outline.clone());
        before.add("compile", Severity::Pass, "Compiled");

        outline.severity = Severity::Fail;
        outline.glyphs = vec!["B".into(), "C".into()];
        let after = QaReport {
            findings: vec![outline],
            ..QaReport::default()
        };
        let delta = after.delta_from(&before);
        assert_eq!(delta.fixed[0].glyphs, ["A"]);
        assert_eq!(delta.regressed[0].glyphs, ["B"]);
        assert_eq!(delta.regressed[1].glyphs, ["C"]);
        assert!(delta.unchanged.is_empty());

        let mut failed = QaReport::default();
        failed.add("compile", Severity::Fail, "Could not compile");
        let delta = failed.delta_from(&before);
        assert!(delta.fixed.is_empty());
        assert_eq!(delta.regressed[0].id, "compile");
    }

    #[test]
    fn delta_matches_a_sampled_check_without_treating_its_examples_as_regressions() {
        let mut finding = Finding::new("case_mapping", Severity::Fail, "Missing counterparts");
        finding.references_sampled = true;
        finding.glyphs = vec!["A".into(), "B".into()];
        let before = QaReport {
            findings: vec![finding.clone()],
            ..QaReport::default()
        };
        finding.references_sampled = false;
        finding.glyphs = vec!["B".into(), "C".into()];
        let after = QaReport {
            findings: vec![finding],
            ..QaReport::default()
        };
        let delta = after.delta_from(&before);
        assert!(delta.fixed.is_empty());
        assert!(delta.regressed.is_empty());
        assert_eq!(delta.unchanged.len(), 1);
    }

    #[test]
    fn production_names_use_cmap_and_detect_greek_coverage() {
        use write_fonts::FontBuilder;
        use write_fonts::tables::{cmap::Cmap, maxp::Maxp, post::Post};

        let set = gf_glyphsets()
            .iter()
            .find(|set| set.id == "GF_Greek_Core")
            .unwrap();
        let database = glyphs_reader::glyphdata::GlyphData::default();
        let names: HashSet<_> = set.glyph_names.iter().cloned().collect();
        let codepoints: Vec<_> = set
            .glyph_names
            .iter()
            .filter_map(|name| char::from_u32(database.query(name, None)?.codepoint?))
            .collect();
        assert!(codepoints.contains(&'Α'));
        for omit_alpha in [false, true] {
            let cmap = Cmap::from_mappings(
                codepoints
                    .iter()
                    .copied()
                    .filter(|&cp| !omit_alpha || cp != 'Α')
                    .map(|ch| (ch, GlyphId::new(1))),
            )
            .unwrap();
            let mut builder = FontBuilder::new();
            builder.add_table(&cmap).unwrap();
            builder.add_table(&Maxp::new(2)).unwrap();
            builder
                .add_table(&Post::new_v2([".notdef", "uni0391"]))
                .unwrap();
            let bytes = builder.build();
            let font = FontRef::new(&bytes).unwrap();
            let mut report = QaReport::default();
            check_coverage(&font, None, &names, &mut report).unwrap();
            let greek = report
                .findings
                .iter()
                .find(|finding| finding.message.contains("GF_Greek_Core"))
                .unwrap();
            if omit_alpha {
                assert_eq!(greek.severity, Severity::Warn);
                assert_eq!(greek.codepoints, [u32::from('Α')]);
            } else {
                assert_eq!(greek.severity, Severity::Pass);
            }
        }
    }

    #[test]
    fn checks_latin_and_arabic_source_families() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        for (path, glyphset) in [
            ("core/Core.designspace", "GF_Latin_Core"),
            ("arabic/Arabic-Regular.ufo", "GF_Arabic_Core"),
        ] {
            let font = Project::load(&fixtures.join(path)).unwrap();
            let (report, compiled) = QaInput::capture(&font, Some(glyphset.into()))
                .unwrap()
                .run();
            assert!(
                report
                    .findings
                    .iter()
                    .any(|finding| finding.id == "opentype/unitsperem"
                        && finding.section.is_some()
                        && finding.rationale.is_some())
            );
            for check in ["linegaps", "googlefonts/glyphsets/shape_languages"] {
                assert!(
                    report.findings.iter().any(|finding| finding.id == check),
                    "{path}: missing {check}"
                );
            }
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
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/arabic/Arabic.designspace");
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
