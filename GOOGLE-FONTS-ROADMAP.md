# Google Fonts Ecosystem Roadmap

This document evaluates Runebender's current readiness as an open-source replacement for Glyphs App and single-designer Fontra workflows in the [Google Fonts](https://googlefonts.github.io/) ecosystem, records Runebender's structural advantages, and plans the work needed to reach full production parity.

Multi-user real-time collaboration (Fontra's server-hosted simultaneous editing model) is explicitly out of scope for this plan.
Single-designer and Git-based team workflows, including large-scale CJKV and complex-script production, are in scope.

## Current Readiness Verdict

As of `9baa3262`, Runebender is **ready for targeted production maintenance, QA, proofing, spacing/kerning passes, and guarded round-trips** on real Google Fonts sources (UFO, Designspace, `sources/config.yaml`, and `.glyphspackage`/`.glyphs`), with `gftools` retained as the release build authority.

Runebender is **not yet a turnkey org-wide replacement** for Glyphs App and Fontra across every Google Fonts authoring workflow.
The core compiler, shaping, QA, and source-preservation engine is strong and already matches `fontc 2.0.1` across 48 independently buildable corpus families and 903/903 shaping samples.
The remaining gaps are concentrated in paired Roman+Italic family workspaces, CJKV variable-component and vertical-metrics authoring UI, `gftools` release-recipe completeness, and high-frequency vector-drawing and kerning-table craft tools.

## Strategic Advantages in the Google Fonts Ecosystem

Runebender is not just a clone of existing font editors.
Its architecture gives Google Fonts and type designers several structural advantages over Glyphs App, Fontra, RoboFont, and FontForge.

### 1. Permissive Licensing (`Apache-2.0 OR MIT`)

- Runebender is dual-licensed under `Apache-2.0 OR MIT`, matching Rust, Fontations, `fontc`, and HarfRust.
- Glyphs App and RoboFont are proprietary, commercial, macOS-only applications.
- Fontra and Counterpunch are `GPL-3.0`, and FontForge is `GPL-3.0`.
- Permissive licensing removes copyleft and per-seat friction for Google internal tooling, corporate workstations, embedded web services, and commercial foundry adoption.

### 2. Native Alignment with the Google Fonts Rust Stack

- Runebender builds directly on the same Rust crates Google Fonts uses in production CI: `fontc 2.0.1`, `fontir 2.0`, `fontbe 2.0`, `fea-rs 2.0`, `harfrust`, `skrifa`, and `write-fonts`.
- Live text shaping, variable preview compilation, and export share this exact pipeline in-process instead of re-implementing simplified shaping or shelling out to a legacy Python `fontmake` / `fontTools` stack.
- Designers catch `fontc` compilation errors, OpenType `STAT` / `OS/2` / `GDEF` issues, and HarfBuzz shaping regressions while editing rather than after pushing to CI.

### 3. Safe Rust and Enterprise Supply-Chain Posture

- The native workspace, `crates/nufo`, `web/`, `web/compat`, and `fuzz/` forbid `unsafe` code (`unsafe_code = "forbid"`).
- End-user installations require no Python runtime, virtual environment, or native extension compiler.
- Both native and browser lockfiles pass `cargo deny` with zero active `RUSTSEC` advisory exceptions.
- Untrusted font inputs are contained: `.fea` `include(...)` directives use confined `openat(..., O_NOFOLLOW | O_NONBLOCK)` resolution with depth, count, and byte caps; Designspace, Fontra, and `gftools` paths reject symlink and directory escapes; local IPC requires peer UID verification and a 256-bit constant-time bearer token; CI actions are SHA-pinned and releases emit SBOMs and attestations.

### 4. One Engine Across Four Surfaces

- One Rust engine (`runebender_core`) drives the native desktop editor (macOS, Linux, Windows), the WebAssembly browser editor, the headless CLI (`runebender`), and the live MCP server.
- Glyphs App is macOS-only, while Fontra splits its logic across a Python backend and a JavaScript frontend.
- Because desktop, browser, CLI, and agent tools share one canonical document model, undo/transaction layer, and compiler, measurements, proofs, and QA reports agree identically across interactive editing, CI pipelines, and AI workflows.

### 5. AI-Native Architecture with Designer-in-the-Loop Verification

- Runebender treats AI agents as first-class collaborators through a built-in MCP server (`runebender mcp --install` for Antigravity and Gemini CLI) and local Gemma 3/4 multimodal supervision via `llama-server` or Ollama.
- Agents do not blindly rewrite font files: they read live unsaved state, inspect multimodal PNG proofs (`proof`, `specimen`, `review_proof`), run `google_fonts_qa`, stage changes as reviewable proposals (`propose_edits`, `experiment_fork`), and require explicit designer approval bound to exact revision digests.
- Closed-loop visual proofing plus `fontspector` QA lets models detect, propose, and verify spacing, kerning, and QA fixes using the same evidence a senior type designer checks.

### 6. Built-In Google Fonts QA and Glyphset Workflows

- Desktop and CLI integrate standalone offline `fontspector` (`runebender qa`, in-editor QA panel, and MCP `google_fonts_qa`), while the browser build lazily loads a WebAssembly `fontspector` worker on demand.
- QA findings remap compiled production glyph names and codepoints back to editable source glyphs so designers can jump directly from a failure to the canvas.
- Bundled Google Fonts glyphsets (`assets/data/gf-glyphsets.json`) and script-specific filters (including Arabic Basic Shapes, Hebrew, and Japanese Hiragana/Katakana/Punctuation) power sidebar coverage counts and Glyphs-style Missing Glyphs generation across all masters in one undoable step.

### 7. Large-Family Performance and Next-Generation OpenType Support

- Release preview snapshots run in ~80 ms and incremental journaled GLIF saves run in ~51 ms at 16,000 glyphs across two masters, with background document I/O and coalesced live previews keeping the UI thread responsive.
- The glyph grid caches caption metrics across full 65k-glyph CJK inventories without thrashing.
- Runebender already compiles bipolar, intermediate, and conditional OpenType `VARC` (Variable Components) tables, authored vertical CJK metrics (`vhea`/`vmtx`/`VORG`), and higher-order interpolation (`HOI`) trajectories.

### 8. Lossless Multi-Format Interoperability

- Runebender edits UFO, Designspace, `sources/config.yaml` (`gftools`), Fontra, and guarded `.glyphs`/`.glyphspackage` sources (with private cached working copies, master background layers, metrics keys, and derived `STAT` tables).
- Google Fonts can adopt Runebender incrementally on existing `.glyphs` and UFO repositories without forcing a risky one-way format migration.

## Roadmap to Full Google Fonts Production Replacement

The phases below prioritize the highest-impact gaps for real-world type design and Google Fonts engineering workflows.

### Phase 1: Paired Families, Corpus Closure, and `gftools` Export Parity

Goal: Make Runebender dependable for complete multi-source Google Fonts families (especially paired Roman + Italic variable families) from edit to PR submission.

- **Paired Roman + Italic workspace**: Support opening all sources listed in `sources/config.yaml` together in one family workspace, with side-by-side Roman/Italic proofing, shared family `STAT` validation against `axisregistry`, and coordinated family-level export.
- **Complete `gftools` release parity**: Expand native `runebender export --config` to cover or cleanly bridge `stat` blocks, `includeSubsets`, `autohintTTF`, `buildOTF` (CFF/CFF2), and Google Fonts packaging metadata (`METADATA.pb`, `DESCRIPTION.en_us.html`, `FONTLOG.txt`) checks.
- **50-family corpus re-baseline and expansion**: Re-run `scripts/font_corpus.py` on `fontc 2.0.1` + native `STAT` to update [docs/guides/GOOGLE-FONTS-CORPUS.md](docs/guides/GOOGLE-FONTS-CORPUS.md) (confirming Rubik and Readex Pro STAT parity), resolve or document the `Bodoni Moda` tabular kerning check difference, and expand the corpus with paired Roman+Italic families and CJK/Kana sources.
- **Glyphs App interoperability suite**: Add automated round-trip checks verifying Glyphs 2/3 custom parameters, corner/cap components, smart components, and clean reopening in Glyphs App without noisy diffs.

### Phase 2: CJKV and Complex-Script Authoring Parity (Fontra-Class Capabilities)

Goal: Make Runebender a genuinely strong editor for Japanese Kana/Kanji, Chinese, Korean, Arabic, Indic, and Southeast Asian typefaces without needing Fontra for CJK scale or variable components.

- **Variable / Smart Components authoring UI**: Expose local component axes, intermediate component layers, and live `VARC` preview/editing directly in the glyph canvas and inspector (building on the existing `runebender compile --varc` engine) for CJK radicals, Hangul jamo, and Kana strokes.
- **Vertical CJKV canvas and inspector editing**: Add inspector fields and interactive canvas handles for `verticalAdvance` (`vmtx`) and `verticalOrigin` (`VORG`/`vhea`), toggleable `vert`/`vrt2` vertical proofing strips, em-box and ideographic character face (ICF) reference guides, and `palt`/`vpal`/`halt` proportional-kana proofing.
- **Japanese Kana and CJK workflow helpers**: Extend the new Hiragana/Katakana/Punctuation filters with JIS / Adobe-Japan1-0 / GF CJK subsets, one-click dakuten/handakuten composite assembly (for example deriving `ga-hira` from `ka-hira` + voiced mark anchors), and `*.vert` vertical alternate generation.
- **Broader OpenType auto-feature generators**: Extend the existing `mark`/`mkmk` and Arabic joining feature generators with reviewable generators for `locl`, `liga`, `calt`, `case`, `tnum`/`pnum`, `vert`, and `kern` group validation.

### Phase 3: Daily-Driver Type Design Craft

Goal: Close the everyday drawing, spacing, kerning, and master-management ergonomics gap with Glyphs App so designers do not reach back for Glyphs during long drawing sessions.

- **Vector drawing and interpolation craft**: Add live offset curve / stroke expansion, interpolated nudge (proportion-preserving point movement), knife/slice tool, live measurement/stem-thickness ruler, curvature harmonization, and visual interpolation-compatibility indicators (start points, contour indices, and winding direction across masters).
- **Kerning table and metrics-key power tools**: Add a dedicated kerning-pairs and group-exceptions inspector (highlighting class-vs-glyph conflicts and unused pairs), full Glyphs metrics-key syntax (`==` master-local keys, `@group` expressions, live dependency tracking), and customizable proofing presets in Text mode (waterfall, spacing strings, multi-script test sheets).
- **Visual Designspace and axis management**: Add UI to add, remove, and reorder masters and axes, edit `avar`/`avar2` axis mappings visually, author Designspace `<rules>` (bracket layers and conditional substitutions), and inspect named instances and derived `STAT` labels live.
- **Hinting and technical zones**: Render PostScript alignment zones (`BlueValues`/`OtherBlues`) as subtle bands on the edit canvas with editable inspector fields, standard stems (`StdHW`/`StdVW`), and `gasp` / hint preservation indicators.

### Phase 4: Scaled AI-Native Production Workflows

Goal: Turn Runebender's AI-native foundation into a measurable productivity multiplier for Google Fonts production and script expansion.

- **Batch agent review queue**: Scale the single-glyph Agent Proof review flow to multi-glyph review queues (for example 50 spacing adjustments or a full Hiragana/Katakana draft batch) with fast keyboard accept, tweak, and reject controls across weights.
- **Closed-loop QA remediation**: Add a guided "Fix with Agent" action on `fontspector` findings (collinear vectors, contour compatibility, anchor placement, `STAT` naming, vertical metrics) that stages a proposal, renders a proof, and re-runs `fontspector` before asking the designer to apply.
- **Script-expansion workflows**: Ship structured skills and MCP recipes for extending an existing Latin family (such as Virtua Grotesk) into Hiragana, Katakana, Cyrillic, Greek, or Arabic while preserving stem weight, optical balance, and master compatibility.

### Phase 5: Distribution, Scripting, and Browser Parity

Goal: Make Runebender effortless to deploy across Google Fonts contributors on every OS and in the browser.

- **Cross-platform release maturity**: Verify signed native builds and installers across macOS, Linux, and Windows, and complete interrupted multi-master save recovery on Windows.
- **Sandboxed scripting and filter extensibility**: Provide a clean, sandboxed scripting or filter API (for example Wasm/Rhai or MCP-backed reusable scripts) so type engineers can port everyday Glyphs/RoboFont batch scripts without reintroducing a Python runtime requirement.
- **Browser parity and designer trials**: Complete browser persistence, accessibility, and WebGPU/Vello stability checks, then qualify the full workflow through real designer trials on paired Roman+Italic, Arabic/Indic, and CJK/Kana families.

## Tracking and Related Guides

- [Google tools for font development](docs/guides/GOOGLE-ECOSYSTEM.md)
- [Prepare a Google Fonts family](docs/guides/GOOGLE-FONTS.md)
- [Google Fonts compatibility baseline](docs/guides/GOOGLE-FONTS-CORPUS.md)
- [Why Runebender](docs/design-notes/why-runebender.md)
- [Engineering backlog](docs/BACKLOG.md)
