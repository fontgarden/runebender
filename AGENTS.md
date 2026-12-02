# Runebender

The root Cargo workspace contains the native editor, CLI, and font engine.
The separate `web/` workspace reuses the editor through a compatibility package.

## Working in this repository

- Edit sibling repositories only when the task explicitly spans them.
- Read the relevant module header before editing code.
- Before changing Rust or documentation, follow the [Linebender formatting scheme](https://linebender.org/wiki/formatting-scheme/).
- Write one prose sentence per source line.
- Keep repository-wide guides in `docs/` and link them from the [documentation index](docs/README.md).
- Keep component READMEs beside their components and update website guidance when a change makes it stale.

## Architecture

- Before moving code or adding a subsystem, read the [module map](docs/ARCHITECTURE.md) and [architecture guide](https://runebender.org/docs/architecture.html).
- Update the module map in the same commit when a path it names changes.
- Edit layers and sources through `font::project::Project` and use its save path for open documents.
- Preserve exact UFO values in private glyph-layer records and keep Norad, Babelfont, and fontdrasil types inside their adapters.
- Keep reusable font behavior in the engine and put view state, file dialogs, and platform services in the application.
- Keep headless file commands portable and live editor sockets Unix-only.

## Rust and dependencies

- Use the pinned toolchain, edition 2024, safe Rust, and the Linebender canonical lints.
- Document public library items and put unit tests beside the code they exercise.
- Have in-place edits report whether or how much they changed.
- Give each UFO lib key one constant, one reader, and one writer.
- Prefer a structural fix or a justified `expect` to a local lint allowance.
- Review dependency changes, pin Git dependencies to exact revisions, commit lockfiles, and use `--locked` in CI.
- Keep personal path patches out of committed Cargo configuration.
- Document the affected dependency and removal condition for each ignored advisory.

## Build and test

- Start with focused checks, then run the relevant checks from the [contributor guide](docs/CONTRIBUTING.md#choose-checks-for-the-change) and [CI workflow](.github/workflows/ci.yml).
- Keep Linux and macOS CI on the pinned toolchain with warnings denied.
- Keep Windows failures visible on current stable and record unresolved support limits in the [limitations guide](https://runebender.org/docs/known-limitations.html).
- Scope Windows-specific work to Windows tasks.
- Use the [test prerequisites](docs/CONTRIBUTING.md#native-test-prerequisites) for full-font fixtures and proof rendering.
- Report ignored model tests separately from passing runtime checks.
- Run the [browser build and smoke checks](web/README.md#browser-quality-checks) when shared changes affect the browser.
- For clean-checkout verification, run the documented checks in a temporary clone or archive.

### Laptop and build resources

- On laptops or hosts with under 24 GiB of RAM, set `CARGO_BUILD_JOBS=2` and run one heavy Cargo, browser, or GPU job at a time across all agents.
- Run browser engines sequentially and prefer hardware-backed rendering when available.
- If the user reports heat, stop the task’s workloads and verify that their child processes exited.
- Reuse each workspace’s default target directory and store deliverables outside it.
- Group temporary files by task, preserve linked evidence, and remove disposable files when finished.
- On this laptop, check for active builds before cleaning each workspace used with `cargo clean` (root) or `cargo clean --manifest-path web/Cargo.toml` (browser).

## Interface work

- Before editing a view, read the [design principles](https://runebender.org/docs/design-principles.html) and [design module](src/application/design/mod.rs).
- Views read workspace state, commands express intent, and the engine owns font behavior.
- Use theme tokens for visual styling, give controls a `ControlKind`, and document area exceptions in `design/areas.rs`.
- Build panel sections from [row recipes](src/application/design/recipes/rows.rs) and follow the [panel guide](docs/UI-DESIGN.md) without raising raw-view budgets.
- Use Transformations for icon-command panels and Coordinates (`Row::Bounds`) for selection bounds.
- For color changes, read the [theme guide](https://runebender.org/docs/themes.html) and validate edited themes with `cargo run --locked -- theme validate <file>`.
- For ordinary UI checks, take a [headless screenshot](docs/UI-DESIGN.md#headless-screenshots) in Gray after idle controls hide.
- Check hierarchy, labels, and legibility beside neighboring sections with and without a selection.
- Check other themes for theme work or when requested.
- Launch a foreground GUI only when interactive evidence is needed and the user agrees to the interruption.

## MCP and local AI

- Use the [README installer instructions](README.md#mcp) to connect an MCP client.
- Keep default design context generic and put font-specific rules beside the font.
- Update the [local AI reference](docs/LOCAL-AI.md) in the same commit when adding, removing, or renaming a feature, tool, prompt, model location, environment variable, or runtime.

## Git

- Preserve unrelated work and stage explicit paths.
- Commit coherent changes with messages that explain why and omit agent co-author trailers.
- Never force-push.
- Remove a worktree only after the user authorizes cleanup and you have inspected and preserved its changes.
