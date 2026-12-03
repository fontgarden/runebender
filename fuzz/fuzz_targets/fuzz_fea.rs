// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Feature parsing in the in-memory shaping path.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    use runebender::text::shape::{ShapingFont, ShapingGlyph, ShapingSource};

    if input.len() <= 4_096
        && let Ok(text) = std::str::from_utf8(input)
    {
        let source = ShapingSource {
            units_per_em: 1000.0,
            glyphs: vec![ShapingGlyph {
                name: "A".into(),
                advance: 500.0,
                height: 0.0,
                unicodes: vec![65],
            }],
            features: text.into(),
        };
        let _ = ShapingFont::build(&source);
    }
});
