# Runebender

The root Cargo workspace contains the native editor, CLI, and font engine.
The separate `web/` workspace reuses the editor through a compatibility package.

## Finding your way around

The [module map](docs/ARCHITECTURE.md) and [architecture guide](https://runebender.org/docs/architecture.html) are useful starting points for changes that cross modules.
Module headers often explain why a boundary exists.
When a move makes the module map or a guide stale, update the affected references with the move.
Repository-wide guides usually belong in the [documentation index](docs/README.md), and component READMEs fit alongside their code.
The repository follows the [Linebender formatting scheme](https://linebender.org/wiki/formatting-scheme/), including one prose sentence per source line for readable diffs.

## Architecture and dependencies

- `font::project::Project` is the shared entry point for editing layers and sources and saving open documents.
  Private glyph-layer records preserve exact UFO values, and format adapters isolate Norad, Babelfont, and fontdrasil types.
- The engine is the natural home for reusable font behavior.
  The application owns view state, file dialogs, and platform services.
  Headless file commands are portable, while the live editor uses Unix sockets.
- The workspace pins its Rust toolchain and uses edition 2024, safe Rust, and Linebender lints.
  Nearby unit tests and public API docs are useful when changing behavior others rely on.
- For in-place edits, a return value is useful when callers need to know what changed.
  A shared reader and writer for a UFO lib key make it easier to keep round trips consistent.
- Exact Git dependency revisions, committed lockfiles, and CI’s `--locked` builds make dependency changes reproducible.
  Keep machine-specific patches local.
  For a temporary advisory exception, note why it applies and when it can be removed.

## Choosing checks

Start with checks that exercise what changed.
The [contributor guide](docs/CONTRIBUTING.md#choose-checks-for-the-change), [fixture prerequisites](docs/CONTRIBUTING.md#native-test-prerequisites), and [CI workflow](.github/workflows/ci.yml) describe broader coverage.
For changes shared with the browser, the [browser build and smoke checks](web/README.md#browser-quality-checks) exercise the browser host.
An archive or temporary clone is useful when the question is whether a fresh checkout works.
Report what actually ran, including skipped model tests and platform issues that affect the result.
The [limitations guide](https://runebender.org/docs/known-limitations.html) tracks known platform gaps.

### Build resources

On a laptop or a host with under 24 GiB of RAM, two Cargo jobs and one heavy build or browser run at a time are good starting points.
The existing target directories are usually the quickest route to a rebuild.
Before using `cargo clean`, check whether another build is using that target directory.
If the user reports heat, stop this task’s heavy workloads and check that their child processes exited.
Keep evidence in a location the user can open after the task.

## Interface work

- The [design principles](https://runebender.org/docs/design-principles.html), [design module](src/application/design/mod.rs), and [panel guide](docs/UI-DESIGN.md) describe the shared design system.
- Shared theme roles, control states, and row recipes are good defaults because changes then carry across panels.
  Transformations and Coordinates are examples for icon commands and selection bounds.
  `design/areas.rs` is a place to document a justified area-specific exception.
  The design and panel tests describe the current budgets for direct styling and layout.
- Choose visual checks that exercise the change in context.
  An ordinary capture can use the editor’s default theme with `RUNEBENDER_THEME` unset.
  For theme work, compare the affected themes and use `cargo run --locked -- theme validate <file>` to check an edited theme.
  A [headless capture](docs/UI-DESIGN.md#headless-screenshots) is useful for layout and color.
  Coordinate a foreground launch with the user when the check depends on desktop interaction.

## MCP and local AI

The [README installer instructions](README.md#mcp) cover MCP setup.
Generic default design context and font-specific guidance beside the font make it easier to reuse the same tools across projects.
The [local AI reference](docs/LOCAL-AI.md) is the place to record changes to the tools, prompts, environment variables, or runtime that users depend on.

## Shared work and Git

Keep changes scoped to the task and coordinate with the user when work spans repositories.
Stage explicit paths when unrelated work is present.
A useful commit message explains why the change was made.
Worktree cleanup and remote history rewrites can affect other people’s work, so coordinate them before acting and preserve existing changes.
