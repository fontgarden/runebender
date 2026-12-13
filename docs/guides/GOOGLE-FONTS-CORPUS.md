# Google Fonts compatibility checks

December 13, 2026 · macOS

Use disposable copies for evaluation and keep the upstream build as the release authority.
The [Google Fonts production guide](https://googlefonts.github.io/gf-guide/build.html) requires reproducible builds.
The [QA guide](https://googlefonts.github.io/gf-guide/qa.html) identifies Fontspector as the primary checker.

## Editing and native export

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

The [runner](../../scripts/font_corpus.py) edits only disposable copies.
It writes per-family logs, Fontspector JSON and a summary in `results.jsonl`.
The edit check compares parsed Glyphs 3 records, package membership and changed glyph records, or the original Designspace XML.
Cabin upgrades from Glyphs 2 to Glyphs 3, so it receives binary checks and no cross-version record equality claim.
The binary checks compare widths at combinations of axis minima, defaults and maxima.
The shaping comparison checks clusters, missing glyphs, advances and offsets at three axis locations.
It does not check rasterized appearance or glyph identity.
Additional native failing check IDs or shaping differences outside the reviewed strings in the manifest fail the run.

## Remaining limits

- The pinned Fraunces designspace places a label under axes.
  Standalone fontc reports a duplicate axis field before editing.
  The runner records that specific failure separately.
- Six of 186 native shaping samples differed, all for marked Arabic text in Cairo and Rubik.
  Investigate mark positioning on the Cairo ligature and the advance of Rubik’s composite mark.
- Heebo added a legacy accent failure.
  Rubik added nested component and STAT failures.
  Review these against the [axis registry](https://github.com/googlefonts/axisregistry) and complete family recipes.
- Run the actual [gftools](https://github.com/googlefonts/gftools) build for production.
  The native exporter rejects unimplemented options such as `includeSubsets`.
  The comparison uses minimal configs and offline QA, so it cannot certify complete releases.
- Before broadening the pilot, test paired italics, contour and feature edits, kerning, master changes, crash recovery and reopening in Glyphs App.
  Require script-specific rendered proofs and designer approval.
