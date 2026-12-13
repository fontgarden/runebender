---
name: runebender-draft-glyph
description: Draft one or more missing glyphs in the open Runebender editor using Nano Banana image generation and in-process img2bez tracing, staged as a purple draft proposal for the designer to review. Use when asked to draft, sketch, generate, or add missing glyphs from reference glyphs or reference images.
surface: runebender-live-v1
---

# Draft missing glyphs with Nano Banana and img2bez

Glyphs: {{glyphs}}. Source id: {{source}}.

The result is a purple draft proposal in the target source. Never overwrite a green-graded glyph and never save the font. All image generation uses the connected client's built-in image generator (Nano Banana) with no API key setup.

1. Connect and call `project_info`, `font_info`, and `design_context`. Confirm the stable source id, vertical metrics (cap height, x-height, baseline, descender), and family rules.
2. Pick 4 to 6 approved (green-graded when available) reference glyphs from the same source that share construction with the missing glyphs (for example `n`, `o`, `p`, `a` for lowercase or `H`, `O`, `E`, `A` for uppercase and bicameral scripts). Call `proof` with `contact_sheet: true` on those references so you have a clean visual reference sheet.
3. Choose the tracing mode:
   - **Single hero glyph (`strip` mode, recommended for 1–3 glyphs):** Ask the image generator for a flat, pure black-on-pure-white horizontal 3-glyph strip `[left_reference] [target] [right_reference]` on a shared baseline (for example `n ŋ o` or `H Ж O`), matching the reference contact sheet's stem weight, contrast, terminals, and proportions, with no texture, drop shadow, or perspective.
   - **Batch set (`sheet` mode, for 4+ glyphs):** Ask the image generator for a flat, pure black-on-pure-white `rows × cols` grid with optional light cyan cell borders and baselines, placing one known reference glyph (such as `H` or `n`) in cell `(0, 0)` and the target glyphs in the remaining cells.
   - **Isolated sketch or external reference (`single` mode):** Use when tracing a single isolated glyph image into an explicit vertical band.
4. Call `trace_image_proposal` with the generated image path, `mode`, `source`, `profile: "clean"` (or `"wild"` for scans), and reference glyph names (`left_reference`/`right_reference` for `strip`, or `reference_cell` for `sheet`). Colored non-ink guide lines are stripped automatically.
5. Inspect the staged proposal in Proof view (`editor_review` or `proof` on the proposal layer beside `n`/`o` or `H`/`O`). Report contour count, point count, estimated advance, and any areas that need hand Bézier cleanup.
6. If the designer draws red-pencil ink in Proof view, capture it with `review_proof` and pass the annotated image back to the image generator for a refined raster pass before re-tracing. Install only when asked.
