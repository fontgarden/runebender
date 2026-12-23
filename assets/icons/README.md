# Application icons

[icons.lilufo](icons.lilufo/) is the editable source for Runebender's toolbar, sidebar, proof, and chat icons.
Open `assets/icons/icons.lilufo` directly in Runebender to inspect or edit any icon as a live-stroked Bézier centerline, or edit its per-glyph JSON shard in `assets/icons/icons.lilufo/glyphs/<name>.json`.

## Grid and optical keylines

Every icon shares one consistent soft-geometric monoline design system:

- **UPM & vertical metrics:** 1024 UPM, 768 ascender and cap height, 576 x-height, -256 descender (matching Virtua Grotesk Regular).
- **Square frame:** `768 × 768` font units (`16 × 16` logical pixels at `48 u/px`, Y-up `0..768`).
- **Grid snap:** All authored on-curve points snap to `24 u` (`0.5 px`).
- **Safe live area:** Centerlines stay inside `96..672` (`2..14 px`) so even the heaviest optical size stays inside the `48..720` (`1..15 px`) safe area and never clips `0..768`.
- **Optical keylines (centerline coordinates):**
  - Circle: centered at `(384, 384)`, radius `264 u` (`120..648`).
  - Square: `144..624` (`480 × 480`), rounded corners `72 u` (`1.5 px`).
  - Horizontal rectangle: `x: 96..672`, `y: 168..600`, rounded corners `72 u`.
  - Vertical rectangle: `x: 168..600`, `y: 96..672`, rounded corners `72 u`.
- **Default live stroke (`style.json`):** `width: 72` (`1.5 px` at `16 px`), `cap: "round"`, `join: "round"`, `remove_overlap: true`.
- **Variable axes (`axes.json`):**
  - `opsz` (`12..24`, default `16`): automatically compensates stroke width (`opsz=12 → 84 u`, `opsz=16 → 72 u`, `opsz=24 → 56 u`) so icons stay optically balanced at `12 / 14 / 16 / 20 / 24 px`.
  - `wght` (`200..700`, default `400`): continuous stroke weight scaling (`48 u .. 96 u`).

## Non-destructive stroke rendering

On disk, stroked icons remain editable single open or closed centerlines with `"stroke": {"inherit": true}`.
Never destructively expand icons on disk.
At runtime (native and browser), `crates/runebender_core/build.rs` embeds `assets/icons/icons.lilufo/` directly into `runebender_core`.
`icon_lilufo` evaluates each optical-size bucket (`12`, `14`, `16`, `20`, `24`), expands strokes through `runebender_core::outline::effects::expand_and_merge_strokes` (`kurbo::stroke` + `linesweeper` boolean union), and caches a single non-overlapping filled `BezPath` per optical size.
This eliminates double-alpha blobs on translucent crossing strokes (`+`, `×`, `eye-closed`, disabled icons) and dogfoods Runebender's own font stroke expansion engine.

## Linting and visual review

Validate grid snapping, unique PUA codepoints, bounds, optical sizes, and ink density:

```sh
cargo run --locked -- icons lint assets/icons/icons.lilufo
```

Render a 2× retina contact sheet (Dark Gray and Light themes at `12 / 16 / 20 / 24 px`):

```sh
cargo run --locked -- icons sheet assets/icons/icons.lilufo --out /tmp/icons-sheet.png
```

Render a 4× wireframe proof showing the `16 × 16` pixel grid, safe margin, optical keyline, expanded silhouette, and editable centerlines:

```sh
cargo run --locked -- icons sheet assets/icons/icons.lilufo --wireframe --out /tmp/icons-wireframe.png
```

## Stable code points

Each icon has one stable Unicode Private Use Area code point.
New icons take the next unused PUA value without renumbering existing glyphs.
The `select-all-layers` glyph is reserved for multi-layer selection.

| Code point | Glyph |
|---|---|
| `U+E000` | `close` |
| `U+E001` | `coordinate-dot` |
| `U+E002` | `coordinate-dot-selected` |
| `U+E003` | `coordinate-grid` |
| `U+E004` | `disclosure-bullet` |
| `U+E005` | `disclosure-closed` |
| `U+E006` | `disclosure-open` |
| `U+E007` | `duplicate` |
| `U+E008` | `duplicate-repeat` |
| `U+E009` | `exclude` |
| `U+E00A` | `eye-closed` |
| `U+E00B` | `eye-open` |
| `U+E00C` | `flip-h` |
| `U+E00D` | `flip-v` |
| `U+E00E` | `glyph-grid` |
| `U+E00F` | `grid` |
| `U+E010` | `hyperpen` |
| `U+E011` | `intersect` |
| `U+E012` | `invert` |
| `U+E013` | `knife` |
| `U+E014` | `lasso` |
| `U+E015` | `list` |
| `U+E016` | `measure` |
| `U+E017` | `menu-check` |
| `U+E018` | `menu-chevron` |
| `U+E019` | `menu-down` |
| `U+E01A` | `minus` |
| `U+E01B` | `node-resize` |
| `U+E01C` | `pen` |
| `U+E01D` | `plus` |
| `U+E01E` | `preview` |
| `U+E01F` | `rot-ccw` |
| `U+E020` | `rot-cw` |
| `U+E021` | `save` |
| `U+E022` | `save-as` |
| `U+E023` | `select` |
| `U+E024` | `select-all-layers` |
| `U+E025` | `select-menu` |
| `U+E026` | `shape-ellipse` |
| `U+E027` | `shape-metaball` |
| `U+E028` | `shape-rectangle` |
| `U+E029` | `shapes` |
| `U+E02A` | `shapes-menu` |
| `U+E02B` | `sidebar-closed` |
| `U+E02C` | `sidebar-open` |
| `U+E02D` | `subtract` |
| `U+E02E` | `text` |
| `U+E02F` | `text-ltr` |
| `U+E030` | `text-rtl` |
| `U+E031` | `union` |
| `U+E032` | `brush` |
| `U+E033` | `download` |
| `U+E034` | `expand` |
| `U+E035` | `contract` |
| `U+E036` | `sidebar-right-open` |
| `U+E037` | `sidebar-right-closed` |
| `U+E038` | `components` |
| `U+E039` | `interpolation` |
| `U+E03A` | `info` |
| `U+E03B` | `label` |
| `U+E0A0` | `shape-ai` |
| `U+E0A1` | `mic` |
| `U+E0A2` | `send` |
| `U+E0A3` | `stop` |
| `U+E0A4` | `listening` |

## macOS application artwork

`runebender.png` is the temporary application artwork supplied by Eli as `runebender-app-icon-001.png` on October 17, 2026.
It is a 2048 × 2048 PNG with transparency, retained here so local builds do not depend on a Desktop file.
The macOS packaging script generates the required ICNS sizes using Apple's `sips` and `iconutil` tools.
Replace this file with approved artwork before a public release, or explicitly approve this temporary artwork and confirm its license and attribution requirements.
