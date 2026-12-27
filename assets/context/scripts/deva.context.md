# Devanagari script context (`deva`)

Devanagari `shirorekha` headline-bar invariants, open-top letter exceptions, width-binned `iMatra` hooks, half-forms, and mandatory `akhn` conjuncts.

## Hero seed order

1. Wave 0 controls: `ka-deva` (`क`), `pa-deva` (`प`), `ma-deva` (`म`), `ra-deva` (`र`), `va-deva` (`व`), `aaMatra-deva` (`ा`).
   Lock the `shirorekha` headline vertical band, vertical stem (`kana`) weight, knot/loop counter density, and baseline depth on these seeds first.
2. Wave 1 open-top and curved consonants: `dha-deva` (`ध`), `bha-deva` (`भ`), `tha-deva` (`थ`), `sha-deva` (`श`), `ga-deva` (`ग`), `ja-deva` (`ज`), `ta-deva` (`त`), `na-deva` (`न`), `la-deva` (`ल`), `sa-deva` (`स`), `ha-deva` (`ह`).
3. Wave 2 vowels, matras, and marks: `a-deva` (`अ`), `i-deva` (`इ`), `u-deva` (`उ`), `iMatra-deva` (`ि`) width alternates, `iiMatra-deva` (`ी`), `uMatra-deva` (`ु`), `uuMatra-deva` (`ू`), `eMatra-deva` (`े`), `aiMatra-deva` (`ै`), `virama-deva` (`्`), `anusvara-deva` (`ं`), `candrabindu-deva` (`ँ`).
4. Wave 3 half-forms and mandatory `akhn` ligatures: `k_half`..`s_half`, `reph` (`rphf`), `rakar` (`blwf`/`vatu`), and atomic `akhn` conjuncts `k_ssa-deva` (`क्ष`), `t_ra-deva` (`त्र`), `j_nya-deva` (`ज्ञ`).

## `Shirorekha` (headline bar) weld and open-top exceptions

- Lock every closed-top consonant and matra headline to one exact horizontal band `[y_headline_bottom, y_headline_top]` with `10–20` UPM negative sidebearing overlap on connecting edges so consecutive glyphs fuse into a seamless horizontal bar with zero staircase steps and zero white gaps.
- Respect mandatory open-top exceptions: `ध` (`dha-deva`), `भ` (`bha-deva`), `थ` (`tha-deva`), and `श` (`sha-deva`) (plus `अ`/`आ` top loop opening) MUST break the `shirorekha` over their left shoulder/loop and carry the headline bar ONLY across their right stem!
- Never draw a continuous closed headline bar across `ध`, `भ`, `थ`, or `श`, or they collide visually with `घ` (`gha`) and `म` (`ma`).

## `iMatra` (`ि`) landing, half-forms, and conjuncts

- Pre-base `iMatra` (`ि`) reorders left of the consonant cluster; calibrate its `top` anchor and provide width-binned alternates (`iMatra-deva.narrow`, `iMatra-deva`, `iMatra-deva.wide`, selected via `calt` / `pres`) so the overhead arch lands directly onto the consonant's vertical `kana` stem.
- Build `virama`-driven half-forms (`half`) cleanly by removing the right vertical stem where structurally appropriate, and ensure `k_ssa-deva` (`क्ष`), `t_ra-deva` (`त्र`), and `j_nya-deva` (`ज्ञ`) are drafted as cohesive `akhn` ligatures.
- Keep `uMatra` (`ु`), `uuMatra` (`ू`), and `virama` (`्`) anchored to bottom stem points without colliding into neighboring knots.

## Proof words

- `Shirorekha` alignment and open-top contrast: `कमल परम धन्य भारत शिक्षा`.
- `iMatra` width bins and half-forms: `कि ति मि किस्मत हिन्दी स्त्रियाँ`.
- Mandatory `akhn` conjuncts and marks: `क्षत्रिय ज्ञान राष्ट्र संगम चाँद`.
