# Runebender

The root Cargo workspace contains the native editor, CLI, and font engine.
The [browser workspace](web/README.md) reuses the editor through a compatibility package.

## Finding your way around

- Start with the [module map](docs/ARCHITECTURE.md) and the relevant module header.
  The [architecture guide](https://runebender.org/docs/architecture.html) explains how the pieces fit together.
- Update references when moving code.
  Link repository guides from the [documentation index](docs/README.md) and keep component READMEs beside their code.
- Follow the [Linebender formatting scheme](https://linebender.org/wiki/formatting-scheme/), including one prose sentence per source line.

## Architecture and dependencies

- Put reusable font operations in the engine and view state, dialogs, and platform services in the application.
  Keep file commands portable.
  The live editor uses Unix sockets.
- Use `font::project::Project` to edit layers and sources and save documents.
  Preserve exact UFO values in private glyph-layer records.
  Keep Norad, Babelfont, and fontdrasil types inside format adapters.
- Pair readers and writers for UFO lib keys.
  Report what an in-place edit changed when callers need that information.
  Update nearby tests and public API docs when behavior changes.
- Use the pinned Rust toolchain, edition 2024, safe Rust, and Linebender lints.
  Pin Git dependencies to exact revisions, commit lockfiles, and keep machine-specific patches local.
  Document the reason and removal condition for each temporary advisory exception.

## Choosing checks

Start with [focused checks](docs/CONTRIBUTING.md#choose-checks-for-the-change).
See [test prerequisites](docs/CONTRIBUTING.md#native-test-prerequisites) and [CI](.github/workflows/ci.yml) for broader coverage.
Run the [browser checks](web/README.md#browser-quality-checks) for shared changes.
Use a temporary clone or archive to verify a fresh checkout.
Report what ran, skipped model tests, and any [platform limits](https://runebender.org/docs/known-limitations.html) that affect the result.
Keep evidence where the user can open it.

### Build resources

On laptops or hosts with under 24 GiB of RAM, start with `CARGO_BUILD_JOBS=2` and one heavy build or browser run at a time.
Reuse existing target directories and check for active builds before running `cargo clean`.
If the user reports heat, stop this task’s heavy workloads and verify that their child processes exited.

## Interface work

- Start with the [design principles](https://runebender.org/docs/design-principles.html), [design module](src/application/design/mod.rs), and [panel guide](docs/UI-DESIGN.md).
- Follow [theme ownership](docs/UI-DESIGN.md#theme-ownership) for every color change, including custom painters, browser chrome and proofs.
  Keep editor colors and opacity in the same `.theme.toml` file.
  Read opacity through `pal.opacity`.
  Reuse a semantic role through `Palette` and use `baseUi` for neutral colors.
  Never add local color or opacity literals, even in the design module.
  Do not increase bypass budgets or weaken checks to make a change pass.
- Treat a screenshot of a control as one example of its family.
  Before editing, trace the rule from the theme through the stock widget, state table or recipe to its callers.
  Look for the same control in other panels, modes and custom canvas painters.
  Change the shared owner and remove local styling that would mask the change.
  Record the reason for any area-specific exception in [areas.rs](src/application/design/areas.rs).
- Exercise the reported control and another consumer of the same rule.
  Run the [design and panel checks](docs/UI-DESIGN.md#changing-a-shared-control) for shared controls and exceptions.
- Check layout and color with a [headless capture](docs/UI-DESIGN.md#headless-screenshots).
  Unset `RUNEBENDER_THEME` for the default theme.
  Compare affected themes and validate edited files with `cargo run --locked -- theme validate <file>`.
  Coordinate foreground launches with the user for desktop interaction checks.

## MCP and local AI

Follow the [MCP setup guide](https://runebender.org/docs/mcp.html) to connect a client.
Keep default design guidance generic and font-specific guidance beside the font.
Update the [local AI reference](docs/LOCAL-AI.md) when tools, prompts, environment variables, or runtime behavior change.

## Shared work and Git

Keep changes scoped to the task and coordinate cross-repository work with the user.
Preserve unrelated edits, stage explicit paths, and explain the reason for each commit.
Coordinate worktree cleanup and remote history rewrites before acting.
