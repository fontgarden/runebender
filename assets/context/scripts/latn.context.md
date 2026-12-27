# Latin script context (`latn`)

Core Latin proportions, hero seed order, rhythm classes, and drafting guardrails for upright and italic faces.

## Hero seed order

1. Wave 0 controls: `H`, `O`, `n`, `o`, `a`, `g`.
   Lock stem weight, horizontal bar thickness, round overshoot, arch tension, and terminal cut on these six glyphs before generating the rest of the alphabet.
2. Wave 1 archetypes: `E`, `A`, `V`, `M`, `S`, `R`, `B`, `p`, `e`, `s`, `v`, `r`, `t`.
3. Wave 2 derived letters: derive straight stems from `H`/`n`, bowls from `O`/`o`, and diagonals from `V`/`v`.
4. Wave 3 figures and punctuation: harmonize `0`–`9` contrast with `O`/`H`, keeping `period` slightly heavier than horizontal hairlines so punctuation holds at text size.

## Contrast and alignment

- Upright Latin carries primary weight on vertical stems and downward left-to-right diagonals (`N`, `M`, `V`, `W`, `A` right leg, `Z` diagonal) while horizontal bars and upward diagonals carry lighter contrast.
- Round tops and bottoms (`O`, `C`, `G`, `Q`, `S`, `o`, `c`, `e`, `s`) overshoot flat zones (`baseline`, `x_height`, `cap_height`) by roughly 1.0–1.5% of UPM so optical height matches `H` and `n`.
- Pointed apices (`A`, `V`, `W`, `M`, `v`, `w`) overshoot slightly more than rounds when sharp, and stay flat when blunted.
- Keep `x_height` visually steady across flat tops (`n`, `u`, `x`, `z`) and round arches (`n`, `m`, `h`, `o`, `e`).

## Nano Banana strip recipes

- `[H] [target] [O]` for uppercase capitals (`B`, `D`, `E`, `F`, `P`, `R`, `K`, `N`, `M`, `S`, `G`).
- `[n] [target] [o]` for lowercase straight/round letters (`a`, `c`, `d`, `e`, `g`, `h`, `m`, `p`, `q`, `r`, `s`, `u`).
- `[V] [target] [H]` and `[v] [target] [n]` for diagonal letters (`A`, `K`, `W`, `X`, `Y`, `Z`, `k`, `w`, `x`, `y`, `z`).
- Always keep neighbor stems aligned to the same baseline, `x_height`, and `cap_height` before calling `trace_image_proposal`.

## Spacing classes and review

- Group straight-sided capitals on `=H` (`B`, `D`, `E`, `F`, `I`, `K`, `L`, `M`, `N`, `P`, `R`) and round capitals on `=O` (`C`, `G`, `Q`).
- Group straight lowercase left stems on `=n` (`h`, `i`, `k`, `l`, `m`, `p`, `r`) and round lowercase bowls on `=o` (`b`, `c`, `d`, `e`, `q`).
- Proof spacing and rhythm in control strings before kerning: `HHHOHOH OOO`, `nnnonon ooo`, `Hamburgefontsiv`, `adhesion minimum`.
