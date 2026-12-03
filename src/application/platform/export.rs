// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Compile and publish production TrueType files from the live document.

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(target_arch = "wasm32")]
use super::font_worker;
use crate::application::workspace::Workspace;

/// One export in progress.
#[derive(Clone)]
pub(crate) struct ExportJob {
    /// Filled once by the worker and consumed by the Xilem pump.
    pub(crate) finished: Arc<Mutex<Option<Result<String, String>>>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn run(
    source: PathBuf,
    compiled: runebender::font::compiler::CompiledFont,
) -> Result<String, String> {
    let directory = source
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("exports");
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let path = directory.join(format!("{stem}.ttf"));
    use runebender::workflows::guarded_file::{self, GuardedFileError};
    let expected = match guarded_file::read_regular(&path, usize::MAX) {
        Ok((bytes, _)) => Some(guarded_file::revision(&bytes)),
        Err(GuardedFileError::NotFound) => None,
        Err(error) => return Err(format!("{}: {error:?}", path.display())),
    };
    guarded_file::write_guarded(
        &directory,
        &path,
        &compiled.bytes,
        expected.as_deref(),
        usize::MAX,
        ".runebender-export",
        guarded_file::FileMode::Normal,
    )
    .map_err(|error| format!("{}: {error:?}", path.display()))?;
    Ok(format!("Exported {}", path.display()))
}

impl Workspace {
    /// Compile an immutable snapshot of unsaved edits without saving source files.
    pub(crate) fn command_export(&mut self) {
        if self.jobs.export_job.is_some() {
            self.note = "an export is already running".into();
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let snapshot = self.font.project.snapshot_for_worker();
        #[cfg(target_arch = "wasm32")]
        let snapshot = match self.font.project.babelfont_snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.note = format!("Export failed: {error}");
                return;
            }
        };
        let source = self.font.document_source().to_path_buf();
        let finished = Arc::new(Mutex::new(None));
        let worker = finished.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let notifications = self.notifications.clone();
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let result = snapshot
                .babelfont_snapshot()
                .and_then(|font| {
                    runebender::font::compiler::CompiledFont::export(
                        font,
                        runebender::font::compiler::ExportCompileOptions::default(),
                    )
                    .map_err(String::from)
                })
                .and_then(|compiled| run(source, compiled));
            *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
            notifications
                .ready(crate::application::workspace::notifications::BackgroundJob::Export);
        });
        #[cfg(target_arch = "wasm32")]
        {
            let encoded = match serde_json::to_vec(&snapshot) {
                Ok(encoded) => encoded,
                Err(error) => {
                    self.note = format!("Export failed: {error}");
                    return;
                }
            };
            let name = format!(
                "{}.ttf",
                source.file_stem().unwrap_or_default().to_string_lossy()
            );
            wasm_bindgen_futures::spawn_local(async move {
                let result = font_worker::download_export(&name, encoded)
                    .await
                    .map(|_| format!("Exported {name}"))
                    .map_err(|error| error.as_string().unwrap_or_else(|| format!("{error:?}")));
                *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
                font_worker::export_finished();
            });
        }
        self.jobs.export_job = Some(ExportJob { finished });
        self.note = "Exporting…".into();
    }

    /// Consume the worker result posted by the Xilem pump.
    pub(crate) fn export_pump(&mut self) {
        let Some(job) = self.jobs.export_job.as_ref() else {
            return;
        };
        let result = job
            .finished
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(result) = result {
            self.note = result.unwrap_or_else(|error| format!("Export failed: {error}"));
            self.jobs.export_job = None;
        }
    }
}
