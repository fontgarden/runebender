// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Fontra glyph payload parsing in a confined fixture.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    if input.len() > 16_384 {
        return;
    }
    let scratch = tempfile::tempdir().expect("create isolated fuzz fixture");
    let path = scratch.path();
    std::fs::create_dir(path.join("glyphs")).expect("create glyph directory");
    std::fs::write(
        path.join("glyph-info.csv"),
        "glyph name;code points\nA;U+0041\n",
    )
    .expect("write glyph inventory");
    std::fs::write(path.join("font-data.json"), r#"{"unitsPerEm":1000,"fontInfo":{"familyName":"Sample"},"sources":{"m":{"name":"Regular","location":{}}}}"#)
        .expect("write font metadata");
    std::fs::write(path.join("glyphs/A^1.json"), input).expect("write glyph payload");
    let _ = runebender::formats::fontra::to_ufo_files(path);
});
