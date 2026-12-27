# Arabic script context (`arab`)

Right-to-left Naskh and modern Arabic construction, flat `kashida` joining-band welds, dotless skeleton decomposition, and mandatory ligature rules.

## Hero seed order

1. Wave 0 controls: `alef-ar`, `behDotless-ar`, `behDotless-ar.init`, `behDotless-ar.medi`, `behDotless-ar.fina`, `seen-ar`, `seen-ar.medi`, `noonghunna-ar`, `ain-ar`, `ain-ar.medi`, `kashida-ar`.
   Lock the horizontal joining band (`y_join` and stroke thickness), tooth pitch, bowl depth, and `alef` height on these seeds before expanding.
2. Wave 1 canonical marks (`nuqta` and harakat): `dotabove-ar`, `dotbelow-ar`, `dotcenter-ar`, `twodotshorizontalabove-ar`, `twodotshorizontalbelow-ar`, `threedotsupabove-ar`, `hamzaabove-ar`, `fatha-ar`, `kasra-ar`, `damma-ar`, `shadda-ar`.
3. Wave 2 dotless skeletons: `hah-ar`, `dal-ar`, `reh-ar`, `sad-ar`, `tah-ar`, `fehDotless-ar`, `qafDotless-ar`, `kaf-ar`, `lam-ar`, `meem-ar`, `heh-ar`, `waw-ar`, `alefMaksura-ar` across their `.isol`, `.init`, `.medi`, and `.fina` positional forms.
4. Wave 3 mandatory ligatures: `lam_alef-ar` and `lam_alef-ar.fina` (plus hamza/madda variants).

## Joining-band (`kashida`) weld invariant

- Establish one canonical joining band `[y_join_bottom, y_join_top]` defined by `kashida-ar` (typically sitting cleanly on `y = 0..t_join`).
- Every `.init` and `.medi` left exit stub and every `.medi` and `.fina` right entry stub MUST terminate cleanly on that exact `[y_join_bottom, y_join_top]` band with a `5–15` UPM (target `8` UPM) horizontal overlap past the advance boundary so adjacent glyphs weld with zero step and zero micro-gap.
- Never let Nano Banana taper or drift joining stubs across separate glyph traces; verify and snap exit/entry bands deterministically.

## Tooth rhythm and dotless skeleton composition

- Keep tooth height, stroke weight, and horizontal spacing consistent across `seen-ar.medi` (`س`) and repeated `behDotless-ar.medi` (`ببب`) while keeping `seen` teeth slightly tighter than separate letter bowls so readers can count teeth immediately at text size.
- Never trace freehand dots inside dotted letters (`beh-ar`, `teh-ar`, `theh-ar`, `jeem-ar`, `khah-ar`, `sheen-ar`, `feh-ar`, `qaf-ar`, `noon-ar`).
  Always trace dotless skeletons plus one canonical `nuqta` dot family and compose via shared `top`, `bottom`, and `center` anchors aligned with `assets/data/arabic-skeletons.toml`.
- Wire OpenType `isol`, `init`, `medi`, `fina`, `ccmp`, and mandatory `rlig` (`lam-ar.init + alef-ar.fina -> lam_alef-ar`) using Runebender's Arabic feature generator.
- Design `lam_alef-ar` (`لا`) as a cohesive diagonal or looped ligature, never two colliding vertical stems.

## Proof words

- Joining and tooth rhythm: `ببب ب سسس س بسبسب`.
- Mandatory ligatures and common words: `باب كتاب سبب لا لإ لأ لآ`.
- Vocalized mark collision check: `بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ`.
