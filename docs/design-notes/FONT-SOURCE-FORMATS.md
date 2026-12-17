# Font source formats for the OpenType and AI era

Last updated: 2026-12-17.
Status: Research and pre-specification architecture study (hold all implementation until architectural open areas below are resolved).
Long-term goal: Finalize this architecture, write the `v0.1` specification, build prototype example fonts (including HOI and dormant-font maintenance showcases), and integrate support into Runebender ahead of the January 7, 2027 Google Fonts demo.

This document audits existing font source formats, evaluates whether `.fontra` repeats the ecosystem lock-in mistakes of `.glyphs`, checks our own blind spots, and works through the foundational design of an editor-agnostic OpenType source format built for:

1. **Git collaboration without file-count extremes** (finding the right middle ground between 1 monolithic `.glyphs` file and 5,000 to 450,000 per-glyph / per-master files).
2. **Post-"master" OpenType variable fonts and first-class Higher-Order Interpolation (HOI)** (continuous and sparse variation fields, parametric axes, `avar` v2, `VARC`, non-linear curved point trajectories, and topological switching).
3. **Pure editor-free AI workflows as well as full GUI font editors** (enabling developers and designers to build variable web fonts directly inside harnesses like Google Antigravity and `agy` without ever opening a desktop font editor, while remaining first-class in [Runebender](https://runebender.org/) and other tools).
4. **2036-scale data engineering and AI training** (querying, transforming, and training foundation models across 100,000+ multi-script font sources).
5. **Google Fonts' long-term migration off `.glyphs`** (clearing the practical engineering gates required for Google Fonts to adopt this as its archival source standard).

---

## Accepted architectural decisions

As we resolve open questions during planning, we record accepted decisions and their rationale here so they feed directly into the upcoming specification and prototype files:

1. **Shard sizing and package granularity (Accepted 2026-12-17):**
   Use top-level separation of concerns (`font.json`, `axes.json`, `design.json`, `features/`, `kerning/`) paired with **deterministic Script / Unicode Block Sharding of roughly 50 to 200 glyphs per `.json` shard** (~12 to 30 files total for typical Latin and multi-script families; ~200 files for 65,535-glyph CJK).
   We will validate this baseline empirically once we build prototype source files and tune shard boundaries from real Git and harness measurements.
   For small pure-AI projects and zero-ceremony bootstrapping, also support a 100% schema-isomorphic **Single-File Quickstart Profile (`Family.ofs.json`)** that splits losslessly into a sharded directory when a project grows.
2. **Whole-family workspace packaging, including Upright + Italic together (Accepted 2026-12-17):**
   Keep coordinated styles of a family (such as Upright and Italic) **together inside a single unified family workspace (`Family.ofs/`)**, sharing family-level metadata, `STAT` axis definitions, `design.json` physical tokens, feature recipes, and proofs while maintaining distinct topological origins for Upright and Italic sub-spaces.
   *Rationale:* Retires Google Fonts' error-prone external `sources/config.yaml` glue, enables better paired Upright/Italic UX in font editors, and gives AI agents complete cross-style family context in one place.

---

## Strategic context and priority focus (January 7, 2027 Google Fonts review)

Following initial discussion with Dave Crossland, we have a 1-hour Google Fonts session scheduled for **January 7, 2027** to demonstrate Runebender and pitch this format as a long-term open migration target when Google Fonts moves off `.glyphs`.
Google highlighted two areas of acute interest that must serve as primary design anchors for this specification:

1. **First-class Higher-Order Interpolation (HOI):** Pushing OpenType variable fonts beyond rigid linear interpolation with clean authoring, stable node correspondence, and clean `avar` v2 / `gvar` compilation.
2. **Long-term data engineering for unmaintained production font sources:** Safely archiving, querying, hotfixing, and extending the 1,500+ font families served live on Google Fonts whose original authors or upstream repositories are no longer actively maintaining them.

**Discipline rule:** Keep all architectural research, edge-case analysis, and schema decisions inside this document first; do not start writing format crates or editor wiring until the pre-implementation research agenda at the bottom of this document is settled.

---

## Why revisit font source formats now?

For the last fifteen years, font source formats assumed that almost every typeface would be drawn manually inside one of three desktop applications: Glyphs, RoboFont, or FontLab.
That assumption is breaking down for four structural reasons:

1. **Software creation costs are collapsing.**
   AI-assisted engineering makes it practical for foundries, script specialists, and individual type designers to build custom editors, parametric generators, QA linters, and domain-specific pipelines.
2. **Many creators now build fonts with pure AI harnesses and zero traditional font editor.**
   Creative developers, web designers, and AI engineers increasingly spin up variable fonts for web showcases, kinetic typography, branding, and custom UIs directly from terminal/IDE harnesses like Antigravity (`agy`) paired with live HTML/CSS browser previews (see modern web variable-font showcases such as [Mittel Grotesk on Codrops](https://tympanus.net/codrops/2026/12/17/mittel-grotesk-variable-font/)).
3. **Professional type design is becoming a hybrid human-agent loop.**
   In workflows built around MCP servers, headless Rust CLIs, and multi-agent swarms, source files are read and mutated concurrently by GUI editors, compilers (`fontc`), linters (`fontspector`), deterministic geometry scripts, and multimodal Gemini models.
4. **Font collections are becoming large-scale machine-learning and data-engineering corpora.**
   Over the next decade (2026–2036), an open font catalog like Google Fonts will evolve from ~2,000 mostly manual repositories into a verifiable data commons of tens of thousands of multi-axis, pan-Unicode variable families continuously audited, extended, and trained upon by AI systems.

In an ecosystem built around the SIL Open Font License (OFL) and Google Fonts, coupling source repositories to a single proprietary or single-application format creates severe long-term data-engineering debt.
See the background discussion in [googlefonts-project-template#64](https://github.com/googlefonts/googlefonts-project-template/issues/64).

---

## Audit of current font source formats

Runebender already maintains production adapters for UFO and DesignSpace ([`ufo.rs`](../../crates/runebender_core/src/formats/ufo.rs)), Glyphs 2/3 and `.glyphspackage` ([`glyphs_import.rs`](../../crates/runebender_core/src/formats/glyphs_import.rs), [`glyphs_export.rs`](../../crates/runebender_core/src/formats/glyphs_export.rs)), Fontra `.fontra` folders ([`fontra.rs`](../../crates/runebender_core/src/formats/fontra.rs)), and Python Babelfont packages ([`babelfont_import.rs`](../../crates/runebender_core/src/formats/babelfont_import.rs)).
Maintaining roughly 420 KB of format-conversion Rust code gives us concrete evidence of where each format succeeds and fails.

### 1. UFO 3 and `.designspace` (DesignSpace 5)

[Unified Font Object (UFO)](https://unifiedfontobject.org/) got the philosophical foundation right.
It separated the file specification from any single vendor, prioritized archival longevity, used plain text, and avoided binary opacity.

However, UFO 3 plus [`.designspace`](https://robofont.com/documentation/tutorials/creating-designspace-files/) breaks down on modern variable OpenType production, Git ergonomics, HOI, and AI workflows:

- **Master-major filesystem explosion.**
  UFO organizes directories by master (`Thin.ufo/glyphs/a.glif`, `Regular.ufo/glyphs/a.glif`, `Black.ufo/glyphs/a.glif`) rather than by glyph or block.
  An 18-master variable family with 3,000 glyphs explodes into 54,000+ `.glif` files across 18 folders, and a 7-master CJK project exceeds 450,000 files.
- **Trapped in the 1990s "full master" mental model.**
  UFO assumes a variable font is a stack of complete static fonts glued together afterward by an external `.designspace` XML file.
  Sparse intermediate shapes, parametric under-the-hood axes, glyph-local `VARC` axes, Higher-Order Interpolation (HOI), and `avar2` fences fit awkwardly or require generating fake "control master" `.ufo` folders full of non-glyph spaghetti geometry.
- **Non-interpolatable 2x3 affine component matrices.**
  Standard UFO `<component>` tags store raw 6-float affine matrices (`xScale`, `xyScale`, `yxScale`, `yScale`, `xOffset`, `yOffset`).
  Linearly interpolating affine matrices across masters shears and collapses rotated components, forcing variable-component support into private `<lib>` extensions such as `com.black-foundry.variable-components`.
- **Vendor lock-in smuggled back through `lib.plist`.**
  Because UFO intentionally left high-level design intent unstandardized (such as linked metrics formulas like `=H`, smart-component poles, export suppression, and automatic OpenType feature generation), real-world UFO repositories accumulated mutually incompatible private keys (`com.schriftgestaltung.*`, `com.typemytype.robofont.*`, `com.github.googlei18n.ufo2ft.*`).
- **XML verbosity and the `.glif` cyclic contour trap.**
  XML property lists consume roughly 15–18 LLM tokens per contour point, require dozens of boilerplate XML files just to bootstrap a hello-world variable font from an AI CLI, and store the incoming off-curve handles for point `0` at the *very end* of closed cubic contours.

### 2. `.glyphs` and `.glyphspackage`

[Glyphs](https://glyphsapp.com/) overtook UFO in Google Fonts repositories not merely through lock-in, but because its data model matched how type designers work on multi-master families.
It grouped all layers of a glyph together and made metrics keys, smart components, and automatic OpenType feature generation effortless.

For Google Fonts, the OFL ecosystem, and editor-free AI workflows, however, `.glyphs` and `.glyphspackage` have become a strategic liability:

- **Single-vendor proprietary governance.**
  The format belongs to a closed-source, $300, macOS-only application outside the control of Google Fonts or the open-source community.
- **Undocumented compiler semantics.**
  There is no formal specification defining how `.glyphs` parameters lower to OpenType tables.
  Open-source compilers ([`glyphsLib`](https://github.com/googlefonts/glyphsLib), `fontc`'s `glyphs2fontir`, and Runebender's 284 KB Glyphs codec) must continually reverse-engineer undocumented behaviors of the macOS binary.
- **Extreme Git anti-patterns at both ends.**
  Monolithic `.glyphs` files pack 40+ MB of NeXTSTEP ASCII plist text into a single file, meaning a 1-field font-info edit touches the same file as every outline edit and crashes GitHub PR diffs.
  Meanwhile, `.glyphspackage` swings to thousands of tiny `glyphs/*.glyph` files with case-mangled filenames (`A_.glyph`), while retaining the exact same proprietary NeXTSTEP plist syntax and undocumented semantics.

### 3. `.fontra` (Fontra's folder format)

[Fontra](https://fontra.xyz/) introduced the `.fontra` directory format to address variable and CJK editing.
Based on Fontra's `fontra/backends/fontra.py` implementation and Runebender's [`fontra.rs`](../../crates/runebender_core/src/formats/fontra.rs) adapter, a `.fontra` directory contains `font-data.json`, `glyph-info.csv` (semicolon-delimited), `kerning.csv` (multi-section state-machine semicolon CSV with Python `\r\n` CRLF line endings), `features.txt`, and thousands of per-glyph `glyphs/<escaped-name>.json` files written with `json.dumps(indent=0)`.

#### What `.fontra` got right

1. **Variable-first glyph grouping (`VariableGlyph`).**
   Fontra ditched UFO's master-folder split, storing font-level and glyph-local variation sources together per glyph.
2. **Decomposed transforms and `VARC` readiness.**
   Components use explicit translation, rotation, scale, skew, transform center, and axis `location` maps that lower cleanly to OpenType `VARC` ([`varc.rs`](../../crates/runebender_core/src/font/compiler/varc.rs)).

#### Where `.fontra` repeats the `.glyphs` mistake (and falls short of an ideal architecture)

1. **No independent specification or multi-editor governance.**
   Despite Just van Rossum having co-created UFO, `.fontra` has no standalone versioned specification; its definition is whatever Fontra's `GPL-3.0` Python backend serializes from its internal WebSocket protocol objects.
2. **Silent schema drift has already broken external Rust tools.**
   Schema drift in Fontra's internal JSON (`contours` point objects to `PackedPath` flat arrays, kerning layout, and source locations) broke `babelfont-rs 0.2.6`'s Fontra loader, forcing Runebender to maintain 2,236 lines of clean-room Rust in [`fontra.rs`](../../crates/runebender_core/src/formats/fontra.rs).
3. **WebSocket wire compression leaked onto disk (`PackedPath`).**
   Splitting outlines across parallel numeric arrays (`coordinates` of length $2N$, bitmask `pointTypes` of length $N$, and `contourInfo` end indices) shrinks WebSocket messages, **but is toxic for humans, Git merges, ML tokenization, and LLM edits**, where a single point insertion shifts every subsequent index and risks array desynchronization.
4. **Still suffers from the 1-file-per-glyph filesystem trap and lacks native HOI.**
   A 3,000-glyph family still creates 3,000+ tiny files (`A^G.json` case-escaping, truncated GitHub directory views, and 65,000-file CJK repositories), centralizes glyph ordering in a conflict-prone `glyph-info.csv`, and still has no native Higher-Order Interpolation trajectory schema.
5. **Mixed ad-hoc sub-formats and `GPL-3.0` branding.**
   Mixing unindented JSON, stateful CRLF semicolon CSVs, and `.fea` under the `.fontra` application name makes every non-Fontra tool a second-class reverse-engineering consumer.

### 4. Other ecosystem efforts: Babelfont (`NFSF`), `fontir`, and `NUFO`

- **Simon Cozens's Babelfont / NFSF ("New Font Source Format").**
  [`babelfont-rs`](https://github.com/simoncozens/babelfont-rs) began with an experimental universal JSON/directory serialization (`nfsf.py` / `.babelfont`).
  It proves the value of a unified Rust data model, though `.babelfont` today functions primarily as a `serde` serialization of an evolving Rust crate rather than a stabilized, canonically formatted archival specification with `VARC`, HOI trajectories, or block-sharded Git ergonomics.
- **Google Fonts' `fontir` (inside `fontc`).**
  `fontir` is the normalized Rust intermediate representation shared by `ufo2fontir`, `glyphs2fontir`, and `fontra2fontir`.
  It is the ideal *compiler target*, not an authoring source format, because it intentionally discards authoring-only data (backup layers, guidelines, `construction` recipes, and draft proposals).
- **Runebender's [`nufo`](../../crates/nufo/src/lib.rs).**
  `nufo` stores labeled handwriting and calligraphy training canvases inside a UFO container, showing that AI training provenance and region ownership belong in explicit, typed records rather than ad-hoc comments.

### Side-by-side comparison across formats

| Dimension | UFO 3 + DesignSpace 5 | `.glyphs` / `.glyphspackage` | `.fontra` | **Proposed OpenType + AI Format (`OFS`)** |
| :--- | :--- | :--- | :--- | :--- |
| **Governance & Spec** | Neutral, versioned public spec | Proprietary single-app (macOS) | Coupled to Fontra (`fontra.py`) | Neutral, versioned spec + JSON Schema |
| **Reference License** | Permissive (`norad`, `fontTools`) | Closed-source app + OSS `glyphsLib` | `GPL-3.0` Python backend | `Apache-2.0 OR MIT` Rust + Python + Wasm |
| **File Granularity** | $M \times G$ files (3.6k–458k) | 1 monolith or $G$ files | $G$ files (600–65k) + CSVs | **12–36 block shards** (or 1-file quickstart) |
| **Variation Model** | Static masters + XML glue | Masters + brace/bracket layers | `VariableGlyph` layers | **Variation field: `origin` + sparse samples/deltas** |
| **HOI / Non-Linear** | None (fake gemowespace UFOs) | Fragile 1-axis `nodeAttr.hoi` | None (only `avar2` axis maps) | **Node-ID trajectories -> `avar2` or sampled `gvar`** |
| **Variable Components (`VARC`)** | Private `lib.plist` extension | Proprietary Smart Components | Native decomposed transforms | **Native decomposed transforms + local axes** |
| **Editor-Free AI (`agy`)** | 25+ XML files + Python `venv` | Closed binary / plist syntax | `PackedPath` index fragility | **1-file quickstart, `construction`, `<80ms` Rust CLI** |
| **Dormant Font Safety** | Python bit-rot, no binary lock | Implicit compiler drift | Unversioned schema drift | **Materialized lowering + `production-baseline.json`** |
| **2036 Corpus / ML Scale** | Slow XML syscalls, random winding | Slow `glyphsLib`, `build.py` hooks | Parallel array desync | **Canonical Normal Form + 1:1 Parquet / Arrow** |

---

## Honest blind-spot check

Before finalizing a specification, we must keep six hard truths front and center:

1. **The "fourth editor-specific format" trap (XKCD #927).**
   If only Runebender uses a format, or if it carries Runebender's branding, the industry will treat it as `.runebender`.
   It must have a vendor-neutral name, a standalone specification, a zero-UI `Apache-2.0 OR MIT` Rust crate (with Python, Node/Wasm, and CLI bindings), and a native `fontc` (`*2fontir`) frontend, so someone who **never uses Runebender** gets just as much value from it.
2. **Designers chose `.glyphs` because UFO refused to standardize design intent.**
   Metrics formulas (`=H`), variable/smart components, conditional substitutions, HOI trajectories, and automatic feature recipes cannot be punted to opaque `lib` dictionaries; they must be first-class schema citizens with **100% deterministic, formally specified lowering rules**.
3. **1 file per glyph is NOT the Git sweet spot.**
   Testing 3,000 to 65,000 glyphs against GitHub PRs, APFS/NTFS 4 KB block overhead, case-insensitive OS filenames, and Wasm loaders shows that 1 file per glyph is nearly as problematic at scale as 1 monolithic file.
4. **"Masters" are an authoring shortcut, not the underlying reality of OpenType variable fonts.**
   In an 8-axis or 12-axis variable font (`wght`, `wdth`, `opsz`, `GRAD`, `slnt`, plus parametric axes `XOPQ`, `YOPQ`, `XTRA` and glyph-local `VARC` axes), requiring "full masters" causes an $O(2^d)$ combinatorial explosion.
5. **Pure-AI creators will abandon any format that requires 20 XML files or manual Bézier calculus just to get a `.woff2` on a webpage.**
   If a developer in Antigravity (`agy`) cannot go from an idea to a valid, QA-checked variable `.woff2` and live HTML specimen in under two minutes with zero Python dependency hell and zero GUI editor installed, they will hack together throwaway SVG-to-TTF scripts instead.
6. **Google Fonts will not migrate 1,500+ `.glyphs` repositories on ideology alone.**
   Google Fonts will migrate only when an open format proves **automated binary-equivalent migration (`glyphs -> new format -> fontc` matching HarfBuzz shaping and Fontspector QA)**, unifies Roman + Italic family configuration, and lowers Google's own CI maintenance cost.

---

## Deep architectural pillars

### Pillar 1: The Git granularity sweet spot (Semantic Block Sharding + Single-File Quickstart)

Compare real file counts across existing formats and our accepted block-sharded layout:

| Project scale | `.glyphs` (Monolith) | `.glyphspackage` / `.fontra` (1 file / glyph) | UFO + DesignSpace ($M \times G$ files) | **OFS Block-Sharded Repo** |
| :--- | :--- | :--- | :--- | :--- |
| **Quick Web Showcase** (100 glyphs, 2 axes) | 1 file (~2 MB) | ~105 files | ~410 files | **1 file (`*.ofs.json`) or ~6 files** |
| **Latin + Italic Family** (1,200 glyphs, 6 sources) | 2 files (~24 MB) | ~1,210 files *(GitHub truncates >1k)* | ~7,225 files | **~16 files** (Upright + Italic unified) |
| **Pan-European / Inter** (6,000 glyphs R+I, 18 sources) | 2 files (~95 MB) | ~6,010 files | ~108,100 files | **~36 files** |
| **Full CJK + Latin** (65,535 glyphs, 7 sources) | 1 file (~600 MB, unusable) | ~65,540 files *(syscall & Git storm)* | ~458,750 files *(filesystem collapse)* | **~220 files** (~300 glyphs/shard) |

#### How it works

1. **Strict top-level separation by concern:**
   `font.json` (family metadata, SPDX license, `STAT`), `axes.json` (axes, `avar2`, bookmarks), `design.json` (machine-readable physical tokens), `features/`, and `kerning/` live in separate files.
   Updating font version, copyright, or `STAT` labels is a **5-line GitHub PR** touching only `font.json`, never touching glyph files.
2. **Whole-family workspace (`styles/upright/` and `styles/italic/` sharing one root):**
   Upright and Italic live together in one `.ofs/` package, sharing `font.json`, `STAT`, `design.json`, feature recipes, and family-level proofs while keeping clean, independent glyph shards (`styles/upright/glyphs/latn-ascii.json`, `styles/italic/glyphs/latn-ascii.json`).
3. **Deterministic Script / Unicode Block Shards (~50–200 glyphs per `.json` file):**
   - **Zero `A_.glif` or `A^G.json` filename mangling:** Because `"A"` and `"a"` are JSON keys inside `latn-ascii.json` (and shard filenames are pure lowercase ASCII), macOS and Windows case-insensitive filesystems never collide.
   - **Zero central `contents.plist` or `glyph-info.csv` merge bottleneck:** Every glyph object is self-contained; adding Hiragana (`hrkt-hiragana.json`) in one branch and Arabic (`arab-base.json`) in another branch has zero shared manifest to conflict on.
   - **Clean Git merges + optional structural key merge driver:** Standard Git 3-way line merge cleanly merges edits to separated glyphs (and even different variation samples within the same glyph), while `ofs git-merge-driver` resolves concurrent adjacent glyph insertions in the same shard with **0% spurious conflicts**.
4. **Single-File Quickstart Profile (`MittelGrotesk.ofs.json`):**
   For small (<250-glyph) pure-AI or web-showcase projects, the entire directory structure can live inline in a single valid JSON file (`MittelGrotesk.ofs.json`) and expand losslessly via `ofs split` into a sharded folder whenever the creator wants multi-person Git collaboration.

---

### Pillar 2: Post-"master" variable fonts & world-class Higher-Order Interpolation (HOI)

#### Why "masters" are the wrong foundation

In OpenType 1.9 and the Boring Expansion specifications ([`avar`](https://learn.microsoft.com/en-us/typography/opentype/spec/avar), `gvar`, `HVAR`, `MVAR`, `VARC`, `FeatureVariations`), **compiled OpenType fonts do not have "masters"**.
Requiring full-font masters across $d$ axes causes an $O(2^d)$ explosion ($2^{12} = 4,096$ corners on a 12-axis parametric font like Roboto Flex or Amstelvar).

Instead, OFS models each style (`upright`, `italic`) as a **continuous and sparse variation field**:
- **Named Bookmarks (`@regular`, `@bold`, `@opsz144`):** Optional named coordinates in `axes.json`.
  In a traditional 2-weight font, bookmarks marked `"coverage": "full"` give GUI users the exact familiar "Master" sidebar experience without restricting 12-axis parametric designs.
- **`origin` + arbitrary sparse `samples` + node-ID `deltas`:**
  Every glyph defines one canonical `origin` topology at the default location plus only the variation `samples` that specific glyph needs, either as full geometry or as **node-ID sparse `deltas`** (`"deltas": {"nodes": {"eye.eye_left": [0, -16]}}`) with an explicit `support` tent, ending the stale duplicate brace-layer problem forever.
- **Native `VARC` decomposed variable components and inline topological `variants`:**
  Glyph-local axes, 8-parameter decomposed transforms, and conditional topology switches (such as `dollar` switching from double-bar to open-bar at heavy weights via `GSUB` `FeatureVariations` / `VARC`) live directly inside the glyph record.

---

#### Deep dive: Making OFS the definitive OpenType source format for Higher-Order Interpolation (HOI)

In standard linear variable fonts, every outline node travels along a **straight line** between variation samples.
As [Underware's pioneering HOI case studies](https://underware.nl/case-studies/hoi/) (*Font Fiction*, *Zeitung*, *Grammato*), the [TypeDrawers #3540 NLI/HOI engineering discussion](https://typedrawers.com/discussion/3540/non-linear-or-higher-order-interpolation-hoi), the [Glyphs HOI Handbook](https://handbook.glyphsapp.com/higher-order-interpolation/), [Google Fonts' `how2avar2` HOI guide](https://googlefonts.github.io/how2avar2/docs/higher-order-interpolation/), and Runebender's own [`HOI-RESEARCH-PLAN.md`](HOI-RESEARCH-PLAN.md) demonstrate, **straight-line node travel breaks down whenever shapes rotate, swing, write calligraphically, or redistribute counter volume**:
- A stem rotating by $90^\circ$ under linear point interpolation shrinks by $29.3\%$ ($\cos 45^\circ = \frac{\sqrt{2}}{2}$) at the midpoint!
- Opening an aperture, morphing terminals, or animating stroke writing requires nodes to travel along **curved spatial trajectories** with controlled **acceleration/timing**.

##### Why every existing source format handles HOI poorly

1. **UFO + DesignSpace ("Gemowespace" spaghetti masters):**
   Has zero native trajectory representation.
   Designers and scripts must fabricate duplicated fake axes (`WGHT_A`, `WGHT_B`, `WGHT_C`) and fake "off-curve control `.ufo` masters" whose `.glif` files contain exploded Bernstein control polygons rather than valid letterforms, ruining normal editing, proofing, and QA linters.
2. **Glyphs 4 (`nodeAttr.hoi`):**
   Stores single-axis relative trajectory attributes (`ip` intermediate point, `rc`/`rd` rotation center, `tl`/`tu`/`al`/`au` time/amplitude) indexed by fragile point order on the lower master layer, with documented export limitations on multi-axis designspaces and no clean separation between authoring semantics and OpenType `avar` v2 versus sampled `gvar` lowering.
3. **Fontra (`.fontra`):**
   Supports `avar2` axis mappings, but still lacks a native per-node / per-group HOI trajectory schema.

##### Four distinct mathematical layers separated cleanly in OFS

A rock-solid OpenType source specification must never conflate the four different non-linear mechanisms:

| Layer | Mathematical meaning | Where it lives in OFS | OpenType binary lowering |
| :--- | :--- | :--- | :--- |
| **1. Axis Remapping & Cross-Axis Coupling** | Scalar speed warping $u \mapsto \hat{u}$ or multi-axis coupling/fencing $(u_1, u_2) \mapsto (p_1, p_2, \dots)$ across all glyphs | `axes.json` (`mappings` & `avar2` expressions/tables) | OpenType [`avar` v1 and `avar` v2](https://learn.microsoft.com/en-us/typography/opentype/spec/avar) (`ItemVariationStore` + `DeltaSetIndexMap`) |
| **2. Spatial & Temporal Node Trajectories (HOI)** | Individual nodes (plus connected handles), anchors, or components move along **quadratic, cubic, or circular-arc curves** $\mathbf{B}(s(t))$ across an axis interval | `glyph.trajectories` (bound to stable node/anchor/component IDs, never fragile point indices!) | **Dual deterministic compiler target:** exact `avar2` linked-axis Bernstein polynomials **or** error-bounded ($\varepsilon \le \frac{M}{8n^2}$) sparse `gvar` tents |
| **3. Smooth Pass-Through Target Shapes** | Designer or AI draws an intended intermediate letterform at $t = 0.5$ that the transition must pass *smoothly through* ($C^1/C^2$) rather than bouncing off linearly | `glyph.samples` with `"interpolation": "hoi_pass_through"` | Analytically solved into Bernstein trajectory controls ($C_1 = 2M - \frac{1}{2}(P_0 + P_1)$ for quadratic, or $C^2$ spline across spans) before lowering |
| **4. Anisotropic $(x, y)$ Split Interpolation** | Horizontal and vertical coordinates interpolate at independent rates (classic MutatorMath / optical compensation) | `axes.json` (`avar2` X/Y parametric split) or trajectory `easing_x` / `easing_y` | `avar2` coupled axes or 2D `gvar` delta decomposition |

##### Concrete OFS HOI schema design

In OFS, authoring stays **100% clean on the real user axis** (never polluting `axes.json` or glyph samples with fake twin axes or exploded control masters):

```json
"trajectories": [
  {
    "id": "bowl_swing",
    "axis": "wght",
    "span": ["@regular", "@bold"],
    "support": {"wdth": [75, 100, 125]},
    "targets": ["outer.right", "outer.top"],
    "handle_policy": "follow_node",
    "curve": {
      "kind": "cubic_bezier",
      "controls": {
        "outer.right": [[536, 210], [552, 238]],
        "outer.top":   [[284, 536], [292, 532]]
      }
    },
    "timing": {"kind": "cubic_1d", "p1": [0.42, 0.0], "p2": [0.58, 1.0]},
    "join_lower": "g1_smooth"
  },
  {
    "id": "dial_rotate",
    "axis": "ROT1",
    "span": [0, 90],
    "targets": ["arm.*"],
    "handle_policy": "rotate_with_tangent",
    "curve": {
      "kind": "circular_arc",
      "center": [500, 350],
      "direction": "cw"
    }
  }
]
```

Look at why this schema is purpose-built to be the **best HOI representation in digital typography**:

1. **Addressed by stable Node IDs and globs (`"outer.right"`, `"arm.*"`), never fragile integer point indices:**
   Inserting a new node elsewhere on `"outer"` never shifts indices or silently corrupts trajectories!
   Optional `endpoint_sha256` guards alert the designer or agent if an endpoint node moved significantly since the trajectory was tuned.
2. **All four human & AI authoring modes are first-class and interconvertible:**
   - `cubic_bezier` / `quadratic_bezier` (explicit spatial control points $C_1, C_2$, matching Runebender's `I` tool and Underware Bernstein math).
   - `relative_chord` (time/amplitude offsets `(t1, a1, t2, a2)` relative to the chord $\vec{P_0 P_1}$, enabling **1:1 lossless import/export of Glyphs 4 `nodeAttr.hoi`** and scale-invariant AI transfers across glyphs!).
   - `circular_arc` (`center` + `direction` + angle, analytically lowered to minimal-error rational-approximating cubic Bernstein segments so rotating strokes never shrink!).
   - `hoi_pass_through` samples (draw the whole glyph counter/join at an intermediate coordinate and let the engine solve the smooth Bernstein spline through it!).
3. **Explicit connected-handle policies (`follow_node` vs. `rotate_with_tangent` vs. `explicit`):**
   Directly encodes Runebender's validated `HOI-RESEARCH-PLAN.md` rule (`follow_node`: off-curve outline handles automatically inherit their parent on-curve node's trajectory displacement) while adding `rotate_with_tangent` so circular-arc rotations rotate a node's Bézier handles seamlessly without kinking!
4. **Multi-axis scoping via `support` tents & non-outline targets:**
   Trajectories carry an optional `support` region on orthogonal axes (`wdth`, `opsz`), and can target `anchors` (`"anchor:top"`) or `VARC` component origins so diacritics never detach from a curving base stem mid-interpolation!
5. **Dual Deterministic OpenType Binary Compilation (`avar2_polynomial` + `sampled_gvar`):**
   - **Exact Polynomial `avar` v2 Lowering (`--hoi-target avar2`):**
     In OpenType `gvar`, multi-axis region scalars multiply ($\prod_i S_i$).
     `ofs2fontir` automatically synthesizes hidden internal companion axes $(t_1, t_2, t_3)$ driven from the user axis $t$ through OpenType [`avar` Version 2](https://learn.microsoft.com/en-us/typography/opentype/spec/avar) (`ItemVariationStore` + `DeltaSetIndexMap`) so $(t_1, t_1 t_2, t_1 t_2 t_3) = (t, t^2, t^3)$, and writes the exact monomial basis deltas:
     $$\Delta_1 = 3(C_1 - P_0), \quad \Delta_2 = 3(P_0 - 2C_1 + C_2), \quad \Delta_3 = -P_0 + 3C_1 - 3C_2 + P_1$$
     into `gvar`.
     Modern engines (HarfBuzz, FreeType, Chrome 148+, CoreText) evaluate the **exact smooth cubic polynomial curve with only 3 delta tuples per trajectory and zero piecewise steps**!
   - **Universal Legacy Fallback (`--hoi-target sampled-gvar`, analytical bound $\varepsilon \le \frac{M}{8n^2}$):**
     For legacy renderers or print/PDF pipelines without `avar` v2 support, the compiler subdivides intervals analytically to guarantee $\le 0.25$ font-unit accuracy using standard OpenType 1.8 glyph-local `gvar` peaks, while leaving the `.ofs` source file completely clean and unbaked!

---

### Pillar 3: Designed for pure editor-free AI workflows (making fonts in Antigravity / `agy` without a font editor)

A growing wave of designers, creative coders, and AI engineers build fonts **without opening Runebender, Glyphs, RoboFont, or Fontra at all**.
They work inside an agentic harness like Google Antigravity (`agy`), Gemini CLI, or VS Code, iterating directly against a live web specimen (the workflow behind rapid modern variable web showcases like [Mittel Grotesk](https://tympanus.net/codrops/2026/12/17/mittel-grotesk-variable-font/)).

If a format only works well when mediated by a heavy GUI editor's live Unix socket, pure-AI creators will bypass it.
OFS is designed so **a developer with nothing installed except `agy`, a browser, and a single standalone `ofs` (or `fontc`) CLI binary has a superpower workflow**:

#### 1. Zero-ceremony single-file bootstrapping (`ofs init` or 1-file `*.ofs.json`)

In UFO, creating a 2-axis variable font from scratch requires generating 4 `.ufo` directories and ~25 interconnected XML plists before compiling a single letter.
In OFS, an Antigravity agent can write a **complete, valid, compilable 2-axis variable font in one single JSON file (`MittelGrotesk.ofs.json`)**:
- 1 `write_file` call creates the axes, `design.json` stem/grid rules, basic glyphs, spacing formulas, and kerning.
- `ofs build MittelGrotesk.ofs.json -o dist/mittel-grotesk.woff2` compiles a production variable `.woff2` in **<80 ms in pure Rust** (zero Python `venv`, zero `pip install fontmake`).
- When the project grows past ~150 glyphs, `ofs split MittelGrotesk.ofs.json -o MittelGrotesk.ofs/` losslessly promotes it into the multi-file Git shard layout.

#### 2. High-level constructive primitives that LLMs speak natively (`construction` -> deterministic `contours`)

Asking an LLM in a terminal to hallucinate raw cubic off-curve coordinates from scratch for 200 glyphs is needlessly hard; LLMs already have deep pretraining fluency in **SVG paths, geometric primitives, centerline stroke skeletons, and modular component composition**.

In OFS, any glyph sample may author geometry via a declarative **`construction`** block that `ofs bake` (or `ofs build`) deterministically lowers into clean, interpolation-compatible, Canonical-Normal-Form cubic `contours`:

- **`svg_path` import/shorthand:** Standard SVG path data (`"d": "M 80 0 L 80 700 L 168 700 L 168 392 ... Z"`) converted deterministically to grid-snapped, extrema-normalized OFS segments with stable node IDs.
- **`primitives` & boolean CSG (`linesweeper` / `kurbo`):** Declarative geometric construction (`union`, `difference`, `intersection` of `rect`, `superellipse`, `ellipse`, `polygon`, `corner_fillet`, `ink_trap`) parameterized by `design.json` tokens (`"$stems.v_stem"`), ideal for geometric, grotesk, display, pixel, and Brutalist web typefaces!
- **`skeleton_stroke` & `hyperbezier`:** Centerline spine paths + stroke width / contrast / nib-angle profiles (or Raphael Levien's hyperbezier splines) lowered analytically to G2-continuous cubic outlines.
- **`varc` parametric assembly:** Building accented Latin, Hangul, Kana dakuten, Arabic rasm + i'jam, or icons from reusable `_part.*` building blocks.

Because `ofs bake` writes the resulting canonical `contours` right beside `construction` (with a `construction_sha256` stamp):
- Pure-AI users can iterate rapidly at the high-level `construction` layer in `agy`,
- Any compiler (`fontc`) can compile `contours` directly without needing every CSG/stroke solver, and
- If the creator later opens the font in `https://runebender.org/wasm-editor/` to hand-tune an optical curve with the Pen tool, the lowered `contours` are already clean, compatible cubic Béziers!

#### 3. Self-contained multimodal feedback & hot-reloading web playground (`ofs check`, `ofs proof`, `ofs serve`)

Without a GUI font editor open, how do Gemini and the human see and verify what they are building?
The standalone `ofs` CLI closes the entire loop from the terminal:

1. **`ofs check --json` (<100 ms deterministic critic):**
   Validates schema, cross-sample node-ID interpolation compatibility, `design.json` grid/stem/overshoot compliance, G1/G2 smooth-join kinks, HOI trajectory bounds, HarfRust shaping assertions, and offline Fontspector rules, returning compact, line- and node-ID-addressed JSON errors tailored for `agy` self-repair turns.
2. **`ofs proof --annotate agent -o proof.png` (Multimodal vision bridge):**
   Renders high-DPI PNG contact sheets, word waterfalls, intermediate axis/HOI frames, curvature combs, and stem-width callouts stamped with exact node IDs (`outer.top`, `eye.eye_left`) so Gemini's multimodal vision inspects its own typography before asking the user.
3. **`ofs serve --specimen` (Instant Codrops-style browser hot-reload):**
   Starts a zero-config localhost dev server that recompiles `.woff2` in memory in <50 ms on every file save and hot-reloads an interactive HTML/CSS variable-font specimen (axis sliders, HOI scrubbers, waterfall sizes, OpenType feature toggles, and A/B diff overlays) in any web browser!
4. **`ofs init --agents` (Zero-plugin harness onboarding):**
   Drops a concise `AGENTS.md` (and `.gemini/skills/`) directly into the font repo explaining the schema, `design.json` rules, and `ofs check` / `ofs proof` loop, so **any** AI harness (`agy`, Gemini CLI, cloud coding agents) becomes an expert font engineer on contact, with zero live MCP setup required.

---

### Pillar 4: Large-scale data engineering & Google Fonts in 2036

By **2036**, an open font commons at Google scale is not 1,800 isolated Git repos maintained manually; it is a **structured, queryable, multi-petabyte typographic data lake of 100,000+ multi-axis, pan-script variable font sources** powering cross-script style harmonization, parametric axis synthesis, and verifiable AI training.

Five data-engineering invariants make OFS ready for 2036 corpus scale:

1. **Lossless 3-Tier Physical Isomorphism (Git JSON <-> Streaming JSONL/`.ofsz` <-> Columnar Apache Parquet / Arrow):**
   The exact same strictly typed logical data model projects losslessly across:
   - **Authoring Tier (`Family.ofs/` sharded JSON or `Family.ofs.json` single-file):** Human- and Git-friendly UTF-8 JSON.
   - **Web / Transport Tier (`Family.ofs.jsonl` or zstd `.ofsz`):** Single-request streaming bundle for serverless Wasm (`https://runebender.org/wasm-editor/`).
   - **2036 Corpus / ML Analytics Tier (`fonts.parquet`, `axes.parquet`, `glyph_samples.parquet`, `trajectories.parquet`, `kerning.parquet` via Apache Arrow):**
     Ingests 100,000+ font families into **BigQuery, DuckDB, Polars, or PyTorch/JAX `Grain` dataloaders** at 10+ GB/s with zero XML or Python plist parsing.
2. **Canonical Contour Normal Form (Tensor-Ready Geometric Invariance):**
   `ofs fmt --canonical` enforces deterministic winding (`ccw` outer, `cw` inner counters with explicit `"parent"` links), deterministic spatial contour ordering, deterministic lowest-extremum start nodes, and dual exact + `1.0`-UPM normalized coordinate views in Arrow/Parquet, collapsing serialization noise so neural networks learn pure typography.
3. **100% Declarative Build Contract (Zero `build.py` Arbitrary Code Execution):**
   Every build rule (`STAT`, `avar2`, HOI compilation mode, `VARC` vs. `glyf`, vertical metrics, feature recipes) is pure typed JSON, allowing 100,000 untrusted repositories to compile hermetically in safe Rust (`fontc`).
4. **Cryptographic Content Hashes and SPDX License Lineage:**
   Mandatory SPDX license identifiers (`"license": "OFL-1.1"`), reserved-name declarations, upstream SHA-256 lineage, and human/agent provenance tags guarantee 100% clean license filtering for AI training datasets.
5. **Embedded RLVR Verifiers (`design.json` + `proofs/`):**
   Machine-checkable physical tolerances and HarfRust shaping assertions turn every font repository into a self-scoring Reinforcement Learning with Verifiable Rewards (RLVR) environment.

---

### Pillar 5: Long-term data engineering for unmaintained and dormant production fonts

For a font service like Google Fonts (`fonts.google.com`), the hardest engineering problem is **not** the 50 families under active designer development; it is the **1,500+ dormant or unmaintained families** commissioned 5 to 15 years ago that are served to millions of websites and Android devices every day.

When the original author has moved on and Google needs to service a dormant font (for example, adding a newly standardized Unicode currency symbol, fixing a shaping regression, upgrading `GF_Latin_Core` to `GF_Latin_Plus`, or recompiling with `fontc`), `.glyphs` and legacy UFO repositories fail in four painful ways:

1. **Bit-rotted build environments and implicit compiler drift.**
   Dormant repositories frequently rely on pinned 2018 Python virtualenvs (`fontmake`, `glyphsLib`, `gftools`, custom `build.py` scripts) that no longer install on current OSes.
   Worse, because `.glyphs` leaves OpenType lowering to *implicit compiler heuristics* (how a specific version of `glyphsLib` or `glyphs2fontir` guesses vertical metrics, decomposes smart/corner filters, orders glyphs, or auto-generates `mark`/`ccmp` features), **recompiling an untouched 8-year-old `.glyphs` file with today's compiler silently mutates hundreds of untouched glyphs and metrics**.
2. **No embedded binary baseline lock (high risk of web layout reflow).**
   Changing `OS/2` or `hhea` line metrics by even 2 units, or shifting existing advance widths, breaks text reflow across millions of live web pages.
   Legacy source formats carry no cryptographic or behavioral record of the currently served production `.ttf` contract.
3. **Lost design DNA ("archaeology without the author").**
   Neither a newly assigned human contractor nor an AI agent has machine-readable records of the orphaned family's stem weights, overshoot zones, grid modulus, contrast model, or spacing rhythm.
4. **Orphaned binary-only legacy families.**
   Some early 2010–2016 catalog families only have shipped `.ttf` binaries or damaged pre-Glyphs sources, leaving them stranded outside modern source pipelines.

#### Five archival and fleet-maintenance mechanisms built into OFS

1. **Zero-heuristic materialized lowering (15-year rebuild stability).**
   Nothing needed to compile the production OpenType binary is left to unversioned compiler guesswork:
   - Exact vertical metrics (`OS/2.sTypo*`, `OS/2.usWin*`, `hhea.*`), `STAT` entries, `post` names, and Unicode mappings are explicitly materialized in `font.json` and `style.json` during migration.
   - Auto-generated features (`features/recipes.json`) materialize exact `.fea` into `features/generated/*.fea`, and constructive geometry (`construction`) materializes lowered `contours` right beside the recipe.
   - Compiling an untouched `.ofs` repository in 2040 with `fontc` produces **the exact same binary behavior** as compiling it in 2027, with zero Python dependencies.
2. **Embedded Production Baseline Lock (`proofs/production-baseline.json`) for "Surgical Hotfix Mode".**
   When migrating a dormant Google Font, `ofs migrate --capture-served-ttf` snapshots the currently served production `.ttf` contract into `proofs/production-baseline.json`: exact vertical reflow metrics, per-instance Unicode coverage, advance widths, kerning pairs, and HarfRust shaping digests on corpus text.
   When an engineer or Gemini agent later adds a new currency symbol (`U+20C1`) to that dormant font, running:
   ```sh
   ofs verify --against-baseline --allow-added-codepoints U+20C1
   ```
   **mathematically proves 0.00-unit drift on line height, existing advances, and existing HarfRust shaping** before a PR is ever merged!
3. **Auto-extracted `design.json` DNA on migration.**
   During migration of an unmaintained font, our analyzer measures and writes `design.json` (`"provenance": "extracted_on_migration"`): per-pole vertical and horizontal stem distributions, overshoot zones, italic angle, coordinate grid modulus, and representative control glyphs.
   Years later, any engineer or AI agent extending that orphaned font immediately operates inside its exact physical tolerances.
4. **Quarantined Foreign Forensics Vault (`migrated_vendor_data` + SHA-256 lineage).**
   Any obscure or unmapped `.glyphs` / UFO vendor custom parameters encountered during migration are preserved verbatim inside a non-compiling `migrated_vendor_data` block alongside the SHA-256 digest of the retired `.glyphs` file, guaranteeing **zero historical data destruction** while keeping active compilation 100% vendor-neutral.
5. **First-class Binary-Revival sources (`provenance: "decompiled_binary"`).**
   Orphaned binary-only `.ttf` families decompile cleanly into valid `.ofs` packages (preserving exact TrueType quadratic `Q_RING`/segment geometry, `gvar` variation peaks, vertical metrics, and `production-baseline.json`), bringing 100% of Google's legacy catalog under one uniform data-engineering format.

---

### Pillar 6: Clearing the 7 gates for Google Fonts' migration off `.glyphs`

To become the format Google Fonts chooses when retiring `.glyphs` as its primary storage format, OFS is engineered around seven practical migration gates:

1. **Automated binary-equivalence proof on the live `.glyphs` corpus:**
   Prove via our Google Fonts corpus harness ([`GOOGLE-FONTS-CORPUS.md`](../guides/GOOGLE-FONTS-CORPUS.md)) that `fontc(ofs migrate(F.glyphs))` matches `fontc(F.glyphs)` across HarfRust shaping samples, `STAT`/`fvar`/`avar` tables, character sets, and offline `fontspector -p googlefonts` checks.
2. **Native safe-Rust `ofs2fontir` inside `fontc` (`Apache-2.0 OR MIT`, `#![forbid(unsafe_code)]`):**
   Zero Python dependencies, matching Google's Oxidize toolchain license and compiling modular JSON shards far faster than 48 MB NeXTSTEP plists or 54,000 XML `.glif` files.
3. **Unified Upright + Italic family workspaces:**
   Eliminates `sources/config.yaml` and `STAT` drift by housing the entire family inside one authoritative `Family.ofs/` root.
4. **Contractor transition escape hatches (`ofs export --format glyphspackage | ufo`):**
   Lets Google Fonts switch its GitHub repositories to canonical `.ofs` storage immediately while allowing external Mac contractors to round-trip `.glyphspackage` or UFO working copies during transition years.
5. **Neutral governance and a 300-line `fontra-ofs` storage plugin:**
   Hosted under a neutral specification repo and permissive license, inviting co-design with Dave Crossland, Simon Cozens (`babelfont-rs` / `fontspector`), Behdad Esfahbod (`VARC` / `avar2`), `fontc` engineers, and Fontra maintainers.
6. **30-year archival legibility:**
   Pure standard UTF-8 JSON, `.fea`, and Markdown, readable in 2056 with any basic JSON parser.
7. **Zero-install browser PR review:**
   Every Google Fonts GitHub PR opens directly in a serverless WebAssembly viewer/editor in under two seconds for visual shaping diffs and Fontspector QA.

---

## Inside the model and harness: Google Gemini + Antigravity (`agy`) mechanics

All five pillars reinforce the low-level mechanics of Gemini models and Antigravity tools:

- **Causal prefix contours + parameterized `"Z"` (zero coordinate duplication):**
  ```json
  ["M", "bottom", [280, -12], {"smooth": "g2", "tangent": "h"}],
  ["C", "right",  [442, -12], [524, 102], [524, 256], {"smooth": "g2", "tangent": "v"}],
  ["C", "top",    [524, 410], [442, 524], [280, 524], {"smooth": "g2", "tangent": "h"}],
  ["C", "left",   [118, 524], [36, 410],  [36, 256],  {"smooth": "g2", "tangent": "v"}],
  ["Z",           [36, 102],  [118, -12]]
  ```
  Every on-curve coordinate appears **once and only once** (preventing `edit_file` edits on `"M"` from tearing closed loops open), handles sit adjacent to their node within a 15-token attention window, and `Q_RING` preserves TrueType implied-midpoint quadratic loops losslessly.
- **Unambiguous `agy` `edit_file` targeting & progressive `read_file` layout:**
  Unique node IDs make single-line `edit_file` replacements unambiguous, while glyph headers (`unicodes`, `status`, `width`, `lsb_expr`, `anchors`) always precede `contours`.
- **Multimodal pixel-to-token grounding:**
  Short node IDs stamped onto `ofs proof --annotate agent` PNGs map visual flaws 1:1 to JSON lines ([`AGENT-CURVES.md`](../guides/AGENT-CURVES.md#L140-L146)).
- **Git-portable `proposals`, workflow guardrails, and Gemini `response_schema` ops:**
  Typed `status` (`"draft" | "needs_review" | "approved" | "locked"`) forbids agents from overwriting `"approved"` artwork directly (requiring `base_sha256`-guarded `proposals` entries), while `ofs.ops.schema.json` provides flat discriminated mutations (`move_node` with `carry_handles: true`, `scale_handle`, `set_trajectory`) for strict `response_schema` constrained decoding.

---

## Unified family workspace layout (`Family.ofs/`)

Putting the accepted decisions and all five pillars together:

```text
MittelGrotesk.ofs/
  font.json                     # Family metadata, SPDX license & lineage, UPM, unified STAT table
  axes.json                     # User axes, parametric axes (XOPQ/XTRA...), avar2 mappings/fences, bookmarks
  design.json                   # Machine-validated physical laws: grid modulus, zones, stem tolerances, controls
  DESIGN.md                     # Human + AI qualitative design brief and aesthetic voice
  AGENTS.md                     # Optional scaffolded workflow guide for editor-free AI harnesses (agy, etc.)
  features/
    main.fea                    # Shared family OpenType feature entry point
    recipes.json                # Declarative auto-feature specs -> materialized features/generated/*.fea
    generated/
      mark.fea
  proofs/
    production-baseline.json    # Frozen served-binary contract (line metrics, advances, shaping hashes)
    shaping.json                # HarfRust cluster, advance, HOI frame, and anchor assertions
    specimens.json              # Waterfall texts, kinetic axis scrub paths, and QA profiles
  styles/
    upright/
      style.json                # Style-specific metrics, italic_angle: 0, fixed axis pins (ital: 0)
      kerning/
        latn.json               # Groups + 1-line-per-pair sparse multi-location kerning
      glyphs/                   # ~50–200 glyphs per deterministic script/block shard (zero case-escaping!)
        base.json               # .notdef, space, whitespace
        latn-ascii.json         # origin + sparse samples, deltas, HOI trajectories, VARC, construction, proposals
        latn-ext-a.json
        marks.json
        punct-symbols.json
        parts.json              # Reusable non-exporting _part.* and _stroke.* VARC components
    italic/
      style.json                # italic_angle: -11, style-level overrides (ital: 1)
      kerning/
        latn.json
      glyphs/
        base.json
        latn-ascii.json         # Independent single-storey 'a' / cursive 'f' topology, full family context!
        latn-ext-a.json
        marks.json
        punct-symbols.json
        parts.json
```

*(Note: For a single-style family without an Italic, `styles/default/`, or top-level `glyphs/` and `kerning/` shorthand, or single-file `MittelGrotesk.ofs.json`, avoids unnecessary nesting.)*

### Concrete `design.json` example (machine-validated physical laws)

```json
{
  "format_version": "0.1",
  "provenance": "authored",
  "grid": { "modulus": 4, "allow_off_grid_handles": false },
  "continuity_default": "g2",
  "scripts": {
    "latn": {
      "controls": ["H", "O", "n", "o"],
      "zones": {
        "cap_height": { "y": 700, "overshoot": 12 },
        "x_height":   { "y": 512, "overshoot": 12 },
        "baseline":   { "y": 0,   "overshoot": -12 },
        "descender":  { "y": -200, "overshoot": -12 }
      },
      "stems": {
        "@regular": { "v_stem": [88, 4], "h_stem": [76, 4], "arch_join_min": 48 },
        "@bold":    { "v_stem": [148, 6], "h_stem": [124, 6], "arch_join_min": 72 }
      }
    },
    "hrkt": {
      "controls": ["a-hira", "ka-hira", "a-kata", "ro-kata"],
      "em_box": [0, -120, 1000, 880],
      "body_frame": [64, -56, 936, 816],
      "stems": {
        "@regular": { "v_stem": [84, 4], "h_stem": [76, 4] },
        "@bold":    { "v_stem": [140, 6], "h_stem": [122, 6] }
      }
    }
  }
}
```

### Concrete glyph record inside `glyphs/latn-ascii.json` (post-master field + sparse deltas + HOI)

```json
"e": {
  "unicodes": ["U+0065"],
  "script": "latn",
  "category": "letter",
  "export": true,
  "status": "approved",
  "origin": {
    "at": "@regular",
    "sha256": "4b91e0c8a12f773d",
    "width": 544,
    "lsb_expr": "=o",
    "rsb_expr": "=o-16",
    "anchors": [
      ["top", [276, 524]],
      ["bottom", [280, -12]]
    ],
    "components": [],
    "contours": [
      {
        "id": "outer",
        "role": "outer",
        "winding": "ccw",
        "segments": [
          ["M", "bottom",  [284, -12], {"smooth": "g2", "tangent": "h"}],
          ["C", "term_se", [404, -12], [478, 36],  [504, 112], {"smooth": "corner"}],
          ["L", "term_in", [424, 140], {"smooth": "corner"}],
          ["C", "in_bot",  [402, 84],  [352, 56],  [284, 56],  {"smooth": "g2", "tangent": "h"}],
          ["C", "in_left", [184, 56],  [124, 124], [120, 232], {"smooth": "corner"}],
          ["L", "bar_end", [516, 232], {"smooth": "corner"}],
          ["C", "right",   [520, 260], [520, 276], [520, 288], {"smooth": "g2", "tangent": "v"}],
          ["C", "top",     [520, 428], [428, 524], [276, 524], {"smooth": "g2", "tangent": "h"}],
          ["C", "left",    [120, 524], [32, 412],  [32, 256],  {"smooth": "g2", "tangent": "v"}],
          ["Z",            [32, 100],  [124, -12]]
        ]
      },
      {
        "id": "eye",
        "role": "counter",
        "parent": "outer",
        "winding": "cw",
        "segments": [
          ["M", "eye_left", [124, 296], {"smooth": "corner"}],
          ["C", "eye_top",  [132, 396], [192, 456], [276, 456], {"smooth": "g2", "tangent": "h"}],
          ["C", "eye_rt",   [364, 456], [424, 396], [432, 296], {"smooth": "corner"}],
          ["Z"]
        ]
      }
    ]
  },
  "samples": [
    {
      "id": "bold",
      "at": "@bold",
      "sha256": "7c02f19b552e819a",
      "width": 576,
      "anchors": [ ["top", [288, 528]], ["bottom", [292, -12]] ],
      "contours": [ "..." ]
    },
    {
      "id": "micro_eye_relief",
      "at": {"wght": 700, "opsz": 8},
      "support": {"wght": [500, 700, 900], "opsz": [6, 8, 14]},
      "deltas": {
        "nodes": {
          "eye.eye_left": [0, -16],
          "eye.eye_rt":   [0, -16],
          "outer.in_left": [0, -16],
          "outer.bar_end": [0, -16]
        }
      }
    }
  ],
  "trajectories": [],
  "variants": [],
  "proposals": {}
}
```

---

## Pre-implementation research agenda: 6 areas to resolve before writing code

Before writing the formal `v0.1` specification, building prototype fonts, or adding Runebender support over Christmas, we should work through and lock down these six areas in order so we do not paint ourselves into an architectural corner:

### 1. Multi-axis HOI mathematics, quadratic conversion, and real-world `avar` v2 renderer survival
- **Renderer & subsetter audit:** Verify how `avar` v2 + hidden `fvar` companion axes (`HIDDEN_AXIS = 0x0001`) behave today across HarfBuzz/`hb-subset` (Google Fonts' dynamic web subsetter!), Chrome 148+, Safari / Apple CoreText (macOS & iOS), Windows DirectWrite, and `fontc`.
  If `hb-subset` or CoreText has caveats with `avar` v2 hidden axes, our dual-target compiler strategy (`avar2_polynomial` + analytical `sampled_gvar` fallback) becomes a decisive technical advantage to highlight on January 7.
- **Multi-axis HOI composition rule:** Define the exact equation when a glyph has HOI along `wght` *and* also varies along `wdth` or `opsz` (Glyphs 4's documented multi-axis pain point): how `relative_chord` vs. `cubic_bezier` controls compose across orthogonal axes without double-counting deltas.
- **Cubic-to-quadratic (`glyf`) curve conversion under HOI:** Because standard TrueType `gvar` applies deltas to quadratic `glyf` points, converting cubic outlines to quadratics independently at each sampled HOI peak can produce incompatible point counts!
  We must specify single-pass topology-locked cubic-to-quadratic conversion across `origin`, `samples`, and HOI peaks.

### 2. Forensic audit of real dormant Google Fonts repositories
- Test our conceptual schema against the *messiest* unmaintained tail of `google/fonts`, not just clean modern variable fonts:
  - Legacy Glyphs 2 custom parameters (`Replace Glyphs`, `Rename Glyphs`, `Decompose Glyphs`, `OffsetCurve` filters, instance-specific parameter overrides).
  - Multi-file static-master `.glyphs` / UFO families from 2014–2019.
  - Orphaned binary-only `.ttf` families (verifying lossless TrueType quadratic `Q_RING` + hinting/`gasp` retention or declarative `ttfautohint` policy).
  - Exact schema of `proofs/production-baseline.json` so "Surgical Hotfix Mode" catches every page-reflow regression while permitting intentional glyph additions.

### 3. Node & contour identity lifecycle (auto-assignment, edits, and boolean baking)
- When migrating an existing 3,000-glyph `.glyphs` file, nodes have no human names: define deterministic auto-IDs (for example, `"n0"`, `"n1"`, ... or topological compass IDs on extrema like `"n0_bot"`, `"n1_rt"`) that stay stable across saves.
- Define strict survival and invalidation rules when destructive operations run (`remove_overlaps`, `ofs bake` from `construction`, or splitting a segment): how unaffected node IDs persist so sparse `deltas` and `trajectories` survive ordinary outline edits.

### 4. World-script, vertical CJKV, and `COLRv1` schema completeness check
- Ensure every glyph sample supports optional vertical metrics (`v_advance`, `v_origin` / `tsb_expr`) alongside horizontal `width` (`lsb_expr`, `rsb_expr`) so vertical Japanese/Chinese/Korean is native from day one.
- Check Arabic/Indic anchor attachment (`mark`, `mkmk`, cursive `entry`/`exit`, ligature caret/component anchors `top_1`, `top_2`) and optional `color.json` (`CPAL` palettes + variable `COLRv1` paint DAGs) so nothing in Google Fonts' catalog hits a schema wall.

### 5. Finalizing single-style vs. multi-style path ergonomics & canonical number formatting
- Decide whether single-style families always use `styles/upright/glyphs/...` (100% uniform tool paths, zero structural refactor when adding Italic later) or allow top-level `glyphs/...` shorthand.
- Lock down coordinate float rounding (for example, exact integers for whole units and max 3–4 decimal places for fractional coordinates to eliminate cross-language IEEE-754 float formatting drift).

### 6. Naming, neutral extension, and exact scope of the December prototype & January 7 Google demo
- Choose a clean, memorable, vendor-neutral name and 3–4 letter extension (checking for collisions with existing OS, CAD, and font formats).
- Lock a tight, high-impact **year-end deliverable scope** once this spec is frozen:
  1. Formal `v0.1` specification + JSON Schemas + standalone `Apache-2.0 OR MIT` Rust crate + `fontir` (`fontc`) lowering.
  2. **Example Font 1 (HOI Showcase):** A compact expressive variable font demonstrating curved & rotating HOI trajectories in Runebender, compiled both via `avar2` and error-bounded `gvar`.
  3. **Example Font 2 (Dormant Google Font Rescue Showcase):** A real unmaintained Google Fonts `.glyphs` family migrated to the new format with `production-baseline.json` and auto-extracted `design.json`, showing a surgical new-glyph addition verified at **0.00-unit regression** on all existing characters.
