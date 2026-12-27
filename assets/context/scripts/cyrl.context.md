# Cyrillic script context (`cyrl`)

Cyrillic upright construction, contrast invariants, Bulgarian and Serbian localization, and true cursive italic forms.

## Hero seed order

1. Wave 0 controls: `En-cy` (`Н`), `O-cy` (`О`), `pe-cy` (`п`), `o-cy` (`о`), `a-cy` (`а`), `be-cy` (`б`).
   Establish shared stem weight, horizontal bar contrast, and x-height flat-top lock across these six seeds first.
2. Wave 1 archetypes: `Pe-cy` (`П`), `Ii-cy` (`И`), `Be-cy` (`Б`), `De-cy` (`Д`), `El-cy` (`Л`), `Zhe-cy` (`Ж`), `ii-cy` (`и`), `de-cy` (`д`), `el-cy` (`л`), `zhe-cy` (`ж`).
3. Wave 2 derived letters: `Ve-cy` (`В`), `Ge-cy` (`Г`), `Ze-cy` (`З`), `Ka-cy` (`К`), `Er-cy` (`Р`), `Es-cy` (`С`), `Te-cy` (`Т`), `U-cy` (`У`), `Ef-cy` (`Ф`), `Tse-cy` (`Ц`), `Che-cy` (`Ч`), `Sha-cy` (`Ш`), `Yeru-cy` (`Ы`), `Softsign-cy` (`Ь`), `Yu-cy` (`Ю`), `Ya-cy` (`Я`).
4. Wave 3 composites and localization: `Iishort-cy` (`Й`), `Io-cy` (`Ё`), `Shcha-cy` (`Щ`), Bulgarian `locl` `BGR`, and Serbian `locl` `SRB`.

## Critical contrast and anatomy guardrails

- `И` (`Ii-cy`) and `и` (`ii-cy`) are NEVER horizontally mirrored Latin `N`.
  Both vertical stems carry full `Н`/`п` vertical weight while the rising bottom-left-to-top-right diagonal is thinner (diagonal <= 0.88 of vertical stem width).
- Draft `Б` (`Be-cy`) in a `[Ve-cy] [Be-cy] [O-cy]` strip with a slightly more compact lower bowl than `В` and a crisp horizontal top arm overhanging rightward.
- Draft `Д` (`De-cy`) and `Л` (`El-cy`) in `[En-cy] [target] [Pe-cy]` with a straight full-weight right stem and an arched or flared lighter left leg, avoiding pointy Greek `Δ`/`Λ` triangles unless the whole typeface is strictly geometric.
- Keep the structural descender feet on `Д/д`, `Ц/ц`, and `Щ/щ` short (around `-0.14 * UPM`), clearly shallower than full `р`/`у` descenders.
- Lowercase `у` (`u-cy`) descends below the baseline like Latin `y` and must never look like a shrunken uppercase `У`.
- Give Cyrillic `breve` on `Й`/`й` slightly thickened terminals rather than reusing a thin Latin breve verbatim.
- Keep `З` (`Ze-cy`) structurally distinct from the numeral `3`.

## Bulgarian/Serbian `locl` and cursive italics

- Russian upright lowercase uses flat-topped small-cap forms (`в, г, д, ж, з, и, к, л, п, т`), whereas Bulgarian (`locl` `BGR`) uses ascending/descending upright forms (`в.loclBGR`, `д.loclBGR`, `г.loclBGR`, `и.loclBGR`, `п.loclBGR`, `т.loclBGR`) and Serbian (`locl` `SRB`) uses a distinctive `б.loclSRB`.
- In cursive italic masters, never mechanically slant upright `т, г, д, и, п`.
  Draw true Cyrillic cursive italics: `т` as an `m`-form, `и` as a `u`-form, `п` as an `n`-form, `г` as a reversed-`s`, and `д` as a cursive `g`/`∂` form.

## Proof words

- Control and contrast rhythm: `НОНОН нонон ПНПНП пнпнп ИЙИЙ ийий`.
- Form audit string: `БВГДЖЗКЛФЦЧШЩЯ бвгджзклфцчшщя`.
- Sentence proof: `Съешь ещё этих мягких французских булок, да выпей же чаю.`
