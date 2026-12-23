# Contributing to Runebender

Describe the problem and the intended change in an [issue](https://github.com/fontgarden/runebender/issues) or pull request.
Use a copy of your font for testing.

## Set up a checkout

Install [rustup](https://rustup.rs/) and Git.
The repository pins Rust in [rust-toolchain.toml](../rust-toolchain.toml).

- **macOS** — Run `xcode-select --install`.
- **Windows** — Follow the [Windows setup and support notes](https://runebender.org/docs/install.html#windows-status).
- **Debian or Ubuntu** — Install the native libraries below.

```sh
sudo apt-get install build-essential pkg-config \
  libfontconfig-dev libwayland-dev libxkbcommon-dev libx11-dev libxcb1-dev \
  libvulkan1 libssl-dev libglib2.0-dev libgtk-3-dev libxdo-dev libasound2-dev
```

Clone the repository and launch the desktop editor.

```sh
git clone https://github.com/fontgarden/runebender.git
cd runebender
cargo run --locked
```

Pass a font at launch with `cargo run --locked -- path/to/Font.designspace`.
The [browser editor](../web/README.md#build) has its own workspace and build script.

Only the browser QA worker and the optional `embedded-fontspector` feature need `protoc`.
The browser script locates it automatically.
For an embedded native build, set `PROTOC` in your shell first.

```sh
export PROTOC="$(python3 scripts/locked_protoc.py)"
```

In PowerShell, use `$env:PROTOC = python scripts/locked_protoc.py`.

## Choose checks for the change

Start with the [tests for the area you changed](../tests/README.md).
These checks run without an external font checkout.

```sh
cargo fmt --all --check
cargo clippy --workspace --lib --bins --locked -- -D warnings
cargo test --locked -p runebender_core --lib --no-default-features
```

| Change | Additional checks |
| --- | --- |
| Interface or theme | [Shared controls](UI-DESIGN.md#changing-a-shared-control) and [headless screenshots](UI-DESIGN.md#headless-screenshots) |
| Code shared with the browser | [Browser build and smoke tests](../web/README.md#browser-quality-checks) |
| Public API | `cargo doc --workspace --no-deps --locked` |
| File parsers | [Fuzz targets](#fuzz-untrusted-font-inputs) |
| Performance | [Engine benchmarks](development/BENCHMARKS.md) |
| Model integrations | [Local AI setup](https://runebender.org/docs/local-ai-setup.html) and [agent evaluations](development/AI-EVALS.md) |

Pushes to main and pull requests run hygiene, release-tool tests, dependency audits, native Clippy and engine unit tests.
Run `gh workflow run ci.yml --ref <branch>` for the full Linux, macOS and browser suite before release or when changing platform or browser behavior.
The Arabic proof uses the editor binary Cargo builds for CLI integration tests.
Weekly CI adds optimized workspace builds on both platforms and a separate Windows diagnostic.
For a public DMG, the local packaging script builds the optimized Mac executable with Sparkle enabled.
See [CI](../.github/workflows/ci.yml) for the full set of checks and [build resources](../AGENTS.md#build-resources) for laptop settings.

## Native test prerequisites

Put the [Fontspector 1.9.3](https://github.com/fonttools/fontspector/releases/tag/fontspector-v1.9.3) executable on `PATH` for QA tests.
Install Designbot for proofs and clone the Virtua Grotesk fixture for `integration-fonts`.

```sh
cargo install --locked --git https://github.com/eliheuer/designbot \
  --rev d723b6b891c9a9c7e5d79790738134bc2d0ce765 \
  --bin designbot designbot-cli

git clone https://github.com/eliheuer/virtua-grotesk.git ../runebender-test-fonts
git -C ../runebender-test-fonts checkout 018488ed9499b7f2c18a249f5406797fc6a20e1d
export RUNEBENDER_TEST_FONTS="$PWD/../runebender-test-fonts/sources"
cargo test --workspace --features integration-fonts --locked -- --test-threads=1
```

Use the [Latin](../tests/fixtures/core/) and [Arabic](../tests/fixtures/arabic/) fixtures for self-contained tests.
Check each ignored test for model or runtime requirements before running it with `--ignored`.

### Fuzz untrusted font inputs

Check the [fuzz targets](../fuzz/) with `cargo check --manifest-path fuzz/Cargo.toml --locked`.
With nightly Rust and cargo-fuzz installed, try `cargo +nightly fuzz run fuzz_designspace -- -max_len=16384`.

## Dependency updates

Run `cargo update` in the affected workspace and commit its lockfile.
[Cargo configuration](../.cargo/config.toml) excludes new registry releases for seven days.
Pin Git dependencies to exact revisions.
When updating fontc, check its [ICU version](https://github.com/googlefonts/fontc/blob/main/Cargo.toml) and refresh both lockfiles.

Run the dependency checks from the repository root.

```sh
python3 web/prepare.py
cargo deny --locked --config .github/deny.toml check advisories licenses bans sources
cargo deny --manifest-path web/Cargo.toml --locked --config .github/deny.toml check advisories licenses bans sources
```

## Windows native crash evidence

The DX12 software adapter (Microsoft WARP) can [crash while compiling compute shaders](archive/AUDIT-2026-11-09.md#1-ci-state).
Runebender draws frames with Vello CPU on this adapter and keeps Masonry's normal window and presentation path.
Hardware adapters use the original renderer.

To exercise WARP on a Windows machine with a GPU, run the following in a fresh PowerShell session.
Check for `warp=true` in the renderer log, open a glyph, resize the window and close it.
Repeat in a new session without the overrides to check the default adapter.

```powershell
$env:WGPU_BACKEND = 'dx12'
$env:WGPU_ADAPTER_NAME = 'Microsoft Basic Render Driver'
$env:RUST_LOG = 'warn,masonry_imaging=info'
cargo run --locked
```

For a startup crash, run the [Windows diagnostic workflow](../.github/workflows/windows.yml) with the public fixture only.

```sh
gh workflow run windows.yml --ref main \
  -f collect_crash_dump=true -f native_observation_seconds=0
```

Check `diagnostic-status.json` for the reproduction result.
An opt-in minidump can contain unsanitized process memory and expires after one day.

## Pull requests

- Keep the change focused and include a regression test for the reported behavior.
  For document edits, check source and layer identity, undo, error handling, and the saved font.
- Use the [module map](ARCHITECTURE.md) to find the code responsible.
  Keep helpers private where possible and document public behavior, errors, and mutations.
- Update callers and documentation together.
  Follow the [Linebender formatting scheme](https://linebender.org/wiki/formatting-scheme/) with one prose sentence per source line.
  Preserve copyright, SPDX, font license, and third-party notices.
- Report checks run and any missing prerequisites.
  Review and disclose material AI assistance in the pull request.
  Omit agent co-author trailers.
  Coding agents should follow [AGENTS.md](../AGENTS.md).
