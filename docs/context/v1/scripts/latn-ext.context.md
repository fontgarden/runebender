# Latin Extended script context (`latn-ext`)

European and Vietnamese Latin Extended construction traps, localization rules, and diacritic stacking guardrails.

## Polish *kreska* (`PLK`)

- Never reuse a flat, centered French `acute` for Polish `ó`, `ś`, `ź`, `ć`, `ń` and `Ó`, `Ś`, `Ź`, `Ć`, `Ń`.
- Draw `acutecomb.loclPLK` steeper (roughly 20–30 degrees off vertical rather than 40–50 degrees), slightly heavier at the upper end, and shifted rightward (+8–14% of base width) over `s`, `c`, `z`, `n`.
- Wire `locl` for `script latn; language PLK;` to substitute `acutecomb` and precomposed Polish acutes to their `.loclPLK` alternates.

## Romanian and Moldovan comma-below (`ROM`, `MOL`)

- Always draw `ș` (`scommaaccent` `U+0219`), `ț` (`tcommaaccent` `U+021B`), `Ș`, and `Ț` with a detached floating comma (`commabelowcomb` `U+0326`) below the baseline.
- Never attach a French or Turkish cedilla touching the bottom of `s` or `t`.
- Leave a clear optical gap (at least 18 UPM at 1000 UPM) below the baseline and map legacy `scedilla`/`tcedilla` via `locl` (`ROM`, `MOL`).

## Turkish, Azeri, and Kazakh casing (`TRK`, `AZE`, `KAZ`, `TAT`, `CRT`)

- Draft `idotless` (`ı` `U+0131`) first and compose `i` and all accented `í`, `ì`, `î`, `ï` from `idotless` plus combining marks so double dots never occur.
- Give capital `İ` (`Idotaccent` `U+0130`) full capital stem weight and a properly scaled `dotaccentcomb.case` with comfortable sidebearings.
- Include `locl` `TRK` (`sub i by i.loclTRK;`) so uppercase and lowercase conversions round-trip cleanly.

## German capital Eszett (`Germandbls` `U+1E9E`)

- Draft capital `ẞ` inside a `[B] [ẞ] [S]` strip on `baseline..cap_height` with zero descender drop.
- Give `ẞ` uppercase architecture: a flat top bar or crisp upper-left corner matching `B`/`E`/`F` and an open right aperture so it never reads like `B` or a scaled-up lowercase `ß`.

## Dutch `IJ` (`NLD`) and Catalan `ŀl` (`CAT`)

- Draft `IJ` inside `[L] [IJ] [U]` as a balanced digraph whose `J` tail harmonizes with `I`, and support `Jacute.loclNLD` when acute accents appear on `ÍJ́`.
- Place Catalan `periodcentered.loclCAT` at roughly `0.55 * x_height`, optically tucked between two `l` stems without opening an awkward word-space gap.

## Vietnamese stacked diacritics and `horn`

- Use compact circumflex and breve marks over `a`, `e`, `o` and offset `acute`, `grave`, and `hookabove` to the upper-right shoulder of the circumflex peak rather than stacking vertically into an oversized tower.
- Attach `horn` on `ơ`, `ư`, `Ơ`, `Ư` tangentially into the upper-right curve or stem so it never floats like a detached apostrophe.
- Proof Vietnamese stacks for zero mark collisions and vertical headroom: `Tiếng Việt`, `nghệ thuật`, `ửng hồng`, `ậ ệ ộ ự`.
- Proof European traps together: `źdźbło śćńó`, `și țeavă`, `İstanbul ılık`, `STRASSE STRAẞE`, `IJssel col·legi`.
