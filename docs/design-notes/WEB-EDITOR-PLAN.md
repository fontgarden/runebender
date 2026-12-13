# One Runebender editor on desktop and web

The shared-editor design was adopted November 26, 2026.
For subsequent measurements of recovery, rendering, and glyph-list scrolling, see the [performance results](../development/BENCHMARKS.md#large-selections-and-file-operations).

Develop the browser version in this repository by compiling the desktop Xilem/Masonry editor to WebAssembly and giving it a browser host.
Build each drawing tool, inspector, shortcut, and undoable command once.
The older `runebender-web` Vue editor is historical.
Reopen the front-end decision only when a specific editing workflow exposes a limitation we can reproduce.

Delta runs its Rust application in the browser through one canvas, with a GPUI platform adapter for GPU selection, text input, and browser events.
Apply that division of responsibilities to Linebender's stack. [Delta announcement](https://zed.dev/blog/introducing-delta) · [GPUI browser platform](https://github.com/zed-industries/zed/blob/main/crates/gpui_web/src/gpui_web.rs) · [Engineers' discussion of the port](https://www.youtube.com/watch?v=4fj9CynHK64)

## Where the code belongs

| Area | Responsibility |
| --- | --- |
| Shared Rust editor | The canonical `Project`, tool gestures, selection, history, shaping, panels, and layout, including collapsible inspectors on narrow screens. |
| Browser host | Frame scheduling and presentation, browser events, native HTML dialogs and text input, accessibility, workers, file access, and recovery. |
| Linebender | Reusable browser input conversion, Masonry surface presentation, and Wasm-compatible runtime setup. |

The [browser entry point](../../src/application/browser/mod.rs) already builds the shared `root_logic`, and [the host](../../web/app.js) schedules redraws on demand and chooses WebGPU, WebGL2, or Canvas2D.
The current editor opens UFO/designspace folders, checks for conflicting source changes on save, offers an editable ZIP when directory writes are unavailable, checkpoints edits in IndexedDB, and exports TTF.
Keep the [browser runbook](../../web/README.md) as the reference for building, saving, recovering, and running CI locally.

## What the GPUI team learned

Cameron describes reusing the Linux renderer's WGSL shaders for WebGPU and adding WebGL2 after the first port left some Linux browser and GPU combinations behind.
In automatic mode GPUI requests a canvas-compatible adapter and device, removes the first canvas on initialization failure, and retries with GL on a fresh canvas.
Its forced-backend modes report a failure to the caller, which makes it possible to prove which path actually ran. [Interview at 1:30](https://www.youtube.com/watch?v=4fj9CynHK64&t=90s) · [WebGL backend change](https://github.com/zed-industries/zed/pull/62165) · [GPUI startup code](https://github.com/zed-industries/zed/blob/a0e666ae930a85ab38947e2d49222b0ea99f1c2f/crates/gpui_web/src/platform.rs#L230-L305) · [GPU device setup](https://github.com/zed-industries/zed/blob/a0e666ae930a85ab38947e2d49222b0ea99f1c2f/crates/gpui_wgpu/src/wgpu_context.rs#L353-L459)

WebGL2 lacks the storage buffers GPUI uses for instance data, so the fallback packs each styled rectangle into ten texture pixels.
The old shader fetched each pixel four times while decoding it.
Cameron's merged change reports roughly 23× faster scrolling frame times on a Pixel 10 Pro and 3.3× on a 1440p desktop with integrated graphics, both in Firefox.
The interview recalls roughly 30× and describes comparing with a Pixel 7 to isolate the issue.
For Runebender, benchmark the same glyph grid and point drag on physical devices under both backends before changing a Vello shader. [Interview at 17:30](https://www.youtube.com/watch?v=4fj9CynHK64&t=1050s) · [Shader change and measurements](https://github.com/zed-industries/zed/pull/64337)

- **Text input.** Delta mirrored focus into one hidden input, tracked the visual viewport when keyboard dismissal left that input focused, and drew its own selection controls.
  Exercise selection, paste, and keyboard dismissal in an actual Runebender text field. [Keyboard and selection](https://www.youtube.com/watch?v=4fj9CynHK64&t=270s) · [iOS demonstration](https://www.youtube.com/watch?v=4fj9CynHK64&t=780s)
- **Fonts and loading.** Loading a missing UI font could shift text under a selection.
  Test delayed font loading while editing mixed-script text and keep project-font proofs faithful to the source.
  The team put Delta's whole-app load at about 23 MB without specifying the encoding. [Font fallback and bundle size](https://www.youtube.com/watch?v=4fj9CynHK64&t=630s)
- **Scrolling.** CPU work on offscreen content and the browser's animation-frame cadence both affected perceived scrolling.
  Time glyph-grid layout separately from rendering, and record actual frame intervals and power mode on a phone or tablet. [CPU profiling](https://www.youtube.com/watch?v=4fj9CynHK64&t=930s) · [Touch scrolling and frame pacing](https://www.youtube.com/watch?v=4fj9CynHK64&t=1380s)

## The editing session to beat

Use a disposable copy of the same multilingual, two-master designspace in native Runebender, the browser build, Counterpunch, and Fontra.
Start with Virtua Grotesk for the design session and the [small two-master fixture](../../tests/fixtures/core) for repeatable file checks.
Counterpunch documents editing in live shaped text and Fontra documents source overlays, multi-source editing, and interpolation diagnostics. [Counterpunch's editing model](https://counterpunch.space/about/) · [Fontra's designspace controls](https://docs.fontra.xyz/reference/editor-view/panels/designspace)

1. Open the project, type an Arabic word with marks beside Latin text, and enter a glyph from the proof.
2. Drag a point and then a mark anchor.
   Check joining, mark position, and whether the text moves unexpectedly.
3. Overlay the other master, scrub the weight axis, and undo and redo the edit.
   Check the active source and resulting geometry.
4. Save, reopen in native Runebender, and compare the edited glyph, shaped proof, and source diff.
   An edit confined to one source glyph should leave unrelated files byte-for-byte intact.
5. Repeat with a conflicting external file edit and with a tab closed after a recovery checkpoint.
   Verify that the designer can recover their edit and retain the external version.

Record completion, lost work, and timings separately for each editor and browser.
An unavailable operation is itself a comparison result.

## Implementation order

### 1. Establish the baseline on the existing canvas

Extend the [browser quality checks](../../web/README.md#browser-quality-checks) to replay the design session in Gray at 1× and 2×.
Record build revision, browser, hardware, font, viewport, and display scale.
Measure cold transfer bytes, time to first editable glyph, input to the next painted change, frame intervals during a drag, and time for a compiled proof to reflect an edit.
Report median and p95, inspect long stalls, and count idle repaints.
The [responsiveness guide](../development/BENCHMARKS.md#editor-responsiveness) gives a 16.7 ms p95 frame target at 60 Hz.

A November 26 headless Chrome probe on an M4 Pro dragged one point in the bundled demo at 1280 × 800 and verified undo.
Across 73 painted frames at each density, p95 for render and Canvas2D upload was 6.7 ms at 1× and 11.5 ms at 2×.
The timer starts after pending pointer motion is dispatched and ends when the Canvas2D upload call returns.
A separate TTF export of the 863-glyph demo produced an 84 ms main-thread task.
The local Wasm file measured 26.7 MB raw and 5.85 MB with Brotli quality 6.
Use an actual cold network load for the transfer baseline.

### 2. Present the shared scene directly on the GPU

The browser build uses Imaging 0.0.1, Vello Hybrid 0.0.7, and wgpu 28 to paint the same retained Masonry scene through WebGPU or WebGL2.
Each attempt requests a single backend on a fresh canvas, using wgpu’s webgpu and webgl features and WebGL2-compatible device limits. [Versioned Vello example](https://github.com/linebender/vello/blob/6a8d981c5d3a0599ab1fee376251657b49b5f9dd/sparse_strips/vello_hybrid/examples/wgpu_webgl/src/lib.rs) · [wgpu 28 features](https://docs.rs/crate/wgpu/28.0.0/features)
The browser host owns renderer selection, and the Rust editor owns the open font, selection, and undo history.
Vello CPU with Canvas2D remains available when both GPU paths fail or when explicitly selected. [Presenter implementation](../../src/application/browser/gpu.rs) · [Build and test instructions](../../web/README.md#test-webgpu-and-webgl2-presentation)

On November 26, 2026, headless Chrome 158 on Apple Silicon rendered the Core fixture’s glyph grid and cubic `zero` outline through both GPU backends at 1280 × 800 and DPR 1.
The test compared compositor screenshots with the CPU reference, including the on-curve nodes and off-curve handles.
The full WebGPU and WebGL2 screenshots in this run were pixel-identical for both the grid and the outline.
Destroying the WebGPU device after dragging an on-curve node switched the running editor to WebGL2 with the node still selected.
Undo restored the original points, redo restored the edited points, and Save produced a ZIP that reopened with those coordinates.
Only the edited GLIF changed across the 75-file project.
The test also forced WebGL2 context loss and denied adapters at startup to exercise the final CPU fallback. [Regression test](../../web/tests/gpu-fallback.cjs)

The local standard build now selects its presenter automatically.
In headless tests on the M4 Pro, Chrome 158 and Playwright WebKit 27.2 selected WebGPU and Firefox 157 selected WebGL2.
All three reopened an edited two-master project with 74 unchanged source files.
During a 60-frame Chrome drag on the Core fixture at DPR 2, p95 main-thread render and submission time was 8.0 ms on WebGPU, 10.4 ms on WebGL2, and 11.3 ms on CPU.
At DPR 1, the same measurements were 6.6, 6.3, and 6.6 ms respectively.
These timings end at submission and exclude compositor and display latency.
With the browser accessibility and preview-worker paths included, the local GPU-enabled Wasm module measured 30,825,091 bytes raw and 6,919,582 bytes with Brotli quality 6, excluding HTTP headers and other assets.
Before public rollout, repeat the workflow in shipping Safari and on physical touch and pen devices.
Measure frame pacing during grid scrolling and point drags, startup transfer size, and memory under both GPU backends.
The Imaging adapter targets `Rgba8Unorm`.
Chrome on the tested Mac accepted that format and reported an extra copy because the preferred WebGPU canvas format is BGRA8.
Measure its cost alongside a preferred-format GPU blit before changing the presentation path. [Imaging adapter](https://github.com/forest-rs/imaging/blob/eea0e47503fdab1c4159a939797ba74acab19876/imaging_vello_hybrid/src/lib.rs)

The December 1 paired tests on the bundled Virtua designspace measured the effect of retaining Vello’s scene between GPU repaints and removing a full-frame copy on Canvas2D.
The largest repeatable improvement on the Mac was in Retina software rendering.
The [per-backend measurements](../development/BENCHMARKS.md#webgpu-webgl2-and-canvas2d) include desktop Chrome, Firefox and Playwright WebKit and distinguish render time from the interval between painted animation callbacks.

### 3. Carry real browser input through to Masonry

The host forwards pointer identities, device kinds, pressure, coalesced samples, and cancellation through Linebender's [UI Events web adapter](https://docs.rs/ui-events-web/latest/ui_events_web/index.html).
The Chromium touch regression exercises a committed point drag, an OS cancellation, and adding a second finger to zoom. [Input check](../../web/tests/pointer-input.cjs)
Test mouse dragging, trackpad pan and zoom, pen drawing, and a second finger interrupting a drag.
A cancelled drag must leave the source and undo history in the state specified by the shared tool.

Masonry now sends its AccessKit tree to the browser after a redraw.
The host exposes named controls to assistive technology and sends focus, activation, and selection actions back to the originating widget.
The focused field uses a browser textarea that mirrors the shared editor's text and selection in UTF-16 units.
A keyboard user can navigate the glyph grid with arrow keys, open a glyph with Enter, and edit its inspector fields.
Collapsed docks are stashed in Masonry so their controls leave both the keyboard path and the accessibility tree. [AccessKit adapter](../../src/application/browser/access.rs) · [Browser semantics](../../web/runtime/accessibility.js) · [Browser input regression](../../web/tests/accessibility.cjs)

For release qualification, check inspector editing with a screen reader, then exercise the pen, the on-screen keyboard, and keyboard dismissal on physical hardware.
Check mixed-script interface text and distinguish UI fallback coverage from missing glyphs in the project font.

### 4. Keep compiled work off the interaction thread

TTF export captures the requested revision and sends the snapshot to a dedicated module worker running the shared Rust compiler.
Working-font previews share the desktop compiler's debounce and allow one job in flight per project.
A drag defers the next snapshot, and intervening edits coalesce into one request for the latest revision.
A completed job belongs to the project that started it, even if the user opens another project while it runs.
The Proof view also dispatches its pinned reading specimens to the worker.
Snapshot preparation and serialization and indexing of the returned font bytes still use the editor thread. [Font compiler](../../crates/runebender_core/src/font/compiler/mod.rs) · [Browser compiler host](../../src/application/browser/mod.rs) · [Worker](../../web/runtime/export-worker.js)

The export test pauses the worker while the user undoes an edit and checks which outlines reach the downloaded font.
The interpolation test holds completed worker replies across undo, redo, and opening a different project before releasing them. [Export regression](../../web/tests/quality.cjs) · [Preview regression](../../web/tests/hoi-editing.cjs)
On the M4 Pro in headless Chrome, five HOI Shapes edits produced 28,405-byte snapshots and a median worker round trip of 26.1 ms.
The corresponding editor-thread poll, including snapshot preparation, serialization, and widget rebuilding, took a median 5.2 ms.
One cold preview of the 863-glyph, two-master Virtua Grotesk project produced a 2.23 MB snapshot, a 21.8 ms editor-thread poll, and a 163.9 ms worker round trip.
That poll exceeded the 16.7 ms budget for one 60 Hz frame.
Repeat this measurement during drawing on physical tablets before setting a frame-rate target.
Live drawing and mark positioning continue to use the shared editing path described in the [Arabic text layout plan](ARABIC-TEXT-LAYOUT-PLAN.md).

### 5. Qualify a browser editing release

The [public editor](https://runebender.org/wasm-editor/) shipped the full demo and GPU fallback from revision `2c10624f`.
The live smoke check verified the WASM digest, Arabic mark selection, the weight sweep, and a downloaded source ZIP identical to the bundled project.
The [live build manifest](https://runebender.org/app/build-info.json) identifies the currently deployed revision.

The opening demo uses the repository's pinned two-master Virtua Grotesk designspace, including its OpenType features and original source files.
In the Text tool, enter `A بَبِ A`, then target the final beh and the marks above and below it.
In the outline editor, enable the Bold overlay while editing Regular to compare the source outlines and anchor positions.
Use the Weight slider to inspect intermediate locations.

The November 28 local round-trip check opened a two-master Core designspace, edited an outline, undid and redid the edit, downloaded the source ZIP, and reopened it in a fresh browser context.
Firefox presented through WebGL2, and installed Chrome and Playwright WebKit through WebGPU.
Every run retained the edited coordinates and preserved the other 76 files byte for byte. [Reproducible round-trip](../../web/tests/portable-source.cjs)

| Manual qualification | Status and acceptance check |
| --- | --- |
| Physical tablet and pen | Pending. Draw and cancel a stroke, interrupt a drag with a second finger, enter proof text, dismiss the on-screen keyboard, then save and reopen the edit. |
| Screen reader | Pending. Use a screen reader to navigate the grid, open a glyph and edit a named inspector field, then check the announced value after undo. |
| Shipping Safari | Pending. The local Safari 26.6.2 WebDriver requires remote automation to be enabled before it can run an editing session. |

Run the design session across desktop Chromium, Firefox, and WebKit, using each browser's available save path.
Retain the existing [source round-trip](../../web/tests/portable-source.cjs) and [recovery](../../web/tests/recovery.cjs) checks, and repeat the interactive workflow on a Retina desktop and a touch or pen tablet.
Record browser-specific limitations and compare each result with the baseline before claiming parity.
For potential upstream work, start with target-specific runtime features in Xilem, then the browser surface and input adapters proven above. [Current compatibility workaround](../../web/README.md#framework-compatibility) · [Linebender contribution notes](../upstream/linebender/README.md)

## When to reconsider

Continue with the shared canvas while the next failure can be addressed in the browser host, a shared widget, or a Linebender dependency.
For example, an unavailable WebGPU adapter selects a fallback, and a missing clipboard event belongs in the host.
Revisit the architecture when a required workflow still fails after a focused attempt at that layer, such as a screen reader being unable to edit an inspector or repeated missed frames making precision drawing impractical on target hardware.
Record the reproduction, expected and observed behavior, affected devices, attempted fix, and the smallest alternative that addresses the failure.
At that point a native HTML control or a DOM-rendered panel can be evaluated against the same test before considering a separate React or Vue front end.
