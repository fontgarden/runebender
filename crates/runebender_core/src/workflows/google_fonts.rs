// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native family export and bounded integrations with gftools and Fontspector.

use std::collections::{BTreeMap, HashSet};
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
            "gftools builder stopped ({outcome:?}): {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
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
    /// Post-processing notes recorded during export.
    pub notes: Vec<String>,
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn defuse(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn ttfautohint_executable() -> Option<PathBuf> {
    executable("ttfautohint").ok()
}

/// Run `ttfautohint --no-info` on `ttf_path` via a temporary sibling file and atomic rename.
///
/// Returns an actionable error when `ttfautohint` is not installed on `PATH` or fails to exit cleanly.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_ttfautohint(ttf_path: &Path) -> Result<(), String> {
    let program = ttfautohint_executable().ok_or_else(|| {
        "ttfautohint was not found on PATH; install ttfautohint or set autohintTTF: false"
            .to_owned()
    })?;
    run_ttfautohint_with(&program, ttf_path)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_ttfautohint_with(program: &Path, ttf_path: &Path) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_AUTOHINT_ID: AtomicU64 = AtomicU64::new(1);

    let parent = ttf_path
        .parent()
        .ok_or_else(|| format!("{}: missing parent directory", ttf_path.display()))?;
    let file_name = ttf_path
        .file_name()
        .ok_or_else(|| format!("{}: missing filename", ttf_path.display()))?;
    let sequence = NEXT_AUTOHINT_ID.fetch_add(1, Ordering::Relaxed);
    let temp_output = parent.join(format!(
        ".runebender-ttfautohint-{}-{sequence}-{}",
        std::process::id(),
        file_name.to_string_lossy()
    ));
    let mut guard = TempFileGuard(Some(temp_output.clone()));

    let mut command = helper_process::command(program, &[]);
    command.arg("--no-info").arg(ttf_path).arg(&temp_output);
    let output = process::run(
        &mut command,
        &[],
        ProcessLimits {
            deadline: Duration::from_secs(2 * 60),
            ..ProcessLimits::default()
        },
        &ProcessCancellation::default(),
        |_, _| {},
    );
    match output.outcome {
        ProcessOutcome::Exited { success: true, .. } => {}
        outcome => {
            return Err(format!(
                "ttfautohint failed for {} ({outcome:?}): {}",
                ttf_path.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
    }
    let file = fs::File::open(&temp_output).map_err(|error| {
        format!(
            "ttfautohint did not produce {}: {error}",
            temp_output.display()
        )
    })?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(format!(
            "ttfautohint produced an empty output for {}",
            ttf_path.display()
        ));
    }
    file.sync_all().map_err(|error| error.to_string())?;
    drop(file);
    fs::rename(&temp_output, ttf_path).map_err(|error| {
        format!(
            "could not replace {} with autohinted font: {error}",
            ttf_path.display()
        )
    })?;
    guard.defuse();
    Ok(())
}

fn unsupported_export_options(config: &crate::formats::gftools_config::BuildConfig) -> Vec<&str> {
    unsupported_export_options_with_hinter(config, ttfautohint_executable().is_some())
}

fn unsupported_export_options_with_hinter(
    config: &crate::formats::gftools_config::BuildConfig,
    has_ttfautohint: bool,
) -> Vec<&str> {
    let build_static = config.build_static.unwrap_or(true);
    let build_ttf = build_static && config.build_ttf.unwrap_or(true);
    let build_webfont = config.build_webfont.unwrap_or(build_static);
    let mut unsupported: Vec<_> = [
        (
            build_static && config.build_otf.unwrap_or(true),
            "static OpenType (OTF/CFF)",
        ),
        (build_webfont && !cfg!(feature = "woff2"), "WOFF2 webfonts"),
        (
            build_ttf && config.autohint_ttf.unwrap_or(true) && !has_ttfautohint,
            "TrueType autohinting",
        ),
        (
            config.include_source_fixes.unwrap_or(false),
            "gftools source fixes",
        ),
        (
            config.additional.contains_key("statFormat4")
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
    .collect();
    // Retain arbitrary options for round trips and external builds. Native builds
    // must not silently ignore a new recipe operation such as includeSubsets.
    for key in config.additional.keys() {
        match key.as_str() {
            "statFormat4" | "stylespaceFile" | "recipe" | "postCompile" | "recipeProvider"
            | "instances" => {}
            other => unsupported.push(other),
        }
    }
    unsupported
}

/// Read the builder options associated with the selected source without running the builder.
pub fn inspect_config(input: &Path, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Options {
        config_path: Option<PathBuf>,
    }
    use crate::formats::gftools_config::find_config;

    let options: Options =
        serde_json::from_value(args.clone()).map_err(|error| error.to_string())?;
    let input = input.canonicalize().map_err(|error| error.to_string())?;
    let source_package = input.extension().is_some_and(|extension| {
        [
            "ufo",
            "nufo",
            "glyphspackage",
            "fontra",
            "lilufo",
            "babelfont",
        ]
        .iter()
        .any(|kind| extension.eq_ignore_ascii_case(kind))
    });
    let source_folder = if input.is_dir() && !source_package {
        input.as_path()
    } else {
        input
            .parent()
            .ok_or("selected source has no project directory")?
    };
    let root = if source_folder
        .file_name()
        .is_some_and(|name| name == "sources")
    {
        source_folder.parent().unwrap_or(source_folder)
    } else {
        source_folder
    };
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = if let Some(path) = options.config_path {
        if path.is_absolute() {
            path
        } else {
            root.join(path)
        }
    } else {
        find_config(&input)
            .or_else(|| find_config(&root))
            .ok_or("no builder config found")?
    };
    let parent = path
        .parent()
        .ok_or("builder config has no parent directory")?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let resolved = path.canonicalize().map_err(|error| error.to_string())?;
    if !parent.starts_with(&root) || !resolved.starts_with(&root) {
        return Err("builder config must be inside the project directory".into());
    }
    let family =
        FamilyBuild::read(&parent.join(path.file_name().ok_or("builder config has no filename")?))?;
    if !family.path.starts_with(&root) {
        return Err("builder config must be inside the project directory".into());
    }
    let config = &family.config;
    let static_fonts = config.build_static.unwrap_or(true);
    Ok(serde_json::json!({
        "ok":true, "config":family.path, "sources":config.sources, "axisOrder":config.axis_order,
        "familyName":config.family_name,
        "targets":{
            "buildVariable":config.build_variable.unwrap_or(true),
            "buildStatic":static_fonts,
            "buildTTF":static_fonts && config.build_ttf.unwrap_or(true),
            "buildOTF":static_fonts && config.build_otf.unwrap_or(true),
            "buildWebfont":config.build_webfont.unwrap_or(static_fonts)
        },
        "unsupported":unsupported_export_options(config),
    }))
}

enum ConfiguredStat {
    Shared(crate::font::compiler::stat::StatPlan),
    PerFile(BTreeMap<String, crate::font::compiler::stat::StatPlan>),
}

fn parse_stat_axes(
    value: &serde_yaml_ng::Value,
) -> Result<crate::font::compiler::stat::StatPlan, String> {
    use crate::font::compiler::stat::{StatAxisPlan, StatLabelPlan, StatPlan};

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct YamlAxisValue {
        name: String,
        #[serde(default)]
        value: Option<f64>,
        #[serde(default)]
        nominal_value: Option<f64>,
        #[serde(default)]
        range_min_value: Option<f64>,
        #[serde(default)]
        range_max_value: Option<f64>,
        #[serde(default)]
        linked_value: Option<f64>,
        #[serde(default)]
        flags: u16,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct YamlAxis {
        name: String,
        tag: String,
        #[serde(default)]
        values: Vec<YamlAxisValue>,
    }

    let raw_axes: Vec<YamlAxis> = serde_yaml_ng::from_value(value.clone())
        .map_err(|error| format!("invalid gftools STAT axis list: {error}"))?;
    let mut axes = Vec::with_capacity(raw_axes.len());
    for axis in raw_axes {
        if axis.tag.len() != 4 || !axis.tag.is_ascii() {
            return Err(format!("invalid STAT axis tag {:?}", axis.tag));
        }
        let mut labels = Vec::with_capacity(axis.values.len());
        for entry in axis.values {
            let coord = entry
                .nominal_value
                .or(entry.value)
                .ok_or_else(|| format!("STAT value {:?} is missing `value`", entry.name))?;
            if !coord.is_finite() {
                return Err(format!("STAT value {:?} must be finite", entry.name));
            }
            labels.push(StatLabelPlan {
                name: entry.name,
                value: coord,
                min_value: entry.range_min_value,
                max_value: entry.range_max_value,
                linked_value: entry.linked_value,
                elidable: (entry.flags & 2) != 0,
                older_sibling: (entry.flags & 1) != 0,
            });
        }
        axes.push(StatAxisPlan {
            tag: axis.tag,
            name: axis.name,
            labels,
        });
    }
    Ok(StatPlan {
        axes,
        elided_fallback_name: Some("Regular".to_owned()),
    })
}

fn parse_configured_stat(value: &serde_yaml_ng::Value) -> Result<ConfiguredStat, String> {
    match value {
        serde_yaml_ng::Value::Sequence(_) => Ok(ConfiguredStat::Shared(parse_stat_axes(value)?)),
        serde_yaml_ng::Value::Mapping(map) => {
            let mut per_file = BTreeMap::new();
            for (key, axes) in map {
                let Some(filename) = key.as_str() else {
                    return Err("gftools STAT mapping keys must be filenames".into());
                };
                per_file.insert(filename.to_owned(), parse_stat_axes(axes)?);
            }
            Ok(ConfiguredStat::PerFile(per_file))
        }
        _ => Err("gftools STAT must be a list of axes or a filename mapping".into()),
    }
}

/// Optionally check staged SFNT binaries before publishing the complete export directory.
///
/// A completed report may contain findings that require corrections in the source.
pub fn export_family_with_report(
    family: &FamilyBuild,
    output: &Path,
    run_qa: bool,
) -> Result<FamilyExport, FamilyExportError> {
    export_family_with_hinter(family, output, run_qa, ttfautohint_executable())
}

fn export_family_with_hinter(
    family: &FamilyBuild,
    output: &Path,
    run_qa: bool,
    ttfautohint: Option<PathBuf>,
) -> Result<FamilyExport, FamilyExportError> {
    use FamilyExportError::{Failed, Invalid, Unsupported};

    let config = &family.config;
    let build_variable = config.build_variable.unwrap_or(true);
    let build_static = config.build_static.unwrap_or(true);
    let build_ttf = build_static && config.build_ttf.unwrap_or(true);
    #[cfg(feature = "woff2")]
    let build_webfont = config.build_webfont.unwrap_or(build_static);
    let autohint_ttf = build_ttf && config.autohint_ttf.unwrap_or(true);
    let unsupported = unsupported_export_options_with_hinter(config, ttfautohint.is_some());
    if !unsupported.is_empty() {
        let guidance = if unsupported.contains(&"TrueType autohinting") {
            "Install ttfautohint on PATH, set autohintTTF: false, or use runebender gf-build with the project builder"
        } else {
            "Use runebender gf-build with the project builder"
        };
        return Err(Unsupported(format!(
            "native family export does not support {}. {guidance}",
            unsupported.join(", ")
        )));
    }
    let autohint_program = if autohint_ttf { ttfautohint } else { None };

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
    let mut autohinted_any = false;
    let mut publish = |compiled: &crate::font::compiler::CompiledFont, variable| {
        let font =
            skrifa::FontRef::new(&compiled.bytes).map_err(|error| Failed(error.to_string()))?;
        let stem =
            crate::analysis::fontspector::family_filename_stem(&font, variable, &config.axis_order)
                .map_err(Failed)?;
        let path = Path::new(if variable { "variable" } else { "ttf" }).join(format!("{stem}.ttf"));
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
        if !variable && let Some(program) = autohint_program.as_deref() {
            run_ttfautohint_with(program, &destination).map_err(Failed)?;
            autohinted_any = true;
        }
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
            let bytes = if !variable && autohint_program.is_some() {
                let (hinted, _) = guarded_file::read_regular(
                    &destination,
                    crate::analysis::fontspector::MAX_FAMILY_BYTES,
                )
                .map_err(|error| Failed(format!("{}: {error:?}", path.display())))?;
                ttf2woff2::encode_no_transform(&hinted, ttf2woff2::BrotliQuality::default())
                    .map_err(|error| Failed(format!("WOFF2 encoding: {error}")))?
            } else {
                compiled
                    .woff2_bytes()
                    .map_err(|error| Failed(error.to_string()))?
            };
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
    let configured_stat = config
        .stat
        .as_ref()
        .map(parse_configured_stat)
        .transpose()
        .map_err(Invalid)?;
    let mut matched_stat_files = HashSet::new();
    for source in &family.sources {
        use crate::font::compiler::{CompiledFont, ExportCompileOptions, StaticExportSource};

        let project = if source
            .extension()
            .is_some_and(|extension| extension == "designspace")
            && !build_variable
        {
            StaticExportSource::load(source)
        } else {
            load_source(source).map(StaticExportSource::from_project)
        }
        .map_err(|error| Failed(format!("{}: {error}", source.display())))?;
        let variable = project.is_variable();
        let fail = |error| Failed(format!("{}: {error}", source.display()));
        if (variable && build_variable) || (!variable && build_ttf) {
            let shared_stat = match (variable, &configured_stat) {
                (true, Some(ConfiguredStat::Shared(plan))) => Some(plan),
                _ => None,
            };
            let mut compiled = project
                .compile_family_source_with_stat(
                    variable,
                    config.family_name.as_deref(),
                    shared_stat,
                )
                .map_err(fail)?;
            if variable && let Some(ConfiguredStat::PerFile(map)) = &configured_stat {
                let font = skrifa::FontRef::new(&compiled.bytes)
                    .map_err(|error| Failed(error.to_string()))?;
                let stem = crate::analysis::fontspector::family_filename_stem(
                    &font,
                    true,
                    &config.axis_order,
                )
                .map_err(Failed)?;
                let filename = format!("{stem}.ttf");
                if let Some(plan) = map.get(&filename) {
                    matched_stat_files.insert(filename);
                    compiled = project
                        .compile_family_source_with_stat(
                            true,
                            config.family_name.as_deref(),
                            Some(plan),
                        )
                        .map_err(fail)?;
                }
            }
            publish(&compiled, variable)?;
        }
        if variable && build_ttf {
            let instances = project.instances();
            if instances.is_empty() {
                return Err(Unsupported(format!(
                    "{}: a static family export requires named Designspace instances",
                    source.display()
                )));
            }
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
    if let Some(ConfiguredStat::PerFile(map)) = &configured_stat {
        let unmatched: Vec<_> = map
            .keys()
            .filter(|name| !matched_stat_files.contains(*name))
            .cloned()
            .collect();
        if !unmatched.is_empty() {
            return Err(Invalid(format!(
                "gftools STAT entry did not match any exported variable font: {}",
                unmatched.join(", ")
            )));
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
    let mut notes = Vec::new();
    if autohinted_any {
        notes.push("autohinted with ttfautohint".to_owned());
    }
    Ok(FamilyExport {
        files: files.into_iter().map(|file| output.join(file)).collect(),
        qa,
        notes,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_export_refuses_unimplemented_recipe_steps_before_staging() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("Example.ufo")).unwrap();
        let path = root.join("config.yaml");
        let output = root.join("out");
        for (key, value) in [
            ("includeSubsets", "[{from: Noto Sans, name: GF_Latin_Core}]"),
            ("futureOperation", "true"),
        ] {
            let yaml = format!("sources: [Example.ufo]\nbuildStatic: false\n{key}: {value}\n");
            fs::write(&path, &yaml).unwrap();
            let family = FamilyBuild::read(&path).unwrap();
            assert_eq!(unsupported_export_options(&family.config), [key]);
            assert!(matches!(export_family_with_report(&family, &output, false),
                Err(FamilyExportError::Unsupported(reason)) if reason.contains(key) && reason.contains("gf-build")));
            assert!(!output.exists());
            assert_eq!(fs::read_to_string(&path).unwrap(), yaml);
        }
    }

    #[test]
    fn config_inspection_reports_native_limits_without_writing_or_escaping() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("family");
        let sources = root.join("sources");
        fs::create_dir_all(sources.join("Example.ufo")).unwrap();
        let config = sources.join("config.yaml");
        let contents = b"sources: [Example.ufo]\nfamilyName: Example\naxisOrder: [wght]\nbuildVariable: false\n";
        fs::write(&config, contents).unwrap();
        let report = inspect_config(&sources.join("Example.ufo"), &json!({})).unwrap();
        assert_eq!(report["familyName"], "Example");
        assert_eq!(report["sources"], json!(["Example.ufo"]));
        assert_eq!(report["targets"]["buildVariable"], false);
        assert!(
            report["unsupported"]
                .as_array()
                .unwrap()
                .contains(&json!("TrueType autohinting"))
        );
        assert_eq!(fs::read(&config).unwrap(), contents);
        let outside = temp.path().join("config.yaml");
        fs::write(&outside, contents).unwrap();
        assert!(inspect_config(&root, &json!({"config_path":outside})).is_err());
        #[cfg(unix)]
        {
            let external = temp.path().join("external");
            fs::create_dir_all(&external).unwrap();
            fs::write(external.join("config.yaml"), contents).unwrap();
            std::os::unix::fs::symlink(&external, root.join("escape")).unwrap();
            assert!(
                inspect_config(&root, &json!({"config_path": "escape"})).is_err(),
                "symlinked directory pointing outside the project must be rejected"
            );
        }
    }

    #[test]
    fn native_export_compiles_paired_roman_and_italic_with_gftools_stat_map() {
        use skrifa::raw::{TableProvider as _, tables::stat::AxisValue};

        let temp = tempfile::tempdir().unwrap();
        let sources = temp.path().join("sources");
        fs::create_dir_all(&sources).unwrap();
        let glyphs_doc = |italic_angle: i32, is_italic: bool| {
            let italic_flag = if is_italic { "isItalic = 1; " } else { "" };
            let regular_name = if is_italic { "Italic" } else { "Regular" };
            let bold_name = if is_italic { "Bold Italic" } else { "Bold" };
            format!(
                r#"{{
.formatVersion = 3;
axes = ({{ name = Weight; tag = wght; }});
familyName = StatPair;
fontMaster = (
{{ axesValues = (400); id = m0; metricValues = ({{ pos = 750; }}, {{ pos = 700; }}, {{ pos = 500; }}, {{ pos = 0; }}, {{ pos = -250; }}, {{ pos = {italic_angle}; }}); name = "{regular_name}"; }},
{{ axesValues = (700); id = m1; metricValues = ({{ pos = 750; }}, {{ pos = 700; }}, {{ pos = 500; }}, {{ pos = 0; }}, {{ pos = -250; }}, {{ pos = {italic_angle}; }}); name = "{bold_name}"; }}
);
glyphs = (
{{ glyphname = A; layers = ({{ layerId = m0; width = 600; }}, {{ layerId = m1; width = 660; }}); unicode = 65; }}
);
instances = (
{{ axesValues = (400); {italic_flag}name = "{regular_name}"; weightClass = 400; }},
{{ axesValues = (700); isBold = 1; {italic_flag}name = "{bold_name}"; weightClass = 700; }}
);
metrics = ({{ type = ascender; }}, {{ type = "cap height"; }}, {{ type = "x-height"; }}, {{ type = baseline; }}, {{ type = descender; }}, {{ type = "italic angle"; }});
unitsPerEm = 1000;
}}"#
            )
        };
        fs::write(sources.join("StatPair.glyphs"), glyphs_doc(0, false)).unwrap();
        fs::write(
            sources.join("StatPair-Italic.glyphs"),
            glyphs_doc(-10, true),
        )
        .unwrap();
        let config_path = sources.join("config.yaml");
        fs::write(
            &config_path,
            r#"sources:
  - StatPair.glyphs
  - StatPair-Italic.glyphs
familyName: StatPair
buildStatic: false
stat:
  StatPair[wght].ttf:
    - name: Weight
      tag: wght
      values:
        - name: Regular
          value: 400
          flags: 2
          linkedValue: 700
        - name: Bold
          value: 700
    - name: Italic
      tag: ital
      values:
        - name: Roman
          value: 0
          flags: 2
          linkedValue: 1
  StatPair-Italic[wght].ttf:
    - name: Weight
      tag: wght
      values:
        - name: Regular
          value: 400
          flags: 2
          linkedValue: 700
        - name: Bold
          value: 700
    - name: Italic
      tag: ital
      values:
        - name: Italic
          value: 1
"#,
        )
        .unwrap();

        let family = FamilyBuild::read(&config_path).unwrap();
        assert!(unsupported_export_options(&family.config).is_empty());
        let out = temp.path().join("out");
        let exported = export_family_with_report(&family, &out, false).unwrap();
        assert_eq!(exported.files.len(), 2);

        let read_ital = |path: &Path| {
            let bytes = fs::read(path).unwrap();
            let font = skrifa::FontRef::new(&bytes).unwrap();
            let stat = font.stat().unwrap();
            let values = stat.offset_to_axis_values().unwrap().unwrap();
            let ital: Vec<_> = values
                .axis_values()
                .iter()
                .filter_map(|v| match v.unwrap() {
                    AxisValue::Format1(v) if v.axis_index() == 1 => {
                        Some((v.value().to_f64(), v.flags().bits(), None))
                    }
                    AxisValue::Format3(v) if v.axis_index() == 1 => Some((
                        v.value().to_f64(),
                        v.flags().bits(),
                        Some(v.linked_value().to_f64()),
                    )),
                    _ => None,
                })
                .collect();
            (ital, font.post().unwrap().italic_angle().to_f64())
        };

        let roman_path = out.join("variable").join("StatPair[wght].ttf");
        let italic_path = out.join("variable").join("StatPair-Italic[wght].ttf");
        assert_eq!(read_ital(&roman_path), (vec![(0.0, 2, Some(1.0))], 0.0));
        assert_eq!(read_ital(&italic_path), (vec![(1.0, 0, None)], -10.0));
        assert!(
            exported.notes.is_empty(),
            "variable-only export should not record ttfautohint notes"
        );
    }

    #[test]
    fn missing_ttfautohint_reports_actionable_error_without_creating_output() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("Example.ufo")).unwrap();
        let path = root.join("config.yaml");
        fs::write(
            &path,
            "sources: [Example.ufo]\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: true\n",
        )
        .unwrap();
        let family = FamilyBuild::read(&path).unwrap();
        let out = root.join("out");
        let error = export_family_with_hinter(&family, &out, false, None)
            .expect_err("missing ttfautohint must reject autohintTTF: true");
        assert!(
            matches!(
                &error,
                FamilyExportError::Unsupported(reason)
                    if reason.contains("TrueType autohinting") && reason.contains("ttfautohint")
            ),
            "unexpected error for missing ttfautohint: {error}"
        );
        assert!(
            !out.exists(),
            "rejected export must not create the output directory"
        );
    }

    #[cfg(unix)]
    #[test]
    fn ttfautohint_hook_runs_on_exported_static_ttf_and_records_note() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let sources = temp.path().join("sources");
        fs::create_dir_all(&sources).unwrap();
        fs::write(
            sources.join("Hinted.glyphs"),
            r#"{
.formatVersion = 3;
axes = ({ name = Weight; tag = wght; });
familyName = Hinted;
fontMaster = (
{ axesValues = (400); id = m0; metricValues = ({ pos = 750; }, { pos = 700; }, { pos = 500; }, { pos = 0; }, { pos = -250; }, { pos = 0; }); name = "Regular"; },
{ axesValues = (700); id = m1; metricValues = ({ pos = 750; }, { pos = 700; }, { pos = 500; }, { pos = 0; }, { pos = -250; }, { pos = 0; }); name = "Bold"; }
);
glyphs = (
{ glyphname = A; layers = ({ layerId = m0; width = 600; }, { layerId = m1; width = 660; }); unicode = 65; }
);
instances = (
{ axesValues = (400); name = "Regular"; weightClass = 400; }
);
metrics = ({ type = ascender; }, { type = "cap height"; }, { type = "x-height"; }, { type = baseline; }, { type = descender; }, { type = "italic angle"; });
unitsPerEm = 1000;
}"#,
        )
        .unwrap();
        let config_path = sources.join("config.yaml");
        fs::write(
            &config_path,
            "sources: [Hinted.glyphs]\nfamilyName: Hinted\nbuildVariable: false\nbuildOTF: false\nbuildWebfont: false\nautohintTTF: true\n",
        )
        .unwrap();

        let log_path = temp.path().join("ttfautohint.log");
        let script_path = temp.path().join("mock-ttfautohint");
        fs::write(
            &script_path,
            format!(
                "#!/bin/sh\nset -eu\nprintf '%s\\n' \"$1\" >> \"{}\"\ncp \"$2\" \"$3\"\n",
                log_path.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

        let family = FamilyBuild::read(&config_path).unwrap();
        let out = temp.path().join("out");
        let exported = export_family_with_hinter(&family, &out, false, Some(script_path)).unwrap();
        assert_eq!(
            exported.files.len(),
            1,
            "static export should publish one TrueType file"
        );
        assert_eq!(
            exported.notes,
            vec!["autohinted with ttfautohint".to_owned()],
            "autohinted export should record the ttfautohint note"
        );
        assert_eq!(
            fs::read_to_string(&log_path).unwrap().trim(),
            "--no-info",
            "ttfautohint hook should pass --no-info"
        );
        let ttf_dir = out.join("ttf");
        let entries: Vec<_> = fs::read_dir(&ttf_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            entries
                .iter()
                .all(|name| !name.starts_with(".runebender-ttfautohint-")),
            "atomic rename must leave no temporary autohint files: {entries:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn failing_ttfautohint_preserves_original_ttf_and_cleans_temp_file() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let font_path = temp.path().join("Sample.ttf");
        let original = b"original-ttf-bytes";
        fs::write(&font_path, original).unwrap();
        let script_path = temp.path().join("fail-ttfautohint");
        fs::write(
            &script_path,
            "#!/bin/sh\nprintf 'partial' > \"$3\"\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(
            run_ttfautohint_with(&script_path, &font_path).is_err(),
            "non-zero ttfautohint exit must return an error"
        );
        assert_eq!(
            fs::read(&font_path).unwrap(),
            original,
            "failed ttfautohint must leave the original font untouched"
        );
        let entries: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            entries
                .iter()
                .all(|name| !name.starts_with(".runebender-ttfautohint-")),
            "failed ttfautohint must clean up its temporary output file: {entries:?}"
        );
    }
}
