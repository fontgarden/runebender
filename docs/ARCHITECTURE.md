# Architecture

Use [Where to start a change](#where-to-start-a-change) to find the relevant module.
The [architecture guide](https://runebender.org/docs/architecture.html) explains the design decisions.

Update this map in the same commit when a named source path changes.
`tests/checks/architecture_map.rs` checks paths, source directory coverage, and declarations named at specific locations.

## Layers

The package has two crate targets.

- The toolkit-free font engine lives in the `runebender_core` workspace crate (`crates/runebender_core/src/lib.rs`), and the root `src/lib.rs` re-exports it.
  It holds the font engine and the interface data that is independent of a GUI toolkit.
- The toolkit-free headless editing session, serializable `EditorCommand` engine, interactive tool state machines, and `CanvasScene` model live in `crates/runebender_editor/src/lib.rs`.
  This experimental crate demonstrates a standalone session and JSON command batches.
  The desktop and browser use their own application session, and the CLI and MCP use engine operations.
  They share the core Project and its transactions with the experimental crate.
- The executable starts at `src/main.rs`.
  The Xilem editor lives in `src/application` and the native command-line interface lives in `src/cli`.

The browser host in `web/` builds the same sources through a compatibility package.
`crates/runebender_core/src/testing` holds test fixtures and compiles only for `cargo test`.

These rules apply between the layers.

1. The library does not name the application.
   Cargo enforces this rule, because the library is a separate crate.
2. The library does not call Xilem, Masonry, winit or a file dialog.
   The command `cargo clippy --locked -p runebender_core --lib --no-default-features -- -D warnings` builds the library without those dependencies.
3. The application can use each library module.
4. The library modules have an order, and the application modules have an order.
   A module can depend only on the modules before it in its order.
   The two tables below give the orders.
5. Norad types stay in the import, export and serialization files that `tests/checks/norad_boundary_allowlist.rs` lists.
6. A view does not set a color, an opacity, a stroke, a radius or a text size.
   `tests/checks/design_system.rs` checks this rule.

The code does not obey rule 4 in each place yet.
`tests/checks/module_layering.rs` counts each reference that goes against an order, and the count for a pair of modules can only go down.
"Back edges" below gives the counts.
The [engineering backlog](BACKLOG.md#architecture-and-performance) tracks work to reduce these dependencies.

## Library modules

The table is in dependency order, lowest layer first.

<!-- check: library-order -->
Library order: `helper_process`, `ui`, `outline`, `font`, `text`, `formats`, `analysis`, `workflows`, `automation`.
<!-- end -->

| Order | Module | Responsibility | Can depend on |
|---|---|---|---|
| 0 | `crates/runebender_core/src/helper_process` | Private scratch directories, process-tree ownership and environment construction for installed helpers. | Standard library and platform process APIs. |
| 1 | `crates/runebender_core/src/ui` | Interface data that each front end shares: the color type, the theme parser, the viewport, the sidebar filter data, icon geometry, node-graph layout, the Vim key model and syntax highlighting. | No library module. |
| 2 | `crates/runebender_core/src/outline` | Geometry: the path types, point and segment edits, the knife, effects, emboldening, metaballs, and the builders that make a `kurbo::BezPath` from a layer. | `ui` |
| 3 | `crates/runebender_core/src/font` | Document, interpolation, history, persistence and compilation. | `outline` and platform-neutral helper infrastructure. The font engine has no UI dependency. |
| 4 | `crates/runebender_core/src/text` | Shaping with the feature code of the font, mark features from anchors, Arabic joining, and the text buffer of the Text tool. | `ui`, `outline`, `font` |
| 5 | `crates/runebender_core/src/formats` | UFO lib keys and complete file formats: UFO, Designspace, Glyphs, Fontra, Babelfont, OpenType binaries, SVG and traced images. | `ui`, `outline`, `font`, `text` |
| 6 | `crates/runebender_core/src/analysis` | Read-only measurement: curvature, dimensions, [stroke width and ink thickness](../crates/runebender_core/src/analysis/thickness.rs), Unicode categories, weight debt, collisions in a shaped line and reports. | `ui`, `outline`, `font`, `text`, `formats` |
| 7 | `crates/runebender_core/src/workflows` | Saved and live node graphs, the bounded process supervisor, and the local model servers. | All modules before it. |
| 8 | `crates/runebender_core/src/automation` | The agent tool contracts: disk tools, live tools, typed edit, graph and proof requests, prompts, design context, and the Unix socket mailbox. | All modules before it. |

## Application modules

The table is in dependency order, lowest layer first.
Each module is below `src/application`.
`design` and `design::recipes` are two layers, because the widgets use the first and the second uses the widgets.

<!-- check: application-order -->
Application order: `design`, `command`, `env`, `widgets`, `design::recipes`, `state`, `menus`, `services`, `controller`, `views`, `launch`, `browser`.
<!-- end -->

| Order | Module | Path | Responsibility |
|---|---|---|---|
| 1 | `design` | `src/application/design` | The design system without the recipes: the `Palette`, the scales, the control states, the control widgets, the themed stock widgets and the area exceptions. |
| 2 | `command` | `src/application/command/mod.rs` | Workspace actions and the [command registry](../src/application/command/registry.rs) shared by the palette and live command discovery. |
| 3 | `env` | `src/application/env.rs` | Parse the capture and scene variables into shared choices; `views/launch_scene.rs` applies them to a workspace. |
| 4 | `widgets` | `src/application/widgets` | The Masonry widgets that the editor owns, and the shortcut host. |
| 5 | `design::recipes` | `src/application/design/recipes` | Panel sections, rows, fields and the proof page blocks. |
| 6 | `state` | `src/application/state` | `Workspace` and `AppState` (`workspace`), `FontModel` glyph cache (`font_model`), neural piece previews (`pieces`), and local model discovery (`local_models`). |
| 7 | `menus` | `src/application/menus.rs` | The `ACTIONS` table for the menus and the keymap, and the native menu bar. |
| 8 | `services` | `src/application/services` | Files, dialogs, file watching, export, browser font worker bindings, configuration, themes, updates, headless capture, script jobs, and the live editor host. |
| 9 | `controller` | `src/application/controller` | Commands, edit sessions, the inspector fields, history, and the tools. |
| 10 | `views` | `src/application/views` | The center modes, the panels, the window chrome and the render tree. |
| 11 | `launch` | `src/application/launch.rs` | The event loop, the window and the first frame. |
| 12 | `browser` | `src/application/browser/mod.rs` | The Wasm host presents the shared widget scene, exposes its AccessKit tree, and registers the preview worker for each opened document. The surface and accessibility adapters live in `src/application/browser`. |

`state` and `menus` are the state layer.
`launch` and `browser` are the entry layer.
The headless CLI lives in `src/cli`.

The native view receives worker progress, completions, and filesystem changes through one background event inbox.
Each workspace coalesces ready events and owns its debounce deadlines.
Replacing the workspace drops its filesystem watcher and prevents its late results from reaching the new document.

## Runtime diagnostics

The native editor and CLI write structured diagnostics to standard error.
Set `RUST_LOG=runebender=debug` to inspect compilation, source I/O, layout, and MCP dispatch.

## Back edges

A back edge is a reference from a module to a module after it in its order.
`tests/checks/module_layering.rs` parses the production code with `syn` and counts one reference for each leaf of a `use` declaration and for each qualified path that starts with `crate`, `self`, `super` or `runebender`.
Code under `#[cfg(test)]` is not counted.
`LIBRARY_BACK_EDGES` and `APPLICATION_BACK_EDGES` in the test record the permitted count for each pair.
The test fails when a count rises above its record, and also when a record is higher than the count.
When a move removes references, lower the record in the same commit.
To list the files and paths behind each pair, run `cargo test --locked --test module_layering -- --ignored --nocapture`.

These are the counts at the start, measured at commit `a8d0682`.
The test holds the current counts.
The library now has 72 back references across 9 module pairs.
With the document header in the chrome view, the application has 109 back references across 18 module pairs.
Browser font compilation now uses `platform::font_worker` for preview and export, eliminating the historical `platform` to `browser` dependency shown below.

Library: 9 pairs, 90 references.

| From | To | References |
|---|---|---|
| `outline` | `font` | 39 |
| `font` | `formats` | 30 |
| `ui` | `workflows` | 5 |
| `font` | `analysis` | 4 |
| `font` | `text` | 4 |
| `outline` | `formats` | 4 |
| `ui` | `font` | 2 |
| `formats` | `workflows` | 1 |
| `ui` | `formats` | 1 |

Application: 21 pairs, 115 references.

| From | To | References |
|---|---|---|
| `widgets` | `workspace` | 18 |
| `editor` | `view` | 16 |
| `platform` | `editor` | 16 |
| `workspace` | `editor` | 13 |
| `workspace` | `platform` | 8 |
| `platform` | `view` | 7 |
| `widgets` | `actions` | 6 |
| `widgets` | `view` | 6 |
| `actions` | `platform` | 4 |
| `actions` | `editor` | 3 |
| `design::recipes` | `workspace` | 3 |
| `font_model` | `editor` | 3 |
| `widgets` | `editor` | 3 |
| `design` | `platform` | 2 |
| `design` | `widgets` | 1 |
| `editor` | `browser` | 1 |
| `pieces` | `workspace` | 1 |
| `widgets` | `design::recipes` | 1 |
| `widgets` | `platform` | 1 |
| `workspace` | `browser` | 1 |
| `workspace` | `view` | 1 |

## Directories

Each directory under `src` has one row.

| Directory | Contents |
|---|---|
| `crates/runebender_core/src/analysis` | Read-only font measurements and reports. |
| `crates/runebender_core/src/analysis/curve` | Signed curvature, extrema and arc length for the editor, proofs and agent reports. |
| `crates/runebender_core/src/analysis/thickness` | Opposing edge pairs, master calibration, probes and width maps shared by the editor, CLI and agents. |
| `src/application` | The executable. `src/application/mod.rs` lists the modules. |
| `src/application/command` | Shared tool, panel and preview choices used by commands and launch settings. |
| `src/cli` | One file or folder for each group of subcommands: `agent`, `font`, `graph`, `hook`, `icons`, `mcp`, `proof_check`, `sidecar`, and `theme`. |
| `src/cli/font` | The font subcommands: features, inspection, outlines, proposals, and QA. |
| `src/cli/mcp` | The stdio MCP host and client installer. |
| `src/cli/proof_check` | HarfBuzz lookup traces for a named proof case in the compiled font. |
| `src/application/design` | The design system. See `src/application/design/mod.rs` for the module overview and `src/application/design/typography.rs` for shared text controls. |
| `src/application/design/controls` | The pressable control widget and the icon button. |
| `src/application/design/recipes` | The `Row` vocabulary in `src/application/design/recipes/rows.rs`, the section recipes and the proof page recipes. |
| `src/application/controller` | Commands, sessions, the inspector, the sidebar filters, source commands, in-place component editing and edit-group history. |
| `src/application/controller/features` | One file for each feature or workflow: text, label, metaballs, trace, sketch, AI shapes, chat, voice, scripts, review, proof images, local AI, interpolation and weight debt. |
| `src/application/controller/features/chat` | The Chat feature, its local HTTP adapter, and offline endpoint tests. |
| `src/application/controller/features/graph` | The node graph in the editor: the open graph, its controls, the live executor, tracing and the workspace state. |
| `src/application/services` | Services outside the window, grouped into `fs`, `jobs`, and `live`. |
| `src/application/services/fs` | Filesystem, dialogs, configuration, export, themes, windowing, updates, and the document host. |
| `src/application/services/fs/host` | Native workspace command regression tests. |
| `src/application/services/jobs` | Background jobs: QA, headless capture, scripts, proof samples, frame times, and model training. |
| `src/application/services/live` | Live editor socket host, live agent edits, and live proof dispatch. |
| `src/application/views` | `src/application/views/render.rs` builds the frame, and `src/application/views/chrome.rs` builds the bars around the center mode. |
| `src/application/views/modes` | The center workspace modes: the glyph grid, the glyph list, the glyph editor, the node graph, the proof and the specimen. |
| `src/application/views/modes/glyph_editor` | The glyph editor widget: pointer and keyboard input, painting, and the Xilem view. |
| `src/application/views/modes/glyph_editor/tools` | One module per edit mode tool, with its press, hover, drag, release and key handlers. |
| `src/application/views/modes/glyph_editor/tests` | Unit tests of the glyph editor widget. |
| `src/application/views/modes/proof` | The reading proof and the reference font cards. |
| `src/application/views/panels` | The side panels, grouped into `core` and `tools`. |
| `src/application/views/panels/core` | Core editor, inspector, navigation, export, QA, and preview panels. |
| `src/application/views/panels/tools` | Optional tool and AI workflow panels. |
| `src/application/widgets` | Reusable Masonry widgets, grouped into `primitives` and `font`. |
| `src/application/widgets/font` | Font- and proof-specific widgets. |
| `src/application/widgets/primitives` | Generic UI widget primitives. |
| `src/application/state` | Application state: `workspace`, `font_model`, `pieces`, and `local_models`. |
| `src/application/state/workspace` | Background completion events, document bindings, and filesystem subscriptions. |
| `crates/runebender_core/src/automation` | One file for each tool surface, and the shared contracts. |
| `crates/runebender_core/src/automation/agent_edit` | The result types of the live edit tools. |
| `crates/runebender_core/src/automation/agent_graph` | The result types of the live graph tools. |
| `crates/runebender_core/src/font` | The document model and its services. `crates/runebender_core/src/font/mod.rs` describes the main child modules. |
| `crates/runebender_core/src/font/babelfont` | The layer adapter: read-only views, the `LayerEditDraft` edit modules, glyph transactions, handle cleanup, curve conversion and the UFO projection. |
| `crates/runebender_core/src/font/compiler` | In-memory OpenType compilation, the tolerant preview snapshot, proof inputs and the proof job queue. `vertical.rs` supplies authored vertical metrics to fontc. `cross_axis.rs` resolves cross-axis mappings for detached static exports. |
| `crates/runebender_core/src/font/compiler/proof` | Source, glyph, comparison, and annotation options for model-facing proof images. |
| `crates/runebender_core/src/font/hoi` | Authoring and evaluation of higher-order interpolation. |
| `crates/runebender_core/src/font/model` | Value types: font info, glyph metadata, designspace data, kerning lookup, entity ids, HOI data and smart components. |
| `crates/runebender_core/src/font/persistence` | UFO and Designspace import (including legacy directives in `crates/runebender_core/src/font/persistence/designspace.rs`), staged save and native save recovery, the in-memory codec, and source-format preservation. |
| `crates/runebender_core/src/font/project` | The project facade, constructors, glyph and proposal transactions, history, import errors, and the file I/O and Save As modules. |
| `crates/runebender_core/src/font/proposal` | Detached proposal capture. |
| `crates/runebender_core/src/font/variable` | Glyph-first storage: constructors, glyph transactions, proposal transactions, background layers and the source builder. |
| `crates/runebender_core/src/formats` | One file for each file format. |
| `crates/runebender_core/src/formats/fontra` | Fontra variable-component axes, pole mappings and placement records. |
| `crates/runebender_core/src/formats/glyphs_export` | Glyphs 2/3 span-preserving write-back, feature merging and package preservation helpers. |
| `crates/runebender_core/src/formats/metadata` | Codecs for UFO lib keys: mark colors, metaballs and metrics keys. |
| `crates/runebender_core/src/outline` | One file for each group of geometry operations. |
| `crates/runebender_core/src/outline/metaballs` | The fit of metaball boundaries to cubic contours. |
| `crates/runebender_core/src/outline/path` | The bezier and hyperbezier path types, their points and their segments. |
| `crates/runebender_core/src/testing` | Fixture font paths for the unit tests of the library: `tests/fixtures/core` and `tests/fixtures/arabic`. |
| `crates/runebender_core/src/text` | Shaping, feature code, layout tables and their variable feature values, joining rules, proof samples and joining context strings. |
| `crates/runebender_core/src/text/buffer` | The text buffer: bidirectional runs, kerning, layout and shaping. |
| `crates/runebender_core/src/ui` | One file for each type of interface data. |
| `crates/runebender_core/src/ui/editing` | The viewport. |
| `crates/runebender_core/src/workflows` | The graph model, the disk runner, the live graph session, and the local process and server helpers. |

## Where to start a change

Each row names the first file to read.
The other files in the row are the next ones that the change touches.

| To change | Start in | Then |
|---|---|---|
| The document model | `Project` in `crates/runebender_core/src/font/project/mod.rs` | `crates/runebender_core/src/font/variable.rs` for glyph storage, `crates/runebender_core/src/font/babelfont.rs` for layer geometry, `crates/runebender_core/src/font/model` for value types. |
| An outline edit | The methods of `LayerEditDraft` in `crates/runebender_core/src/font/babelfont` | `crates/runebender_core/src/outline` for the geometry, and `Session` in `src/application/controller/session.rs`, which holds the layer transaction that editor commands and drags change. |
| Open and save | `Project::load` and `Project::save` in `crates/runebender_core/src/font/project/source_io.rs` | `ImportPlan` and `ExportPlan` in `crates/runebender_core/src/font/persistence/mod.rs` for the staged file work, `crates/runebender_core/src/font/project/save_as.rs`, and `src/application/services/fs/host.rs` for the open and save commands of the editor; their regressions are in `src/application/services/fs/host/tests.rs`. |
| A file format | The file of the format in `crates/runebender_core/src/formats` | `load_inner` in `crates/runebender_core/src/font/project/source_io.rs`, which selects the importer, and `crates/runebender_core/src/formats/foreign.rs` for the write-back to Glyphs and Fontra sources. |
| Atomic graph, script and client configuration writes | `crates/runebender_core/src/workflows/guarded_file.rs` | Shared bounded reads, revision checks and synced replacement files. |
| Font QA | `crates/runebender_core/src/analysis/google_fonts.rs` for source preflight and cmap coverage | `crates/runebender_core/src/analysis/fontspector.rs` for the Google Fonts, Universal, and OpenType profiles (via the installed `fontspector` CLI on desktop, or `embedded-fontspector` in the lazy browser QA worker) and `crates/runebender_core/src/workflows/google_fonts.rs` for external tools. |
| An installed proof renderer or graph tool | The renderer in `crates/runebender_core/src/formats` or graph runner in `crates/runebender_core/src/workflows/graph_run.rs` | `crates/runebender_core/src/helper_process/mod.rs` for private scratch directories and the child environment allowlist. |
| Google Fonts preparation | `crates/runebender_core/src/analysis/google_fonts.rs` for offline font checks | `crates/runebender_core/src/formats/gftools_config.rs` for family settings, `crates/runebender_core/src/workflows/google_fonts.rs` for native family export and installed tools, and `src/application/services/jobs/qa.rs` for live reports. |
| Compile and export | `crates/runebender_core/src/font/compiler/mod.rs` | `src/application/services/fs/export.rs` and `src/application/views/panels/core/export.rs` for the native Export command and its panel, `preview_font` in `src/application/state/font_model.rs` for the preview compile. Text is not shaped by a compiled font: see `live_layout` there and `crates/runebender_core/src/text/layout_tables.rs`. |
| Undo | `crates/runebender_core/src/font/project/timeline.rs` owns document history ordering and replay. `crates/runebender_core/src/font/project/history_api.rs` exposes the layer and metadata operations. | `undo_active_edit` in `src/application/controller/agent_history.rs` applies a transaction and restores its canvas selection. |
| Application state | `src/application/state/workspace/mod.rs` | `src/application/controller/session.rs` for one glyph tab, `src/application/state/font_model.rs` for caches of the font. |
| A menu item | `ACTIONS` in `src/application/menus.rs` | `AppAction` in `src/application/command/mod.rs`, `dispatch` in `src/application/controller/commands.rs`, and the command method that it calls. |
| Canvas interaction | `src/application/views/modes/glyph_editor/pointer.rs` | `src/application/views/modes/glyph_editor/tools` for each tool, `src/application/views/modes/glyph_editor/keyboard.rs`, `src/application/views/modes/glyph_editor/paint.rs`, `src/application/views/modes/glyph_editor/text_line.rs` for the text line during a gesture, and `src/application/controller/session.rs` for the edit. |
| A panel section | `src/application/design/recipes/rows.rs` and `docs/UI-DESIGN.md` | The panel file in `src/application/views/panels`. `src/application/views/panels/core/info.rs` selects the sections of the info panel. |
| Colors and sizes | [Theme ownership](UI-DESIGN.md#theme-ownership) in `assets/themes/default` | `crates/runebender_core/src/ui/theme.rs` for the parser, `src/application/design/theme.rs` for the `Palette`, `src/application/design/tokens.rs` for the scales, `src/application/design/areas.rs` for an exception. |
| A background job | `with_events` in `src/application/views/background.rs` | `crates/runebender_core/src/font/compiler/proof_jobs.rs` as the model of a job queue, `src/application/services/jobs/script_jobs.rs`, and `crates/runebender_core/src/workflows/process.rs` with `crates/runebender_core/src/helper_process/process_tree.rs` for a supervised process tree. |
| An agent tool | `tools` in `crates/runebender_core/src/automation/agent.rs` for a disk tool, `tools` and `call` in `crates/runebender_core/src/automation/live.rs` for a live tool | `crates/runebender_core/src/automation/tool_contracts.rs` for effects, `handle_live` in `src/application/services/live/dispatch.rs` for dispatch, `docs/LOCAL-AI.md` for the reference. |
| The MCP transport | `src/cli/mcp/mod.rs` for the stdio host | `crates/runebender_core/src/automation/live_socket.rs` for the socket mailbox, `src/application/services/live/dispatch.rs` for the editor side, `src/cli/mcp/install.rs` for client registration. |
| A CLI subcommand | The `Command` enum in `src/cli/mod.rs` | The file of the command group in `src/cli`. |
| The node graph | `crates/runebender_core/src/workflows/graph.rs` for the model | `crates/runebender_core/src/workflows/graph_run.rs` for the disk runner, `crates/runebender_core/src/workflows/graph_session.rs` and `src/application/controller/features/graph` for the live graph, `crates/runebender_core/src/workflows/graph_layout.rs` for layout, `src/application/views/modes/node_graph.rs` for the canvas. |
| Text | `crates/runebender_core/src/text/buffer/mod.rs` for the buffer, `crates/runebender_core/src/text/shape.rs` for shaping | `src/application/controller/features/text.rs` for the Text tool. |
| Kerning direction | `crates/runebender_core/src/text/kern_direction.rs` for the rules of the kerning writer of fontc | `crates/runebender_core/src/text/buffer/kerning.rs` for the pair of a kerning drag, `src/application/views/modes/glyph_editor/metrics_card.rs` for the warning on the metrics card. |
| Arabic feature generators | `crates/runebender_core/src/text/arabic_features.rs` | `assets/data/arabic-skeletons.toml` for the skeletons and marks of the letters, `generate_joining_features` in `src/application/controller/inspector.rs` for the feature draft of the panel, and `src/cli/font/features.rs` for `runebender features --joining`. |
| Mark and dot collisions | `find_collisions` in `crates/runebender_core/src/analysis/collisions.rs` | `CollisionCache` there for a line that changes during a drag, and `benches/collisions.rs` for the cost of one line. |
| Agent spacing review | `scan_page` in `crates/runebender_core/src/analysis/spacing.rs` | `crates/runebender_core/src/analysis/spacing_sheet.rs` renders the same rows for the CLI and live MCP. |
| Ligature anchors | `propose_ligature_anchors` in `crates/runebender_core/src/font/ligature_anchors.rs` | `classify_anchor` there for the rule of anchor names, `ligature_input_names` in `crates/runebender_core/src/text/arabic_features.rs` for the components, and `write_anchor_proposal_project` in `crates/runebender_core/src/font/proposal.rs` for the proposal layer. |
| Proof samples and joining contexts | `crates/runebender_core/src/text/proof_samples.rs` and `assets/data/proof-samples.toml` | `crates/runebender_core/src/text/contexts.rs` for the joining context strings, `crates/runebender_core/src/text/joining_data.rs` for their joining table, and `glyph_proof_samples` in `src/application/controller/features/review_reading.rs` for the samples of the open glyph. |
| Headless capture | `src/application/services/jobs/screenshot.rs` | `src/application/env.rs`, which reads the `RUNEBENDER_*` variables, and the list of variables in `docs/UI-DESIGN.md`. |
