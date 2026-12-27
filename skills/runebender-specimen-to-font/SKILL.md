---
name: runebender-specimen-to-font
description: Stream a dropped or named specimen image into a clean, organic G2-continuous draft font live in Runebender's Glyph Grid with instant progress, direct img2bez tracing, grayscale curve-comb audits, and Nano Banana synthesis for missing glyphs.
surface: runebender-live-v1
---

# Specimen to font live in Runebender

Specimen: {{specimen}}. Family: {{family}}.

Stream a purple-marked draft font into Runebender's Glyph Grid with live progress in `< 2 s` and the first traced glyphs arriving within `< 5 s`.
Runebender cascades each multi-glyph `specimen_populate` wave at one cell every `65 ms`, auto-scrolling and spotlighting each purple draft cell as it lands.
Never overwrite green or yellow designer-graded glyphs, never overwrite non-purple drawn glyphs, and never save the font automatically.

## 1. Immediate handshake (< 2 s)

1. Call `editor_sessions` and `editor_connect` to attach to the open Runebender window.
2. Call `editor_context` (reading `diagnostics.dropped_specimen` or the explicit specimen path), `project_info`, `font_info`, and `design_context` to record `document_epoch`, stable source id, and family rules.
3. Immediately call `specimen_populate` (`glyphs: []`, `stage: "Inspecting specimen & calibrating metrics…"`, `authorization: "user-approved"`) so Runebender's live progress bar lights up right away.

## 2. Fast Line-1 calibration and first hero glyphs live (< 5 s)

1. Do not segment the entire specimen sheet up front in silence.
2. Transcribe the visible text lines, estimate `expected_total`, and calibrate `px_per_upm` and Line 1's baseline.
3. Push `family_name`, `style_name`, vertical metrics, `expected_total`, and `stage: "Streaming hero glyphs…"` with `specimen_populate` (`glyphs: []`, `authorization: "user-approved"`).
4. Crop, mask sibling bounding boxes, and stream 3–4 structural hero glyphs (`H`, `O`, `n`/`u`, `o`) one by one via `trace_image_proposal` (`mode: "specimen"`, `profile: "photo"`, `crop_px`, `sibling_boxes_px`, `baseline_y_px`, `px_per_upm`, `trace_mode: "organic"`, `populate: true`, `authorization: "user-approved"`) so the designer watches the first letters appear within seconds.

## 3. Audit heroes and stream observed lines in 4–6-glyph micro-waves

1. Verify hero `curve_audit` (`kink_count == 0`, `non_hv_extrema_count == 0`, `collapsed_handle_count == 0`, `mismatch_segment_count == 0`, `bunched_node_count == 0`, `raster_iou_permille >= 930`, and compact on-curve node counts) and inspect one grayscale underlay `proof` (`annotate: ["underlay", "points", "curvature", "continuity"]`).
2. Never run Nano Banana on clear observed characters because `img2bez`'s `photo` profile traces directly from the scan in ~40 ms per glyph with authentic proportions and open eyelets.
3. Reserve `restored_image_path` strictly for physically torn or missing ink, and opt into `recover_valleys: true` only for stubborn 1.5 px ink-bled apertures.
4. Refine any failing crop box or sibling mask and re-stream with `trace_image_proposal` (`populate: true`) or `specimen_populate` (`overwrite_drafts: true`).
5. Segment and stream the remaining observed characters line by line in micro-waves of `4–6` glyphs using `specimen_populate` with descriptive `stage` updates (such as `"Tracing Line 1 lowercase (a–f)…"`) or `trace_image_proposal` (`populate: true`), never buffering 30+ glyphs silently.

## 4. Announce and stream missing glyph extrapolations live

1. Before invoking Nano Banana (`image-generator`) for missing glyphs in calibrated `[left_ref] [target] [right_ref]` strips flanked by approved hero glyphs, call `specimen_populate` (`glyphs: []`, `stage: "Synthesizing missing glyphs (…) with Nano Banana…"`, `authorization: "user-approved"`) so the editor shows the active synthesis phase while images render.
2. Trace and stream each extrapolated glyph directly into the Glyph Grid as soon as each strip finishes.

## 5. Final QA and completion banner

1. Run `spacing_scan`, `analyze_font`, and `google_fonts_qa` on the live source to check sidebearings, stems, kinks, and preparation findings.
2. Call `specimen_populate` (`glyphs: []`, `stage: "Specimen build complete — review purple drafts & press Cmd+S to Save As .lilufo"`, `complete: true`, `authorization: "user-approved"`).
3. Leave every drafted glyph marked purple so the designer can inspect the Glyph Grid or Proof view and press `Cmd+S` (`Save As`) to save as a `.lilufo` package.
