# Runebender Application

This directory holds the Xilem desktop and browser editor plus the headless CLI.
The toolkit-free font engine lives in `crates/runebender_core`, and the toolkit-free headless editing engine lives in `crates/runebender_editor`.
See `docs/ARCHITECTURE.md` for the full module dependency order and change routing guide.

## Directory Map

```text
src/application/
├── actions.rs / app_action/   # Menu table, keymap, and workspace-level AppAction choices
├── state/                     # Open documents (workspace), font caches (font_model), pieces, local_models
├── services/                  # Outside-the-window services grouped into fs/, jobs/, and live/
├── controller/                # Command dispatch, edit sessions, inspector logic, sidebar filters, tools/
├── design/                    # Design system: tokens, theme Palette, control states, controls/, recipes/
├── widgets/                   # Reusable Masonry widgets (splitters, sliders, menus, row_window, etc.)
├── views/                     # Everything rendered in the window:
│   ├── render.rs / chrome.rs  # Frame layout, window chrome, background inbox, launch scene
│   ├── modes/                 # Center modes: glyph_editor/, glyph_grid, glyph_list, node_graph, proof/, specimen
│   └── panels/                # Side panels: inspector, sidebar, tabs, QA, export, and mode-specific panels
├── cli/                       # Headless CLI subcommands and MCP stdio host
├── launch.rs                  # Native event loop and window startup
└── browser/                   # Wasm host and browser accessibility/GPU adapters
```
