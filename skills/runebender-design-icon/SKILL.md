---
name: runebender-design-icon
description: Design, edit, lint, and visually verify a UI icon in Runebender's `.lilufo` icon set (`assets/icons/icons.lilufo`) using live non-destructive Bézier centerlines, optical keylines, and Vello contact sheets. Use when asked to add, redraw, or refine a Runebender UI icon.
surface: runebender-repo-v1
---

# Design a Runebender UI icon in `assets/icons/icons.lilufo`

Icon name: {{name}}. Concept: {{concept}}.

All Runebender UI icons live as single-glyph `.lilufo` JSON shards in `assets/icons/icons.lilufo/glyphs/<name>.json`.
Keep every stroked icon as an editable open or closed centerline skeleton with `"stroke": {"inherit": true}` — never bake or pre-expand strokes on disk.

## 1. Visual language & coordinate contract

- **Grid:** `16 × 16` logical pixels at `48 u/px` = `768 × 768` font units, Y-up (`y = 0` bottom, `y = 768` top, center `(384, 384)`).
- **Grid snap:** Every authored on-curve point MUST be an exact multiple of `24 u` (`0.5 px`).
- **Safe live area:** Keep stroked centerlines inside `[96..672]` (`2..14 px`) so even the `opsz = 12` (`84 u`) stroke expansion stays cleanly inside `[48..720]` and never clips `0..768`.
- **Default live stroke (`style.json`):** `width: 72` (`1.5 px` at `16 px`), `cap: "round"`, `join: "round"`, `remove_overlap: true`.
  - `opsz = 12` automatically widens to `84 u`; `opsz = 24` refines to `56 u`.
- **Optical keylines (centerline coordinates):**
  - **Circle:** center `(384, 384)`, radius `264 u` (`120..648`).
  - **Square:** `144..624` (`480 × 480`), corner radius `72 u` (`k = 0.552285 × 72 ≈ 39.76 u`).
  - **Horizontal rectangle:** `x: 96..672`, `y: 168..600`, corner radius `72 u`.
  - **Vertical rectangle:** `x: 168..600`, `y: 96..672`, corner radius `72 u`.
- **Filled accents (omit `stroke`):** Use sparingly ONLY for tiny dots, pupils (`r = 48..72 u`), small directional triangles, or active/filled toggle states.

## 2. Authoring template (`assets/icons/icons.lilufo/glyphs/<name>.json`)

Pick the next unused PUA code point listed in `assets/icons/README.md` (without renumbering existing glyphs), then write one compact shard:

```json
{
  "format_shard": "glyphs",
  "glyphs": {
    "example-icon": {
      "unicodes": ["U+E03B"],
      "origin": {
        "at": {},
        "width": 768,
        "v_advance": 768,
        "contours": [
          {
            "id": "stem",
            "role": "open",
            "winding": "open",
            "stroke": { "inherit": true },
            "segments": [
              ["M", "p0", [384, 144]],
              ["L", "p1", [384, 624]]
            ]
          }
        ]
      }
    }
  }
}
```

Use `"role": "outer", "winding": "ccw"` with a closing `["Z"]` or `["ZC", c1, c2]` for closed stroked loops (circles, rounded boxes, triangles) and filled accents.
Crossing stroked contours (like `+` or `×`) are automatically unioned via `linesweeper` at runtime, so author them as clean intersecting centerlines without breaking segments.

## 3. Lint and visually verify every edit

1. **Inspect siblings first:** Render related icons in the same toolbar or panel to match weight, density, and corner radius:
   ```sh
   cargo run --locked -- icons sheet assets/icons/icons.lilufo --only pen,hyperpen,brush,knife --out /tmp/siblings.png
   ```
2. **Lint the icon set (must report `Errors: 0  Warnings: 0`):**
   ```sh
   cargo run --locked -- icons lint assets/icons/icons.lilufo
   ```
3. **Render and visually inspect BOTH sheets** (inspect the PNGs directly — never approve an icon from JSON alone!):
   ```sh
   cargo run --locked -- icons sheet assets/icons/icons.lilufo --only <name>,plus,save,info --out /tmp/icon-check.png
   cargo run --locked -- icons sheet assets/icons/icons.lilufo --wireframe --only <name> --out /tmp/icon-wire.png
   ```
4. Check legibility at **12 px** and **16 px** on both Dark Gray and Light backgrounds, verify optical weight matches neighbors (`plus`, `save`, `info`), and refine coordinates until balanced.
5. Update the PUA table in `assets/icons/README.md` and run `cargo test -p runebender_core --lib ui::icons`.
