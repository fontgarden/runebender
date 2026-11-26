# One Runebender editor on desktop and web

**Decision adopted November 26, 2026**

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

The [browser entry point](../src/application/browser.rs) already builds the shared `root_logic`, and [the host](../web/app.js) schedules redraws on demand and uploads a Vello CPU image to Canvas2D.
The current editor opens UFO/designspace folders, checks for conflicting source changes on save, offers an editable ZIP when directory writes are unavailable, checkpoints edits in IndexedDB, and exports TTF.
Keep the [browser runbook](../web/README.md) as the reference for building, saving, recovering, and running CI locally.

## The editing session to beat

Use a disposable copy of the same multilingual, two-master designspace in native Runebender, the browser build, Counterpunch, and Fontra.
Start with Virtua Grotesk for the design session and the [small two-master fixture](../tests/fixtures/core) for repeatable file checks.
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

Extend the [browser quality checks](../web/README.md#browser-quality-checks) to replay the design session in Gray at 1× and 2×.
Record build revision, browser, hardware, font, viewport, and display scale.
Measure cold transfer bytes, time to first editable glyph, input to the next painted change, frame intervals during a drag, and time for a compiled proof to reflect an edit.
Report median and p95, inspect long stalls, and count idle repaints.
The [responsiveness guide](BENCHMARKS.md#editor-responsiveness) gives a 16.7 ms p95 frame target at 60 Hz.

A November 26 headless Chrome probe on an M4 Pro dragged one point in the bundled demo at 1280 × 800 and verified undo.
Across 73 painted frames at each density, p95 for render and Canvas2D upload was 6.7 ms at 1× and 11.5 ms at 2×.
The timer starts after pending pointer motion is dispatched and ends when the Canvas2D upload call returns.
A separate TTF export of the 863-glyph demo produced an 84 ms main-thread task.
The local Wasm file measured 26.7 MB raw and 5.85 MB with Brotli quality 6.
Use an actual cold network load for the transfer baseline.

### 2. Present the shared scene directly on the GPU

Start with an outline and the glyph grid, keeping the font, widget tree, and undo history alive while changing only the presenter.
Try WebGPU first and verify that the surface can present a frame.
If initialization has already bound the canvas to a context, recreate the canvas before trying WebGL2 or the Vello CPU fallback.
Upstream Vello GPU uses CPU path preparation and GPU rasterization with wgpu and WebGL2 backends.
The browser currently builds the CPU adapter, and the corresponding generation of Imaging offers a GPU adapter under the older `imaging_vello_hybrid` name.
First prove that the pinned Masonry scene can be presented directly to a browser texture without a full-frame pixel readback. [Vello renderer guide](https://github.com/linebender/vello#choose-a-renderer) · [Masonry Imaging](https://github.com/linebender/xilem/blob/main/masonry_imaging/src/lib.rs)

Force each backend in tests and compare visible outlines, handles, text, clipping, and overlays against the CPU reference.
Adapt the current pixel checks to sample a browser screenshot so the same assertions work across presenters.
Force initialization failure and mid-session device loss after a point edit, then undo, redo, and save the project.
Enable GPU presentation by default on configurations where those checks pass and frame pacing or main-thread time improves on representative work.

### 3. Carry real browser input through to Masonry

The current host converts all pointers to one mouse and sends a release on browser cancellation.
Use the [UI Events web adapter](https://docs.rs/ui-events-web/latest/ui_events_web/index.html) to carry pointer IDs, device kind, pressure, coalesced samples, and cancellation into the shared tools.
Test mouse dragging, trackpad pan and zoom, pen drawing, and a second finger interrupting a drag.
A cancelled drag must leave the source and undo history in the state specified by the shared tool.

Extend the existing textarea bridge to mirror the focused text and selection, following [GPUI's IME implementation](https://github.com/zed-industries/zed/blob/main/crates/gpui_web/src/ime_mirror.rs).
Test composition, replacing a selection, browser-menu cut/copy/paste, and keeping the caret visible when a tablet keyboard opens.
Expose Masonry's accessibility updates through browser semantics and route focus and actions back to the same widgets.
Check keyboard-only glyph selection and inspector editing with a screen reader, and exercise the pen and software keyboard on physical hardware.
Use fallback fonts for interface labels while keeping missing glyphs visible in proofs of the project font.

### 4. Keep compiled work off the interaction thread

Move compiled preview and TTF export to a Web Worker using the shared [font compiler](../src/font/compiler/mod.rs).
Keep live drawing and mark positioning on the shared editing path described in the [Arabic text layout plan](ARABIC-TEXT-LAYOUT-PLAN.md).
Send an immutable input snapshot with its document identity and revision, coalesce pending previews, and publish only preview results that still match the open document.
Measure the main-thread cost of preparing and transferring that snapshot as well as the worker's compile time.
An export should finish from the snapshot the user requested.
Start a large compile, continue drawing, and switch documents before the result arrives.
Verify that input stays responsive, a late proof cannot replace the current one, and the downloaded font contains the requested revision.

### 5. Qualify a browser editing release

Run the design session across desktop Chromium, Firefox, and WebKit, using each browser's available save path.
Retain the existing [source round-trip](../web/portable-source.cjs) and [recovery](../web/recovery.cjs) checks, and repeat the interactive workflow on a Retina desktop and a touch or pen tablet.
Record browser-specific limitations and compare each result with the baseline before claiming parity.
For potential upstream work, start with target-specific runtime features in Xilem, then the browser surface and input adapters proven above. [Current compatibility workaround](../web/README.md#framework-compatibility) · [Linebender contribution notes](upstream/linebender/README.md)

## When to reconsider

Continue with the shared canvas while the next failure can be addressed in the browser host, a shared widget, or a Linebender dependency.
For example, an unavailable WebGPU adapter selects a fallback, and a missing clipboard event belongs in the host.
Revisit the architecture when a required workflow still fails after a focused attempt at that layer, such as a screen reader being unable to edit an inspector or repeated missed frames making precision drawing impractical on target hardware.
Record the reproduction, expected and observed behavior, affected devices, attempted fix, and the smallest alternative that addresses the failure.
At that point a native HTML control or a DOM-rendered panel can be evaluated against the same test before considering a separate React or Vue front end.
