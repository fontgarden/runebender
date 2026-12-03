// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native family export and bounded integrations with gftools and Fontspector.

use std::collections::HashSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fmt, fs};

use crate::analysis::google_fonts::{QaReport, QaRunner, load_source};
use crate::font::persistence::move_to_vacant_path;
use crate::formats::gftools_config::FamilyBuild;
use crate::helper_process::{self, TemporaryDirectory};

use super::guarded_file::{self, FileMode};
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

/// Why the native family export did not finish.
#[derive(Debug)]
pub enum FamilyExportError {
    /// The build requests capabilities outside the native exporter's supported set.
    Unsupported(String),
    /// The selected output is unusable or the build selects no fonts.
    Invalid(String),
    /// Loading, compilation, or publication failed.
    Failed(String),
}

impl fmt::Display for FamilyExportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(message) | Self::Invalid(message) | Self::Failed(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for FamilyExportError {}

/// Export the configured TrueType family to a new output directory.
///
/// The destination is published only after all fonts have compiled and their files have synced.
/// The exporter does not execute any code declared by the configuration.
pub fn export_family(
    family: &FamilyBuild,
    output: &Path,
) -> Result<Vec<PathBuf>, FamilyExportError> {
    export_family_with_report(family, output, false).map(|result| result.files)
}

/// Published artifacts and the report produced from their uncompressed font binaries.
#[derive(Debug)]
pub struct FamilyExport {
    /// Absolute paths of every published artifact, including WOFF2 companions.
    pub files: Vec<PathBuf>,
    /// Embedded Google Fonts report when the caller requested QA.
    pub qa: Option<QaReport>,
}

/// Optionally check staged SFNT binaries before publishing the complete export directory.
///
/// A completed report may contain findings that require corrections in the source.
pub fn export_family_with_report(
    family: &FamilyBuild,
    output: &Path,
    run_qa: bool,
) -> Result<FamilyExport, FamilyExportError> {
    use FamilyExportError::{Failed, Invalid, Unsupported};

    let config = &family.config;
    let build_variable = config.build_variable.unwrap_or(true);
    let build_static = config.build_static.unwrap_or(true);
    let build_ttf = build_static && config.build_ttf.unwrap_or(true);
    let build_webfont = config.build_webfont.unwrap_or(build_static);
    let unsupported = [
        (
            build_static && config.build_otf.unwrap_or(true),
            "static OpenType (OTF/CFF)",
        ),
        (build_webfont && !cfg!(feature = "woff2"), "WOFF2 webfonts"),
        (
            build_ttf && config.autohint_ttf.unwrap_or(true),
            "TrueType autohinting",
        ),
        (
            config.include_source_fixes.unwrap_or(false),
            "gftools source fixes",
        ),
        (
            config.stat.is_some()
                || config.additional.contains_key("statFormat4")
                || config.additional.contains_key("stylespaceFile"),
            "custom STAT definitions",
        ),
        (
            config.additional.contains_key("recipe")
                || config.additional.contains_key("postCompile")
                || config
                    .additional
                    .get("recipeProvider")
                    .is_some_and(|provider| provider.as_str() != Some("googlefonts")),
            "custom gftools recipes",
        ),
        (
            config.additional.contains_key("instances"),
            "configured static instances",
        ),
    ]
    .into_iter()
    .filter_map(|(enabled, label)| enabled.then_some(label))
    .collect::<Vec<_>>();
    if !unsupported.is_empty() {
        return Err(Unsupported(format!(
            "native family export does not support {}",
            unsupported.join(", ")
        )));
    }

    let output = std::path::absolute(output).map_err(|error| Invalid(error.to_string()))?;
    let name = output
        .file_name()
        .ok_or_else(|| Invalid("output directory has no name".into()))?;
    let parent = output
        .parent()
        .ok_or_else(|| Invalid("output directory has no parent".into()))?
        .canonicalize()
        .map_err(|error| Invalid(format!("{}: {error}", output.display())))?;
    let output = parent.join(name);
    match fs::symlink_metadata(&output) {
        Ok(_) => return Err(Invalid(format!("{} already exists", output.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Failed(format!("{}: {error}", output.display()))),
    }
    let stage = TemporaryDirectory::new_in(&parent, ".runebender-family-export")
        .map_err(|error| Failed(error.to_string()))?;
    let payload = stage.path().join("fonts");
    fs::create_dir(&payload).map_err(|error| Failed(error.to_string()))?;
    let mut files = Vec::new();
    let mut names = HashSet::new();
    let mut publish = |compiled: &crate::font::compiler::CompiledFont, variable| {
        let path =
            family_artifact_path(&compiled.bytes, variable, &config.axis_order).map_err(Failed)?;
        if !names.insert(path.to_string_lossy().to_ascii_lowercase()) {
            return Err(Invalid(format!(
                "duplicate family export path {}",
                path.display()
            )));
        }
        let destination = payload.join(&path);
        let directory = destination
            .parent()
            .expect("artifact has a destination directory");
        fs::create_dir_all(directory).map_err(|error| Failed(error.to_string()))?;
        guarded_file::write_guarded(
            directory,
            &destination,
            &compiled.bytes,
            None,
            usize::MAX,
            ".runebender-export",
            FileMode::Normal,
        )
        .map_err(|error| Failed(format!("{}: {error:?}", path.display())))?;
        #[cfg(feature = "woff2")]
        if build_webfont {
            let web = Path::new("webfonts").join(
                path.with_extension("woff2")
                    .file_name()
                    .expect("the TTF artifact has a filename"),
            );
            if !names.insert(web.to_string_lossy().to_ascii_lowercase()) {
                return Err(Invalid(format!(
                    "duplicate family export path {}",
                    web.display()
                )));
            }
            let directory = payload.join("webfonts");
            fs::create_dir_all(&directory).map_err(|error| Failed(error.to_string()))?;
            let bytes = compiled
                .woff2_bytes()
                .map_err(|error| Failed(error.to_string()))?;
            guarded_file::write_guarded(
                &directory,
                &payload.join(&web),
                &bytes,
                None,
                usize::MAX,
                ".runebender-export",
                FileMode::Normal,
            )
            .map_err(|error| Failed(format!("{}: {error:?}", web.display())))?;
            files.push(web);
        }
        files.push(path);
        Ok::<(), FamilyExportError>(())
    };
    for source in &family.sources {
        use crate::font::compiler::{CompiledFont, ExportCompileOptions};

        let project = load_source(source)
            .map_err(|error| Failed(format!("{}: {error}", source.display())))?;
        let variable = project.document_sources().count() > 1;
        let fail = |error| Failed(format!("{}: {error}", source.display()));
        if (variable && build_variable) || (!variable && build_ttf) {
            let compiled = project
                .compile_family_source(variable, config.family_name.as_deref())
                .map_err(fail)?;
            publish(&compiled, variable)?;
        }
        if variable && build_ttf {
            let instances = project
                .document_designspace()
                .map(crate::font::model::designspace::CanonicalDesignspace::instances)
                .filter(|instances| !instances.is_empty())
                .ok_or_else(|| {
                    Unsupported(format!(
                        "{}: a static family export requires named Designspace instances",
                        source.display()
                    ))
                })?;
            for instance in instances {
                let mut snapshot = project
                    .named_instance_snapshot_by_id(instance.id())
                    .map_err(fail)?;
                if let Some(family) = &config.family_name {
                    snapshot.names.family_name = family.as_str().into();
                    snapshot.names.typographic_family = family.as_str().into();
                    snapshot.names.postscript_name = babelfont::I18NDictionary::default();
                }
                let compiled = CompiledFont::export(snapshot, ExportCompileOptions::default())
                    .map_err(fail)?;
                publish(&compiled, false)?;
            }
        }
    }
    if files.is_empty() {
        return Err(Invalid(
            "the builder sources and format settings select no exports".into(),
        ));
    }
    let qa = run_qa
        .then(|| inspect_staged_family(&payload, &files))
        .transpose()
        .map_err(Failed)?;
    guarded_file::sync_directory(&payload)
        .map_err(|error| Failed(format!("could not sync export: {error:?}")))?;
    move_to_vacant_path(&payload, &output).map_err(Failed)?;
    guarded_file::sync_directory(&parent)
        .map_err(|error| Failed(format!("could not sync {}: {error:?}", parent.display())))?;
    Ok(FamilyExport {
        files: files.into_iter().map(|file| output.join(file)).collect(),
        qa,
    })
}

fn inspect_staged_family(stage: &Path, files: &[PathBuf]) -> Result<QaReport, String> {
    use crate::analysis::fontspector;
    use crate::analysis::google_fonts::QaProfile;

    let mut remaining = fontspector::MAX_FAMILY_BYTES;
    let mut inputs = Vec::new();
    for path in files
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "ttf"))
    {
        let (bytes, _) = guarded_file::read_regular(&stage.join(path), remaining)
            .map_err(|error| format!("could not read {} for font QA: {error:?}", path.display()))?;
        remaining -= bytes.len();
        inputs.push((path.clone(), bytes));
    }
    let findings = fontspector::inspect(QaProfile::GoogleFonts, inputs)?;
    Ok(QaReport {
        findings,
        fontspector: None,
    })
}

fn family_artifact_path(
    bytes: &[u8],
    variable: bool,
    axis_order: &[String],
) -> Result<PathBuf, String> {
    use skrifa::MetadataProvider as _;

    let font = skrifa::FontRef::new(bytes).map_err(|error| error.to_string())?;
    let name = font
        .localized_strings(skrifa::string::StringId::POSTSCRIPT_NAME)
        .english_or_first()
        .map(|name| name.chars().collect::<String>())
        .filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        })
        .ok_or("compiled font needs a PostScript name usable as an export filename")?;
    if variable {
        let mut tags = font
            .axes()
            .iter()
            .map(|axis| axis.tag().to_string())
            .collect::<Vec<_>>();
        if tags.is_empty() {
            return Err("source did not compile to a variable font".into());
        }
        if tags
            .iter()
            .any(|tag| !tag.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        {
            return Err("compiled axis tag cannot be used in a family filename".into());
        }
        tags.sort_by(|left, right| {
            let position = |tag: &str| {
                axis_order
                    .iter()
                    .position(|axis| axis == tag)
                    .unwrap_or(usize::MAX)
            };
            position(left)
                .cmp(&position(right))
                .then_with(|| left.cmp(right))
        });
        let stem = name.strip_suffix("-Regular").unwrap_or(&name);
        Ok(Path::new("variable").join(format!("{stem}[{}].ttf", tags.join(","))))
    } else {
        Ok(Path::new("ttf").join(format!("{name}.ttf")))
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
        let input = temporary
            .path()
            .join(crate::analysis::fontspector::compiled_filename(bytes));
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
