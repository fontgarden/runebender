// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! GLIF XML byte parsing and serialization.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &[u8]| {
    if input.len() <= 16_384
        && let Ok(glyph) = norad::Glyph::parse_raw(input)
    {
        let encoded = glyph.encode_xml().expect("decoded glyph serializes");
        let decoded = norad::Glyph::parse_raw(&encoded).expect("GLIF round trip");
        // Compare canonical XML so parseable NaNs do not fail float equality.
        assert_eq!(
            decoded.encode_xml().expect("decoded GLIF serializes"),
            encoded
        );
    }
});
