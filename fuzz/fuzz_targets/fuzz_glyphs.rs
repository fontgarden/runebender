// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Glyphs source decoding and conversion.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    if input.len() <= 16_384
        && let Ok(text) = std::str::from_utf8(input)
    {
        let _ = runebender::formats::glyphs_import::glyphs_to_ufo_files(text);
    }
});
