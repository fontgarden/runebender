# Changelog

Record notable user-facing changes here as they land.
See [the release runbook](RELEASING.md#changelog-practice) for how these entries become versioned release notes.

## Unreleased

The next planned version is `0.1.0-alpha.2`; outstanding tests and planned work belong in [the next-alpha checklist](RELEASING.md#next-alpha-010-alpha2), not in the list of shipped changes.

### Added

- The browser demo opens the full Virtua Grotesk designspace, including Regular, Bold, OpenType features, and the source license.
- The browser renderer can switch from WebGPU to WebGL2 after an edit and preserve the selection and undo history.
  Canvas2D provides a further fallback.
- In the glyph editor, Layers can overlay another master’s outline and anchors, and the Text tool highlights the shaped glyph under the pointer and displays its name.
- The native `check-proof` command checks a project's words at chosen axis locations and compares their glyphs, positions, and optional reference images.
  Pass `--trace-case` to inspect the OpenType lookups that shaped one case using HarfBuzz.
- The Shaping panel lists the scripts, language systems and features in the font and can enable discretionary features.
- Compare opens an incompatible glyph with its master overlays.
  The Axes panel identifies the mismatch and offers a start-point repair when the selected point has the required sequence of point types.
- Selecting one anchor exposes its name in the inspector.
  Renaming the anchor and updating attached components share an undo step.
- Review queue on the proof page: `1` to `4` grade the open glyph red, orange, yellow or green and open the next purple draft of the active master; `[` and `]` step through the drafts without a grade. The status line gives the number of drafts left. The same commands are in the Glyph menu.
- A font's own context file can be named `CONTEXT.md`: the plain name `context.md` is read in any case.
- Thickness overlay in the Curves section: the local thickness field of the ink (Hildebrand and Rüegsegger), filled as a smooth gradient on the warm end of the theme's mark ramp around the glyph's median thickness.
  `RUNEBENDER_VIEW=thickness` turns it on in a headless capture.

- Proof samples from the project: the proof view reads the `sample` tables of `sources/proof-samples.toml`, the file of the Font.Garden web proof, and offers the samples for the script of the glyph.
  The default samples cover Latin, Hebrew, and Arabic, each with a spacing sample of the glyph in its own script.
- A Proof section in the editor panel shows the open glyph in a sample of its script, shaped from the live outline as you edit.
- Generate Joining in the Features section writes the Arabic `isol`, `fina`, `medi`, `init` and `rlig` features from the glyph names, such as `beh-ar.init` and `lam_alef-ar.fina`, into the feature draft for review.
  The code goes in one delimited block of `features.fea`, which a second run replaces; a feature that the file already defines is kept and named in the status line.
  `runebender features --joining` does the same from the command line.
- The same block holds `ccmp` decompositions for Arabic letters whose glyph is empty while the font has their skeleton and marks, such as `teh-ar` from `behDotless-ar` and `twodotshorizontalabove-ar`.
  The parts come from the `com.runebender.compose` recipe of the glyph, or from a table of the Arabic, Persian and Urdu letters in `assets/data/arabic-skeletons.toml`, and the marks attach through the anchors of the font.
- Quranic and Arabic proof samples: the basmala, the pause marks, end of ayah with Arabic-Indic and Extended Arabic-Indic digits, ornate parentheses, rub el hizb and sajdah, the small high and low letters, alef wasla, hamza and madda in precomposed and decomposed spellings, tanween and open tanween with iqlab, stacked marks in both input orders, the Allah and lam-alef ligatures, the marks of U+08D3 to U+08FF, and tatweel with marks.
  Samples for Persian, Urdu and Kurdish letters follow them.
  The optional `covers` and `carriers` keys of a sample list the code points that it tests and the other code points that it uses.
- Joining contexts: for an Arabic letter or mark, the proof samples end with "Joining contexts", which shows the letter isolated, initial, medial and final, then with one mark of each anchor class of the font and with shadda stacks, and "Joining pairs", which joins it to each basic letter.
  A right-joining letter shows only its isolated and final forms.
  View > Joining Contexts shows the contexts in the Proof section and the reading proof.

### Changed

- Glyph categories, mark detection, and bidirectional character classes now use the same Unicode 17 property data as the Google Fonts compiler.
- Source builds require Rust 1.100.1, and Cargo applies a seven-day cooldown when selecting new registry dependency versions.
- Register a checkout’s live MCP server with `runebender mcp --install` or `runebender mcp --install codex` after installing the CLI.
- Large glyph lists render the visible rows, and the browser redraws on animation frames when a widget requests a redraw.

- An ordinary browser Save preserves untouched empty UFO tables and checks for conflicting edits before replacing a file.
- Saving back to Glyphs preserves unrelated drawing metadata and extra package files, and reports when another editor has changed the original.
- Changing a Fontra advance or moving a named anchor preserves the original contour data and unrelated native fields in the glyph.

- A kerning drag in the Text tool skips marks: a drag on the alef of `رَا` edits the pair of reh and alef, in their kerning groups, and the fatha moves with reh.
  The pairs of the metrics card skip marks in the same way.
- The metrics card says "not exported" or "partly exported" for a kerning pair that the font compiler leaves out because its glyphs have mixed direction, such as reh and an Arabic-Indic digit, or reh and a Latin letter.
- Glyphs 3 right-to-left kerning (`kerningRTL`) is read, with the groups of its glyphs as glyphsLib reads them, and edited pairs are written back to it.
  Before, the import dropped it.
- The text line keeps every glyph that shaping gives one character, such as a letter that `ccmp` decomposes into a skeleton and its dots, or a hamza that `ccmp` separates before a lam-alef ligature.
  Before, only the last glyph of such a cluster was drawn.
  A click on the ink of one of the glyphs makes that glyph the one being edited, at its place in the line, and the caret and the selection treat the cluster as one character.
- Every character of the Arabic blocks, and every character that Unicode gives the Arabic script, is shaped in the Arabic run, with the joining type of the Unicode data.
  Arabic-Indic digits inside an Arabic line are shaped left to right with the Arabic script, so their kerning applies as in the exported font.
- A click in an Arabic line with automatic direction places the caret at the nearest edge in right-to-left order.
- The background preview compile no longer fails for the whole font because of one unfinished glyph.
  It removes the contours of a glyph that does not interpolate and an anchor that the default master lacks, and records each change; export still reports the error.
- At a master, text is shaped with layout tables built from the live advances, anchors, kerning and feature code of that master, in the same step as the edit.
  The kerning, mark and cursive attachment lookups come from the feature writers of fontc and go at the `# Automatic Code` comments of the feature file, so their order is that of the exported font.
  No background compile takes part, and a glyph that does not interpolate, or an anchor that one master lacks, does not affect the text.
- The text line follows a drag in the same frame, at a master and between masters: marks follow a dragged anchor on every base in the line, including composites that take the anchor from the dragged glyph, the line follows a dragged advance or sidebearing, and kerning follows a kerning drag.
  The drag and the commit build the layout with the same function, so the line does not move when the pointer is released.
- When an edit moves the glyph being edited in the text line, the canvas moves with it, so the glyph stays at the same place on the screen in left-to-right and right-to-left lines.
- Variable values in the feature code, such as `<anchor (wght=400:360 wght=700:400) 384>`, are read at the displayed location, so a feature file with them no longer stops the layout of the text.
- When the feature code does not compile, text keeps the substitutions of the last feature code that compiled, and advances, anchors and kerning still update.
  The status bar shows the error on one line with its line number.
- A composite glyph without anchors takes the anchors of its components in the compiled font too, not only in the editor.
  Before, an exported font did not attach marks to such a glyph, for example a kasra under a beh built from a dotless beh and a dot.
- Between masters, text is shaped the same way, with advances, anchors and kerning interpolated from the live masters, each glyph and each anchor alone.
  The text outlines are interpolated from the live masters too, and only for the glyphs the text shows.
  A value that cannot be interpolated, such as an anchor that one master lacks, comes from the nearest master, and the status bar names the glyph and the anchor.
  No compiled font supplies positions or outlines to the text line, so moving or deleting points does not move it, and a glyph whose contours do not interpolate changes only that glyph.
  When the feature file does not compile, text keeps the last feature code that compiled, with live values, and the status bar shows the error.
- Purple marks a machine draft that the designer has not reviewed, as in the Font.Garden source repositories.
  The Weight debt block marks installed drafts purple instead of orange, only green glyphs are frozen references, and `flag_glyph` refuses a purple draft.
- The macOS renderer uses a [revision-pinned `block` compatibility fix](https://github.com/vaimeai/rust-block/commit/b88ec0fad1ed2a675bef651e8e23d49b649ba0be) instead of the crates.io 0.1.6 source.
  The private Objective-C class marker is now inhabited, fixing Rust's `uninhabited_static` future-compatibility warning without changing the block API or upgrading Metal/wgpu.
  Production-source review against the published crate found only that marker change and documentation-link formatting; remove the patch when the renderer drops `block` or a compatible upstream release fixes the declaration.
- Glyph grids reuse packed rows and encoding/layout decisions until their cells, metrics or viewport change.
  Painting, scrolling and hit testing share the same cached geometry.
- Initial text compositions insert mapped characters as a batch and shape the completed buffer instead of reshaping every prefix.
  Empty and unmapped input preserve selections, and ordinary single-character editing remains incremental.
- Grid thumbnails and filled piece/neural previews borrow outlines and apply painter transforms rather than copying transformed paths on every repaint.
  Stroke widths and point-marker sizing are unchanged; Label mode skips construction of hidden point and handle geometry.
- Successful, unchanged font shaping no longer invokes the Arabic fallback.
  Repeated shaping preserves compiled ligatures, positioning and absorbed-sort identities instead of overwriting them.
- Feature generation, live measurements, and compiler category inference use fewer temporary allocations without changing their results.
- Background Copy, Swap, Clear and their Undo/Redo use layer-local staging and the shared grouped history instead of whole-document snapshots.
  History retains only touched or consulted layers and any newly created layer container.
  Replay preserves unrelated glyph edits and rejects changed layers, glyph identities, layer ordering or reused containers before publication.
  The Rust background-command APIs return an optional history group and invalidation scope; replay uses `replay_document_edit_history_group`, not source-structure history.
- Component dependency invalidation traverses stored glyphs directly instead of repeatedly searching the glyph list, while retaining canonical layer order.
- Guarded edit checks compare borrowed layer data rather than cloning snapshots; identity and exact metadata conflicts still reject.
- Text compositions share cached outlines and apply placement transforms at paint time.
  Retained proof and specimen paths are drawn without extra transformed copies on every repaint.
- Overview Undo and Redo follow chronological order across geometry and metadata edits, and new edits clear both redo branches.
  Update Metrics and Bake Masks publish all affected glyphs and masters as one guarded, undoable command.
- Disk-graph progress and completion stay with the graph snapshot that started the run.
  Replacing, reopening, or editing that graph cancels obsolete publication without claiming to undo disk effects.
- AI drawing results and acceptance are guarded by document, glyph, source, layer, and revision.
  Switching targets or editing the document discards stale previews instead of offering them to another glyph; training is unaffected.
- Removing a glyph preserves the active surviving tab and updates its editor index after the glyph list shifts.
  Closing every tab for the deleted glyph selects the next surviving tab or clears the deleted session, without leaving stale state in the overview or graph.
- Glyph rename and removal update every source's glyph order and production-name mapping, Designspace substitutions, and supported HOI trajectory references in the same guarded transaction.
  Renaming retains production-name values, rule identities, and unrelated metadata; removal retains empty rules and their conditions.
  Saves persist the changed Designspace as well as its UFO sources.
  Malformed reference metadata, unsupported HOI payloads, and conflicting destination entries reject the edit without changing the document.
- Decomposing components and replacing proposal geometry discard smart values belonging to removed components before projection or saving.
  Proposal installation retains foreground values for surviving component identities, including reordered components.
  Undo restores the original components and values together; source axes, pole selections, and unrelated glyph metadata remain intact.
- Save As detaches Glyphs and Fontra write-back only after successfully publishing the new UFO/Designspace document.
  Later saves cannot overwrite the original foreign input.
- Glyphs and Fontra saves preserve glyphs skipped during import while retaining intentional deletions.
  Fontra component locations and extension data follow component identity through edits and reordering.
  Older foreign working copies without import provenance must reopen the original source before write-back.
  Preserve pending edits with Save As before reopening an older working copy.
- Default graph specimens render built-in pages without implicitly compiling a Rust example.
  Script examples remain available through the explicit add action; existing saved graphs are unchanged.
- MCP installation reports use typed internal fields while retaining their JSON format.
  Headless compilation now lives beside the other font commands, preserving variable-project support and overwrite protection.
- Canonical project import returns typed metadata errors instead of panicking on malformed UFO input.
  Source display names and locations are read-only views maintained by source operations.
  Snapping policy belongs to each edit context rather than process-global font-engine state.
- Geometry regressions exercise canonical document transactions, and ordinary unit tests use repository-owned synthetic fonts.
  Pinned full-font coverage remains available through `--features integration-fonts` and is required in CI.
- CI separates production, auxiliary, and headless checks, audits both Cargo workspaces and browser packages weekly, and checks TOML formatting and spelling.
  Normal browser builds validate dependency pins without rewriting tracked manifests; pin updates are explicit.
- Added a [contributor guide](CONTRIBUTING.md), [worker contract](development/WORKER-CONTRACT.md), and [reproducible engine benchmarks](development/BENCHMARKS.md).

## 0.1.0-alpha.1 — 2026-10-28

[GitHub release](https://github.com/fontgarden/runebender/releases/tag/v0.1.0-alpha.1) · [Full release notes](releases/0.1.0-alpha.1.md)

### Added

- First Developer ID signed and Apple-notarized DMG for Apple Silicon, with a drag-to-Applications installation and bundled editor resources.
- Untitled startup font in the normal glyph grid, with 324 empty Latin Core slots and faint placeholder glyphs.
- Native Before/Working Compare and Toggle modes, plus selectable Waterfall and Text proofs.
- Project-local `reference-fonts/` discovery shared with Virtua's live proof workflow, with consistent family and weight selection.
- Guarded `review_proof` MCP comparison images for agents and local Chat through separately installed Designbot; real Pi image transport was tested.
- Sparkle alpha update checks at launch and through the macOS application menu.

### Changed

- Collapsible sidebar sections, a fixed-size glyph color palette, neutral save status in the top bar, and coordinated grid-dot/point-marker sizing.
- Proof controls, spacing and light/dark appearance follow the native gray interface.
- Versioned GitHub downloads, website installation guidance and a signed alpha update feed are available.

### Validation and limitations

- Exact-source Linux/macOS CI passed; the native local suite passed 1,401 tests with 10 ignored.
- Finder installation and launch were confirmed on Apple Silicon macOS 26.6.2; declared minimum macOS 12.0 has not been tested.
- Full manual editing/save/reopen regression and a real two-version updater installation were deferred by the maintainer and remain outstanding.
- Intel/Windows installers and Cargo/Homebrew registry packages are not included.
- Local AI models, llama-server and Designbot are separate installations; work on copies of important font sources.

## Pre-release development notes (historical)

The following record preserves earlier development history, including intermediate designs that were superseded before alpha.1.
It is not a list of changes waiting for alpha.2 or a definitive description of the shipped package.
Use the dated release notes above for the public feature and support claims.

### Added

- Native launch opens the normal glyph grid with an untitled, empty font.
  New fonts stay in memory until Save or Save As chooses a destination folder.
  An untouched starter can be replaced or closed without a save prompt; edits retain save/discard/cancel protection.
- Chat: the model can ask for proof images of a glyph and its proposal, the
  pair and a difference image with its pixel counts, and sees them when its
  model folder holds a vision projector. The source open in the editor is
  filled into tool calls that leave it out, and a turn may make eight tool
  calls.
- Chat: a `llama-server` in router mode answers with chunked transfer
  encoding, which the chat client now reads, so the shared model server works.
- Edits: a `transform_points` that chooses points but gives no move is
  refused with a worked example, instead of recording a proposal that
  changes nothing.
- Measure tool: a drag lays a ruler across the glyph, cut and labeled where it crosses the outline, with its length and angle at the end.
  Shift holds it to 45 degree steps, ends snap to points, and a click or Escape clears it.
  With no ruler, a line through the pointer measures the margins, stems and counters across the advance, or vertically with Option held.
  Picking the tool no longer turns on the handle and segment labels, which stay in the Measure section.
- Chat: a Talk button records a spoken request through a local whisper.cpp model and puts the words in the text field.
- Proof view: a button at the foot of the editor swaps the canvas for a
  proof of the open glyph. It shows the current drawing and the proposal
  waiting for it side by side at one scale, and both in running text at
  three reading sizes, with Install and Discard at hand. The text is the
  open composition, or a sample built around the glyph.
- Packaging: `scripts/release/bundle_llama.py` puts a pinned llama.cpp release's
  `llama-server` and libraries into the app bundle, where the editor looks
  first, so a DMG runs the chat without Homebrew.
- Chat: a `model.json` beside a model's GGUF sets the server's thinking,
  context, sampling and chat template values for that model, so each
  family runs with the settings it was published with.
- Chat: every reply is restated for the designer before it is shown. A
  second request, constrained to a schema with no tools, turns the model's
  reply into one or two plain sentences and a detail; a Detail word under
  the answer opens the rest. The model's own reply stays in the history for
  follow-up questions, and is logged beside the restated one. When the
  restating request fails, the reply is shown as it is.
- Design context in three layers, read by agents before they design: the editor's default `type-design` and `font-engineering` files in `assets/context/`, the designer's own `*.context.md` files in `~/.config/runebender/context/` (or `RUNEBENDER_CONTEXT_PATH`), and the font's own `*.context.md` files beside the designspace up to the repository root. A later layer wins where it disagrees. `design_context` returns the files on the live and disk tool surfaces; the Chat panel puts the merged text in the local model's prompt within a budget.
- The Chat panel prints every tool call, its arguments and its result to the terminal, so a wrong call can be read instead of guessed from the model's reply.
- Proposal operations `transform_points` (move or scale a chosen set of points, by index or by a region in font units, handles included) and `adjust_width` (add to the advance), so a request such as "wider by 64" is one short edit instead of a redraw.

- Local macOS application and drag-to-Applications DMG packaging for maintainer testing, with a temporary application icon.
- Live MCP tool `analyze_font`: one audit of a whole source, with counts by mark label, off-grid points, kinks, stem medians per case and missing or incompatible glyphs against every other source, worst offenders named.
- Live MCP tool `analyze_glyph`: stem and bar, ink spans, node continuity, grid fit, mark label, and point-structure compatibility with every other source, with a reason.
- The Chat panel serves a selected GGUF through a supervised `llama-server` child when that binary is found beside the editor, at `RUNEBENDER_LLAMA_SERVER`, or on PATH: loopback only, the model's own chat template for tool calls, thinking off by default, one server kept across turns and stopped with the panel. `font-ml chat` remains the fallback. A chat model folder now needs only a `.gguf`.
- Live MCP tool `flag_glyph`: the agent's needs-eyes flag. Marks a glyph pink and appends a dated reason to its UFO note; refuses green, purple and yellow glyphs and never clears a mark.
- A `triage-font` workflow, served as an MCP prompt and a skill, that runs `analyze_font` and ranks what needs the designer's eyes.
- The editor removes dead live-session sockets left by crashed or killed editors when it starts.
- `analyze_glyph` on the saved-file tool surface too (`runebender agent call analyze_glyph --font`), with compatibility against the other masters of a designspace.
- Chat panel tool set now includes `analyze_glyph`, `analyze_font`, `glyph_inventory`, `editor_context`, `read_kerning` and `specimen`, and the prompt tells the model to quote measured numbers rather than compute them from points. Typing `/review-glyph H` or another workflow name sends that workflow's text.
- `runebender mcp --install` writes the live server, by the binary's absolute path, into Claude Code, Codex, Claude Desktop and Cursor settings; `--dry-run` reports without writing.
- A `runebender` hub skill and prompt with the connection, targeting and safety rules; every skill under `skills/` declares `surface: runebender-live-v1` and the host refuses another surface.
- Live MCP workflows served as prompts (`review-glyph`, `compatibility-check`, `spacing-pass`, `kerning-pass`, `draft-weight`); the same files under `skills/` can be linked into a client's skills folder.

### Changed

- Chat: the DMG build finds a Homebrew `llama-server` when opened from the
  Finder, where PATH does not include Homebrew's folders.
- Chat: the model picker opens as a list of full-width rows, the chosen
  model inverted, in place of the chip that opened it. The conversation
  gives up height first, so the controls stay inside the panel.
- Chat: the conversation is a list that grows up from the field and shows whole cards only; a card the panel cannot show entirely is left out instead of cut by the top edge. The wheel scrolls up through older cards, and a new card keeps the list on its end.
- Chat: the cards take the theme's mark colors, as the glyph grid does: yellow for what the person typed, green for an answer, red for a problem, and a purple-to-pink wash while the model works.
- `propose_edits` on the live surface returns `changes`: for each glyph, the advance, sidebearings, ink width and point count before and after, whether the outline moved, and a warning when the new advance ends inside the outline. The Chat panel shows this account of a proposal as the editor's own note beside the model's answer, and gives each proposal task a time stamp so the same request can run twice.
- Chat: two proposal entries for one glyph are joined into one entry with both operations before the batch is written, instead of being refused as a duplicate.
- Chat: earlier turns keep only what was asked and answered; their tool calls and results no longer ride along in the next request, and the local server's context is 32768 tokens. A request that still exceeds it reads as a plain sentence.
- Chat: a glyph revision the model mistyped in `propose_edits` is replaced by the revision a tool returned for that glyph in the same run, so a 76-character hash no longer has to survive transcription by a small model. A glyph the model never read keeps the stale-revision guard.
- Chat: the local model no longer gets an experiment `branch` parameter to fill with a guess, a layer named `foreground` (or `default`, `public.default`) reads the glyph itself instead of failing, and the prompt tells the model to correct a failed call once before reporting it.

- While the chat model works, its status is the last card in the conversation, with the cards' keyline around a soft yellow-green to blue-green wash that drifts slowly across it. The wash takes the field's lightness in every theme, and the status drops its trailing ellipsis, whose glyph in the UI font read as a smudge.
- Chat errors read as one plain sentence with what to do next, such as "The conversation got longer than the model can hold. Clear the chat and ask again, or ask for a smaller step.", with the original message under it in lighter type for bug reports. One function maps every chat failure to that language. A reply cut off at the context limit now says so, where before it surfaced as a missing finish reason.
- The chat model's context is 16,384 tokens, up from 8,192.
- The working wash runs from green to blue-green.
- Hard shadows on panels, glyph tiles and graph nodes are the shape swept along the offset, not a slid copy. A copy slid down and to the left showed at the top-left corner as a crescent that thickened along the edge beside the keyline; the swept shape is an even band that follows the corner. Geometry tests check the notch is filled and the area matches the sweep.
- Outlined controls, fields and cards draw even corners. Masonry stroked a border at the full corner radius from a centerline half a stroke inside the box, so its corner arcs were not concentric with the box and a sliver of ground showed between fill and border, which read as heavier corners. The pinned xilem fork now strokes at the radius minus half the width and fills to the stroke's centerline.
- A chat turn no longer ends when a tool says no. A rejection, such as a glyph that is not in the font, goes back to the model as the tool's answer, so it can retry or say what it could not find. Before, the turn stopped and the same error printed twice.
- Tools accept a glyph by its character: `U+0035`, `uni0035`, or `5` finds `five`, on the live and disk surfaces.
- `analyze_glyph` reports point counts, total, on-curve, and off-curve, so a model answers "how many off-curve points" from a number. `font_info` reports whole font units as integers, 1024 rather than 1024.0.
- Field placeholders are the text ink at half strength in every theme, so a hint reads as a hint beside typed text. The gray theme's muted step was one shade from the text and the two looked the same.
- While the chat model works, its status ("Measuring a glyph…", "Loading the model…") is a wrapped caption above the field. It had been a bare label in the control row, and a long tool name pushed the whole left column past the dock until the work ended. A layout test now types into the chat field, rebuilds the view, and sets the working status, and fails if the column widens at any of those steps.
- Section headers (Categories, Coordinates, Glyph and the rest) show no hover or press. The hover fill sat inside the group's inset and stopped short of the rules and edges, which read as a mistake. Folding the section is the feedback, and the control tests now assert that a header paints the same in every state.
- Rail panels no longer print their name under the tab strip; the tab icon is the label. The Chat panel opens with a short note on what to do.
- The Chat panel is a column of cards that share the field's keyline: your question on the selection face, the model's answer on the panel face, and a problem on a light red wash in the normal ink. Text in every card starts on the field's text edge. The field grows a line at a time as you type, Return sends, Shift+Return starts a new line, and Escape stops the model. The hint shows only before the first question, Send is disabled while the field is blank, and Return while the model works keeps your text instead of dropping it. One spacing step sets the rhythm between cards, around the field, and to the panel edge.
- The Local AI panel's weight debt block is built from the panel row vocabulary, so its lines wrap at the dock; it had used bare labels that pushed the whole left column wider than the dock, which cut off the buttons and stretched the marks bar. The last legacy row kind is gone from the vocabulary, and a layout test now renders every rail with the marks bar at the dock width and fails on the first widget that leaves it.

- The canonical source repository is now [fontgarden/runebender](https://github.com/fontgarden/runebender).
  Existing GitHub repository links redirect to the new location.
