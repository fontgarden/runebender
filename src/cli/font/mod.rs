// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Headless font commands and the project loading they share.

use super::*;

mod features;
mod inspection;
mod outlines;
mod proposals;
pub(super) mod qa;

pub(super) use features::{ComposeArgs, FeaturesArgs, compose, features};
pub(super) use inspection::{
    DiffFontsArgs, InfoArgs, PROOF_COLUMNS, ProofArgs, diff_fonts, info, proof, proof_content,
};
pub(super) use outlines::{
    BoldenArgs, CollapseMetaballsArgs, TraceArgs, bolden, collapse_metaballs, trace,
};
pub(super) use proposals::{
    ProposalAction, ProposalDiscardArgs, ProposalListArgs, ProposeArgs, find_font_ml,
    proposal_command, proposal_discard, proposal_list, propose,
};

/// Arguments of `spacing-scan`.
#[derive(clap::Args)]
pub(super) struct SpacingScanArgs {
    /// UFO or designspace to inspect.
    font: PathBuf,
    /// Stable source identity, required for a family.
    #[arg(long)]
    source: Option<usize>,
    /// Number of ranked candidates to return.
    #[arg(long, default_value_t = 20)]
    limit: usize,
    /// Number of ranked candidates to skip.
    #[arg(long, default_value_t = 0)]
    offset: usize,
    /// Create this new directory with report.json and proof.svg.
    #[arg(long)]
    out: Option<PathBuf>,
}

pub(super) fn spacing_scan(args: &SpacingScanArgs) -> CommandResult {
    use runebender::analysis::{spacing, spacing_sheet};
    use runebender::font::variable::SourceId;

    let project = Project::load(&args.font).map_err(CliError::usage)?;
    let source = match args.source {
        Some(id) => SourceId(id),
        None if project.document_sources().count() == 1 => {
            project.document_sources().next().expect("one source").id()
        }
        None => return Err(CliError::usage("select a family source with --source ID")),
    };
    let report =
        spacing::scan_page(&project, source, args.limit, args.offset).map_err(CliError::usage)?;
    let display = serde_json::to_string_pretty(&report).map_err(CliError::failed)? + "\n";
    if let Some(out) = &args.out {
        let svg = spacing_sheet::render(&project, source, &report).map_err(CliError::failed)?;
        std::fs::create_dir(out).map_err(CliError::usage)?;
        let write = |name: &str, contents: &str| -> std::io::Result<()> {
            use std::io::Write as _;
            let path = out.join(name);
            let mut file = std::fs::File::create_new(&path)?;
            if let Err(error) = file.write_all(contents.as_bytes()) {
                drop(file);
                let _ = std::fs::remove_file(path);
                return Err(error);
            }
            Ok(())
        };
        let result = write("proof.svg", &svg).and_then(|()| {
            write("report.json", &display).inspect_err(|_| {
                let _ = std::fs::remove_file(out.join("proof.svg"));
            })
        });
        if let Err(error) = result {
            let _ = std::fs::remove_dir(out);
            return Err(CliError::failed(error));
        }
    }
    Ok(CommandOutput::new(report, display))
}

/// Arguments of `compile`.
#[derive(clap::Args)]
pub(in crate::cli) struct CompileArgs {
    /// Editable source to read without modifying it.
    source: PathBuf,
    /// New TTF or WOFF2 file to write.
    #[arg(long)]
    out: PathBuf,
    /// Export a named static instance or use normalized coordinates such as Weight=0.5.
    #[arg(
        long = "instance",
        value_name = "NAME_OR_AXIS=VALUE",
        value_delimiter = ','
    )]
    instance: Vec<String>,
    /// Preserve source glyph names in the exported post table.
    #[arg(long)]
    source_names: bool,
    /// Produce VARC for supported variable components.
    #[arg(long)]
    varc: bool,
}

/// Compile a single-source or variable project without overwriting an existing output.
///
/// A source that does not load and an output that cannot be created are usage errors.
/// A source that loads and does not compile is a failure.
pub(in crate::cli) fn compile(args: &CompileArgs) -> CommandResult {
    use runebender::font::compiler::{
        CompileError, CompiledFont, ExportCompileOptions, StaticExportSource,
    };
    use runebender::font::var_model::Location;
    use runebender::workflows::guarded_file::{self, GuardedFileError};
    let extension = args.out.extension().and_then(std::ffi::OsStr::to_str);
    let woff2 = extension.is_some_and(|extension| extension.eq_ignore_ascii_case("woff2"));
    if !woff2 && !extension.is_some_and(|extension| extension.eq_ignore_ascii_case("ttf")) {
        return Err(CliError::usage(
            "the pinned fontc backend supports TrueType output as .ttf or .woff2",
        ));
    }
    let mut location = Location::new();
    let instance = args
        .instance
        .first()
        .filter(|first| args.instance.len() == 1 && !first.contains('='));
    for coordinate in args.instance.iter().filter(|_| instance.is_none()) {
        let (axis, value) = coordinate
            .split_once('=')
            .ok_or_else(|| CliError::usage("--instance expects one name or AXIS=VALUE pairs"))?;
        let value = value.parse::<f64>().map_err(CliError::usage)?;
        if location.insert(axis.to_owned(), value).is_some() {
            return Err(CliError::usage(format!("duplicate instance axis {axis}")));
        }
    }
    let snapshot = if instance.is_none() && location.is_empty() {
        Project::load(&args.source)
            .map_err(CliError::usage)?
            .babelfont_snapshot()
    } else {
        let source = StaticExportSource::load(&args.source).map_err(CliError::usage)?;
        if let Some(name) = instance {
            source.named_instance_snapshot(name)
        } else {
            source
                .static_babelfont_snapshot(&location)
                .map_err(CompileError::from)
        }
    }
    .map_err(|error| CliError::failed_typed(&error))?;
    let compiled = CompiledFont::export(
        snapshot,
        ExportCompileOptions {
            production_names: !args.source_names,
            produce_varc_table: args.varc,
        },
    )
    .map_err(|error| CliError::failed_typed(&error))?;
    let output_bytes = if woff2 {
        std::borrow::Cow::Owned(
            compiled
                .woff2_bytes()
                .map_err(|error| CliError::failed_typed(&error))?,
        )
    } else {
        std::borrow::Cow::Borrowed(compiled.bytes.as_slice())
    };
    let parent = args
        .out
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    guarded_file::write_guarded(
        parent,
        &args.out,
        &output_bytes,
        None,
        usize::MAX,
        ".runebender-export",
        guarded_file::FileMode::Normal,
    )
    .map_err(|error| match error {
        GuardedFileError::AlreadyExists => {
            CliError::usage(format!("{} already exists", args.out.display()))
        }
        _ => CliError::failed(format!("{}: {error:?}", args.out.display())),
    })?;
    let bytes = output_bytes.len();
    Ok(CommandOutput::new(
        json!({"ok":true,"output":args.out,"bytes":bytes}),
        format!("Compiled {} ({bytes} bytes)\n", args.out.display()),
    ))
}

/// Load one canonical source for a headless command.
fn open_project(path: &Path) -> Result<Project, CliError> {
    let project = Project::load(path)
        .map_err(|error| CliError::usage(format!("{}: {error}", path.display())))?;
    if project.document_sources().count() != 1 {
        return Err(CliError::usage(
            "this command requires a single source; open the variable project in the editor",
        ));
    }
    Ok(project)
}

/// Load a project that must hold exactly one source, and return that source.
///
/// `command` names the command in the message for a variable project.
fn open_single_source(
    path: &Path,
    command: &str,
) -> Result<(Project, runebender::font::variable::SourceId), CliError> {
    let project = Project::load(path)
        .map_err(|error| CliError::usage(format!("{}: {error}", path.display())))?;
    let mut sources = project.document_sources();
    let selected = sources
        .next()
        .ok_or_else(|| CliError::usage("the font has no source"))?
        .id();
    if sources.next().is_some() {
        return Err(CliError::usage(format!(
            "{command} requires one UFO source, not a variable project"
        )));
    }
    drop(sources);
    Ok((project, selected))
}

/// Save a canonical Project, reporting a write failure as such.
fn save_project(project: &mut Project) -> Result<(), CliError> {
    let path = project
        .document_sources()
        .next()
        .map(|source| source.path().to_path_buf())
        .unwrap_or_default();
    project
        .save()
        .map_err(|error| CliError::failed(format!("{}: {error}", path.display())))
}

fn codepoints(codepoints: impl Iterator<Item = char>) -> Vec<String> {
    codepoints
        .map(|c| format!("U+{:04X}", u32::from(c)))
        .collect()
}
