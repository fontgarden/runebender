# Greek script context (`grek`)

Modern Monotonic Greek uppercase and lowercase construction, cursive lowercase ductus, and capital `tonos` placement rules.

## Hero seed order

1. Wave 0 controls: `Eta` (`Η`), `Omicron` (`Ο`), `nu` (`ν`), `omicron` (`ο`), `alpha` (`α`), `gamma` (`γ`).
   Establish capital stem weight, cursive lowercase flow, diagonal tension, and x-height rhythm on these six seeds first.
2. Wave 1 archetypes: `Alpha` (`Α`), `Delta` (`Δ`), `Lambda` (`Λ`), `Pi` (`Π`), `Sigma` (`Σ`), `Omega` (`Ω`), `delta` (`δ`), `epsilon` (`ε`), `eta` (`η`), `kappa` (`κ`), `mu` (`μ`), `upsilon` (`υ`), `omega` (`ω`).
3. Wave 2 derived letters: `Beta`, `Gamma`, `Theta`, `Xi`, `Phi`, `Psi`, `beta`, `zeta`, `theta`, `iota`, `lambda`, `xi`, `pi`, `rho`, `sigma`, `sigmafinal` (`ς`), `tau`, `phi`, `chi`, `psi`.
4. Wave 3 accented letters and `case`: `Alphatonos` (`Ά`), `Epsilontonos` (`Έ`), `Etatonos` (`Ή`), `Iotatonos` (`Ί`), `Omicrontonos` (`Ό`), `Upsilontonos` (`Ύ`), `Omegatonos` (`Ώ`), lowercase tonos and dialytika composites.

## Capital `tonos` and `case` feature

- Never place `tonos` centered *above* a Greek capital like a Latin acute accent.
- In Modern Monotonic Greek, capital `tonos` (`tonos.case`) sits in the **upper-left margin beside the capital** (`Ά`, `Έ`, `Ή`, `Ί`, `Ό`, `Ύ`, `Ώ`), widening the left sidebearing so the accent clears the upper-left overhang cleanly.
- On `Α` (`Alphatonos`), tuck `tonos.case` slightly lower and closer to the left diagonal slope so it does not leave a floating gap.
- Always implement OpenType `case` (and all-caps conversion hygiene) so accented capitals strip `tonos` in all-caps runs (`sub Alphatonos by Alpha;`, keeping dialytika on `Ϊ`/`Ϋ`).

## Lowercase cursive ductus guardrails

- Avoid forcing rigid Latin vertical modularity onto Greek lowercase; Greek lowercase has a continuous, flowing cursive rhythm with rounded bottom turns and gentle entry/exit flares.
- Draw `ν` (`nu`) with a straight or slightly curved left stroke and an inward-curving right bow rather than a rigid geometric Latin `v`.
- Draw `κ` (`kappa`) with fluid curved diagonals (not a miniaturized uppercase `K`) and `υ` (`upsilon`) with a rounded asymmetric bowl and right inward hook (not a bare Latin `u`).
- Ensure `α` (`alpha`), `γ` (`gamma`), `δ` (`delta`), `ζ` (`zeta`), `ξ` (`xi`), `σ`/`ς` (`sigma`/`sigmafinal`), and `ω` (`omega`) share a coherent pen angle and counter density.
- Keep `σ` (`sigma`) and word-final `ς` (`sigmafinal`) clearly balanced in optical weight with `ο` and `α`.

## Nano Banana strip recipes and proof words

- `[Eta] [target] [Omicron]` for Greek capitals (`Delta`, `Lambda`, `Pi`, `Sigma`, `Omega`, `Theta`, `Phi`, `Psi`).
- `[omicron] [target] [nu]` for lowercase cursive forms (`alpha`, `gamma`, `delta`, `epsilon`, `kappa`, `lambda`, `upsilon`, `omega`, `sigma`, `sigmafinal`).
- Control and spacing proof: `ΗΟΗΟΗ νονονο αβγδεζηθικλμνξοπρσςτυφχψω`.
- Monotonic tonos proof: `Άλφα Έψιλον Ήτα Όμικρον Ώρα για δοκιμή τόνου.`
