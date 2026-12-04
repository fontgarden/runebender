// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Headless Google Fonts preparation, config round-tripping, and builds.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use runebender::analysis::fontspector;
use runebender::analysis::google_fonts::{
    OfflineQa, QaInput, QaProfile, QaReport, QaRunner, Severity, load_source,
};
use runebender::formats::gftools_config::{FamilyBuild, find_config};
use runebender::workflows::google_fonts::{
    FamilyExportError, Fontspector, build_family, export_family_with_report, inspect_binaries,
};
use runebender::workflows::guarded_file;
use serde_json::json;

use super::{CliError, CommandOutput, CommandResult, exit};

/// Minimum finding severity that makes the CLI return a failed exit status.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::application::cli) enum FailOn {
    #[default]
    Fail,
    Warn,
}

/// Arguments of `qa`.
#[derive(clap::Args)]
pub(in crate::application::cli) struct QaArgs {
    /// A UFO, designspace, TTF, OTF, builder config, or family directory.
    font: PathBuf,
    /// Check this bundled Google Fonts glyphset instead of inferring the script.
    #[arg(long)]
    glyphset: Option<String>,
    /// Select the embedded Fontspector profile to run alongside source preparation checks.
    #[arg(
        long,
        value_enum,
        default_value = "googlefonts",
        conflicts_with = "fontspector"
    )]
    profile: QaProfile,
    /// Minimum finding severity that makes QA return a failed exit status.
    #[arg(long, value_enum, default_value = "fail")]
    fail_on: FailOn,
    /// Also run the installed Fontspector Google Fonts profile without network checks.
    #[arg(long)]
    fontspector: bool,
    /// Compare the embedded QA findings with this baseline source or binary.
    #[arg(long, value_name = "BASELINE")]
    compare: Option<PathBuf>,
}

/// Arguments of `gf-config`.
#[derive(clap::Args)]
pub(in crate::application::cli) struct GfConfigArgs {
    /// A gftools YAML file or family folder.
    family: PathBuf,
    /// Write a validated copy beside the original config.
    #[arg(long)]
    out: Option<PathBuf>,
}

/// Arguments of `gf-build`.
#[derive(clap::Args)]
pub(in crate::application::cli) struct GfBuildArgs {
    /// A gftools YAML file or family folder whose build recipe you intend to execute.
    family: PathBuf,
}

/// Arguments of `export`.
#[derive(clap::Args)]
pub(in crate::application::cli) struct FamilyExportArgs {
    /// A gftools YAML file or family folder.
    #[arg(long)]
    config: PathBuf,
    /// A new directory in which to publish the compiled family.
    #[arg(long)]
    out: PathBuf,
    /// Run the embedded Google Fonts QA profile on the exported family.
    #[arg(long)]
    qa: bool,
}

pub(in crate::application::cli) fn export(args: &FamilyExportArgs) -> CommandResult {
    let family = FamilyBuild::read(&args.config).map_err(CliError::usage)?;
    let result =
        export_family_with_report(&family, &args.out, args.qa).map_err(|error| match error {
            FamilyExportError::Unsupported(message) => CliError::not_built(message),
            FamilyExportError::Invalid(message) => CliError::usage(message),
            FamilyExportError::Failed(message) => CliError::failed(message),
        })?;
    let mut text: String = result
        .files
        .iter()
        .map(|path| format!("Exported {}\n", path.display()))
        .collect();
    let mut value =
        json!({"ok": true, "config": family.path, "out": args.out, "files": result.files});
    let mut code = exit::OK;
    if let Some(report) = result.qa {
        let failed = write_report(&report, &mut text, FailOn::Fail);
        value["passed"] = json!(!failed);
        value["qa"] = json!(report);
        if failed {
            code = exit::FAILED;
        }
    }
    Ok(CommandOutput::new(value, text).with_code(code))
}

fn binary(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("ttf") || extension.eq_ignore_ascii_case("otf")
    })
}

struct InspectedFont {
    report: QaReport,
    binary: Option<Vec<u8>>,
}

fn inspect(
    path: &Path,
    glyphset: Option<&str>,
    fontspector: bool,
    collect_binary: bool,
) -> Result<InspectedFont, CliError> {
    if binary(path) {
        let (bytes, _) = guarded_file::read_regular(path, fontspector::MAX_FAMILY_BYTES)
            .map_err(|error| CliError::usage(format!("{}: {error:?}", path.display())))?;
        let mut report = OfflineQa
            .inspect(&bytes, glyphset, &HashSet::new())
            .map_err(CliError::failed)?;
        if fontspector {
            report.fontspector = Some(
                inspect_binaries(&[std::path::absolute(path).map_err(CliError::usage)?])
                    .map_err(CliError::failed)?,
            );
        }
        return Ok(InspectedFont {
            report,
            binary: collect_binary.then_some(bytes),
        });
    }
    let project = load_source(path).map_err(CliError::usage)?;
    let (mut report, compiled) = QaInput::capture(&project, glyphset.map(str::to_owned))
        .map_err(CliError::usage)?
        .with_profile(QaProfile::Preflight)
        .run();
    if fontspector && let Some(compiled) = &compiled {
        report.fontspector = Fontspector
            .inspect(&compiled.bytes, None, &HashSet::new())
            .map_err(CliError::failed)?
            .fontspector;
    }
    Ok(InspectedFont {
        report,
        binary: compiled
            .filter(|_| collect_binary)
            .map(|font| std::sync::Arc::unwrap_or_clone(font.bytes)),
    })
}

pub(in crate::application::cli) fn qa(args: &QaArgs) -> CommandResult {
    qa_font(
        &args.font,
        args.glyphset.as_deref(),
        args.fontspector,
        if args.fontspector {
            QaProfile::Preflight
        } else {
            args.profile
        },
        args.fail_on,
        args.compare.as_deref(),
    )
}

/// Read and check font sources without changing disk or invoking builder recipes.
pub(in crate::application::cli) fn qa_font(
    path: &Path,
    glyphset: Option<&str>,
    fontspector: bool,
    profile: QaProfile,
    fail_on: FailOn,
    compare: Option<&Path>,
) -> CommandResult {
    let current = inspect_family(path, glyphset, fontspector, profile)?;
    let mut reports = Vec::new();
    let mut display = String::new();
    let mut failed = false;
    for (source, report) in &current.sources {
        let _ = writeln!(display, "{}", source.display());
        failed |= write_report(report, &mut display, fail_on);
        reports.push(json!({ "source": source, "report": report }));
    }
    if !current.family.findings.is_empty() {
        let _ = writeln!(display, "Fontspector {profile:?} family");
        failed |= write_report(&current.family, &mut display, fail_on);
    }
    let mut value = json!({
        "ok": true, "passed": !failed, "profile": profile, "sources": reports, "family": current.family
    });
    if let Some(baseline) = compare {
        let before = inspect_family(baseline, glyphset, false, profile)?;
        let delta = current
            .comparison_report(path)
            .delta_from(&before.comparison_report(baseline));
        let _ = writeln!(
            display,
            "QA delta from {}: {} fixed, {} regressed, {} unchanged",
            baseline.display(),
            delta.fixed.len(),
            delta.regressed.len(),
            delta.unchanged.len()
        );
        value["compare"] = json!(baseline);
        value["delta"] = json!(delta);
    }
    // The tool completed even when the report found problems.
    let code = if failed { exit::FAILED } else { exit::OK };
    Ok(CommandOutput::new(value, display).with_code(code))
}

struct InspectedFamily {
    sources: Vec<(PathBuf, QaReport)>,
    family: QaReport,
}

impl InspectedFamily {
    fn comparison_report(self, input: &Path) -> QaReport {
        if let [(_, report)] = self.sources.as_slice() {
            return report.clone();
        }
        let root = find_config(input)
            .and_then(|config| config.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| input.to_path_buf());
        let mut report = self.family;
        for (source, source_report) in self.sources {
            let name = source.strip_prefix(&root).unwrap_or(&source);
            report
                .findings
                .extend(source_report.findings.into_iter().map(|mut finding| {
                    if finding.file.is_none() {
                        finding.file = Some(name.display().to_string());
                    }
                    finding
                }));
        }
        report
    }
}

fn inspect_family(
    path: &Path,
    glyphset: Option<&str>,
    fontspector: bool,
    profile: QaProfile,
) -> Result<InspectedFamily, CliError> {
    let mut paths = if let Some(config) = find_config(path) {
        FamilyBuild::read(&config).map_err(CliError::usage)?.sources
    } else {
        vec![path.to_path_buf()]
    };
    if paths == [path]
        && path.is_dir()
        && path.extension().is_none_or(|ext| {
            !ext.eq_ignore_ascii_case("ufo")
                && !ext.eq_ignore_ascii_case("glyphspackage")
                && !ext.eq_ignore_ascii_case("fontra")
        })
    {
        let mut binaries = Vec::new();
        for entry in std::fs::read_dir(path).map_err(CliError::usage)? {
            let entry = entry.map_err(CliError::usage)?;
            if entry.file_type().map_err(CliError::usage)?.is_file() && binary(&entry.path()) {
                binaries.push(entry.path());
            }
        }
        if !binaries.is_empty() {
            binaries.sort();
            paths = binaries;
        }
    }
    let mut sources = Vec::new();
    let mut files = Vec::new();
    let mut total = 0_usize;
    for source in paths {
        let inspected = inspect(
            &source,
            glyphset,
            fontspector,
            profile != QaProfile::Preflight,
        )?;
        if let Some(bytes) = inspected.binary {
            total = total.saturating_add(bytes.len());
            if total > fontspector::MAX_FAMILY_BYTES {
                return Err(CliError::usage(
                    "Font family exceeds 128 MiB of compiled binaries",
                ));
            }
            let name = if binary(&source) {
                source.clone()
            } else {
                fontspector::compiled_filename(&bytes)
            };
            files.push((name, bytes));
        }
        sources.push((source, inspected.report));
    }
    let mut family = QaReport::default();
    if !files.is_empty() {
        let findings = fontspector::inspect(profile, files).map_err(CliError::failed)?;
        if let [(_, report)] = sources.as_mut_slice() {
            report.findings.extend(findings);
        } else {
            family.findings = findings;
        }
    }
    Ok(InspectedFamily { sources, family })
}

fn write_report(report: &QaReport, display: &mut String, fail_on: FailOn) -> bool {
    for finding in &report.findings {
        let _ = writeln!(
            display,
            "{:?} {} — {}",
            finding.severity, finding.id, finding.message
        );
    }
    let warn = fail_on == FailOn::Warn;
    let external_failed = report
        .fontspector
        .as_ref()
        .and_then(|report| report.get("summary"))
        .is_some_and(|summary| {
            let _ = writeln!(display, "Fontspector googlefonts {summary}");
            ["FAIL", "FATAL", "ERROR"]
                .into_iter()
                .any(|key| summary[key].as_u64().unwrap_or(0) > 0)
                || warn && summary["WARN"].as_u64().unwrap_or(0) > 0
        });
    report.failed()
        || external_failed
        || warn
            && report
                .findings
                .iter()
                .any(|finding| finding.severity == Severity::Warn)
}

pub(in crate::application::cli) fn config(args: &GfConfigArgs) -> CommandResult {
    let family = FamilyBuild::read(&args.family).map_err(CliError::usage)?;
    let yaml = family.config.to_yaml().map_err(CliError::failed)?;
    if let Some(path) = &args.out {
        let root = family
            .path
            .parent()
            .ok_or_else(|| CliError::usage("builder config has no directory"))?;
        let absolute = std::path::absolute(path).map_err(CliError::usage)?;
        let parent = absolute
            .parent()
            .ok_or_else(|| CliError::usage("output has no directory"))?;
        if parent.canonicalize().map_err(CliError::usage)? != root {
            return Err(CliError::usage(
                "write the new config beside the original so its relative sources stay valid",
            ));
        }
        let destination = root.join(
            absolute
                .file_name()
                .ok_or_else(|| CliError::usage("output has no filename"))?,
        );
        guarded_file::write_guarded(
            root,
            &destination,
            yaml.as_bytes(),
            None,
            256 * 1024,
            ".runebender-gf-config",
            guarded_file::FileMode::Normal,
        )
        .map_err(|error| CliError::failed(format!("{}: {error:?}", destination.display())))?;
    }
    Ok(CommandOutput::new(
        json!({"ok": true, "config": family.path, "yaml": yaml, "out": args.out}),
        yaml,
    ))
}

pub(in crate::application::cli) fn build(args: &GfBuildArgs) -> CommandResult {
    let family = FamilyBuild::read(&args.family).map_err(CliError::usage)?;
    let display = build_family(&family).map_err(CliError::failed)?;
    let text = format!("Built {}\n{display}", family.path.display());
    Ok(CommandOutput::new(
        json!({"ok": true, "config": family.path, "log": display}),
        text,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qa_produces_json_and_readable_results_for_latin_and_arabic() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for (path, glyphset) in [
            ("core/Core.designspace", "GF_Latin_Core"),
            ("arabic/Arabic-Regular.ufo", "GF_Arabic_Core"),
        ] {
            let result = qa_font(
                &fixtures.join(path),
                Some(glyphset),
                false,
                QaProfile::GoogleFonts,
                FailOn::Fail,
                None,
            )
            .unwrap();
            assert_eq!(result.value["ok"], true);
            assert!(
                result
                    .text
                    .contains("googlefonts/glyphsets/shape_languages")
            );
            assert!(
                result.text.contains("opentype/unitsperem"),
                "{}",
                result.text
            );
            assert!(
                result.value["sources"][0]["report"]["findings"]
                    .as_array()
                    .is_some_and(|items| items.len() > 6)
            );
            assert!(result.text.contains(glyphset), "{}", result.text);
        }
        let unfinished = qa_font(
            &fixtures.join("arabic/Arabic.designspace"),
            Some("GF_Arabic_Core"),
            false,
            QaProfile::Preflight,
            FailOn::Fail,
            None,
        )
        .unwrap();
        assert_eq!(unfinished.code, exit::FAILED);
        assert_eq!(unfinished.value["ok"], true);
        assert_eq!(unfinished.value["passed"], false);
        assert!(unfinished.text.contains("Fail compile"));
    }
}
