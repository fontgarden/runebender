// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Headless Google Fonts preparation, config round-tripping, and builds.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use runebender::analysis::google_fonts::{OfflineQa, QaInput, QaReport, QaRunner, load_source};
use runebender::formats::gftools_config::{FamilyBuild, find_config};
use runebender::workflows::google_fonts::{
    FamilyExportError, Fontspector, build_family, export_family, inspect_binaries,
};
use runebender::workflows::guarded_file;
use serde_json::json;

use super::{CliError, CommandOutput, CommandResult, exit};

/// Arguments of `qa`.
#[derive(clap::Args)]
pub(in crate::application::cli) struct QaArgs {
    /// A UFO, designspace, TTF, OTF, builder config, or family directory.
    font: PathBuf,
    /// Check this bundled Google Fonts glyphset instead of inferring the script.
    #[arg(long)]
    glyphset: Option<String>,
    /// Also run the installed Fontspector Google Fonts profile without network checks.
    #[arg(long)]
    fontspector: bool,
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
    if args.qa {
        return Err(CliError::not_built(
            "embedded family-level Fontspector QA is unavailable",
        ));
    }
    let files = export_family(&family, &args.out).map_err(|error| match error {
        FamilyExportError::Unsupported(message) => CliError::not_built(message),
        FamilyExportError::Invalid(message) => CliError::usage(message),
        FamilyExportError::Failed(message) => CliError::failed(message),
    })?;
    let text = files
        .iter()
        .map(|path| format!("Exported {}\n", path.display()))
        .collect();
    Ok(CommandOutput::new(
        json!({"ok": true, "config": family.path, "out": args.out, "files": files}),
        text,
    ))
}

fn binary(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("ttf") || extension.eq_ignore_ascii_case("otf")
    })
}

fn inspect(path: &Path, glyphset: Option<&str>, fontspector: bool) -> Result<QaReport, CliError> {
    if binary(path) {
        let (bytes, _) = guarded_file::read_regular(path, 128 * 1024 * 1024)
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
        return Ok(report);
    }
    let project = load_source(path).map_err(CliError::usage)?;
    let (mut report, compiled) = QaInput::capture(&project, glyphset.map(str::to_owned))
        .map_err(CliError::usage)?
        .run();
    if fontspector && let Some(compiled) = compiled {
        report.fontspector = Fontspector
            .inspect(&compiled.bytes, None, &HashSet::new())
            .map_err(CliError::failed)?
            .fontspector;
    }
    Ok(report)
}

pub(in crate::application::cli) fn qa(args: &QaArgs) -> CommandResult {
    qa_font(&args.font, args.glyphset.as_deref(), args.fontspector)
}

/// Read and check font sources without changing disk or invoking builder recipes.
pub(in crate::application::cli) fn qa_font(
    path: &Path,
    glyphset: Option<&str>,
    fontspector: bool,
) -> CommandResult {
    let paths = if let Some(config) = find_config(path) {
        FamilyBuild::read(&config).map_err(CliError::usage)?.sources
    } else {
        vec![path.to_path_buf()]
    };
    let mut reports = Vec::new();
    let mut display = String::new();
    let mut failed = false;
    for source in paths {
        let report = inspect(&source, glyphset, fontspector)?;
        let _ = writeln!(display, "{}", source.display());
        for finding in &report.findings {
            let _ = writeln!(
                display,
                "{:?} {} — {}",
                finding.severity, finding.id, finding.message
            );
        }
        if let Some(summary) = report
            .fontspector
            .as_ref()
            .and_then(|report| report.get("summary"))
        {
            let _ = writeln!(display, "Fontspector googlefonts {summary}");
            failed |= ["FAIL", "FATAL", "ERROR"]
                .into_iter()
                .any(|key| summary[key].as_u64().is_some_and(|count| count > 0));
        }
        failed |= report.failed();
        reports.push(json!({ "source": source, "report": report }));
    }
    // The tool completed even when the report found problems.
    let code = if failed { exit::FAILED } else { exit::OK };
    Ok(CommandOutput::new(
        json!({"ok": true, "passed": !failed, "sources": reports}),
        display,
    )
    .with_code(code))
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
            guarded_file::FileMode::Secret,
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
            let result = qa_font(&fixtures.join(path), Some(glyphset), false).unwrap();
            assert_eq!(result.value["ok"], true);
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
        )
        .unwrap();
        assert_eq!(unfinished.code, exit::FAILED);
        assert_eq!(unfinished.value["ok"], true);
        assert_eq!(unfinished.value["passed"], false);
        assert!(unfinished.text.contains("Fail compile"));
    }
}
