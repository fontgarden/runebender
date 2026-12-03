// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Nufo source loading with a mutated glyph or font metadata file.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    let Some((&kind, payload)) = input.split_first() else {
        return;
    };
    if payload.len() > 16_384 {
        return;
    }
    let scratch = tempfile::tempdir().expect("create isolated fuzz fixture");
    let path = scratch.path().join("Source.nufo");
    let mut font = norad::Font::new();
    font.default_layer_mut()
        .insert_glyph(norad::Glyph::new("sample"));
    font.save(&path).expect("write nufo fixture");
    let affected = if kind % 2 == 0 {
        path.join("fontinfo.plist")
    } else {
        let layer = path.join("glyphs");
        std::fs::read_dir(layer)
            .expect("read glyph layer")
            .map(|entry| entry.expect("read glyph entry").path())
            .find(|entry| entry.extension().is_some_and(|ext| ext == "glif"))
            .expect("fixture GLIF")
    };
    std::fs::write(affected, payload).expect("write fuzz payload");
    let _ = nufo::Source::load(&path);
});
