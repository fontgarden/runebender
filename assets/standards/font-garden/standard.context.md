# Font.Garden Design Standard (1024 UPM, Dyadic 8/2 Grid)

Font.Garden is Runebender's default design standard, built around Virtua Grotesk's dyadic self-labeling `1024 UPM` ($2^{10}$) coordinate system and `.lilufo` source packages.

## Vertical Metrics and OpenType Line Box

- **UPM**: `1024` ($2^{10}$), enabling exact binary subdivision down to the `8`-unit structural grid and `2`-unit optical subgrid.
- **Default vertical zones**: `cap_height = 768` ($3 \times 256$), `ascender = 768`, `x_height = 576` ($9 \times 64$, or snapped to the nearest `8`-unit multiple when calibrated from a specimen), `descender = -256`, and `overshoot = 16`.
- **OpenType line box**: `typo_ascender = 1024`, `typo_descender = -256`, `typo_line_gap = 0`, `hhea_ascender = 1024`, `hhea_descender = -256`, `hhea_line_gap = 0`, `OS/2.fsSelection` bit 7 (`USE_TYPO_METRICS = true`), and `vendor_id = "FGDN"`.
- **Placeholder metrics**: default glyph width `640` and `space` width `256`.

## Dyadic Two-Tier Grid (`8 / 2`)

- **Structural tier (`8`-unit dot grid)**: Place flat metric anchors (`baseline = 0`, `x_height`, `cap_height`), plumb vertical and horizontal stem walls, bar heights, and outer H/V extrema on multiples of `8`.
- **Self-labeling popcount discipline**: Prefer low binary popcount (`popcount` 1–2, such as `64`, `80`, `96`, `128`) for primary stem widths, bar thicknesses, and advance widths so measurements read cleanly at a glance.
- **Optical tier (`2`-unit quarter-subgrid)**: Step curved on-curve joins, optical compensations, and G2 off-curve handles down to the `2`-unit subgrid (`off_2 == 0`).
- **No odd integers or off-grid floats**: Every on-curve point and off-curve handle sits strictly on even integer coordinates (`x % 2 == 0` and `y % 2 == 0`) with `allow_off_grid_handles = false`.
- **Advance widths (`8`-unit multiples)**: Quantize glyph advance widths to multiples of `8` (`width_off_8 == 0`) with `8`-unit sidebearing anchors where practical.

## Curve Quality Priority

- **Curve smoothness (G2 continuity) comes before popcount.**
- Keep every smooth join G1-collinear (`kinks == 0`), keep H/V extrema locked (`non_hv == 0`), and minimize curvature jumps (`g1_jumps`) on the `2`-unit subgrid rather than distorting an arc to force an `8`-unit or low-popcount coordinate.
- Prefer `.lilufo` packages when saving new Font.Garden fonts so `design.json`, `DESIGN.md`, calibrated specimen references, and native curves stay together.
