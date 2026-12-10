// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Lazy-loaded WebAssembly worker for offline Fontspector QA profiles.
//!
//! Kept separate from `runebender-browser` so visitors who do not run QA checks
//! never download the Fontspector profiles or their embedded metadata tables.

use std::path::PathBuf;

use runebender_core::analysis::fontspector;
use runebender_core::analysis::google_fonts::QaProfile;
use wasm_bindgen::prelude::*;

/// Inspect a compiled font binary with the requested Fontspector profile and return
/// JSON-encoded `Vec<Finding>`.
#[wasm_bindgen]
pub fn inspect_fontspector(
    profile: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<Vec<u8>, JsError> {
    let profile = match profile {
        "googlefonts" => QaProfile::GoogleFonts,
        "universal" => QaProfile::Universal,
        "opentype" => QaProfile::OpenType,
        "preflight" => QaProfile::Preflight,
        other => return Err(JsError::new(&format!("unknown QA profile: {other}"))),
    };
    let findings = fontspector::inspect(profile, vec![(PathBuf::from(filename), bytes.to_vec())])
        .map_err(|error| JsError::new(&error))?;
    serde_json::to_vec(&findings).map_err(|error| JsError::new(&error.to_string()))
}
