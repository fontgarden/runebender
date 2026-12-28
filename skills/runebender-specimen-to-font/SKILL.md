---
name: runebender-specimen-to-font
description: Turn a dropped or named specimen image into a clean, organic G2-continuous draft font live in Runebender's Glyph Grid using the 4-stage pipeline: raw specimen crop, Nano Banana cleanup, procedural img2bez photo tracing, and Gemini Neon side-by-side visual review and outline cleanup.
surface: runebender-live-v1
---

# Specimen to font live in Runebender

Specimen: {{specimen}}.
Family: {{family}}.

Stream a purple-marked draft font into Runebender's Glyph Grid with live progress in `< 2 s` and the first traced glyphs arriving within `< 5 s`.
Runebender cascades each multi-glyph `specimen_populate` wave at one cell every `65 ms`, auto-scrolling and spotlighting each purple draft cell as it lands.
Never overwrite green or yellow designer-graded glyphs, never overwrite non-purple drawn glyphs, and never save the font automatically.

## 0. Immediate handshake (< 2 s)

1. Call `editor_sessions` and `editor_connect` to attach to the open Runebender window.
2. Call `editor_context` (reading `diagnostics.dropped_specimen` or the explicit specimen path), `project_info`, `font_info`, and `design_context` to record `document_epoch`, stable source id, and family rules.
3. Immediately call `specimen_populate` (`glyphs: []`, `stage: "Inspecting specimen & calibrating metrics…"`, `authorization: "user-approved"`) so Runebender's live progress bar lights up right away.

## 1. Stage 1 — Input Specimen Crop, Trace Mode & Metric Calibration

1. Do not segment the entire specimen sheet up front in silence.
2. Read `diagnostics.specimen_trace_mode` (or `diagnostics.dropped_specimen.trace_mode`) from `editor_context`:
   - If `"default"` (`Regular`), lock `trace_mode: "default"` to preserve sharp corners, straight stems, and curves.
   - If `"smooth"` (`Smooth`), lock `trace_mode: "smooth"` for all-smooth organic curves.
   - If `"auto"` (or omitted), visually inspect the specimen image and classify it: choose `"default"` for sans/grotesk, serif, slab, geometric, or monospaced faces with sharp corners and straight stems, or `"smooth"` for organic, Art Nouveau, brush, or rounded display faces, and announce your choice in the stage message.
3. Transcribe the visible text lines, estimate `expected_total`, and calibrate `px_per_upm` and each line's baseline.
4. Push `family_name`, `style_name`, vertical metrics, `expected_total`, and `stage: "Calibrating specimen crops & hero glyphs…"` with `specimen_populate` (`glyphs: []`, `authorization: "user-approved"`).
5. Crop each target glyph cleanly with `crop_px` and mask neighboring letter bleed via `sibling_boxes_px`.
6. Always preserve the raw specimen crop image as the ground-truth reference for Stage 4 visual verification so proportions, counters, eyelets, and optical quirks never drift from the original source.

## 2. Stage 2 — Nano Banana Cleaned-Up High-Res Image

1. When a specimen crop has low resolution, halftone grain, ink bleed, paper stains, neighbor touch, or missing strokes, or when synthesizing missing glyphs in calibrated `[left_ref] [target] [right_ref]` strips, announce the synthesis phase via `specimen_populate` (`glyphs: []`, `stage: "Cleaning glyph image with Nano Banana…"`, `authorization: "user-approved"`).
2. Generate an isolated, high-resolution, clean black-on-white glyph render with Nano Banana (`image-generator`) that removes neighbor bleed and paper texture while staying faithful to the raw specimen crop's silhouette and counters.
3. Save the Nano Banana render beside the raw crop so Stage 3 can trace and embed it as the clean underlay and Stage 4 can compare both images side by side.

## 3. Stage 3 — Procedural `img2bez` Trace

1. Trace each glyph through native `img2bez` via `trace_image_proposal` (`mode: "specimen"`, `profile: "photo"`, `crop_px`, `sibling_boxes_px`, `baseline_y_px`, `px_per_upm`, `trace_mode: "<default|smooth>"` from Stage 1, `populate: true`, `authorization: "user-approved"`), passing `restored_image_path` (CLI `--restored-image`) whenever a Nano Banana cleaned-up image was produced.
2. Always use `profile: "photo"` (CLI `--profile photo`) on Nano Banana diffusion renders as well as scanned crops so Runebender's resolution-aware de-wobble `pre_blur` filters out `2–4 px` AI diffusion ripples before iso-contour fitting while automatically rescuing any tiny interior eyelet counters lost to blur.
3. Stream 3–4 structural hero glyphs (`H`, `O`, `n`/`u`, `o`) first so the designer sees letters appear live within seconds, then stream remaining observed lines in micro-waves of `4–6` glyphs with descriptive `stage` updates.
4. Opt into `recover_valleys: true` only for stubborn 1.5 px ink-bled apertures on raw scans.

## 4. Stage 4 — Gemini Neon Visual Review & Outline Cleanup

1. Inspect `curve_audit` and `analyze_glyph` on every drafted glyph, checking `kink_count == 0`, `non_hv_extrema_count == 0`, `self_intersection_count == 0`, `magic_triangle_violation_count == 0`, `collapsed_handle_count == 0`, `bunched_node_count == 0`, `excess_quadrant_node_count == 0`, `flat_ripple_node_count == 0`, `mismatch_segment_count == 0`, and `raster_iou_permille >= 930`.
2. Render a side-by-side visual proof comparing BOTH the Original Specimen Input crop AND the Nano Banana Cleaned-Up Image against the Traced Vector Outline with Node IDs (`proof` with `annotate: ["underlay", "points", "curvature", "continuity"]`).
3. Look directly at both reference images alongside the traced nodes before approving or editing any glyph.
4. Delete every unnecessary intermediate slope node (`excess_quadrant_node_count`) and multi-node baseline, top, or stem ripple node (`flat_ripple_node_count`), and restore any counter, eyelet, terminal, or proportion detail where Nano Banana drifted from the Original Specimen Input.
5. Stage outline repairs with `propose_edits` (or re-stream via `specimen_populate` with `overwrite_drafts: true`), then visually verify the updated proof before moving on to the next glyph wave.

## 5. Final QA and completion banner

1. Run `spacing_scan`, `analyze_font`, and `google_fonts_qa` on the live source to verify sidebearings, stems, kinks, `glyphs_with_excess_quadrant_nodes == 0`, `glyphs_with_flat_ripple_nodes == 0`, and preparation findings.
2. Call `specimen_populate` (`glyphs: []`, `stage: "Specimen build complete — review purple drafts & press Cmd+S to Save As .lilufo"`, `complete: true`, `authorization: "user-approved"`).
3. Leave every drafted glyph marked purple so the designer can inspect the Glyph Grid or Proof view and press `Cmd+S` (`Save As`) to save as a `.lilufo` package.
