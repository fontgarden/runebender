# Google Fonts Design Standard (1000 UPM, Integer Grid)

The Google Fonts standard prepares font sources for Google Fonts onboarding, `gftools builder`, and Fontspector `googlefonts` QA compliance.

## Vertical Metrics and OpenType Line Box

- **UPM**: `1000`, the traditional PostScript and Google Fonts baseline em square.
- **Default vertical zones**: `cap_height = 700`, `ascender = 800`, `x_height = 500`, `descender = -200`, and `overshoot = 14`.
- **OpenType line box**: `typo_ascender = 800`, `typo_descender = -200`, `typo_line_gap = 0`, `hhea_ascender = 800`, `hhea_descender = -200`, `hhea_line_gap = 0`, and `OS/2.fsSelection` bit 7 (`USE_TYPO_METRICS = true`).
- **Placeholder metrics**: default glyph width `600` and `space` width `260`.

## Coordinate Grid and Outline Hygiene

- **Integer coordinate grid (`modulus = 1`)**: Keep every on-curve point, off-curve handle, and advance width on whole integer units (`off_integer == 0`) with `allow_off_grid_handles = false`.
- **Curve continuity**: Maintain G2-smooth curve joins, H/V extremum handles, clean contour winding, and compatible point order across variable masters.
- **Editor snapping**: Grid spacing defaults to `1` unit with Shift nudge `4` units and Command+Shift nudge `32` units.

## Onboarding and QA Baseline

- **Coverage**: Start from the `GF_Latin_Core` 324-glyph baseline and expand to additional Google Fonts glyphsets as the family requires.
- **Licensing**: Target SIL Open Font License 1.1 (`OFL-1.1`) with consistent `copyright`, `license`, and `STAT` axis metadata.
- **QA gate**: Aim for zero `FAIL` results under Fontspector's `googlefonts` profile before delivery.
