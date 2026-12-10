# Contributing to Runebender

Start with a focused [issue](https://github.com/fontgarden/runebender/issues) or pull request that explains the user-visible problem and the intended change.
Runebender is experimental; work on copies of important fonts and preserve unrelated changes in your checkout.
The [main README](../README.md) covers downloads and local builds, and [AGENTS.md](../AGENTS.md) contains the repository's detailed engineering rules.

## Set up a checkout

Install [Rust through rustup](https://rustup.rs/) and your platform's native build tools.
Cargo uses `rust-toolchain.toml`; do not substitute a newer compiler when checking the minimum supported version.
On macOS, install the Xcode Command Line Tools with `xcode-select --install`.
On Debian or Ubuntu, install the native dependencies:

```sh
sudo apt-get install build-essential pkg-config \
  libfontconfig-dev libwayland-dev libxkbcommon-dev libx11-dev libxcb1-dev \
  libvulkan1 libssl-dev libglib2.0-dev libgtk-3-dev libxdo-dev libasound2-dev

git clone https://github.com/fontgarden/runebender.git
cd runebender
cargo build --locked
```

Default native builds do not require `protoc`; only the browser QA worker (`web/build.sh`) and optional `--features embedded-fontspector` builds compile Fontspector’s bundled axis registry schema.
When building with `--features embedded-fontspector`, set `export PROTOC="$(python3 scripts/locked_protoc.py)"` (or `$env:PROTOC = python scripts/locked_protoc.py` in PowerShell).
The locator uses the platform binary in locked Cargo dependencies and works with `CARGO_NET_OFFLINE=true` after `cargo fetch --locked`.
The browser build script locates the compiler automatically.
The clone and Cargo commands apply on macOS too; only the package installation is Linux-specific.
Use the [local native build instructions](../README.md#local-native-builds) to launch the editor.
See the [installation guide](https://runebender.org/docs/install.html) for Windows prerequisites and support limits; Windows desktop support is not a release guarantee.
The browser has a separate workspace and lockfile: follow [web/README.md](../web/README.md) for its tools, preparation, build, and Playwright checks.
Local models are optional for ordinary development; follow the [local AI setup guide](https://runebender.org/docs/local-ai-setup.html), [model package reference](guides/LOCAL-MODELS.md), and [worker contract](development/WORKER-CONTRACT.md) rather than installing model runtimes for every test.

## Native test prerequisites

Font QA tests and desktop QA profiles require `fontspector` on `PATH`.
Install it with Cargo:

```sh
cargo install fontspector --locked
```

Proof and graph integration tests require `designbot` on `PATH`.
Install the same pinned renderer as [.github/workflows/ci.yml](../.github/workflows/ci.yml):

```sh
cargo install --locked --git https://github.com/eliheuer/designbot \
  --rev d723b6b891c9a9c7e5d79790738134bc2d0ce765 \
  --bin designbot designbot-cli
```

Ordinary unit tests use repository-owned synthetic fixtures and do not require a font checkout.
`tests/fixtures/core` holds a small Latin font, and `tests/fixtures/arabic` holds an Arabic font for joining, marks, cursive attachment and right-to-left kerning; each folder has a `generate.py` that writes it.
Tests behind `--features integration-fonts` additionally use the pinned Virtua Grotesk fixture checkout used by CI.
Keep it outside this repository, or use an existing checkout at the same revision:

```sh
git clone https://github.com/eliheuer/virtua-grotesk.git ../virtua-grotesk
git -C ../virtua-grotesk checkout 018488ed9499b7f2c18a249f5406797fc6a20e1d
export RUNEBENDER_TEST_FONTS="$(pwd)/../virtua-grotesk/sources"
```

Do not commit personal fixture paths or use font sources without their license notices.
Keep ordinary unit tests self-contained where possible, and use the real canonical model rather than a test-only reimplementation.
Ignored tests that require models, external runtimes, or interactive resources are separate checks, not passing coverage from an ordinary test run.
Read the relevant test's prerequisite before explicitly running it with `--ignored`.

## Choose checks for the change

Run focused tests during development and the relevant broader checks before submitting.
These commands cover native formatting, production and test code, the engine without the application, and documentation:

```sh
cargo fmt --all --check
bash .github/scripts/copyright.sh
cargo clippy --workspace --lib --bins --locked -- -D warnings
cargo clippy --workspace --tests --examples --benches --locked -- -D warnings
cargo clippy --workspace --tests --examples --benches --features integration-fonts --locked -- -D warnings
cargo clippy --lib --no-default-features --locked -- -D warnings
env -u RUNEBENDER_TEST_FONTS cargo test --lib --no-default-features --locked -- --test-threads=1
cargo test --workspace --features integration-fonts --locked -- --test-threads=1
cargo doc --workspace --no-deps --locked
```

CI checks TOML formatting with `taplo fmt --config .github/taplo.toml --check` and spelling with `typos --config .github/typos.toml`.
Tool versions and platform-specific commands are in the [CI workflow](../.github/workflows/ci.yml).
For dependency changes, run the root and browser advisory checks described there and review both lockfiles when both workspaces are affected.
On laptops and hosts with less than 24 GiB of RAM, set `CARGO_BUILD_JOBS=2` and run Cargo and browser checks one at a time across all agents.
Follow the [repository instructions](../AGENTS.md#build-and-test) for final cleanup.

### Fuzz untrusted font inputs

The standalone `fuzz/` workspace exercises GLIF, Designspace, Glyphs, Fontra, FEA, SVG, and Nufo inputs with bounded payload sizes.
Run `cargo check --manifest-path fuzz/Cargo.toml --locked` to check the harnesses on the pinned toolchain.
With cargo-fuzz and nightly installed, use `cargo +nightly fuzz run fuzz_designspace -- -max_len=16384` from the repository root.
Each target has its own corpus and artifacts under `fuzz/`.
Shared editor changes also need the [browser build and smoke checks](../web/README.md#browser-quality-checks).
Use [headless screenshots](UI-DESIGN.md#headless-screenshots) for visual work, but do not treat screenshots as proof of native input, accessibility, or GPU behavior.
See [engine benchmarks](development/BENCHMARKS.md) for repeatable performance measurements rather than timing a debug build.
Report the commands actually run, their results, and any missing prerequisites; never silently skip a meaningful assertion to make a check pass.

## Dependency updates

Run `cargo update` from the workspace whose lockfile you want to refresh.
The pinned Cargo uses [the repository configuration](../.cargo/config.toml) to filter registry versions published within the last seven days, with an exception for versions already in the lockfile.
When updating the Google Fonts compiler, match the editor’s ICU properties version to the [fontc workspace manifest](https://github.com/googlefonts/fontc/blob/main/Cargo.toml) and refresh both lockfiles.
Run both RustSec advisory checks from the repository root with the shared [advisory policy](../.github/deny.toml).

```sh
python3 web/prepare.py
cargo deny --locked --config .github/deny.toml check advisories licenses bans sources
cargo deny --manifest-path web/Cargo.toml --locked --config .github/deny.toml check advisories licenses bans sources
```

## Windows native crash evidence

The Windows workflow keeps CLI, CPU rendering, and actual native-window startup as separate gates.
If native startup fails, dispatch a diagnostic run against an explicit revision:

```sh
gh workflow run windows.yml --ref main \
  -f collect_crash_dump=true -f native_observation_seconds=0
```

The script retains bounded startup and Masonry logs.
On failure, the opt-in collector uses an installed x64 CDB and the exact build's executable/PDB for one bounded reproduction, capturing only an unhandled second-chance access violation.
It never installs or changes the graphics driver, changes render backends, or treats debugger failure or timeout as successful startup.
Missing debugger support and incomplete reproduction remain explicit in `diagnostic-status.json`.
The original native failure still fails the workflow.

Use only the workflow's public font fixture for this run.
The separate minidump artifact contains unsanitized process memory, is limited to 64 MiB, and expires after one day.
Normal push and pull-request runs do not collect dumps.

## Architecture and source ownership

Use the [module map](ARCHITECTURE.md) to find the owner of a change and read the relevant module header before editing.
For interface changes, follow the [design principles](https://runebender.org/docs/design-principles.html) and [panel language](UI-DESIGN.md).

## Review and policy

Keep a pull request limited to its stated behavior, with regression coverage for the shipped implementation and updated documentation when behavior changes.
Follow the [Linebender formatting scheme](https://linebender.org/wiki/formatting-scheme/), including one prose sentence per source line and the repository's Rust formatting and lint configuration.
Preserve existing copyright, SPDX, bundled-font, and third-party notices; adding a contributor to [AUTHORS](../AUTHORS) does not replace those notices or change licensing.

Review API changes narrowly:

- Prefer private or `pub(crate)` helpers unless a real cross-crate caller needs a public API.
- Keep public items under their domain module instead of adding broad root re-exports or parallel facades.
- Document public behavior, errors, and mutation effects; an in-place edit reports whether or how much it changed.
- Review source/layer identity, preservation, undo, and error propagation when changing document operations.
- Migrate affected callers and tests together; do not leave unused compatibility wrappers or duplicate implementations behind.
- Do not broaden visibility, dependencies, or architecture merely to accommodate a test.

Pin Git dependencies to exact revisions, commit lockfiles, and review dependency changes explicitly.
Keep warnings visible rather than hiding failures with blanket allowances or removing platform checks.
Disclose material AI assistance in the pull request and review its output yourself; do not add agent co-author trailers.
Coding agents must follow [AGENTS.md](../AGENTS.md), and human review remains responsible for correctness and font preservation.

See the [engineering backlog](BACKLOG.md) for open work identified in past reviews.
Use the [documentation index](README.md) for release, testing, and design guides.
