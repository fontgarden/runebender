// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Services outside the window: filesystem/OS (`fs`), live MCP host (`live`),
//! and background jobs (`jobs`).

pub(crate) mod fs;
pub(crate) mod jobs;
pub(crate) mod live;

#[cfg(unix)]
pub(crate) use self::fs::graph_file;
pub(crate) use self::fs::{config, dialogs, export, host, reference_fonts, themes};
#[cfg(target_os = "macos")]
pub(crate) use self::fs::{updates, window};

#[cfg(unix)]
pub(crate) use self::jobs::graph_proofs;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::jobs::screenshot;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use self::jobs::script_library;
pub(crate) use self::jobs::{frame_times, model, proof_samples, script_jobs, train};

#[cfg(unix)]
pub(crate) use self::live::{live_fixture, live_host, live_proofs};

/// Browser font compilation and completion signals provided by the page.
#[cfg(target_arch = "wasm32")]
pub(crate) mod font_worker {
    use runebender::font::compiler::{CompileError, CompiledFont};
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
    pub(crate) async fn compile_specimen(
        snapshot: Vec<u8>,
    ) -> Result<Arc<CompiledFont>, CompileError> {
        let bytes = compile_preview(snapshot).await.map_err(|error| {
            CompileError::Backend(error.as_string().unwrap_or_else(|| format!("{error:?}")))
        })?;
        CompiledFont::from_bytes(bytes.to_vec()).map(Arc::new)
    }
}
