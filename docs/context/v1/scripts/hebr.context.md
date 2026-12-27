# Hebrew script context (`hebr`)

Right-to-left Square and contemporary sans Hebrew construction, reversed horizontal-bar contrast, and minimal-pair legibility gates.

## Hero seed order

1. Wave 0 controls: `he-hb` (`ה`), `vav-hb` (`ו`), `mem-hb` (`מ`), `samekh-hb` (`ס`).
   Lock horizontal bar weight, vertical stem weight, top alignment zone, and counter openness on these four seeds first.
2. Wave 1 minimal pairs: `bet-hb` (`ב`), `kaf-hb` (`כ`), `dalet-hb` (`ד`), `resh-hb` (`ר`), `het-hb` (`ח`), `tav-hb` (`ת`), `zayin-hb` (`ז`), `nun-hb` (`נ`), `finalnun-hb` (`ן`).
3. Wave 2 remaining letters and finals: `alef-hb` (`א`), `gimel-hb` (`ג`), `tet-hb` (`ט`), `yod-hb` (`י`), `lamed-hb` (`ל`), `ayin-hb` (`ע`), `pe-hb` (`פ`), `tsadi-hb` (`צ`), `qof-hb` (`ק`), `shin-hb` (`ש`), `finalkaf-hb` (`ך`), `finalmem-hb` (`ם`), `finalpe-hb` (`ף`), `finaltsadi-hb` (`ץ`).

## Critical contrast invariant (reversed from Latin)

- Authentic Hebrew stroke contrast is **reversed relative to Latin**: top roofs and bottom horizontal bases (`ב`, `ד`, `ה`, `ח`, `כ`, `מ`, `פ`, `ר`, `ת`) carry heavier weight than vertical stems (`h_bar > v_stem`).
- In modulated styles aim for `h_bar / v_stem` around `1.25–1.85`; even in low-contrast geometric sans keep `h_bar >= 1.05 * v_stem` and NEVER allow vertical stems to outweigh horizontal roof bars.
- Because Hebrew reading relies strongly on the upper horizontal roofline, keep top bars optically aligned along the Hebrew height zone (typically slightly below Latin cap height when harmonizing dual-script families).

## Mandatory minimal-pair legibility gates

- `ב` (`bet-hb`) vs `כ` (`kaf-hb`): `bet-hb` MUST have a crisp horizontal base heel protruding rightward past the right vertical stem (at least `0.04 * UPM`), while `kaf-hb` turns smoothly with no right heel.
- `ד` (`dalet-hb`) vs `ר` (`resh-hb`): `dalet-hb` MUST have a top roof overhang extending rightward past the right vertical stem (at least `0.04 * UPM`), while `resh-hb` forms a continuous rounded or mitered upper-right corner.
- `ה` (`he-hb`) vs `ח` (`het-hb`) vs `ת` (`tav-hb`): `he-hb` MUST keep an open detached gap above its left leg (at least `0.04 * UPM`), `het-hb` closes cleanly to the roof bar, and `tav-hb` terminates its left leg with a clear leftward foot.
- `ו` (`vav-hb`) vs `ז` (`zayin-hb`) vs `ן` (`finalnun-hb`): `vav-hb` has a short left-facing top hook on the baseline, `zayin-hb` has a roof projecting on both sides of its central stem, and `finalnun-hb` descends cleanly below the baseline.

## Nano Banana strip recipes and proof words

- Always draft lookalike pairs beside their counterparts: `[he-hb] [bet-hb] [kaf-hb]`, `[he-hb] [dalet-hb] [resh-hb]`, `[he-hb] [het-hb] [tav-hb]`, `[vav-hb] [zayin-hb] [finalnun-hb]`.
- Contrast and minimal-pair proofs: `היה חיה תחיה`, `בכ דר החת וזן`, `מם סם פף צץ כך`.
- Niqqud mark check: `הָ חַ תֵ הּ חִ תַ`.
