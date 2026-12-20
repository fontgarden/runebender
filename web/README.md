# Runebender in the browser

This is the desktop application's Xilem/Masonry widget tree, compiled to WASM.
`src/application/browser.rs` embeds that tree in a browser host and sends input through Masonry.
The standard browser build paints the retained scene with Vello Hybrid through WebGPU or WebGL2 and falls back to Vello CPU with Canvas2D.

The opening demo loads the pinned Virtua Grotesk designspace, both UFO masters, and their OpenType features from `assets/font-sources/variable-fonts/VirtuaGrotesk`.
The build packs these files for the same in-memory importer used by File → Open.
An editable copy includes the original license.
In a glyph editor, open Layers and turn on the Bold eye while editing Regular to compare outlines and anchor positions.
Use the Weight slider to preview locations between 400 and 700.
With the Text tool, type `A بَبِ A` and hover over a vowel mark or the final beh to see the shaped glyph name before selecting it.
File → Open accepts a UFO or a project folder with one top-level designspace and its referenced masters, including masters in subdirectories.
Choose the project folder you want included in an editable copy.
Runebender includes sidecar files and skips Git internals and Finder metadata.
Local AI processes stay outside the browser version.
File → Export compiles the current in-memory font in Rust and downloads a TTF.
File → Export WOFF2 wraps the same production font in a WOFF2 download.
The editor snapshots the font on the main thread and sends exports and Google Fonts QA to one reusable Web Worker.
Later edits belong to the next export.
The browser compiles working-font previews and pinned Proof specimens in a separate reusable module worker so QA and export run independently of proof updates.
Working previews wait for an editing pause, keep at most one job outstanding per project, and discard a result when its source revision has changed.
Preparing the snapshot and indexing the returned OpenType bytes still use the main thread.
For project proofs, choose the folder that directly contains the designspace and the `reference-fonts/` directory.
The same layout works with a single UFO inside the selected folder.
The browser searches within that folder for `sources/proof-samples.toml` first and then `proof-samples.toml`.
For example, if the designspace is at `MyFamily/sources/MyFamily.designspace`, choose `MyFamily/sources` and put companion fonts in `MyFamily/sources/reference-fonts/` and samples in `MyFamily/sources/proof-samples.toml`.

## Keyboard and assistive technology

Choose **View → Command Palette…** or press Cmd+K or Ctrl+K to open the [command palette](../docs/guides/COMMAND-PALETTE.md) and type `?` for the command index.

The browser exposes the shared Masonry widget tree through AccessKit.
Use the arrow keys on the glyph grid to change selection and press Enter to open the glyph.
Assistive technology can also identify, select, and open individual visible glyph cells.
Text fields expose their current contents and selection to browser input, including clipboard and composition events.
Run `node web/tests/accessibility.cjs` with the Playwright settings below to exercise the grid, inspector, Unicode text editing, and collapsed panels.

## Open and save editable sources

In browsers that grant directory access, Open and folder drop connect to a folder on disk.
Save updates its managed font files, and Save As writes a full copy into a chosen destination.
Runebender remembers the folder handle and can reopen it when the browser retains permission.
An import can contain up to 32,768 files, 256 MiB of file data, and 64 directory levels including the selected folder.
File → Download Editable Sources (.zip) also makes a portable copy while leaving the original folder connected.

When the directory picker is unavailable or access is denied, Open offers a directory input.
Save and Save As then download the editable project as a ZIP.
Extract the archive and choose the folder that directly contains the designspace or UFO to continue editing.
If the browser denies a write to a connected folder, Runebender downloads a backup and keeps the edits pending for a retry.
A folder save writes one file at a time, and a failure can leave some changes on disk.
Runebender reports how many files changed and where the save stopped, retains the in-memory edits and recovery checkpoint, and tracks completed writes for a retry.
A download notice means the browser received the archive for download.

The Rust memory adapter in `src/font/persistence/memory.rs` preserves layers, UFO images and data, original GLIF file names, and unchanged GLIF bytes.
A full copy includes the current descriptor, the referenced masters, and files beside them.
An ordinary folder save leaves project sidecars and externally added glyphs in place.
It removes glyphs deleted in the editor and previously saved feature, group, or kerning files cleared in the editor.
If the same file also changed on disk, Save reports its path so the editor's version can be saved into a separate folder.
Both Save and Save As preserve the original bytes of unchanged UFO metadata, including comments and explicitly empty optional plists.

## Recover a font session

Runebender checkpoints edited font sources and the active master's unapplied feature text in IndexedDB after a short editing pause.
The first checkpoint stores a complete source package.
Subsequent outline edits replace only the affected GLIFs, and switching masters or editing unapplied feature text can update the checkpoint without rewriting the font.
Structural edits and changes that have aged out of the edit history establish a new complete package.
The base, changed files, and draft metadata are updated in one transaction so a failed write leaves the previous checkpoint available.
When a tab with a checkpoint closes, reopening Runebender in the same browser profile and origin offers **Recover**, **Later**, and **Discard selected checkpoint**.
Discard requires Web Locks to confirm that the checkpoint's tab has closed.
Without that confirmation, Recover keeps the original checkpoint and opens a copy.
Recovery opens an independent editable copy that can be saved as a ZIP.
A completed folder save clears that session's checkpoint once all edits are saved.
A downloaded copy keeps its last checkpoint available because the browser can still cancel the download.
Clearing site data also clears checkpoints.
The recovery dialog's **Clear local recovery data** action removes checkpoints for the site after confirmation.
Open tabs can create new checkpoints as editing continues.
Runebender retains up to eight checkpoints and expires checkpoints older than seven days when their tab is closed.
When all recovery slots belong to open tabs, another tab cannot create a checkpoint until a slot becomes available.
Open the editor URL with `?ephemeral=1` to edit without reading or writing local checkpoints or remembered folder handles.
Selection, undo history, and graph-panel work are session-only.

Run `node web/tests/folder.cjs` with the Playwright variables below to check the opening demo and folder import.
The check compares the demo ZIP with every bundled source file, selects an Arabic final form and both combining marks in the opening proof, and exercises Regular, Bold, and an intermediate weight.
It then opens the Virtua Grotesk sources through the test hooks, edits a point, and compares the saved file set with the opened one.

Run `node web/tests/hoi-preservation.cjs` against the built editor to check that HOI Shapes opens and all 18 unchanged GLIFs retain their exact bytes in a browser save package.
The check also copies the family into Chromium's temporary origin-private file system with Save As and reopens it.
It exercises ordinary Save after both a failed and a successful copy of a standalone UFO.
Run `node web/tests/hoi-editing.cjs` to exercise the interpolation tool with real pointer and keyboard input at 1280 × 800, DPR 1.
It covers trajectory and control dragging, cancellation, selection, easing, scrubbing, compiled comparison, a read-only filled preview, history, interval scope, and save/reopen with all 18 GLIFs unchanged.
It also delays preview-worker replies across edits and document replacement, and opens the shared Proof view.
Set `RUNEBENDER_HOI_PROOF_DIR` to save a screenshot of the authored result.
The browser host refreshes Masonry's keyboard-focus fallback after rebuilding, so shortcuts remain available after panel controls leave no widget focused.

## Build

The top-level `index.html` and `app.js` are the served entry points.
The build copies the browser stylesheet and helper modules from `runtime/` into the generated `pkg/` directory.
Browser checks and test-site hooks live in `tests/`.

Install Python 3.11 or later, the Rust `wasm32-unknown-unknown` target, and wasm-bindgen-cli 0.2.127, then run `./web/build.sh` from the repository root.
`RUNEBENDER_WASM_BINDGEN` can select a matching executable without replacing the system installation.
When `wasm-opt` (from Binaryen) is installed on `PATH`, `./web/build.sh` optimizes both Wasm binaries with `-Oz`; set `RUNEBENDER_WASM_OPT` to choose an executable or `none` to skip optimization.
Normal preparation and builds validate the browser's Xilem pins and never rewrite tracked Cargo manifests.
Serve `web/` over HTTP and open `index.html`.
The page uses a same-origin Content Security Policy, with permission to compile WebAssembly and load the generated stylesheet in `pkg/`.
It disallows form submissions that navigate to a URL.
Deploy only `index.html`, `app.js`, `pkg/`, `licenses/`, `manifest.webmanifest`, and `icons/`; build caches and source font JSON are not separate runtime requests.
The website packager copies the complete `licenses/` tree alongside the editor page so the footer's third-party notices and source link resolve.

Configure the production server to send `Content-Security-Policy: frame-ancestors 'self'` for the editor document when using a same-origin frame like the Runebender website wrapper.
Use `frame-ancestors 'none'` for a standalone editor or list the exact permitted parent origins for cross-origin embedding.
Set `X-Content-Type-Options: nosniff` on all editor responses and serve JavaScript and Wasm with their correct content types.
The HTML meta policy cannot enforce `frame-ancestors`, so set it in the HTTP response.

## Test WebGPU and WebGL2 presentation

Build with `./web/build.sh`, serve `web/` on localhost, and open `/`.
Automatic selection tries WebGPU, WebGL2, then Canvas2D.
Use `?renderer=webgpu` or `?renderer=webgl2` to require a specific backend at startup.
Use `?renderer=cpu` for the CPU reference or `./web/build.sh --cpu` for a smaller CPU-only artifact.
Inspect `window.runebender.metrics().backend` for the active presenter.

Both GPU paths render the recorded Masonry scene directly into an RGBA8 canvas surface.
Each presenter reuses Vello’s native scene at a fixed surface size so glyph caches and tile storage survive the next repaint.
The Canvas2D fallback reuses its RGBA image and passes a borrowed Wasm byte view to `ImageData` for synchronous presentation.
The browser host keeps keyboard and pointer input on the original canvas and replaces only the visual surface when a device or context is lost.
The open project, selection, and undo history belong to the same Rust editor throughout.

With the GPU build served on port 4326 and Playwright installed, run `node web/tests/gpu-fallback.cjs` in an environment with working WebGPU and WebGL2.
Set `RUNEBENDER_ENGINE=webkit` for Playwright WebKit, `RUNEBENDER_CHROME` to select a Chrome executable and `RUNEBENDER_PROOFS` to save the compositor screenshots.
The test compares the glyph grid, a cubic outline, and its control points against the CPU reference.
It drags a point, destroys the WebGPU device, checks the edited outline on WebGL2, undoes and redoes the move, and saves through the portable source workflow.
It reopens the extracted ZIP in a fresh browser session and compares every source file with the original.
It also forces WebGL context loss during the session and tests automatic startup with unavailable adapters.

Run `node web/tests/renderer-bench.cjs` against the same server to compare the three presenters at 1× and 2× density.
Each workload scrolls the bundled Virtua grid or drags a point of `exclam` through the browser input handlers for 72 animation callbacks.
Each JSON row reports the median, p95, and maximum render-call duration, input dispatch to draw-callback return, and interval between painted animation callbacks after eight warmup repaints.
The latter two metrics include browser scheduling, and none measures the time at which the display presents a pixel.
The first positional argument selects backends and the second selects densities.
For example, `RUNEBENDER_ENGINE=firefox node web/tests/renderer-bench.cjs webgl2,cpu 2` exercises both Firefox fallback paths at Retina resolution.
Use `RUNEBENDER_DEMO_URL` to select the build and `RUNEBENDER_CHROME` for an installed Chrome.

## Installable web app

`manifest.webmanifest` and `icons/` make the deployed page installable.
Chrome, Edge, and ChromeOS show an install button in the address bar when the
page is served over HTTPS. The installed app opens in its own window with the
Runebender icon. There is no service worker, so the app needs a network
connection to start. The icons come from `assets/icons/runebender.png`:

```sh
magick assets/icons/runebender.png -resize 192x192 web/icons/icon-192.png
magick assets/icons/runebender.png -resize 512x512 web/icons/icon-512.png
magick -size 512x512 xc:'#15131a' \( assets/icons/runebender.png -resize 400x400 \) \
  -gravity center -composite web/icons/icon-512-maskable.png
```

On runebender.org the install entry point is `/wasm-editor/`, which has its
own manifest in the website repository and wraps this page in an iframe.

## Framework compatibility

Native builds continue to use the pinned Xilem revision unchanged.
`prepare.py` uses locked Cargo metadata to locate the desktop pin and stages a fresh copy of that exact revision's `xilem_masonry` adapter in the ignored `web/target/xilem_masonry` directory.
Its Rust source is unchanged.
The generated manifest resolves package fields and dependencies from the upstream TOML, disables the adapter's desktop default features, and removes Tokio's `rt-multi-thread` feature.
Preparation validates that both `web/Cargo.toml` and `web/compat/Cargo.toml` already match the desktop Git URL and revision.
A mismatch stops preparation before generating the adapter and reports the expected pins without changing either tracked manifest.

After intentionally moving the desktop pin, explicitly synchronize the browser manifests and refresh the browser lockfile:

```sh
python3 web/prepare.py --update-pins
cargo check --manifest-path web/Cargo.toml --target wasm32-unknown-unknown
```

Review both manifest diffs and `web/Cargo.lock` together.
Only `--update-pins` permits preparation to rewrite tracked manifests; `./web/build.sh` never passes that option and always builds with `--locked`.
The updater preserves unrelated manifest text and rejects unfamiliar dependency layouts with instructions for a manual pin update.
Run `PYTHONPATH=web python3 -m unittest discover -s web/tests -p 'test_prepare.py'` to check pin validation, explicit updates, and fresh adapter staging without invoking Cargo.
This host uses a current-thread context and does not start desktop async task pumps.
`compat/` supplies the re-exports used by the desktop source.

The browser is a separate Cargo workspace and lockfile so this manifest
adaptation and browser dependencies cannot change native dependency selection.
The Fontspector QA module in `qa-worker/` has its own lockfile and loads only when a Fontspector profile runs.
The font is under the SIL Open Font License in `licenses/`.
Redistribute the [Fontspector notices and source links](licenses/fontspector/NOTICE.txt) with the compiled editor.

## Browser quality checks

The `tests/` folder holds the Playwright checks, benchmarks, and their helpers.
These Node.js scripts use the CommonJS `.cjs` extension.

Build with `./web/build.sh`, then serve `web/` on port 4326. The build enables
WebAssembly SIMD so Vello CPU uses its vectorized renderer. No WebGPU or
cross-origin-isolation headers are required. Browser dependencies remain separate
from the desktop lockfile.

Lint browser-specific code with warnings denied while excluding the generated upstream adapter:

```sh
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS='-C target-feature=+simd128' \
cargo clippy --manifest-path web/Cargo.toml --locked \
  --target wasm32-unknown-unknown --no-deps -- -D warnings
```

`web/package.json` pins Playwright, and CI runs every check below on each push and pull request (the `browser editor` job).
To run them locally, install the pinned version once:

```sh
(cd web && npm ci && npx playwright install chromium firefox webkit)
python3 web/prepare.py --test-site
python3 -m http.server 4326 --bind 127.0.0.1 --directory web &
node web/tests/quality.cjs
```

`folder.cjs` also needs `RUNEBENDER_TEST_FONTS`.
Some checks click at fixed coordinates in a 1280 × 800 viewport, so a layout change can move a target.
When a check fails on a coordinate, measure the new position before you change the assertion.

The default matrix of `quality.cjs` covers
1×, 2×, and 1.25× displays; 1000–1440px windows; density changes without reload;
actual outline dragging and undo/redo; painted zoom; splitter cursors; themes;
keyboard focus; paste; composition events; and that the Graph view is unavailable in standard builds.
It also checks that a pending worker export retains its original glyph data while the editor undoes the edit.
An idle editor should stop requesting frames.

Environment variables:

- `RUNEBENDER_DEMO_URL`: another local or published URL.
- `RUNEBENDER_TEST_URL`: a different URL for the prepared Playwright site, default `http://127.0.0.1:4326/target/test-site/`.
- `RUNEBENDER_IFRAME=1`: test the website's full-screen wrapper.
- `RUNEBENDER_CHROME`: an installed Chrome executable.
- `RUNEBENDER_PLAYWRIGHT`: an existing Playwright module installation.
- `RUNEBENDER_DPRS`: comma-separated display densities, default `1,2,1.25`.
- `RUNEBENDER_PROOFS`: save screenshots and frame timing measurements here.
- `RUNEBENDER_TEST_GRAPH=1`: test the Graph canvas in a browser build made with the `experimental_graph_view` Cargo feature.

Checks that call the editor's file test hooks use the generated `web/target/test-site/` site.
Regenerate the test site after editing the browser host or its HTML, and serve it only for local tests.
Browser frame timings are local measurements, not guarantees for other machines.
The composition checks dispatch DOM events; they do not certify every OS IME.

The canvas tracks physical resolution independently of CSS layout. Masonry receives
that same scale for layout, painting, and pointer input. Browser resize, resolution,
and focus events keep it in sync. Mouse motion is coalesced per animation frame;
only requested repaints run the renderer.
Linebender’s UI Events web adapter carries mouse, pen, and touch events into Masonry.
A cancelled pointer or a second touch cancels the active drawing gesture on the outline canvas, and a two-finger spread zooms the glyph.
`node web/tests/pointer-input.cjs` exercises these paths with Chromium touch input.
A hidden text area bridges paste, composition, and software-keyboard insertions and deletions to the focused widget.
In experimental builds, the bundled Graph example is editable in memory.
Executing its proof and export workflow requires the desktop application.

Run `node web/tests/portable-source.cjs` to edit and reopen a downloaded two-master family in Firefox, WebKit, and Chromium.
The check compares the entire file inventory and every untouched file byte-for-byte and exercises the permission fallback in Chromium.
Run `node web/tests/recovery.cjs` to close an edited tab, recover its committed checkpoint in a new tab, and compare the downloaded sources with the originals.
It exercises edits in both masters, undo, interrupted writes and retries, older full-package checkpoints, and unapplied feature text.
Run `node web/tests/recovery-bench.cjs` to compare full and incremental checkpoints after the same six point edits in the bundled Virtua designspace.
The benchmark reports synchronous capture and elapsed time through the IndexedDB commit, with the first full checkpoint shown separately.

For menu appearance checks, run `node web/tests/menu-appearance.cjs` with the same
Playwright/Chrome variables and `RUNEBENDER_PROOFS` set to a capture directory.
The browser uses the shared in-window header; macOS normally keeps its OS menus.

The HOI preservation check also compares scoped trajectory metadata when present.
Set `RUNEBENDER_HOI_SOURCE` to the generated Phase 2 proof's `source/` directory to exercise the authored package; see `docs/design-notes/HOI-RESEARCH-PLAN.md` for its generation command.
