// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native, bounded integrations with the installed gftools and Fontspector commands.

use std::collections::HashSet;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::analysis::google_fonts::{QaReport, QaRunner};
use crate::formats::gftools_config::FamilyBuild;
use crate::helper_process::{self, TemporaryDirectory};

use super::process::{self, ProcessCancellation, ProcessLimits, ProcessOutcome};

fn executable(name: &str) -> Result<PathBuf, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).find_map(|directory| {
        let file = directory.join(name);
        if file.is_file() {
            return Some(file);
        }
        #[cfg(windows)]
        {
            let file = file.with_extension("exe");
            if file.is_file() {
                return Some(file);
            }
        }
        None
    });
    let found = found.ok_or_else(|| format!("{name} was not found on PATH"))?;
    std::path::absolute(found).map_err(|error| error.to_string())
}

/// Run the installed builder for an explicitly chosen configuration.
///
/// gftools applies the configured output paths, formats, postprocessing, and any custom recipe.
/// This command executes only on a deliberate build request made outside MCP.
pub fn build_family(family: &FamilyBuild) -> Result<String, String> {
    let mut command = helper_process::command(executable("gftools")?, &[]);
    if let Some(directory) = family.path.parent() {
        command.current_dir(directory);
    }
    command.arg("builder").arg(&family.path);
    let output = process::run(
        &mut command,
        &[],
        ProcessLimits {
            deadline: Duration::from_secs(30 * 60),
            ..ProcessLimits::default()
        },
        &ProcessCancellation::default(),
        |_, _| {},
    );
    match output.outcome {
        ProcessOutcome::Exited { success: true, .. } => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        outcome => Err(format!(
            "gftools builder stopped ({outcome:?}): {}",
            String::from_utf8_lossy(&output.stderr)
        )),
    }
}

/// The full Google Fonts profile, through the installed Fontspector CLI.
#[derive(Debug)]
pub struct Fontspector;

impl QaRunner for Fontspector {
    fn inspect(
        &self,
        bytes: &[u8],
        _glyphset: Option<&str>,
        _source_names: &HashSet<String>,
    ) -> Result<QaReport, String> {
        let temporary =
            TemporaryDirectory::new("runebender-fontspector").map_err(|error| error.to_string())?;
        let name = skrifa::FontRef::new(bytes)
            .ok()
            .and_then(|font| {
                use skrifa::MetadataProvider as _;
                font.localized_strings(skrifa::string::StringId::POSTSCRIPT_NAME)
                    .english_or_first()
                    .map(|name| name.chars().collect::<String>())
            })
            .filter(|name| {
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
            });
        let input = temporary
            .path()
            .join(format!("{}.ttf", name.as_deref().unwrap_or("font")));
        fs::write(&input, bytes).map_err(|error| error.to_string())?;
        let report = run_fontspector(&input, temporary.path())?;
        Ok(QaReport {
            findings: Vec::new(),
            fontspector: Some(report),
        })
    }
}

/// Inspect existing font binaries together so the full profile can run family checks.
pub fn inspect_binaries(paths: &[PathBuf]) -> Result<serde_json::Value, String> {
    let temporary =
        TemporaryDirectory::new("runebender-fontspector").map_err(|error| error.to_string())?;
    run_fontspector_command(paths, temporary.path())
}

fn run_fontspector(path: &Path, directory: &Path) -> Result<serde_json::Value, String> {
    run_fontspector_command(&[path.to_path_buf()], directory)
}

fn run_fontspector_command(
    paths: &[PathBuf],
    directory: &Path,
) -> Result<serde_json::Value, String> {
    const MAX_REPORT_BYTES: u64 = 16 * 1024 * 1024;
    if paths.is_empty() {
        return Err("Fontspector needs at least one compiled font".into());
    }
    let mut command = helper_process::command(executable("fontspector")?, &[]);
    let report = directory.join("report.json");
    command
        .args([
            "--profile",
            "googlefonts",
            "--skip-network",
            "--jobs",
            "2",
            "--quiet",
            "--json",
        ])
        .arg(&report)
        .arg("--")
        .args(paths);
    let output = process::run(
        &mut command,
        &[],
        ProcessLimits {
            deadline: Duration::from_secs(5 * 60),
            ..ProcessLimits::default()
        },
        &ProcessCancellation::default(),
        |_, _| {},
    );
    if !matches!(
        output.outcome,
        ProcessOutcome::Exited {
            code: Some(0 | 1),
            ..
        }
    ) {
        return Err(format!(
            "Fontspector stopped ({:?}): {}",
            output.outcome,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let mut bytes = Vec::new();
    fs::File::open(&report)
        .and_then(|file| file.take(MAX_REPORT_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("Fontspector did not write its report: {error}"))?;
    if bytes.len() as u64 > MAX_REPORT_BYTES {
        return Err("Fontspector report exceeds 16 MiB".into());
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid Fontspector report: {error}"))
}
