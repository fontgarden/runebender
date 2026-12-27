---
name: runebender-specimen-to-font
description: Turn a specimen image (dropped onto Runebender's Glyph Grid or passed by path) into a clean, organic G2-continuous font live in the editor using Gemini Neon, Nano Banana restoration/extrapolation, valley-aware img2bez tracing, and grayscale curve-comb audits.
surface: runebender-live-v1
---

# Specimen to font live in Runebender

Specimen: {{specimen}}. Family: {{family}}.

The result is a live purple-marked draft font streamed into the open Runebender Glyph Grid for the designer to inspect and save as a `.lilufo` package.
Never overwrite a green or yellow designer-graded glyph, never overwrite non-purple drawn glyphs, and never save the font automatically.

## 1. Connect and inspect the dropped specimen

1. Call `editor_sessions` and `editor_connect` to attach to the open Runebender window.
2. Call `editor_context` and read `diagnostics.dropped_specimen` (`path`, `width_px`, `height_px`, `sha256`), or use the explicit specimen path provided by the designer.
3. Call `project_info`, `font_info`, and `design_context` to record the `document_epoch`, stable source id, and any existing family metrics or design rules.

## 2. Segment lines, calibrate metrics, and mask neighbors

1. Inspect the specimen image to transcribe visible text lines, identify every distinct observed character, and determine the target family name, style name, UPM, ascender, descender, cap height, and x-height.
2. Measure line baselines to sub-pixel accuracy and compute `px_per_upm` from reliable cap-height or x-height anchors.
3. Crop each observed character with generous vertical padding and explicitly mask sibling bounding boxes before tracing so concave shapes such as `(`, `)`, `F`, `j`, and `R` never capture adjacent ink.

## 3. Trace and audit hero glyphs directly from the specimen first

1. Start with the structural hero glyphs (`H`, `n` or `u`, `o` or `a`) so stems, arches, bowls, terminals, and contrast are verified before scaling out.
2. Set the empty font's family name and vertical metrics once with `specimen_populate` (`glyphs: []`, `authorization: "user-approved"`), then trace and stream each observed hero crop **directly from the specimen scan** via `trace_image_proposal` (`mode: "specimen"`, `profile: "photo"`, `crop_px`, `sibling_boxes_px`, `baseline_y_px`, `px_per_upm`, `trace_mode: "organic"`, `populate: true`, `authorization: "user-approved"`) or headlessly via `runebender trace --mode specimen`.
3. Never run Nano Banana over clear observed specimen characters: `img2bez`'s `photo` profile already upscales low-resolution crops, de-textures paper/JPEG grain, refines handles against the source pixels, and preserves authentic proportions and decorative eyelets with minimal nodes (`~10–25` on-curve points per glyph). Reserve `restored_image_path` (`--restored-image`) strictly for characters whose ink is physically torn, missing, or illegible in the scan, and opt into `recover_valleys: true` (`--recover-valleys`) only when a severely ink-bled mid-gray valley fails to open under `photo` tracing.
4. Check `curve_audit` returned by `trace_image_proposal` and audit every hero glyph visually with `analyze_glyph` and `proof` using `annotate: ["underlay", "points", "curvature", "continuity"]`.
5. Confirm compact on-curve node counts, `line_segment_count == 0` for organic styles, `kink_count == 0`, `bunched_node_count == 0`, `non_hv_extrema_count == 0`, and faithful 1:1 visual alignment against the grayscale scan underlay.
6. Refine any failing crop box or sibling mask and re-stream with `trace_image_proposal` (`populate: true`) or `specimen_populate` (`overwrite_drafts: true`) until every hero glyph looks hand-drawn and faithful to the input.

## 4. Stream remaining observed glyphs live

1. Trace the remaining observed specimen glyphs in batches of up to 32 glyphs using the calibrated metrics and verified tracing settings.
2. Call `specimen_populate` in waves so the designer watches the Glyph Grid populate live with purple draft cells and calibrated grayscale crop underlays.
3. Run `proof` with `annotate: ["underlay", "curvature", "continuity"]` on complex or ink-bled glyphs to verify every subtle join and counter.

## 5. Synthesize missing glyphs, run QA, and hand off for `.lilufo` save

1. Identify missing alphabet letters, figures, punctuation, and diacritics needed for the requested glyphset.
2. Generate calibrated `[left_ref] [target] [right_ref]` Nano Banana strips flanked by approved hero glyphs and trace them via `trace_image_proposal` or stream them via `specimen_populate`.
3. Run `spacing_scan`, `analyze_font`, and `google_fonts_qa` on the live source to check sidebearings, stems, kinks, and preparation findings.
4. Leave every generated glyph marked purple so the designer can review cells in the Glyph Grid or Proof view and press `Cmd+S` (`Save As`) to save directly as a `.lilufo` package.
