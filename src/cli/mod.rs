// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Font operations from a shell.
//!
//! A thin shell over Runebender's font modules, where the work lives.
//! Conventions match `font-ml`, so the two are driven the same
//! way: `--json` on every command, and exit codes that separate a
//! usage mistake from a real failure.
//! Parsing and dispatch stay here; command behavior lives in the named child modules.
//! Each command is a function from its clap arguments to a [`output::CommandResult`],
//! and [`output::emit`] is the one place that prints a result.

use std::path::{Path, PathBuf};

mod agent;
mod font;
mod graph;
mod hook;
mod icons;
mod init;
pub(crate) mod mcp;
mod output;
mod proof_check;
mod sidecar;
mod theme;

use agent::{AgentAction, agent_command};
use font::{
    BoldenArgs, CollapseMetaballsArgs, CompileArgs, ComposeArgs, DiffFontsArgs, FeaturesArgs,
    InfoArgs, ProofArgs, ProposalAction, ProposeArgs, TraceArgs, bolden, collapse_metaballs,
    compile, compose, diff_fonts, features, info, proof, proposal_command, propose, trace,
};
use graph::{GraphAction, graph_command};
use hook::{HookAction, hook_command};
use icons::{IconsAction, icons_command};
use init::{InitArgs, init_command};
use mcp::{McpArgs, mcp_command};
use output::{CliError, CommandOutput, CommandResult, emit, exit, push_line};
use sidecar::{SidecarArgs, sidecar_command};
use theme::{ThemeAction, theme_command};

use clap::{Parser, Subcommand};
use runebender::font::compose as font_compose;
use runebender::font::project::Project;
use runebender::font::proposal;
use runebender::font::variable::{GlyphLayerAddress, LayerId};
use runebender::workflows::graph_run;
use serde_json::json;

#[derive(Parser)]
#[command(
    name = "runebender",
    version,
    subcommand_precedence_over_arg = true,
    about = "Runebender font editor and headless font tools",
    long_about = "Runebender font editor and headless font tools.\n\nOpen the editor with no \
                  arguments, or pass a UFO, designspace, or gftools builder config. Subcommands run without \
                  opening a window.\n\nUse --json for machine-readable output. \
                  Exit codes: 0 ok, 2 usage, 3 not built, 4 failed."
)]
struct Cli {
    /// Machine-readable output.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
    /// A UFO, designspace, or Google Fonts family config to open in the editor.
    #[arg(exclusive = true)]
    font: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect, create, or validate portable editor themes.
    Theme {
        #[command(subcommand)]
        action: ThemeAction,
    },
    /// Lint or render contact sheets for `.lilufo` application icon sets.
    Icons {
        #[command(subcommand)]
        action: IconsAction,
    },
    /// Initialize a new `.lilufo` package or font repository for a design standard.
    Init(InitArgs),
    /// Compile a UFO or Designspace with the same Rust pipeline as live preview.
    Compile(CompileArgs),
    /// Export a family with the native compiler and a saved builder configuration.
    Export(font::qa::FamilyExportArgs),
    /// Convert all live metaballs in a UFO to cubic outlines in a new UFO.
    CollapseMetaballs(CollapseMetaballsArgs),

    /// List local editor socket paths (a crashed editor may leave a stale entry).
    Sessions,
    /// What a font is: names, metrics, counts, and any proposals
    /// waiting in it.
    Info(InfoArgs),
    /// Compare two compiled OpenType or TrueType font binaries.
    DiffFonts(DiffFontsArgs),
    /// Report Google Fonts preparation checks on a source, binary, or builder family.
    Qa(font::qa::QaArgs),
    /// Read or write a gftools builder configuration without running it.
    GfConfig(font::qa::GfConfigArgs),
    /// Run gftools builder for a family and its configured output formats.
    GfBuild(font::qa::GfBuildArgs),
    /// Draw a proof sheet as SVG, with metrics per glyph.
    Proof(ProofArgs),
    /// Rank spacing proof strings for one source and optionally write a review sheet.
    SpacingScan(font::SpacingScanArgs),
    /// Compile a UFO or designspace and check its project-owned shaping proofs.
    CheckProof(proof_check::Args),
    /// Measure opposing stroke edges in a font glyph or SVG path.
    #[command(visible_alias = "stroke-width")]
    Thickness(ThicknessArgs),
    /// Proposals: edits offered by a tool, waiting in the UFO as
    /// `com.runebender.proposal.<task>` layers.
    Proposal {
        #[command(subcommand)]
        action: ProposalAction,
    },
    /// The harness a language model works the font through: the
    /// prompt, the tool list, and one call at a time.
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },
    /// An MCP server over stdio: the same tool list as `agent`, for
    /// a chat client that speaks the Model Context Protocol. Disk edits
    /// remain proposals; live tools can apply explicitly authorized edits.
    Mcp(McpArgs),
    /// Derive precomposed glyphs from their base and marks through
    /// anchors, into the `com.runebender.proposal.compose` layer.
    Compose(ComposeArgs),
    /// Write `mark` and `mkmk` features from the font's anchors, the
    /// ones the editor shapes with, so a compiled font positions marks
    /// the same way.
    Features(FeaturesArgs),
    /// Graph: a workflow of tools as boxes and wires, in a
    /// `<name>.graph.json` file.
    Graph {
        #[command(subcommand)]
        action: GraphAction,
    },
    /// Run a font-ml task over the UFO. font-ml is its own program; it
    /// writes what it proposes into the UFO as a proposal layer, and
    /// this reports what arrived.
    Propose(ProposeArgs),
    /// Learn how much weight a heavier master adds, from glyphs drawn
    /// in both, and report what it would do to the rest.
    Bolden(BoldenArgs),
    /// Trace a single glyph, calibrated 3-glyph strip, or batch contact sheet with `img2bez`.
    Trace(TraceArgs),
    /// Serve the embedded Runebender WASM editor and workspace bridge for Antigravity's sidecar pane.
    Sidecar(SidecarArgs),
    /// Pure-Rust lifecycle hook handlers for Antigravity (`hooks.json`).
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },
}

#[derive(clap::Args)]
struct ThicknessArgs {
    /// Font source with --glyph, otherwise a file of SVG path data in font units (y up).
    outline: PathBuf,
    /// Glyph name in the font source.
    #[arg(long)]
    glyph: Option<String>,
    /// Zero-based master index (defaults to the font's default master).
    #[arg(long, requires = "glyph")]
    source: Option<usize>,
    /// Use local inscribed-disc diameter instead of stroke width.
    #[arg(long)]
    ink: bool,
    /// Probe a location in font units (x,y).
    #[arg(long, value_name="X,Y", allow_hyphen_values=true, value_parser=parse_probe)]
    at: Option<[f64; 2]>,
    /// Override the master reference in font units.
    #[arg(long)]
    reference: Option<f64>,
    /// Units per em for raw SVG path data.
    #[arg(long, default_value_t = 1024, conflicts_with = "glyph")]
    units_per_em: u32,
    /// Write a transparent PNG in addition to the measurements.
    #[arg(long)]
    out: Option<PathBuf>,
}

fn parse_probe(s: &str) -> Result<[f64; 2], String> {
    let parse = |v: &str| v.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    s.split_once(',')
        .and_then(|(x, y)| Some([parse(x)?, parse(y)?]))
        .ok_or_else(|| "expected two finite coordinates x,y".into())
}

fn thickness(args: &ThicknessArgs) -> CommandResult {
    use runebender::analysis::thickness::{WidthQuery, WidthScale};
    let (path, mut scale) = if let Some(name) = &args.glyph {
        let project = Project::load(&args.outline).map_err(CliError::failed)?;
        let source = project
            .source_id(
                args.source
                    .unwrap_or_else(|| project.default_source_index()),
            )
            .ok_or_else(|| CliError::usage("Unknown source index"))?;
        let layer = project
            .document_source(source)
            .ok_or_else(|| CliError::usage("Unknown source"))?
            .default_layer();
        let path = project
            .document_layer_path(&GlyphLayerAddress {
                glyph: name.clone(),
                layer,
            })
            .map_err(CliError::failed)?;
        (path, WidthScale::for_source(&project, source))
    } else {
        let data = std::fs::read_to_string(&args.outline).map_err(CliError::failed)?;
        (
            kurbo::BezPath::from_svg(&data).map_err(CliError::usage)?,
            WidthScale::for_em(f64::from(args.units_per_em)),
        )
    };
    if let Some(reference) = args.reference {
        if !reference.is_finite() || reference <= 0.0 {
            return Err(CliError::usage("Reference must be positive and finite"));
        }
        scale.reference = reference;
    }
    let query = WidthQuery {
        ink: args.ink,
        at: args.at,
    };
    let map = query
        .measure(scale, &path)
        .ok_or_else(|| CliError::usage("Empty or oversized outline, or invalid units per em"))?;
    if let Some(out) = &args.out {
        let colors = runebender::ui::theme::load_theme_checked("gray")
            .map_err(CliError::failed)?
            .width_colors();
        image::save_buffer_with_format(
            out,
            &map.rgba(colors),
            u32::try_from(map.field.width).map_err(CliError::failed)?,
            u32::try_from(map.field.height).map_err(CliError::failed)?,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(CliError::failed)?;
    }
    Ok(CommandOutput::json(map.report_at(query.at)))
}

/// Startup either opens the editor or completes a headless command.
#[derive(Debug)]
pub(crate) enum Startup {
    Editor(Option<PathBuf>),
    Exit(std::process::ExitCode),
}

/// Reject mixed editor paths and headless commands without restricting global flags.
fn parse_args<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    use clap::CommandFactory as _;
    let cli = Cli::try_parse_from(args)?;
    if cli.font.is_some() && cli.command.is_some() {
        return Err(Cli::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "Use either an editor font path or a headless subcommand",
        ));
    }
    Ok(cli)
}

/// The exit status for an exit code.
fn exit_code(code: i32) -> std::process::ExitCode {
    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// Parse arguments and finish headless work before any window setup.
pub(crate) fn run() -> Startup {
    let cli = match parse_args(std::env::args_os()) {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            return Startup::Exit(exit_code(error.exit_code()));
        }
    };
    let json = cli.json;
    let Some(command) = cli.command else {
        if json {
            let error = CliError::usage("--json requires a headless subcommand");
            return Startup::Exit(exit_code(emit(true, Err(error))));
        }
        if let Some(path) = &cli.font
            && !path.exists()
        {
            let error = CliError::usage(format!("{}: font path does not exist", path.display()));
            return Startup::Exit(exit_code(emit(false, Err(error))));
        }
        return Startup::Editor(cli.font);
    };
    let code = match &command {
        Command::Theme { action } => emit(json, theme_command(action)),
        Command::Icons { action } => emit(json, icons_command(action)),
        Command::Init(args) => emit(json, init_command(args)),
        Command::Compile(args) => emit(json, compile(args)),
        Command::Export(args) => emit(json, font::qa::export(args)),
        Command::CollapseMetaballs(args) => emit(json, collapse_metaballs(args)),
        Command::Sessions => emit(true, sessions()),
        Command::Info(args) => emit(json, info(args)),
        Command::DiffFonts(args) => emit(json, diff_fonts(args)),
        Command::Qa(args) => emit(json, font::qa::qa(args)),
        Command::GfConfig(args) => emit(json, font::qa::config(args)),
        Command::GfBuild(args) => emit(json, font::qa::build(args)),
        Command::SpacingScan(args) => emit(json, font::spacing_scan(args)),
        Command::Proof(args) => emit(json, proof(args)),
        Command::CheckProof(args) => emit(json, proof_check::check(args)),
        Command::Thickness(args) => emit(json, thickness(args)),
        Command::Proposal { action } => emit(json, proposal_command(action)),
        Command::Agent { action } => agent_command(action),
        Command::Mcp(args) => mcp_command(args, json),
        Command::Compose(args) => emit(json, compose(args)),
        Command::Features(args) => emit(json, features(args)),
        Command::Graph { action } => graph_command(action, json),
        Command::Propose(args) => emit(json, propose(args)),
        Command::Bolden(args) => emit(json, bolden(args)),
        Command::Trace(args) => emit(json, trace(args)),
        Command::Sidecar(args) => emit(json, sidecar_command(args)),
        Command::Hook { action } => emit(true, hook_command(action)),
    };
    Startup::Exit(exit_code(code))
}

/// `sessions`: the live editor sockets on this machine, always as JSON.
fn sessions() -> CommandResult {
    #[cfg(unix)]
    return Ok(CommandOutput::json(
        json!({"ok": true, "sessions": runebender::automation::live_socket::sessions()}),
    ));
    #[cfg(not(unix))]
    Err(CliError::failed("live sockets require Unix"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_measurements_match_saved_and_live_agents() {
        let path = "tests/fixtures/core/Core.designspace";
        let mut project = Project::load(Path::new(path)).unwrap();
        let source = project.source_id(0).unwrap();
        for (ink, key) in [(false, "stroke_width"), (true, "ink_thickness")] {
            let mut flags = vec![
                "runebender",
                "thickness",
                path,
                "--glyph",
                "H",
                "--source",
                "0",
                "--at",
                "96,200",
            ];
            if ink {
                flags.push("--ink");
            }
            let Some(Command::Thickness(args)) = parse_args(flags).unwrap().command else {
                panic!()
            };
            let report = thickness(&args).unwrap().value;
            assert_eq!(report["mode"], key);
            assert_eq!(report["probe"]["status"], "measured");
            if !ink {
                assert_eq!(report["probe"]["width"], 64.);
            }
            let live = runebender::automation::live::call(
                &mut project,
                "analyze_glyph",
                &json!({"glyph":"H","source":source.0,"ink":ink,"at":[96,200]}),
            );
            let saved = agent::agent_call_value(
                "analyze_glyph",
                Path::new(path),
                &json!({"glyph":"H","master":0,"ink":ink,"at":[96,200]}),
                None,
            );
            assert_eq!(report, live[key], "{live}");
            assert_eq!(report, saved[key], "{saved}");
        }
    }

    #[test]
    fn the_cli_parses() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn editor_paths_and_subcommands_are_unambiguous() {
        let empty = parse_args(["runebender"]).unwrap();
        assert!(empty.command.is_none());
        assert!(empty.font.is_none());
        let font = parse_args(["runebender", "My Font.designspace"]).unwrap();
        assert_eq!(font.font.as_deref(), Some(Path::new("My Font.designspace")));
        assert!(font.command.is_none());
        let info = parse_args(["runebender", "info", "Font.ufo", "--json"]).unwrap();
        assert!(matches!(info.command, Some(Command::Info(_))));
        assert!(info.font.is_none());
        assert!(info.json);
        let info = parse_args(["runebender", "--json", "info", "Font.ufo"]).unwrap();
        assert!(matches!(info.command, Some(Command::Info(_))));
        assert!(info.json);
        assert!(parse_args(["runebender", "info"]).is_err());
        assert!(parse_args(["runebender", "Font.ufo", "info", "Other.ufo"]).is_err());
        let diff = parse_args([
            "runebender",
            "diff-fonts",
            "before.ttf",
            "after.ttf",
            "--axis",
            "wght=700",
            "--axis",
            "slnt=-12",
            "--markdown",
            "--json",
        ])
        .unwrap();
        assert!(
            diff.json,
            "global --json flag should parse after diff-fonts"
        );
        let Some(Command::DiffFonts(args)) = diff.command else {
            panic!("expected DiffFonts subcommand");
        };
        assert_eq!(args.before, Path::new("before.ttf"), "baseline path");
        assert_eq!(args.after, Path::new("after.ttf"), "candidate path");
        assert_eq!(
            args.axis,
            vec!["wght=700".to_owned(), "slnt=-12".to_owned()],
            "repeatable --axis values"
        );
        assert!(args.markdown, "--markdown flag should be set");
    }
}
