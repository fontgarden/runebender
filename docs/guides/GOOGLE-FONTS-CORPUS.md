# Google Fonts compatibility checks

December 13, 2026 · macOS

Use disposable copies for evaluation and keep the upstream build as the release authority.
The [Google Fonts production guide](https://googlefonts.github.io/gf-guide/build.html) requires reproducible builds.
The [QA guide](https://googlefonts.github.io/gf-guide/qa.html) identifies Fontspector as the primary checker.

## Extended trial across 50 families

Keep the upstream build for production and restrict editor trials to backed-up copies.
This is a purposive sample of upright variable sources, weighted toward single-file Glyphs projects.
It does not measure coverage of the entire catalog, complete family build recipes, browser interaction, visual quality or interoperability with the Glyphs application.

- The width trial passed for all 48 independently buildable sources.
  It checked saved records, reopening, external recompilation, axis and instance data, sampled advances and new Fontspector failure IDs.
  Fraunces failed before editing on an axis field and Work Sans referenced missing bracket glyphs in the original titling feature.
- On separate copies, 47 families passed all eight operations.
  We moved an outline point, undid and redid the move, changed an anchor, transformed a component, edited kerning, switched masters and appended a positioning feature.
  The probe checks history and master switching in memory and checks persisted edits after reopening.
  Noto Sans Telugu passed five operations because its target glyph lacked an on-curve point.
  All 48 rebuilt with fontc and HarfBuzz measured the intended seven-unit advance increase when enabling the test feature.
  Only the feature received an independent behavioral check in this combined trial.
- The Noto Sans Arabic package now retains its Glyphs 2 records through the combined trial.
  Runebender compares the staged package with the intended edits before replacing the original.
  Fraunces still failed to open and Work Sans still failed to rebuild.
- Native exports introduced failing Fontspector check IDs in three families, down from 17 at `9bd006f7`.
  All 48 matched their reference axis ranges, named instance coordinates and encoded character sets.
  All 903 HarfBuzz samples matched, including 123 new samples of `74` with tabular figures and kerning enabled.
  The previous build differed on 18 samples across Cairo, Onest, Readex Pro and Rubik.

We re-exported every independently buildable source and compared it with the pinned fontc reference and its existing offline Fontspector report.
For editing, this table combines the previous trial with fresh width checks on Montserrat, Onest, Space Grotesk, Spline Sans Mono, Noto Sans Arabic and Noto Sans Devanagari.
We repeated combined edits on Onest, Spline Sans Mono and both Noto packages.
Each family links to the source revision.
The last two columns compare untouched native exports with fontc, independently of the editing trials.
A dash means no new check ID or no available comparison.
An unchanged check ID can still hide a change in the number or severity of findings.

| Family | Width | Combined edits | Additional native failing checks | Changed shaping samples |
| --- | --- | --- | --- | ---: |
| [cabin](https://github.com/googlefonts/Cabin/tree/70efa8c3179359cc50b01ca184fec8a694156140) | passed | passed | — | 0 |
| [cairo](https://github.com/googlefonts/Cairo/tree/73d16933c6a0f341c27a69e401da83dcb0d53114) | passed | passed | — | 0 |
| [frankruhllibre](https://github.com/googlefonts/frankruhllibre/tree/2372d1998e51dc011f86554c0d23f1ccf44afddf) | passed | passed | — | 0 |
| [fraunces](https://github.com/undercasetype/Fraunces/tree/d6d385783609ceb11ac0f220f3abd9f1631c8a36) | baseline unavailable | edit failed | — | — |
| [heebo](https://github.com/googlefonts/heebo/tree/76c7d538568d3e6d7f052a12c5675c84430df25f) | passed | passed | — | 0 |
| [notosansarabic](https://github.com/notofonts/arabic/tree/6c8320740db19efbb3127c3697b0ee5d0fa62319) | passed | passed | — | 0 |
| [notosansdevanagari](https://github.com/notofonts/devanagari/tree/e123d230c160ebe949d731cc19017cdb354180d1) | passed | passed | — | 0 |
| [notosansthai](https://github.com/notofonts/thai/tree/f8f3f024703f9d939d02f4e2fe16f1d5a39ca963) | passed | passed | — | 0 |
| [oswald](https://github.com/googlefonts/OswaldFont/tree/89795261ac9eeb9aa8cd99f43982c4e4b0e53261) | passed | passed | — | 0 |
| [rubik](https://github.com/googlefonts/rubik/tree/9167c98fa8699d75ee51769eba20d81beb16bcb5) | passed | passed | googlefonts/STAT/axisregistry, googlefonts/STAT/compulsory_axis_values | 0 |
| [figtree](https://github.com/googlefonts/figtree/tree/032dfa7fe219ef3a02890d6d3add84eacc9aebfe) | passed | passed | — | 0 |
| [literata](https://github.com/googlefonts/literata/tree/0c2761b727a1b3a7cffd313c37f0f5163dfc7a63) | passed | passed | — | 0 |
| [commissioner](https://github.com/googlefonts/Commissioner/tree/7fbf3f7d183e3b211a1a027ce8de44f41a87e8c1) | passed | passed | — | 0 |
| [readexpro](https://github.com/googlefonts/readexpro/tree/563dfbb36ae45e52ec50829b016ce724ac2fca70) | passed | passed | googlefonts/STAT/compulsory_axis_values | 0 |
| [montserrat](https://github.com/JulietaUla/Montserrat/tree/cc8daf2e7085006b9c112542fc82b58afc13521d) | passed | passed | — | 0 |
| [quicksand](https://github.com/googlefonts/QuicksandFamily/tree/02ead1c009102a433b9cd155f611df1e5f49bd9c) | passed | passed | — | 0 |
| [outfit](https://github.com/googlefonts/Outfit-Fonts/tree/902773808eb372f70fb34e8946dd1ffe604efc79) | passed | passed | — | 0 |
| [nunito](https://github.com/googlefonts/nunito/tree/8c6a9bb9732545b9ed53f29ec5e1ab0ff53c4e6f) | passed | passed | — | 0 |
| [onest](https://github.com/simpals/onest/tree/8739b1910618a15335e4cc48842052d0ee739ade) | passed | passed | — | 0 |
| [urbanist](https://github.com/googlefonts/Urbanist/tree/549716453f76335ccc5a9e537cbe0da03d6fed34) | passed | passed | — | 0 |
| [worksans](https://github.com/weiweihuanghuang/Work-Sans/tree/b35c81086186162164947bd39574683073d9b268) | baseline unavailable | rebuild failed | — | — |
| [manrope](https://github.com/googlefonts/manrope/tree/6f81ebecdf65e4463b798cc07b16a4f8d5216917) | passed | passed | — | 0 |
| [mulish](https://github.com/googlefonts/mulish/tree/5503f7a18ce79870148b9f9cb8e592ac44c044c3) | passed | passed | — | 0 |
| [asap](https://github.com/Omnibus-Type/Asap/tree/2de32f20d7a0d48d4084adcf4bd6ac8115cf2f1a) | passed | passed | — | 0 |
| [epilogue](https://github.com/googlefonts/Epilogue/tree/7a46afad13fd6e996e387559478fe8b4c7bb1807) | passed | passed | — | 0 |
| [bitter](https://github.com/googlefonts/BitterPro/tree/3238d7ae2cb0b564b81225d68b3c893a40b1d3ce) | passed | passed | — | 0 |
| [bodonimoda](https://github.com/googlefonts/Bodoni/tree/30ce6cdc354ef179a3b72ba0f0e71826e599348c) | passed | passed | tabular_kerning | 0 |
| [comfortaa](https://github.com/alexeiva/comfortaa/tree/4aa21cfb7b018629dcf17aab6220e638411c7164) | passed | passed | — | 0 |
| [crimsonpro](https://github.com/googlefonts/CrimsonPro/tree/24e8f7bf59ec45d77c67879ad80d97e5f94c787b) | passed | passed | — | 0 |
| [karla](https://github.com/googlefonts/karla/tree/69b25f663101efb4113dd7ed416c120dd2dce56a) | passed | passed | — | 0 |
| [lemonada](https://github.com/googlefonts/Lemonada/tree/21a53a1760f6f3c3e585bc50bc3463e97f1fa7e6) | passed | passed | — | 0 |
| [lora](https://github.com/googlefonts/Lora-Cyrillic/tree/403b1a66ca2e79f81d749c5299559e168591a4df) | passed | passed | — | 0 |
| [publicsans](https://github.com/googlefonts/public-sans/tree/c7923167a592d941646f99fb7b5fba17aa7d69e1) | passed | passed | — | 0 |
| [spacegrotesk](https://github.com/floriankarsten/space-grotesk/tree/03507d024a01282884232081fc6011c09ff4e849) | passed | passed | — | 0 |
| [splinesansmono](https://github.com/googlefonts/SplineSansMono/tree/b167db03b7d7ae754bf7071c13415e7aeee7d073) | passed | passed | — | 0 |
| [baloo2](https://github.com/yanone/Baloo2-Variable/tree/da523dfa21aa0e376253d61c21e39146dc55702a) | passed | passed | — | 0 |
| [balooda2](https://github.com/yanone/Baloo2-Variable/tree/ffd6308743a5829fe6980ce86f5629ba0250df98) | passed | passed | — | 0 |
| [changa](https://github.com/googlefonts/changa-vf/tree/fb3207d4fe7234f610d0d4ef77dce01cfda57027) | passed | passed | — | 0 |
| [notosansarmenian](https://github.com/notofonts/armenian/tree/6eda0736b79b405c7151fd558c83ecec1c9c534c) | passed | passed | — | 0 |
| [notosansgujarati](https://github.com/notofonts/gujarati/tree/825b7f9e39b0eea6f02a4646ffa4ce18d482250a) | passed | passed | — | 0 |
| [notosansgurmukhi](https://github.com/notofonts/gurmukhi/tree/231c5c6e9c622c4ef3792ead7a91045af0ee610a) | passed | passed | — | 0 |
| [notosanshebrew](https://github.com/notofonts/hebrew/tree/d2ce986faa9c149e8961c7bceddb8e376760541a) | passed | passed | — | 0 |
| [notosanskannada](https://github.com/notofonts/kannada/tree/7eeac8993f890e3d8568ba909ae67f554113ea92) | passed | passed | — | 0 |
| [notosanskhmer](https://github.com/notofonts/khmer/tree/5d2251a4e32635c6657967a157759aac7a662fc9) | passed | passed | — | 0 |
| [notosanslao](https://github.com/notofonts/lao/tree/ab77daf4d8d6d9564da2dae84ae31bd9c971090f) | passed | passed | — | 0 |
| [notosansmalayalam](https://github.com/notofonts/malayalam/tree/ea3898d22b4659221728ad8a854c076c57e33836) | passed | passed | — | 0 |
| [notosansmyanmar](https://github.com/notofonts/myanmar/tree/bd348056676051ac9076de5737436f0308b0de29) | passed | passed | — | 0 |
| [notosanssinhala](https://github.com/notofonts/sinhala/tree/66e5a2ed9797e575222d6e7c5b3710c7bf68be79) | passed | passed | — | 0 |
| [notosanstamil](https://github.com/notofonts/tamil/tree/626575fa0c68c81dee17a0342003c08c0ab8375e) | passed | passed | — | 0 |
| [notosanstelugu](https://github.com/notofonts/telugu/tree/af5b949ed1906ead47608577d092fb013d3145d3) | passed | passed (skipped point move, redo, undo) | — | 0 |

## Original ten-family trial at `e5a8d644`

We selected one upright variable source per family at the catalog revision linked below.
We compiled the original with fontc 2.0.1, changed one advance to 777 through the headless EditSession and Project, saved, reopened and compiled with the same external compiler.
The target was A except for alef-ar, ka-deva and khoKhai-thai in the Noto sources.
Nine of nine independently buildable sources survived this operation, up from six at `b9d7747e`.
Each Noto package changed only the requested width in one glyph file.
This covers one operation and does not establish interactive editor parity.

We separately exported untouched sources with a single-source YAML config and `buildStatic: false`.
We ran Fontspector 1.9.3 on the original build, the external rebuild and the native export in isolation under the same catalog filename.

```sh
fontspector -p googlefonts --skip-network --json report.json path/to/font.ttf
```

Counts are distinct check IDs per binary with `worst_status` equal to `FAIL`.
Repeated messages for a check count once.
Reference means standalone fontc and native means Runebender export.
Neither includes full upstream recipe postprocessing.
A dash means no pair was available.

| Pinned source | External rebuild after editing | Reference | Native |
|---|---|---:|---:|
| [Cabin](https://github.com/googlefonts/Cabin/tree/70efa8c3179359cc50b01ca184fec8a694156140/sources/CabinRegular_v3001.glyphs) | Passed | 6 | 6 |
| [Cairo](https://github.com/googlefonts/Cairo/tree/73d16933c6a0f341c27a69e401da83dcb0d53114/sources/Cairo.glyphs) | Passed | 13 | 12 |
| [Frank Ruhl Libre](https://github.com/googlefonts/frankruhllibre/tree/2372d1998e51dc011f86554c0d23f1ccf44afddf/sources/FrankRuhlLibre.glyphs) | Passed | 5 | 5 |
| [Fraunces](https://github.com/undercasetype/Fraunces/tree/d6d385783609ceb11ac0f220f3abd9f1631c8a36/sources/Roman/Fraunces.designspace) | Original also failed to compile | — | — |
| [Heebo](https://github.com/googlefonts/heebo/tree/76c7d538568d3e6d7f052a12c5675c84430df25f/sources/Heebo.glyphs) | Passed | 9 | 9 |
| [Noto Sans Arabic](https://github.com/notofonts/arabic/tree/6c8320740db19efbb3127c3697b0ee5d0fa62319/sources/NotoSansArabic.glyphspackage) | Passed | 13 | 12 |
| [Noto Sans Devanagari](https://github.com/notofonts/devanagari/tree/e123d230c160ebe949d731cc19017cdb354180d1/sources/NotoSansDevanagari.glyphspackage) | Passed | 11 | 11 |
| [Noto Sans Thai](https://github.com/notofonts/thai/tree/f8f3f024703f9d939d02f4e2fe16f1d5a39ca963/sources/NotoSansThai.designspace) | Passed | 11 | 11 |
| [Oswald](https://github.com/googlefonts/OswaldFont/tree/89795261ac9eeb9aa8cd99f43982c4e4b0e53261/sources/Oswald.glyphs) | Passed | 7 | 7 |
| [Rubik](https://github.com/googlefonts/rubik/tree/9167c98fa8699d75ee51769eba20d81beb16bcb5/sources/Rubik.glyphs) | Passed | 7 | 9 |

No external rebuild introduced a new failing check ID.
Runebender matched the reference axis tags, limits, defaults, named instance coordinates and encoded character sets for all nine native exports.
The previous seven native exports all introduced a `googlefonts/use_typo_metrics` failure.
None did in this run.

## Reproduce the comparison

Use the Linux **Run workflow** option for the font corpus in [CI](../../.github/workflows/ci.yml), or run the following from the repository root with Python 3.11 or newer in a virtual environment.
Install Fontspector 1.9.3 on PATH.
The first run downloads the [pinned sources](../../scripts/font_corpus.json) and verifies their SHA-256 digests.
Keep the cache and use a new output directory for each run.
Omit `--fetch` to work offline.
Select a subset with repeated `--family` flags, for example `--family cabin --family notosansthai`.

```sh
cargo install --locked fontc --version 2.0.1
python3 -m pip install fonttools==4.69.1 openstep-plist==0.5.2 uharfbuzz==0.57.0
cargo build --locked --bin runebender
cargo build --locked -p runebender_editor --example corpus_edit
python3 scripts/font_corpus.py --fetch --cache output/font-cache --out output/font-check
```

The default run retains the original ten-family scope.
For the extended trial choose the 50-family workflow option or run the following command.

```sh
python3 scripts/font_corpus.py --fetch --extended --exercise --cache output/font-cache --out output/font-check-extended
```

The extended run is expected to exit nonzero while the documented blockers remain.
Use `--exercise` with `--family` for a focused retry.
Inspect `operations` for skipped checks even when `exercise_status` is `passed`.
The `native regression` status means the width check passed but native differences exceeded the reviewed manifest allowances.

The [runner](../../scripts/font_corpus.py) edits only disposable copies.
It writes per-family logs, Fontspector JSON and a summary in `results.jsonl`.
The edit check compares parsed Glyphs 2 or 3 records, package membership and changed glyph records, or the original Designspace XML.
Width-only edits now retain the original single-file Glyphs 2 format, including Cabin.
Other single-file Glyphs 2 edits may still upgrade the file and change unrelated metadata.
The binary checks compare widths at combinations of axis minima, defaults and maxima.
The shaping comparison checks clusters, missing glyphs, advances and offsets at three axis locations.
It does not check rasterized appearance or glyph identity.
Additional native failing check IDs outside the reviewed manifest allowances and any sampled shaping difference fail the run.

## Remaining limits

- The pinned Fraunces designspace places a label under axes.
  Standalone fontc reports a duplicate axis field before editing.
  The runner records that specific failure separately.
  On a disposable copy, moving both labels inside their corresponding axes allowed a width edit and reopen.
  Standalone fontc then rejected inconsistent components in `gcircumflex`.
  This diagnostic copy is excluded from the trial.
- The original Work Sans titling feature references missing bracket alternates.
  Resolve the baseline build using the upstream recipe before attributing this failure to editing.
- The Rubik and Readex Pro reference STAT tables each contain eight axis values.
  Both native exports have zero.
  The sources include variable export settings, while the current instance projection carries only single and static instances.
  Preserve those settings and style links before deriving STAT records.
  A targeted Rubik rerun verified its default master’s flattenComponents filter reduced maximum component depth from two to one and resolved the nested-component failure.
  Review these against the [axis registry](https://github.com/googlefonts/axisregistry) and complete family recipes.
- Fontspector reports tabular kerning on the native Bodoni Moda build alone.
  With tabular figures enabled at the default location, HarfBuzz measured the same advance for seven before four in both builds, 1059 with kerning and 1160 without.
  The reference encodes the left glyph in implicit class zero of a GPOS class pair.
  The native export uses an explicit nonzero class.
  Fontspector 1.9.3 skips the implicit class in this check, which explains the different reports.
  Both fonts apply the authored kerning, so changing the intended behavior would require a source decision.
- Run the actual [gftools](https://github.com/googlefonts/gftools) build for production.
  The native exporter rejects unimplemented options such as `includeSubsets`.
  The comparison uses minimal configs and offline QA, so it cannot certify complete releases.
- Before broadening the pilot, test paired italics, multi-session editing, adding and removing masters, crash recovery and reopening in Glyphs App.
  Require script-specific rendered proofs and designer approval.
