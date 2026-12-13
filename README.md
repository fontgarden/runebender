# Runebender

Runebender is a free, open-source, cross-platform font editor written in [Rust](https://www.rust-lang.org/) using crates from the [Linebender](https://linebender.org/), [Font.Garden](https://font.garden/), and [Google Fonts](https://fonts.google.com/) ecosystems.
In the tradition of [RoboFont](https://robofont.com/), Runebender is designed for people who want to build their own tools, workflows, and even full custom font editors on top of a customizable editor base.
Runebender edits UFO and Designspace sources by default and [supports several other formats](https://runebender.org/docs/opening.html), including Glyphs and Fontra.
A new UFO-like, editor-agnostic format is in development for 2027.
There is also experimental support for [post-OpenType formats](https://elih.net/blog/neuraltype/) like NUFO and UFOs containing [Hyperbezier contours](https://www.cmyr.net/blog/hyperbezier.html).

Runebender works with AI harnesses that support local [MCP](#mcp) servers, including [Google Antigravity](https://antigravity.google/), [OpenAI Codex](https://openai.com/codex/), and [Pi](https://pi.dev/).
AI agents can also use Runebender headlessly through its command-line interface.
In Antigravity, you can open Runebender in the sidecar pane.
Runebender’s [local AI tools](https://runebender.org/docs/local-ai-setup.html) let you use models running on your own computer.

Runebender shares the same Rust editor code across desktop and web, an approach inspired by how the [Delta](https://zed.dev/blog/gpui-own-repository) team got [GPUI](https://gpui.rs/docs/platforms/web/) [running in the browser](https://www.youtube.com/watch?v=4fj9CynHK64).
The [browser editor](web/README.md) compiles the Xilem interface to WebAssembly (Wasm) and uses WebGPU for rendering when available.
You can also build a custom web editor around [Runebender’s Rust crates](docs/ARCHITECTURE.md#layers).
For example, you could build menus, toolbars, and panels in React or Vue, run the drawing tools and editing commands in Wasm, and render the glyph canvas with WebGPU.

[Visit Runebender.org](https://runebender.org/) · [Try Runebender in the browser](https://runebender.org/wasm-editor/) · [Download for macOS](#download) · [Read the manual](https://runebender.org/docs/)

![Glyph outline editing in Runebender](https://runebender.org/images/runebender-xilem-outline.png)

## Try the editor

The [browser editor](https://runebender.org/wasm-editor/) opens with Virtua Grotesk, a family with Regular and Bold masters.

1. Select **A** in the glyph grid and press **Enter** to open it.
2. In the right panel, move the **Weight** slider (`wght`) under **Axes** from 400 to 700.
   Watch how the strokes and counter change between Regular and Bold.
3. Under **Masters**, choose **List** and select **Regular** to edit the source outline.
   Drag a point, then move the slider again to see how your edit affects the intermediate weights.
4. Choose **File → Save As** to keep an editable copy.
   Depending on your browser, you can choose a folder or download a ZIP archive.

For a longer exercise, [draw a glyph and test its spacing in a word](https://runebender.org/docs/tutorial-first-glyph.html).

## Download

[Download Runebender 0.1.0-alpha.1 for Apple Silicon Macs](https://github.com/fontgarden/runebender/releases/download/v0.1.0-alpha.1/Runebender-0.1.0-alpha.1-macos-apple-silicon-notarized.dmg).
The signed and notarized application requires macOS 12 or later.
Open the disk image and drag Runebender to Applications.
For other platforms, see the [installation guide](https://runebender.org/docs/install.html).

The browser editor and this README may include features added since the [macOS alpha](https://github.com/fontgarden/runebender/releases/tag/v0.1.0-alpha.1).

## Open and save fonts

**Work on copies of important fonts while Runebender is in alpha.**

| Desktop format | How Runebender saves your edits |
| --- | --- |
| UFO (`.ufo`) | Edit and save a single master in place. |
| Designspace (`.designspace`) | Open the referenced UFO masters together and save changes to the designspace and its sources. |
| Glyphs (`.glyphs`, `.glyphspackage`) and Fontra (`.fontra`) | Edit a converted working copy. **Save** also writes supported changes back to the original. **Save As** creates independent UFO or designspace sources. |
| Python Babelfont directory (`.babelfont`) | Import as UFO or designspace sources. The original package is read-only. |
| Compiled font (`.ttf`, `.otf`) | Import as an editable UFO in memory. Save the UFO to keep your edits. |

Some data, including hints and layer metadata, can be lost when editing converted sources.
See [Opening and saving](https://runebender.org/docs/opening.html) for preservation details and [Browser file access](web/README.md#open-and-save-editable-sources) for working with local folders.

## Local native builds

Install [Rust](https://rustup.rs/) 1.100.1 or later and the [build tools for your platform](docs/CONTRIBUTING.md#set-up-a-checkout).

Install the development version of the desktop editor and command-line tools from GitHub.

```sh
cargo install --locked --git https://github.com/fontgarden/runebender
```

If you already have a checkout, you can open the bundled Virtua Grotesk family from the repository root.

```sh
make run-release FONT=assets/font-sources/variable-fonts/VirtuaGrotesk/VirtuaGrotesk.designspace
```

`make run-release` builds an optimized editor with incremental recompilation.
Use `make run` for a debug build or `make install` to install the checkout with the release profile.

## Check a font

In the font overview, expand **QA** in the right panel, choose a profile and click **Run QA Checks**.
The editor checks the current edits.
The command-line tools check files on disk.

From the repository root, run the built-in preflight checks on Virtua Grotesk.

```sh
runebender qa assets/font-sources/variable-fonts/VirtuaGrotesk/VirtuaGrotesk.designspace --profile preflight
```

The report lists master compatibility, compilation results and missing glyphs by character set.

For the Google Fonts, Universal and OpenType profiles, the browser loads [Fontspector](https://github.com/fonttools/fontspector) on demand.
For desktop and command-line use, install `fontspector` on your `PATH`.

```sh
cargo install fontspector --locked
```

From the root of a family repository with a gftools configuration, check the sources listed in `sources/config.yaml`.

```sh
runebender qa sources/config.yaml --profile googlefonts --json
```

The profiles run offline.
If a check fails, the CLI still prints the report and exits with code `4`.
To check filenames and family metadata, run QA on the exported fonts in their distribution folder.
See [Prepare a Google Fonts family](docs/guides/GOOGLE-FONTS.md) for build, export and QA examples.

## MCP

The Model Context Protocol (MCP) server lets a client inspect and edit a font open in the desktop editor.
After installing the development CLI, register Runebender with Codex once.

```sh
runebender mcp --install codex
```

For Gemini CLI, install the live tools and bundled font-editing skills together with `runebender mcp --install gemini-cli --install-skills`.
See [Editing fonts with Gemini](docs/guides/GEMINI.md) for Antigravity and local Gemma setup.

Use `runebender mcp --install` for all supported clients or add `--dry-run` to preview changes.
See the [MCP guide](https://runebender.org/docs/mcp.html) for other clients, manual setup, and document selection.

## Documentation

- [User guide](https://runebender.org/docs/) for drawing, editing, and working with variable fonts, including a [guide to quadratic outlines](docs/guides/QUADRATIC-OUTLINES.md).
- [Local AI setup](https://runebender.org/docs/local-ai-setup.html) to run a model on your computer and review its proposed edits.
- [Contributor guide](docs/CONTRIBUTING.md) for build prerequisites and tests, and [AGENTS.md](AGENTS.md) for coding agent instructions.
- [Repository guides](docs/README.md) for architecture, browser builds, packaging, and releases.
- [GitHub issues](https://github.com/fontgarden/runebender/issues) for bug reports and proposed changes.

## License

Runebender is available under either the [Apache 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) license.
The bundled Virtua Grotesk font uses the [SIL Open Font License 1.1](assets/fonts/VirtuaGrotesk-OFL.txt).
The browser QA worker’s embedded Fontspector checks ship with [third-party notices and corresponding source links](web/licenses/fontspector/NOTICE.txt).
