# Runebender

## An Open-Source Font Editor Designed for Customization and AI Workflows

Runebender is a free, open-source, cross-platform font editor written in [Rust](https://www.rust-lang.org/) using crates from the [Linebender](https://linebender.org/), [Font.Garden](https://font.garden/), and [Google Fonts](https://fonts.google.com/) ecosystems.
In the tradition of [RoboFont](https://robofont.com/), Runebender is designed for people who want to build their own tools, workflows, and even full custom font editors on top of a customizable editor base.
Runebender edits UFO and Designspace sources by default and supports several other formats, including Glyphs and Fontra.
A new UFO-like, editor-agnostic format is in development for 2027.
There is also experimental support for [post-OpenType formats](https://elih.net/blog/neuraltype/) like NUFO and UFOs containing [Hyperbezier contours](https://www.cmyr.net/blog/hyperbezier.html).

Runebender works with AI harnesses that support local [MCP](#mcp) servers, including [Google Antigravity](https://antigravity.google/), [OpenAI Codex](https://openai.com/codex/), and [Pi](https://pi.dev/).
AI agents can also use Runebender headlessly through its command-line interface.
In Antigravity, you can open Runebender in the sidecar pane.
Runebender’s [local AI tools](https://runebender.org/docs/local-ai-setup.html) let you use models running on your own computer.

Runebender shares the same Rust editor code across desktop and web, an approach inspired by how the [Delta](https://zed.dev/blog/gpui-own-repository) team got [GPUI](https://gpui.rs/docs/platforms/web/) [running in the browser](https://www.youtube.com/watch?v=4fj9CynHK64).
The browser editor compiles the Xilem interface to WebAssembly (Wasm) and uses WebGPU for rendering when available.
You can also build a custom web editor around [Runebender’s Rust crates](docs/ARCHITECTURE.md#layers).
For example, you could build menus, toolbars, and panels in React or Vue, run the drawing tools and editing commands in Wasm, and render the glyph canvas with WebGPU.

[Visit Runebender.org](https://runebender.org/) · [Try Runebender in the browser](https://runebender.org/wasm-editor/) · [Download for macOS](https://runebender.org/download.html) · [Read the manual](https://runebender.org/docs/)

![Editing Arabic calligraphy in Runebender with the glyph browser and rendered preview visible](https://runebender.org/images/runebender-xilem-nufo-glyphs.png)

![Runebender showing ink thickness and curvature combs on the numeral 3 in Virtua Grotesk](https://runebender.org/images/runebender-xilem-ink-thickness.png)

![Runebender’s glyph grid in dark mode with a Latin and Hebrew text sample and an outline preview of the numeral 3](https://runebender.org/images/runebender-xilem-dark-grid.png)

## Build

```sh
cargo build
```

Release build

```sh
cargo build --release
```

## Run

```sh
cargo run
```

Run in release mode

```sh
cargo run --release
```

Open a font at launch

```sh
cargo run -- path/to/Font.designspace
```

## Install

```sh
cargo install --git https://github.com/fontgarden/runebender
```

## MCP

```sh
runebender mcp
```

## Documentation

- [User guide](https://runebender.org/docs/)
- [MCP setup guide](https://runebender.org/docs/mcp.html)
- [Local AI setup](https://runebender.org/docs/local-ai-setup.html)
- [Contributor guide](docs/CONTRIBUTING.md)
- [AGENTS.md](AGENTS.md)
- [Repository guides](docs/README.md)
- [GitHub issues](https://github.com/fontgarden/runebender/issues)

## License

Runebender is available under either the [Apache 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) license.
The bundled Virtua Grotesk font uses the [SIL Open Font License 1.1](assets/fonts/VirtuaGrotesk-OFL.txt).
The browser QA worker’s embedded Fontspector checks ship with [third-party notices and corresponding source links](web/licenses/fontspector/NOTICE.txt).
