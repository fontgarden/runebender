---
name: runebender-path-hygiene
description: Audit and clean up lumpy, kinked, over-pointed, or self-overlapping glyph outlines in the open Runebender editor using extrema, Magic Triangle, straight-stem, and corner-vs-smooth rules, staged as a proposal.
surface: runebender-live-v1
---

# Clean glyph path hygiene

Glyph: {{glyph}}. Source id: {{source}}.

Stage repairs as a proposal only. Never save the font or alter designer mark labels.

1. Connect to the live session (`editor_sessions` -> `editor_connect`) if not already connected, then read `project_info`, `editor_context`, and `design_context` (noting the active design standard grid and `drawing-good-paths` rules).
2. Run `analyze_glyph` and `read_glyph` on `{{glyph}}`, and capture a visual `proof` with `annotate: ["points", "continuity", "underlay"]` (or `["points", "curvature"]` when no specimen underlay exists). Look directly at the rendered image before planning edits.
3. Diagnose every path-hygiene defect against the six core rules:
   - **Twisted ear loops & self-intersections**: Find any junction where a sharp concave turn (such as a serif curl or bowl waist meeting a stem) was mistakenly marked `smooth: true`, forcing a handle backward into an overlapping loop. Convert that junction to a clean **Corner point** (`smooth: false`) and delete any redundant loop points or accidental ink-bleed pinholes.
   - **Lumpy straight stems & flat floors**: Find vertical stems, horizontal bars, inner counter walls, or flat baselines broken into multiple wavy curve nodes. Collapse intermediate wobble nodes so the stem or floor is a single clean `line` segment (or one subtle two-point tapered curve) aligned to the font's structural grid.
   - **Extrema & orthogonal handles**: Verify on-curve nodes sit at true N/S/E/W extrema with strictly horizontal (`dy = 0`) or vertical (`dx = 0`) handles, and remove unnecessary non-extremum points unless they mark a true S-inflection spine.
   - **Magic Triangle & handle balance**: Check that no single-arc handles cross each other, overshoot their tangent intersection triangle, or collapse below `12%` of the segment chord (`handle_health.collapsed_count == 0`), and keep the handle-to-handle line roughly parallel to the endpoint chord.
   - **Underlay fidelity**: When a placed specimen image is present, verify `underlay_fit.mismatch_segments` is empty and outlines track the true typographic edge rather than slicing across ink or chasing 1-pixel scan noise.
4. Stage the cleaned outline via `propose_edits` using the current foreground `revision`, keeping contour winding (CCW outer, CW counters) and the active coordinate grid (`2`-unit subgrid / `8`-unit structural grid on Font.Garden, `1`-unit integer grid on Google Fonts) exact.
5. Re-run `analyze_glyph` and `proof` on the proposal layer to verify zero self-intersections, zero kinks, zero collapsed handles, and clean visual silhouette before presenting the before/after comparison for designer review.
