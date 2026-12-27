---
name: runebender-path-hygiene
description: Audit and clean up lumpy, kinked, over-pointed, or self-overlapping glyph outlines in the open Runebender editor using the 4-stage pipeline's visual review against original and cleaned references, parsimony checks, extrema, Magic Triangle, straight-stem, and corner-vs-smooth rules, staged as a proposal.
surface: runebender-live-v1
---

# Clean glyph path hygiene

Glyph: {{glyph}}.
Source id: {{source}}.

Stage repairs as a proposal only.
Never save the font or alter designer mark labels.

1. Connect to the live session (`editor_sessions` -> `editor_connect`) if not already connected, then read `project_info`, `editor_context`, and `design_context` (noting the active design standard grid and `drawing-good-paths` rules).
2. Run `analyze_glyph` and `read_glyph` on `{{glyph}}`, and capture a visual `proof` with `annotate: ["points", "continuity", "underlay"]` (or `["points", "curvature"]` when no specimen underlay exists).
3. When cleaning a glyph produced by the 4-stage pipeline (`Input Specimen -> Nano Banana Cleaned Image -> Procedural img2bez --profile photo Trace -> Visual Review & Cleanup`), compare the rendered proof with Node IDs side by side against BOTH the Original Specimen Input crop AND the Nano Banana Cleaned-Up Image before planning edits.
4. Look directly at the rendered images to catch both vector lumpiness and any counter, eyelet, terminal, or proportion drift introduced by Nano Banana relative to the Original Specimen Input.
5. Diagnose every path-hygiene and parsimony defect against the core rules:
   - **Excess quadrant nodes (`handle_health.excess_quadrant_node_count`)**: Find smooth non-extremum slope nodes where both adjacent cubic segments move monotonically in the same quadrant without an inflection, and delete those redundant nodes so each convex quarter-arch is a single clean cubic between true extrema.
   - **Flat baseline, top, and stem ripples (`handle_health.flat_ripple_node_count`)**: Find consecutive smooth nodes within `<= 10 u` in Y near the baseline or top (or `<= 6 u` in X near a vertical stem wall) that create multi-node ripples, and collapse intermediate wobble nodes into a single clean `line` segment or smooth two-point curve aligned to the structural grid.
   - **Twisted ear loops & self-intersections (`handle_health.self_intersection_count`)**: Find any junction where a sharp concave turn (such as a serif curl or bowl waist meeting a stem) was mistakenly marked `smooth: true`, forcing a handle backward into an overlapping loop; convert that junction to a clean **Corner point** (`smooth: false`) and delete any redundant loop points or accidental ink-bleed pinholes.
   - **Extrema & orthogonal handles**: Verify on-curve nodes sit at true N/S/E/W extrema with strictly horizontal (`dy = 0`) or vertical (`dx = 0`) handles, and remove unnecessary non-extremum points unless they mark a true S-inflection spine.
   - **Magic Triangle & handle balance (`handle_health.magic_triangle_violation_count`, `handle_health.collapsed_count`)**: Check that no single-arc handles cross each other, overshoot their tangent intersection triangle, or collapse below `12%` of the segment chord, and keep the handle-to-handle line roughly parallel to the endpoint chord.
   - **Dual-reference underlay fidelity (`underlay_fit.mismatch_segments`)**: Verify the outline tracks the true typographic silhouette and counters of the Original Specimen Input as well as the clean Nano Banana underlay rather than slicing across ink or chasing diffusion ripples.
6. Stage the cleaned outline via `propose_edits` using the current foreground `revision`, keeping contour winding (CCW outer, CW counters) and the active coordinate grid (`2`-unit subgrid / `8`-unit structural grid on Font.Garden, `1`-unit integer grid on Google Fonts) exact.
7. Re-run `analyze_glyph` and `proof` on the proposal layer to verify zero self-intersections, zero Magic Triangle violations, zero kinks, zero collapsed handles, zero `excess_quadrant_node_count`, zero `flat_ripple_node_count`, and clean visual match against both references before moving on.
