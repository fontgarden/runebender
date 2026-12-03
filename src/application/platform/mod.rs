// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The world outside the window: files, watching, and headless frames.

pub(crate) mod config;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod dialogs;
#[cfg(target_arch = "wasm32")]
#[path = "browser_dialogs.rs"]
pub(crate) mod dialogs;
pub(crate) mod export;
pub(crate) mod qa;

/// Browser font compilation and completion signals provided by the page.
#[cfg(target_arch = "wasm32")]
pub(crate) mod font_worker {
    use runebender::font::compiler::CompiledFont;
    use std::sync::Arc;
    use wasm_bindgen::prelude::*;
    use web_sys::js_sys::Uint8Array;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(catch, js_namespace = ["window", "runebender"], js_name = downloadExport)]
        pub(crate) async fn download_export(
            name: &str,
            snapshot: Vec<u8>,
        ) -> Result<JsValue, JsValue>;
        #[wasm_bindgen(js_namespace = ["window", "runebender"], js_name = exportFinished)]
        pub(crate) fn export_finished();
        #[wasm_bindgen(catch, js_namespace = ["window", "runebender"], js_name = compilePreview)]
        async fn compile_preview(snapshot: Vec<u8>) -> Result<Uint8Array, JsValue>;
        #[wasm_bindgen(js_namespace = ["window", "runebender"], js_name = previewFinished)]
        pub(crate) fn preview_finished();
        #[wasm_bindgen(catch, js_namespace = ["window", "runebender"], js_name = checkGoogleFonts)]
        pub(crate) async fn check_google_fonts(snapshot: Vec<u8>) -> Result<Uint8Array, JsValue>;
    }

    /// Compile a project or reading specimen snapshot in the page's module worker.
    pub(crate) async fn compile_specimen(snapshot: Vec<u8>) -> Result<Arc<CompiledFont>, String> {
        let bytes = compile_preview(snapshot)
            .await
            .map_err(|error| error.as_string().unwrap_or_else(|| format!("{error:?}")))?;
        CompiledFont::from_bytes(bytes.to_vec()).map(Arc::new)
    }
}

pub(crate) mod frame_times;
pub(crate) mod model;
pub(crate) mod proof_samples;
pub(crate) mod reference_fonts;
pub(crate) mod train;

pub(crate) mod host;
pub(crate) mod screenshot;
#[allow(
    dead_code,
    unused_imports,
    reason = "the parallel Scripts UI phase consumes this foundation after integration"
)]
pub(crate) mod script_jobs;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod script_library;
pub(crate) mod themes;
#[cfg(target_os = "macos")]
pub(crate) mod updates;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod watch;
#[cfg(target_arch = "wasm32")]
#[path = "browser_watch.rs"]
pub(crate) mod watch;
#[cfg(target_os = "macos")]
pub(crate) mod window;

#[cfg(unix)]
pub(crate) mod live;
#[cfg(unix)]
pub(crate) mod live_edits;
#[cfg(unix)]
pub(crate) mod live_proofs;
#[cfg(unix)]
pub(crate) mod review_proof;

#[cfg(unix)]
pub(crate) mod live_fixture;

#[cfg(unix)]
pub(crate) mod live_host;

#[cfg(unix)]
pub(crate) mod graph_file;
#[cfg(unix)]
pub(crate) mod graph_proofs;
