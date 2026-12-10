# Runebender

Runebender is an experimental font editor built in Rust with the [Linebender toolkit](https://linebender.org/).
It opens and saves UFO and Designspace sources and supports cubic and [quadratic outlines](docs/guides/QUADRATIC-OUTLINES.md).

![Glyph outline editing in Runebender](https://runebender.org/images/runebender-xilem-outline.png)

## Download

- [Try the browser editor](https://runebender.org/wasm-editor/) with the included Virtua Grotesk masters and use **Save As** to keep your edits.
- [Download the signed and notarized macOS alpha](https://github.com/fontgarden/runebender/releases/download/v0.1.0-alpha.1/Runebender-0.1.0-alpha.1-macos-apple-silicon-notarized.dmg) for Apple Silicon.
- For other platforms, see the [installation requirements](https://runebender.org/docs/install.html) and [release notes](https://github.com/fontgarden/runebender/releases/tag/v0.1.0-alpha.1).

Work on copies of important fonts.
Glyphs files and packages and Fontra folders use converted working copies with limited write-back.
Python `.babelfont` directories and compiled TTF/OTF fonts are import-only. [Format and preservation guide](https://runebender.org/docs/opening.html)

## Local native builds

To install the development CLI and editor from GitHub, use Rust 1.100.1 or later.
Install `protoc` on your path so the embedded Fontspector profiles can build.

```sh
cargo install --locked --git https://github.com/fontgarden/runebender
```

From a checkout, open a font with the pinned toolchain.

```sh
make run FONT=path/to/Font.designspace
```

Use `make run-release` for an optimized local build with incremental recompilation.
The first run populates its own cache in `target/local-release`.
`make install` installs the checkout’s binary with the distribution release profile.
These Make targets use Python 3 to locate the protocol compiler pinned by the checkout unless you set `PROTOC` yourself.
For direct Cargo commands from a checkout on macOS or Linux, set it in your shell first.

```sh
export PROTOC="$(python3 scripts/locked_protoc.py)"
```

The [contributor guide](docs/CONTRIBUTING.md) includes the PowerShell equivalent.

## MCP

Install the development CLI and open a font in the native editor to give an MCP client access to the live document.
To register Runebender with Codex, run the installer once.

```sh
runebender mcp --install codex
```

For Gemini CLI, install the live tools and bundled font-editing skills together with `runebender mcp --install gemini-cli --install-skills`.
See [Editing fonts with Gemini](docs/guides/GEMINI.md) for Antigravity and local Gemma setup.

Use `runebender mcp --install` for all supported clients or add `--dry-run` to preview changes.
See the [MCP guide](https://runebender.org/docs/mcp.html) for other clients, manual setup, and document selection.

## Documentation

- [User guide](https://runebender.org/docs/) for drawing, editing, and working with variable fonts.
- [Local AI setup](https://runebender.org/docs/local-ai-setup.html) to run a model on your computer and review its proposed edits.
- [Contributor guide](docs/CONTRIBUTING.md) for build prerequisites and tests, and [AGENTS.md](AGENTS.md) for coding agent instructions.
- [Repository guides](docs/README.md) for architecture, browser builds, packaging, and releases.
- [GitHub issues](https://github.com/fontgarden/runebender/issues) for bug reports and proposed changes.

## License

Runebender is available under either the [Apache 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) license.
The bundled Virtua Grotesk font uses the [SIL Open Font License 1.1](assets/fonts/VirtuaGrotesk-OFL.txt).
The embedded Fontspector checks ship with [third-party notices and corresponding source links](web/licenses/fontspector/NOTICE.txt).
