# Runebender Application

This directory holds the Xilem desktop and browser editor.
The headless CLI and MCP stdio host live in `src/cli/`.
The toolkit-free font engine lives in `crates/runebender_core`, and the toolkit-free headless editing engine lives in `crates/runebender_editor`.
See `docs/ARCHITECTURE.md` for the full module dependency order and change routing guide.

## Directory Map

```text
src/
├── cli/                           # Headless CLI subcommands and MCP stdio host
└── application/                   # Xilem desktop and browser editor
    ├── command/                   # AppAction enum and shared tool/panel choices
    ├── env.rs                     # Parsed RUNEBENDER_* environment options
    ├── menus.rs                   # Native menu bar and keyboard shortcut table
    ├── state/                     # workspace/, font_model, pieces, local_models
    ├── services/                  # Outside-the-window services: fs/, jobs/, live/
    ├── controller/                # commands, session, inspector, sidebar, features/
    ├── design/                    # tokens, theme Palette, states, controls/, recipes/
    ├── widgets/                   # Reusable Masonry widgets: primitives/, font/
    ├── views/                     # Everything rendered in the window:
    │   ├── render.rs / chrome.rs  # Frame layout, chrome, background inbox, launch scene
    │   ├── modes/                 # glyph_editor/, glyph_grid, glyph_list, node_graph, proof/, specimen
    │   └── panels/                # Side panels: core/, tools/
    ├── launch.rs                  # Native event loop and window startup
    └── browser/                   # Wasm host and browser accessibility/GPU adapters
```
