# Google Fonts compatibility baseline

December 13, 2026 · Runebender `b9d7747e` · macOS

Use disposable copies for evaluation and keep the upstream build as the release authority.
The [Google Fonts production guide](https://googlefonts.github.io/gf-guide/build.html) requires reproducible builds.
The [QA guide](https://googlefonts.github.io/gf-guide/qa.html) identifies Fontspector as the primary checker.

## Editing and native export

We selected one upright variable source per family at the catalog revision linked below.
We compiled the original with fontc 2.0.1, changed one advance to 777 through the headless EditSession and Project, saved, reopened and compiled with the same external compiler.
The target was A except for alef-ar, ka-deva and khoKhai-thai in the Noto sources.
Six of nine independently buildable sources survived this operation.
Each Noto package changed only the requested width in one glyph file.
This covers one operation and does not establish interactive editor parity.

We separately exported untouched sources with a single-source YAML config and `buildStatic: false`.
For each available pair we ran Fontspector 1.9.3 on each binary in isolation under the catalog filename.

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
| [Cabin](https://github.com/googlefonts/Cabin/tree/70efa8c3179359cc50b01ca184fec8a694156140/sources/CabinRegular_v3001.glyphs) | Saved but failed to compile | 6 | 12 |
| [Cairo](https://github.com/googlefonts/Cairo/tree/73d16933c6a0f341c27a69e401da83dcb0d53114/sources/Cairo.glyphs) | Passed | 13 | 17 |
| [Frank Ruhl Libre](https://github.com/googlefonts/frankruhllibre/tree/2372d1998e51dc011f86554c0d23f1ccf44afddf/sources/FrankRuhlLibre.glyphs) | Import blocked | — | — |
| [Fraunces](https://github.com/undercasetype/Fraunces/tree/d6d385783609ceb11ac0f220f3abd9f1631c8a36/sources/Roman/Fraunces.designspace) | Original also failed to compile | — | — |
| [Heebo](https://github.com/googlefonts/heebo/tree/76c7d538568d3e6d7f052a12c5675c84430df25f/sources/Heebo.glyphs) | Passed | 9 | 10 |
| [Noto Sans Arabic](https://github.com/notofonts/arabic/tree/6c8320740db19efbb3127c3697b0ee5d0fa62319/sources/NotoSansArabic.glyphspackage) | Passed | 13 | 18 |
| [Noto Sans Devanagari](https://github.com/notofonts/devanagari/tree/e123d230c160ebe949d731cc19017cdb354180d1/sources/NotoSansDevanagari.glyphspackage) | Passed | 11 | 17 |
| [Noto Sans Thai](https://github.com/notofonts/thai/tree/f8f3f024703f9d939d02f4e2fe16f1d5a39ca963/sources/NotoSansThai.designspace) | Import blocked | — | — |
| [Oswald](https://github.com/googlefonts/OswaldFont/tree/89795261ac9eeb9aa8cd99f43982c4e4b0e53261/sources/Oswald.glyphs) | Passed | 7 | 8 |
| [Rubik](https://github.com/googlefonts/rubik/tree/9167c98fa8699d75ee51769eba20d81beb16bcb5/sources/Rubik.glyphs) | Passed | 7 | 10 |

All seven native exports added a failure for `googlefonts/use_typo_metrics`.
Six changed axis ranges or defaults relative to the reference, with Rubik the exception.
Both conversion and compiler versions can affect these results.

## Conditions for broadening the pilot

1. Validate staged sources before replacement.
   Cabin saved three coordinates for two axes and still reopened internally.
   Require an independent build and verify unchanged records, including numeric precision in Cairo and Heebo.
2. Handle negative winDescent in Frank Ruhl Libre and preserve source copy directives in Noto Sans Thai.
   Check Fraunces separately with its own build recipe.
3. Preserve user coordinates and default masters across import, preview and export.
   Compare named instances and intermediate shaping against the project build.
4. Reject unsupported output operations or delegate them to the upstream builder.
   A variable-only copy of the Noto Sans Arabic recipe requested GF_Latin_Core through includeSubsets but native export succeeded without U+0041.
5. Require reviewed Fontspector deltas, script-specific rendered proofs and real designer trials covering features, kerning, contours, undo and recovery before approving a workflow.
