# Local AI reference

Look up in-editor features, agent tools, runtimes, and model locations here.
For installation, see [local model packages](guides/LOCAL-MODELS.md).

Update this reference when a feature, tool, prompt, model location, environment variable, or runtime changes.
`tests/checks/local_ai_reference.rs` checks the tool and prompt lists against the registries and verifies repository paths.

The [typography evaluations](development/AI-EVALS.md) use synthetic fixtures and an offline mock agent by default.
Their opt-in model driver reads `RUNEBENDER_EVAL_PROVIDER`, `RUNEBENDER_EVAL_MODEL`, and either `GEMINI_API_KEY` for Gemini or `RUNEBENDER_EVAL_PORT` for the local Gemma server.

## 1. Runtimes

Each feature runs on one of five local runtimes.
The default `application` feature stays free of audio and neural-model crates; enable the opt-in `voice` feature for microphone dictation (`cpal`) and the opt-in `neural` feature for the trained-font preview (`neuraltype-core`).

| Runtime | Used by | Found at |
| --- | --- | --- |
| `llama-server` (llama.cpp) | Chat | app bundle, `RUNEBENDER_LLAMA_SERVER`, PATH, Homebrew |
| `whisper-server` (whisper.cpp) | Talk in Chat | app bundle, `RUNEBENDER_WHISPER_SERVER`, PATH, Homebrew |
| `font-ml` | Local AI rail, Bolden, Local AI Shapes, Weight Debt, `font-ml.*` graph nodes, Chat fallback | `RUNEBENDER_FONT_ML`, PATH, `~/.cargo/bin/font-ml` |
| FontGarden `glyphlab.sketch2glyph` (Python) | Brush, Draft with Virtua | `runtime.json` or `RUNEBENDER_SKETCH_REPOSITORY` |
| post-opentype `train-nufo.sh` and `neuraltype-core` | Neural training, Model preview | `[neural]` in `~/.config/runebender/config.toml` |

Editor-managed chat and voice servers inherit `PATH`, `HOME`, and `TMPDIR` when set.
The chat server receives a newly generated credential in `LLAMA_API_KEY`.
On Windows, helpers also inherit `SYSTEMROOT`, `WINDIR`, `TEMP`, `TMP`, `USERPROFILE`, `LOCALAPPDATA`, and `COMSPEC`.
Each startup creates a private temporary directory and an exclusive log file, with Unix permissions `0700` and `0600`.
Cancelling a job during model loading terminates its process tree and reaps the child.
Failed startups remove their logs by default.
Enabling debug logging for `runebender::workflows::model_server` with `RUST_LOG` retains the log and includes its path in the startup error.
Successful sessions remove their logs when the server closes.

The MCP server (`runebender mcp`) runs no model. The connected client supplies it.

All features follow the same rules. A model result is a proposal. Only the
designer installs it, only the designer grades a glyph green, and no tool saves the font.

## 2. In-editor features

### 2.1 Chat

Rail tab Chat. Source: `src/application/views/panels/tools/chat.rs`,
`src/application/controller/features/chat/mod.rs`, `src/application/controller/features/chat/endpoint.rs`,
`crates/runebender_core/src/workflows/llama_server.rs`, `crates/runebender_core/src/workflows/local_chat.rs`.

- Controls: the field "Ask about the open font", the model picker, and three icon
  buttons: a cross that clears the conversation, a microphone for voice input, and
  an arrow that sends, which is a stop square while the model answers.
  Each answer has a Detail toggle.
- Backend, chosen for each turn:
  1. `RUNEBENDER_CHAT_ENDPOINT` and `RUNEBENDER_CHAT_MODEL`.
  2. A shared `llama-server` on `127.0.0.1:8080`, when `GET /v1/models` lists the selected folder name.
  3. A supervised `llama-server` child for the folder's GGUF.
  4. `font-ml chat`.
- The child server listens on loopback only, with context 32768, thinking off
  and `-ngl 99`. It stops when the model changes, the panel closes or the editor quits.
- Each supervised chat server receives a fresh system-generated API key at launch.
  The editor sends that key in its HTTP bearer authorization header.
- A `model.json` beside the GGUF sets `context`, `thinking`, `temperature`, `top_p`,
  `top_k`, `min_p`, `presence_penalty` and `template_kwargs`.
- Tools the model can call: `design_context`, `project_info`, `font_info`,
  `editor_context`, `glyph_inventory`, `analyze_glyph`, `analyze_font`, `read_glyph`,
  `read_kerning`, `proof`, `specimen`, `proposal_list`, `propose_edits`, and
  `proof_image`, which the chat answers itself. A turn has at most 8 tool calls.
  When the model leaves out `source`, the source open in the editor is filled in.
- `proof_image` draws a glyph beside its proposal, A and B in their advance boxes
  at one scale, and a difference image, red where only A has ink, blue where only
  B has, grey where both do. The pictures go to the model as images when the
  model folder holds an `mmproj*.gguf` vision projector; the server passes it with
  `--mmproj`. Each picture is also written to `runebender-proof-images/` in the
  temporary folder. Source: `src/application/controller/features/proof_image.rs`.
  Known limit: the sentence that introduces attached pictures to the model
  describes `proof_image`'s pair and difference; a `review_proof` picture from
  the chat gets that same sentence. Checked findings on what a vision model
  reads reliably are in font-garden-lab, `experiments/chat-requests-2026-10-18/requests.md`.
- The prompt includes the design context, up to 20,000 characters.
- A second request, constrained to a schema, restates each reply in one or two plain sentences.
- `/review-glyph H` and the other workflow names send the workflow text.
- Each tool call, its arguments and its result are printed to the terminal.
- The default model is the first folder whose name contains `4b`.
- Desktop only.

### 2.2 Voice input

Microphone button in Chat (requires building with `--features voice`). Source: `src/application/controller/features/voice.rs`,
`crates/runebender_core/src/workflows/whisper_server.rs`.

- Records up to 90 s and sends 16 kHz mono WAV to `POST /inference`, with a
  vocabulary prompt and the family name.
- Each transcription uses a fresh multipart boundary and accepts a response up to 1 MiB including headers.
- The microphone icon becomes sound bars while it listens; pressing them stops it.
- Puts the text in the field, after any text already there. The designer checks it and sends it.
- A bracketed transcription such as `(audience mumbling)` counts as nothing heard.
- Model: `RUNEBENDER_WHISPER_MODEL`, or `model.bin` in a `whisper*` folder under a model root.
- The button is hidden until the binary and a model are found.

### Model-facing proof lenses

See [Curve quality and stroke width](guides/AGENT-CURVES.md) for a worked handle edit, the differences between canvas and proof overlays, and repeatable checks.

Set `annotate` on a live `proof` or `specimen` to request `points`, `anchors`, `metrics`, `collisions`, `stroke_width`, `ink_thickness`, `curvature`, `continuity` or `underlay`.
Choose one width overlay per proof.
The older `thickness` name selects `stroke_width`.

Check that `analyze_glyph.revision` matches `read_glyph.revision` before associating measurements with points.
The signed `curvature.peak` and `curvature.events` locate bends by nonempty contour, segment, parameter `t` and position in font units.
Check `unresolved_segments` and `omitted_events` before drawing conclusions.
An unresolved segment has no trustworthy comb.
A side-by-side curvature proof uses a common scale for both drawings.

The editor’s **Curves → Thickness** overlay, `analyze_glyph` and the CLI default to **Stroke Width**.
The engine pairs opposing edges at 512 samples per em and reports widths in font units.
Each master uses one reference, the mean of the available stem and bar measurements from H, O, n and o.
Without those measurements it uses 9% of the em.
Colors saturate at ±20% of the reference.
In the editor, crossbars mark the ends of measured spans.
Color blends across unpaired joins and terminals for continuity.
Isolated shapes without any edge pairs stay hatched.
PNG maps and agent proofs hatch all unpaired areas because they omit the guides.
Unpaired areas have no stroke width and do not contribute to the statistics.

Use `analyze_glyph` with `{"glyph":"H","at":[96,200]}` to probe a point in glyph coordinates, y up.
The same request on the command line is `runebender --json thickness Font.ufo --glyph H --at 96,200`.
For a family, select the same master with the live source ID, saved tool’s `master` index or CLI `--source` index.
Add `--out H.png` to export a map.

- `stroke_width.sections` gives representative endpoints, widths and stroke directions.
  A horizontal cross-section measures a vertical stroke.
  The section `kind` is `exact_nodes`, `near_node` or `run_sample`.
  The two `contacts` identify positions on the resolved path, which can include components.
  Use the active layer’s point IDs for edits.
- `stroke_width.probe` reports `measured`, `unpaired` or `outside` when `at` is supplied.
  The latter two return a null width.
- `stroke_width.stats` contains unclamped measurements over paired cells.
  The agent’s `thickness` field aliases the stats for the selected mode.
- For local ink diameter at a join, choose **Ink Thickness**, pass `"ink":true` or use `--ink`.
  The agent returns `ink_thickness` with the largest inscribed disc diameter covering each sampled location.

The labeled points and anchors use the exact identities returned by `read_glyph` in that document.
Use `contact_sheet: true` for a labeled grid of up to 24 glyphs.
Use `compare_overlay: "onion_skin"` or `"side_by_side"` with a `reference_glyph`, or specify a proposal layer to compare with its foreground.
The red reference and blue inspected outlines overlap in purple.
For positioned mark collisions, use `specimen` with a single line of foreground text.
Local Chat attaches the returned PNG as an image.
The shell equivalent is `runebender proof FONT.ufo --glyphs A,H --annotate points,curvature --out proof.png`.
A compiled `proof_start` recipe can include `vision: {"source": 0, "glyphs": ["H"], "options": {"annotate": ["points"]}}`.
Use `proof_status` with `view: "vision"` and `include_image: true` to retrieve that source view from the captured revision.
The context and detail views still show the shaped compiled font.
After an agent receives a vision image, select **Agent vision** in the Proof heading to inspect the same PNG.
**Return to proof** restores the existing review mode.
The debug view starts off and its last image belongs to the open document.

### 2.3 Proof view

The reference cards come from the `reference-fonts/` folder at the root of the
Git repository of the font, and its subfolders. This is the layout of a
Font.Garden project, where `make reference-fonts` fills the folder. The view
shows the faces that cover the character of the glyph. If no face covers it,
each card gives the reason.

The existing toolbar Brush remains in the edit view. Agent Proof provides its
own Red pencil, Undo ink and Clear ink buttons, without adding an edit-toolbar
icon or group. These annotations are session-only and disappear on quit;
font saving never includes them. Ink is stored in font coordinates and keyed by
document/source/glyph and drawing geometry, so resize preserves placement and
changed outlines do not inherit old marks. Undo reverses a stroke or a whole Clear.
Drawing is available in Compare/Toggle, including reference cards; Text/Waterfall
remain selectable text. Use Compare for form sketches and corrections.

`review_proof` includes red ink in the returned MCP PNG by default and returns
stroke coordinates/widths with drawing keys. `include_annotations=false` produces
a clean PNG. Capture rejects an unfinished pencil stroke. The existing sketch
brush remains its existing trace/model workflow; annotation ink does not trigger
inference or change outlines. Review annotations before quitting if they must be
retained externally. Bounds:128 strokes per drawing,2048 points per stroke,
256 retained drawing keys,16 undo entries. No new font edits or grading.


Editor footer, the fourth button.
Sources: `src/application/views/modes/proof.rs`, `src/application/controller/features/review.rs`, and `src/application/design/recipes/proof.rs`.

- Replaces the canvas with a native review page for the open glyph; the same footer button returns to editing.
- The outlined Dark toggle changes the entire center proof area above the editor footer, including its heading, controls, fields, and unused space.
  It derives the softer paper and ink from the active theme and keeps the shared button geometry and interaction styling.
  Mode, revision, and action buttons use the same outlined controls as other editor sections.
- Compare shows the two drawings side by side with captions and no revision-switching controls.
  In Toggle mode, Before and Working select the visible revision, and the separate Toggle action on the right switches between them in place.
  The selected Before or Working button shows what is visible; only the mode tabs change modes.
  Both drawings contribute to the shared fit, including overhangs and sidebearings, so switching revisions keeps their scale and baseline fixed.
- Opening review pins the first Before drawing in memory.
  Before survives returning to the canvas and editing Working; toggling revisions never replaces it.
  If you switch glyphs, return to editing and reopen Proof to capture a Before for that glyph.
  A baseline belongs to its document, source, and glyph, and is not saved to the font or restored after quitting.
- When proposals are available, Comparison source lists Before / Working and the waiting proposals as persistent choices.
  Choosing a source leaves the revision buttons available for repeated switching.
  It also follows a proposal explicitly selected for comparison in Local AI, rather than automatically choosing the newest task.
- Apply glyph changes only the displayed glyph and retains the pre-apply drawing as Before.
  Atomic multi-glyph model candidates must be reviewed and applied together in Local AI.
  Discard proposal names its batch size when it contains more than one glyph.
- Compare and Toggle support the active editable master.
  Other axis locations show an explanation instead of comparing a master drawing with an interpolated instance.
- Waterfall and Text show compiled font specimens with native shaping, wrapping, selection, and Cmd+C (Ctrl+C on Linux).
  Waterfall uses 72/48/36/24/18/12 px rows; Text has a size field and slider.
  Sample offers Glyph, the proof samples for the script of the glyph, Alphabet, and Custom; Custom accepts multiline Unicode text.
  The proof samples are the defaults in `assets/data/proof-samples.toml` and the `sample` tables of `sources/proof-samples.toml` at the project root, the file that the Font.Garden web proof reads; outside Git, `proof-samples.toml` next to the font.
  A sample with the key of a default replaces it, and `defaults = false` removes the defaults.
  `{glyph}` in a sample text is the character of the open glyph; the defaults use it in Latin, Hebrew, Arabic, and East Asian spacing samples.
  The script comes from the Unicode value of the glyph, or of its base glyph for an unencoded form; glyphs outside the supported scripts get every sample.
  The editor’s Proof section offers Horizontal and Vertical for samples containing Han, Hiragana, Katakana, or Hangul.
  Vertical sets columns from right to left using the active location’s vertical advances and shaping features.
  The proof opens on the first sample of the script, and an error in the file is shown on the page while the defaults stay in use.
- Capturing Before also keeps an immutable full-font snapshot for reading proofs.
  That full-font snapshot remains available across glyph selections in the same document; the outline comparison still requires a matching glyph and source.
  Working recompiles as the document changes; selecting a proposal compares Working with a private compiled replacement, without applying it.
  Compilation failures and missing character coverage are reported beside the affected specimen.
  A specimen with missing character coverage is withheld rather than displaying system-font substitutes.
- Variable fonts expose proof-only axis controls in Waterfall and Text; these do not move the editor's location or edit the font.
  References come from the project's `reference-fonts/` directory and appear in all four modes; References hides or shows them.
  The folder is at the nearest Git root, or next to the opened font outside Git.
  Files are grouped by family, width and slope, with real weight selection and no synthetic bold.
  The sample file is read again within a second of a change, as the reference folder is.
  Proof settings are session-only; reference choices persist as the files in that folder.
  See [Proof reference fonts](guides/PROOF-REFERENCES.md) for the shared native/live-web convention.
- Agents and local Chat can call `review_proof` after reading `editor_context`.
  It captures the same Before/Working or selected proposal and reference drawings, with a shared fit and explicit source/glyph/revision guards.
  Designbot renders the captured scene outside the editor thread; the model receives an image attachment, not base64 text.
  Both revisions remain visible in the exported comparison even when the page is in Toggle.
  References are paged four at a time with immutable font hashes; missing coverage remains explicit.
  This glyph comparison requires Compare/Toggle at an editable master; shaped text images use the existing `proof_start` workflow.
  Graph keeps its existing retained compiled proof images; neither image route applies or saves a font.
  The separate Text tool and editor preview strip remain available.
- `RUNEBENDER_PROOF_VIEW=1` opens Compare; `toggle` opens Toggle on the right-hand revision, and `before` opens Toggle on the left-hand revision.
  `waterfall` and `text` open the reading modes.
  `RUNEBENDER_PROOF_TEXT` sets a custom screenshot sample (up to 4096 characters), and `RUNEBENDER_PROOF_MENU=1` opens the sample menu.
  Headless screenshots use the same project reference directory as the interactive editor.
  `RUNEBENDER_PROOF_DARK=1` opens the proof page in dark mode.
  With `RUNEBENDER_GLYPH=<name>`, `RUNEBENDER_PROOF_SAMPLE=1` creates and selects an in-memory sample proposal for headless screenshots.

The Proof section of the editor panel shows the open glyph in a proof sample of its script, shaped from the live outline, so it follows each edit before the font is saved.
It sets the sample on one line, or on two lines when one line would be too small, and its Sample pills choose among the same samples as the proof view.
`RUNEBENDER_EXPAND=Proof` opens it in a headless capture.
Source: `src/application/views/panels/core/live_proof.rs`.

To test the review loop, open a glyph, open Proof view to pin Before, return to the canvas and edit it, then reopen Proof view and switch between Compare and Toggle.
Test a different glyph or source as well: it must not inherit another glyph's baseline.
Review layout and fitting tests run with `cargo test --bin runebender --locked view::canvas::proof -- --test-threads=1`; state and Apply tests run with `cargo test --bin runebender --locked review -- --test-threads=1`.

### 2.4 Local AI rail

Rail tab Local AI. Source: `src/application/views/panels/tools/local_ai.rs`,
`src/application/views/panels/tools/weight_debt.rs`, `src/application/controller/features/local_ai.rs`.

| Section | Contents |
| --- | --- |
| Model | Model picker, Strength slider from 0 to 3 |
| Tasks | "This Glyph" and "Every Glyph" buttons for each task in `font-ml tasks --json`, Cancel |
| Weight Debt | Draft by offset, Draft with the model, Mark installed drafts purple, Measure |
| Proposals | Compare, Install, Discard, Undo Install |
| Graph | Graph file picker |

- Runs `font-ml run <task> --model <dir> --source <exported UFO> --write --json`.
- Keeps at most 16 candidates for the session. Install is one undo group.
- Glyph > Bolden With Model… runs the `bolden` task on the open glyph.

### 2.5 Local AI Shapes

Toolbar Shapes group, Local AI Shapes. Source: `src/application/controller/features/ai_shapes.rs`,
`src/application/views/panels/tools/ai_shapes.rs`.

- Drag a box and choose a word. The model draws a ghost in the box. Enter keeps
  it, Tab draws another and Esc removes it. Resizing the box draws it again.
- Drawing jobs and previews belong to one document, glyph identity, source, layer, and captured revision.
  Switching targets or making a canonical document edit discards them conservatively; unrelated training keeps running.
  Enter asks the workspace to validate the exact displayed preview before inserting it as one ordinary undoable edit.
- Draws with `font-ml run draw --prompt <word> --box x,y,w,h`.
- Trains with `font-ml run train-draw`: Quick is 6000 steps (about 12 minutes),
  Thorough is 15000 steps (about 30 minutes). Add This Font's Shapes continues
  from the current model with 1000 or 3000 steps.
- Buttons: Train From This Font, Add This Font's Shapes, Train From the Sample Shapes, Stop.
- Writes to `~/Runebender/models/shapes/` for the sample font, or to
  `<Font>.models/shapes/` for the open font.

### 2.6 Brush and Draft with Virtua

Toolbar Brush tile. Source: `src/application/views/panels/tools/sketch.rs`,
`src/application/controller/features/sketch.rs`, `crates/runebender_core/src/workflows/local_sketch.rs`,
`src/application/state/local_models.rs`. Unix only.

- Trace to draft traces the ink with `img2bez`. It uses no model.
- Draft with Virtua runs `.venv/bin/python -m glyphlab.sketch2glyph` from the
  FontGarden repository with the selected checkpoint. It records hashes of the
  interpreter, modules and checkpoint, and checks the result against the ink.
- The editor sends 1 candidate, temperature 0.0, seed 0 and an identity strength from 0 to 1.5.
- Review: Check status, Retry current ink, Use draft in glyph, Open proof comparison.

### 2.7 Neural fonts

Source: `crates/nufo`, `src/application/controller/features/label.rs`,
`src/application/views/panels/tools/neural.rs`, `src/application/services/jobs/train.rs`,
`src/application/services/jobs/model.rs`, `src/application/state/pieces.rs`.

- A `.nufo` is a UFO whose glyphs are canvases of samples. Labels are in the glyph
  lib key `com.runebender.neuralItem`.
- The Label tool shows the Samples section in the inspector.
- The Neural section has Train, Train this sample, Cancel, Reset preview, and the
  trained versions with score and epochs.
- Training requires a configured post-opentype checkout and runs locally by default.
  The editor starts its `train-nufo.sh` with an explicit environment allowlist.
  When a configured `train_host` answers over SSH, training runs there.
  Versions go to `<Name>.models/<NNN>/`.
- `[neural]` keys: `post_opentype`, `train_host`, `epochs` (800), `sample_epochs` (200).
- The preview strip has Pieces, which assembles labeled pieces with no model, and
  Model, which draws with a trained version through `neuraltype-core`.

### 2.8 Graph

The Graph tab requires the `experimental_graph_view` Cargo feature.

Source: `crates/runebender_core/src/workflows/graph.rs`, `crates/runebender_core/src/workflows/graph_run.rs`,
`crates/runebender_core/src/workflows/graph_live.rs`, `crates/runebender_core/src/workflows/graph_session.rs`.

- File graphs are `<name>.graph.json`. Each task in `font-ml tasks --json` is a
  node `font-ml.<task>`. Unchanged runs are cached by input hash.
- Live graphs use `live.font`, `live.python`, `live.specimen_script` and `live.proof`.
  A `live.python` node fed by `live.font` makes a detached font version, and the proofs show it.
  Apply is a user action outside the graph (`graph_apply`), not a node.
- New live graphs contain only built-in specimen pages.
  Add a specimen script explicitly to use DesignBot Rust or DrawBot Python examples; cold Rust compilation can take several minutes and shares the proof worker.
- `graph_trace` with `local_sketch` runs the local sketch model and puts the
  result in a `live.python` recipe node.
- Graph runs from MCP on saved files are always proposal-only.
- `graph_run` accepts only execution version 2, which is the default when `execution_version` is absent.
- The native approval dialog shows the Python source and graph content digest for an agent-requested run.
  A request for version 1, the earlier four-node comparison contract, is rejected with an error that names version 2.

### 2.9 Design context

Source: `crates/runebender_core/src/automation/context.rs` and `crates/runebender_core/src/automation/script_context.rs`.
Four layers apply in precedence order, and a later layer wins.

1. Default: `assets/context/type-design.context.md`, `assets/context/font-engineering.context.md`, and `assets/context/drawing-good-paths.context.md`.
2. Script: auto-detected or explicitly requested script packs (`latn`, `latn-ext`, `cyrl`, `grek`, `arab`, `hebr`, `deva`) loaded from `RUNEBENDER_SCRIPT_CACHE_DIR` (or the user cache for `https://runebender.org/context/v1/scripts/`) with offline fallbacks in `assets/context/scripts/` and static registry payloads in `docs/context/v1/index.json`.
3. Personal: `*.context.md` in `~/.config/runebender/context/` and `RUNEBENDER_CONTEXT_PATH`.
4. Font: `CONTEXT.md` (or `context.md`), `*.context.md`, `DESIGN.md`, or `design.json` beside the font, up to the repository root.

The `design_context` tool and the Chat prompt read these files and report `detected_scripts` and `script_packs` metadata.

## 3. Agent surface

### 3.1 Commands

| Command | Purpose |
| --- | --- |
| `runebender mcp --install [clients] [--dry-run]` | Registers `runebender mcp --live` by absolute path in Claude Code, Codex, Claude Desktop, Cursor, Gemini CLI and both Antigravity settings locations |
| `runebender mcp` | Live server for open editors by default (`--live` is optional) |
| `runebender mcp --font <path>` | Server for saved files |
| `runebender qa <font>` | Offline Google Fonts preparation report for a saved font or builder family |
| `runebender agent serve --font <path> --glyph <name>` | Headless unsaved session (Unix) |
| `runebender agent tools [--contracts]` | Prompt and tools as JSON; the live surface when `RUNEBENDER_LIVE_SESSION` is set |
| `runebender agent call <tool>` | One tool call |
| `runebender sessions` | Lists editor sockets |
| `runebender graph check\|types\|run\|schema` | File graph commands |
| `runebender propose`, `runebender proposal`, `runebender bolden`, `runebender trace` | font-ml tasks and in-process `img2bez` draft tracing from the shell |

`runebender agent tools` does not list the four host tools `editor_sessions`,
`editor_connect`, `export_proof` and `trace_image_proposal`. MCP `tools/list` lists all of them.

To enable file export, pass `--proof-output-dir DIR` to the live host or installer, where DIR is an existing directory chosen by the user.
The installer passes `--toolset core` through to the client entry.
The [Antigravity and Gemini CLI guide](guides/ANTIGRAVITY.md#gemini-cli-and-proof-files) includes the optional skill copy command.
Pass a single new filename such as `latin.png` or `spacing.pdf` to `export_proof`, with a matching `format`.
The host rejects paths, symlinks and existing files and returns the full path after writing.

See the [Antigravity setup and spacing test](guides/ANTIGRAVITY.md) to run these tools from a Gemini session in the App or CLI.
The live `google_fonts_qa` tool checks unsaved edits and can filter its findings by severity.
Run QA before an edit, retain its `document_revision`, and pass it as `compare_revision` after the edit with the same profile and glyphset.
Each editor retains its four most recent revision/profile/glyphset combinations for comparison.
The `delta` lists fixed or improved, regressed, and unchanged warnings, failures, and errors, independent of the severity filter.
If a check is skipped or absent in the new report, its missing findings do not count as fixed.
Some findings include `suggested_operations` to inspect before preparing a guarded edit.
The saved-file MCP tool `google_fonts_qa` checks its selected font or family configuration using the same offline backend as `runebender qa`.
Both run the installed Fontspector CLI's `googlefonts` profile on the compiled fonts by default.
Use `universal` or `opentype` to select a narrower Fontspector profile, or `preflight` for source and binary preparation alone.
The profiles skip network checks.
Use `runebender qa FONT --profile googlefonts --fail-on warn --json` to include warnings in the command's failure threshold.
Use `runebender qa FONT --compare BASELINE --json` to compare findings from two saved fonts or families using the same profile and glyphset.
For multi-file families, keep the same relative source and binary names so findings can be matched.
Use `--fontspector` to include the standalone Fontspector JSON report. [Google Fonts workflow](guides/GOOGLE-FONTS.md)

### 3.2 Live tools

<!-- check: live-tools -->
The live server publishes 57 tools.

| Group | Tools |
| --- | --- |
| Connection and state | `editor_sessions`, `editor_connect`, `project_info`, `editor_context`, `editor_commands`, `editor_set_source`, `editor_open_glyph`, `editor_review`, `editor_select_points`, `editor_set_text` |
| Read and analysis | `gf_config_inspect`, `google_fonts_qa`, `font_info`, `read_glyph`, `glyph_inventory`, `design_context`, `analyze_glyph`, `analyze_font`, `spacing_scan`, `read_kerning`, `proof`, `specimen`, `review_proof`, `export_proof` |
| Proposals and marks | `propose_edits`, `proposal_list`, `proposal_discard`, `proposal_install`, `flag_glyph`, `trace_image_proposal`, `specimen_populate` |
| Experiments | `experiment_fork`, `experiment_list`, `experiment_kern`, `experiment_apply`, `experiment_undo_apply` |
| Guarded apply | `agent_apply`, `agent_receipt`, `agent_cancel`, `agent_history` |
| Compiled proofs | `proof_start`, `proof_status`, `proof_cancel`, `proof_release` |
| Graph | `graph_discover`, `graph_snapshot`, `graph_mutate`, `graph_trace`, `graph_trace_status`, `graph_trace_cancel`, `graph_trace_release`, `graph_run`, `graph_status`, `graph_cancel`, `graph_release`, `graph_apply`, `graph_image` |
<!-- end -->

Registries: `crates/runebender_core/src/automation/live.rs`, `crates/runebender_core/src/automation/agent_edit.rs`,
`crates/runebender_core/src/automation/agent_proof.rs`, `crates/runebender_core/src/automation/agent_graph.rs`,
`crates/runebender_core/src/automation/tool_contracts.rs`.

Use `editor_commands` in a live editor to discover the View → Command Palette menu item, keyboard shortcuts and typed palette operations.
The default response lists enabled actions for the current workspace.
Pass `{"query":"sidebearing","include_disabled":true}` to find matching commands even when unavailable.
This read-only tool shares the palette registry and never dispatches a command.
Use the dedicated live tools for navigation and authorized edits.

Set `recipe.direction` to `ttb` in `proof_start` for a compiled vertical text proof.
Columns start at the right and progress left, with newline characters starting new columns.
The compiled glyph result includes signed `y_advance` values when present.
See [project proofs](guides/PROJECT-PROOFS.md) for shared rendering options and the headless CLI workflow.

The live `spacing_scan` tool reads a root source, ranks spacing candidates, and returns a report for the requested offset and limit.
Set `include_sheet` to receive the corresponding SVG in `proof_svg`.
The shell command `runebender spacing-scan FONT --out DIR` creates a new directory containing the report and SVG.

To review one staged glyph in real words, open that glyph in the native editor and call `editor_review` with `action: "spacing"`, the proposal task, a fresh context revision and one to eight words.
Agent Proof opens Text mode with the same sample in the Working and Proposal cards.
The designer can accept a live proposal in the editor or review the agent's install or discard request using the native editor footer.
Send `expected_document_epoch` and the reviewed `expected_document_revision` on `proposal_install` or `proposal_discard` to bind that decision to the comparison.
An accepted change takes effect in the live document and can be saved from the editor.
See the [spacing review workflow](guides/AGENT-SPACING.md) for a sample request.

Dropping a raster specimen onto the Welcome screen or Glyph Grid opens the Local AI rail's **Specimen to Font** card, scans the sheet's detected text lines and approximate shape count in the background, and enables one-click prompt copy.
Live `specimen_populate` requests accept optional `stage`, `expected_total`, and `complete` progress fields, including stage-only calls with an empty `glyphs` list when announcing calibration, Nano Banana synthesis, or build completion.
When multi-glyph waves arrive, Runebender commits the outlines and calibrated grayscale PNG underlays immediately while cascading the Glyph Grid spotlight and auto-scroll across each purple draft cell.

**Live MCP resources**

Use `resources/list` for the available URIs and `resources/read` for the current JSON snapshot in a connected editor.
Each resource includes the document epoch and revision.

| URI | Snapshot |
| --- | --- |
| `runebender://active-glyph` | Active glyph name, glyph ID, exact source and layer, layer revision, and metrics in font units |
| `runebender://selection` | Selected point and anchor IDs and zero-based indices of contours containing selected points |
| `runebender://qa-summary` | Latest QA profile, glyphset, report revision, and failure, warning, and error counts |
| `runebender://font-info` | Family name, axes in user coordinates, and stable sources |

The selection is empty outside the edit canvas.
Use `report_revision` or `current` in the QA summary to identify results from an earlier edit.
Resource reads observe the current editor state.

**Selection and review in the live editor**

- Pass canonical point IDs from `read_glyph` and a fresh `editor_context` revision to `editor_select_points`.
- The tool activates Select and rejects unknown IDs or an active gesture without changing the selection.
- Pass an empty list to clear selection or use guarded `agent_apply` to move selected points.
- In `editor_review`, use `pin_before` before editing, `edit` to show selected points, and `compare`, `before`, or `after` to inspect the result.
- In Proof, **Y** applies the reviewed glyph, **N** discards the selected proposal, and **Shift+N** opens the next proposal in the active source.
- The QA badge uses the QA panel's profile and glyphset to compare the current font with a detached copy containing the proposed edit.
- Use `review_proof` to capture the comparison without applying, saving, or grading it.
- When the designer takes over, stop mutations and reread the live geometry after their edits before preparing another proposal.
- Record correction pairs separately and get explicit approval before using one as a training target.

**Semantic glyph edits**

Guarded `agent_apply` and detached preview requests accept the following semantic operations in each layer's ordered `operations` array.

| Operation | Behavior |
| --- | --- |
| `add_extrema` | Split ordinary cubic and quadratic segments at interior extrema, including implied quadratic endpoints. |
| `correct_contour_direction` | Set `convention` to `postscript` (default) for counterclockwise exteriors or `truetype` for clockwise exteriors, with opposite winding for counters. |
| `remove_overlaps` | Union ordinary closed contours with nonzero winding while retaining anchors and components. |
| `fix_compatibility` | Reverse or rotate each corresponding contour to match the default master, minimizing total point travel, and reject irreparable structural differences. |
| `align_anchor` | Supply `anchor_id`, `horizontal` and `vertical` (each `min`, `center`, or `max`), optional `offset_x` and `offset_y` in font units, and optionally a `component_id` for transformed component bounds. |

Master comparisons and anchor alignment depend on other document geometry, so stage again if the document changed before approval.
Pipe the same operations to a saved-source preview, or add `--output-directory` pointing to an existing directory to export an independent edited copy.
On disk, `align_anchor` accepts a unique `anchor_name` and optional zero-based `component_index` in place of session-bound identities.

```sh
printf '%s\n' '[{"op":"correct_contour_direction","convention":"truetype"}]' |
  runebender agent edit --font tests/fixtures/core/Core.designspace --master 1 --glyph A
```

### 3.3 Disk tools

<!-- check: disk-tools -->
The saved-file server publishes 14 tools: `project_info`, `font_info`, `google_fonts_qa`, `gf_config_inspect`,
`read_glyph`, `design_context`, `analyze_glyph`, `proof`, `propose`, `graph_run`,
`proposal_list`, `proposal_discard`, `docs`, `propose_edits`.
<!-- end -->

`gf_config_inspect` reports the builder sources, axes, family name, requested targets, and unsupported native export options in either host.
It reads the project configuration without running the builder.

There is no install tool for saved files. Registry: `crates/runebender_core/src/automation/agent.rs`.

`read_glyph` exposes `contour_source_ids` alongside `contour_ids` and includes optional `source_id` and `name` fields on points when present.
`propose_edits` accepts stable named-node operations (`move_node`, `set_named_point`, `scale_handle`, `enforce_tangent`, and `transform_points` with `nodes`, including `.in` and `.out` handle suffixes) as well as deterministic geometry operations (`boolean_contours`, `expand_strokes`, and `cleanup_handles`).

The MCP server advertises Gemini-compatible schemas while retaining the runtime tool checks.
Use `runebender mcp --live --toolset core` for the curated design and QA tools.
The default `--toolset full` includes graph and advanced editing tools.

### 3.4 Prompts

<!-- check: prompts -->
The live server serves 11 prompts: `runebender`, `review-glyph`, `triage-font`,
`compatibility-check`, `spacing-pass`, `kerning-pass`, `draft-weight`, `google-fonts-qa`, `draft-glyph`, `specimen-to-font`, `path-hygiene`.
<!-- end -->

The spacing prompt uses whole-glyph translation and an advance adjustment so components and anchors follow a left-sidebearing edit.
The kerning prompt works on an experiment for one source and can use existing kerning groups.

Each prompt is `skills/runebender-<name>/SKILL.md` (the hub is `skills/runebender/SKILL.md`),
compiled into the binary by `crates/runebender_core/src/automation/prompts.rs`. Each declares
`surface: runebender-live-v1`. Use `resources/list` to discover live document snapshots.

### 3.5 Safety model

- Live clients authenticate with a private per-session credential file and the operating system verifies that both socket peers belong to the current user.
  Linux uses `XDG_RUNTIME_DIR/runebender` when available.
- Each open document has one epoch. A request with a stale epoch is refused.
- The native editor requires a one-time approval for remote foreground installs, applies, agent history, Graph execution and changes to Graph content.
  Use **Review Agent Request** in the footer, inspect the request, and retry the exact request after approval.
  The editor holds one request per document for up to two minutes and expires it when the document revision changes.
  The `authorization: "user-approved"` wire field records intent for tools that require it.
- `agent fixture` and `agent serve` require the local `--allow-test-automation` flag to grant the same operations during headless tests.
  Native Graph Run can execute specimen scripts, while the socket rejects specimen scripts in graph runs and proof requests.
  Graph autorun skips Python and specimen scripts.
- `design_context` labels font-repository context files as untrusted project data.
  These files supply design references such as spacing and metrics.
- Red marks permit outline replacement. Green glyphs are frozen and are the only references.
  Purple marks a machine draft that the designer has not reviewed.
  `flag_glyph` sets pink only. Source: `crates/runebender_core/src/automation/glyph_grading.rs`.
- Receipts are keyed by actor, operation key and payload hash. An exact retry
  returns the first result. Receipts are in memory and end with the document.
- Every live result carries `saved: false`.

### 3.6 Python recipes

Source: `crates/runebender_core/src/automation/script_recipe.rs`. Schema version 2. The recipe reads one
JSON object on stdin and writes one on stdout, with `job_id` and `input_hash`
unchanged. Operations: `set_width`, `set_anchor`, `set_point`, `append_contours`,
`replace_contours`. Chat, MCP and `live.python` graph nodes use the same contract.

Recipes run `RUNEBENDER_PYTHON`, else `~/Runebender/python/bin/python3`, else the system `python3`.

### 3.7 Runebender Python environment

`~/Runebender/python` is an ordinary Python virtual environment beside `~/Runebender/models`.
Python recipes run its `python3`, and DrawBot specimen scripts run its `drawbot`.
The editor never creates or changes it, and the same tools work outside the editor after `source ~/Runebender/python/bin/activate`.
Set it up once:

```sh
python3 -m venv ~/Runebender/python
~/Runebender/python/bin/python -m pip install "drawbot-skia @ git+https://github.com/eliheuer/drawbot-skia.git"
```

DrawBot is found in this order: `DRAWBOT_BIN`, `drawbot` under `[specimen]` in `~/.config/runebender/config.toml`, this environment, then `PATH`.
DesignBot is found from `DESIGNBOT_BIN`, `designbot` under `[specimen]`, then `PATH`.

Runebender keeps DesignBot's specimen script under `$XDG_CACHE_HOME/runebender/designbot-specimen` when `XDG_CACHE_HOME` is an absolute path.
The default cache root is `~/Library/Caches` on macOS, `~/.cache` on other Unix systems, and `~/AppData/Local` on Windows.
On Unix, the specimen cache directory must be owned by the current user, have mode `0700`, and be a real directory.
Renderers and external graph tools inherit only `PATH`, `HOME`, and `TMPDIR` when present.
DesignBot script compilation also inherits `CARGO_HOME` and `RUSTUP_HOME`.

## 4. Models on disk

| Kind | Location | Files |
| --- | --- | --- |
| Shapes | `~/Runebender/models/shapes/`, `<Font>.models/shapes/` | `config.json`, `weights.safetensors`, `vocab.txt`, `manifest.json` |
| Bolden | `~/Runebender/models/bolden/`, `<Font>.models/` | `config.json`, `weights.safetensors`, `vocab.txt` |
| Chat | a folder under a model root that holds a non-projector GGUF | `.gguf`, optional `model.json`, optional `mmproj*.gguf` for images |
| Whisper | a `whisper*` folder under a model root | `model.bin` |
| Virtua sketch | `~/runebender/models/<id>/` | `manifest.json`, `config.json`, `vocab.txt`, `weights.safetensors`, and `runtime.json` at the root |
| Neural | `<Name>.models/<NNN>/` | output of `train-nufo.sh` |

Model roots: `RUNEBENDER_MODELS` or `~/Runebender/models`, the older
`~/.runebender/models`, and extra roots from `~/.runebender/model_paths` and
`RUNEBENDER_MODEL_PATHS`. Virtua sketch models use `RUNEBENDER_MODELS_DIR` or
`~/runebender/models`. The two defaults resolve to different directories on a case-sensitive filesystem.

A `presets.ini` at the model root holds each chat model's settings for a shared
`llama-server` in router mode, one section per folder name; see
[the shared model server](guides/LOCAL-MODELS.md#one-server-for-every-local-agent).

The editor downloads no models. `scripts/release/bundle_llama.py` copies a pinned
`llama-server` build into the macOS app bundle.

## 5. Status

| Feature | Status |
| --- | --- |
| Chat, voice input, Proof view | Working |
| Local AI rail, Bolden, Weight Debt | Working; the models score only slightly better than a mean shift |
| Local AI Shapes | Working |
| Live MCP, experiments, compiled proofs | Working on macOS and Linux |
| Graph file runs, live Python nodes | Working; live model nodes are not finished |
| Draft with Virtua | Runs; the Arabic quality gate is open |
| Neural training, Model preview | Working |
| Finetune button in the editor | Planned |
| Chat model catalog with download | Planned |
| Sketch redraw with a drawing model | Planned |
| Spacing and kerning models | Planned; named in font-ml, not built |
| Draft ranking model, one model for several families | Planned |

See the [engineering backlog](BACKLOG.md#agent-and-model-workflows) for open workflow and model-quality work.

Local Chat accepts up to 8 MiB of serialized request data for attached proof images.
Gemma thinking markup and structured reasoning are omitted from the displayed answer.
Editor runtime diagnostics use application tracing, while CLI command output is unchanged.
See [Gemma and Ollama setup](guides/LOCAL-MODELS.md#gemma-3-and-gemma-4) for the sampling preset, projector layout and local endpoint.

The MCP installer accepts `--install-skills` to install the bundled workflow files and `--force` to replace customized copies.
See [Editing fonts with Gemini](guides/GEMINI.md) for client setup.
