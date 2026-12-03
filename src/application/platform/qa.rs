// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Workstation and browser background jobs for the Google Fonts preparation panel.

use std::sync::{Arc, Mutex};

use runebender::analysis::google_fonts::QaInput;

use crate::application::workspace::{QaJob, Workspace};

impl Workspace {
    pub(crate) fn start_google_fonts_qa(&mut self) {
        if self.jobs.qa.pending.is_some() {
            return;
        }
        let revision = self.font.project.document_revision();
        #[cfg(not(target_arch = "wasm32"))]
        let snapshot = self.font.project.snapshot_for_worker();
        #[cfg(target_arch = "wasm32")]
        let input = match QaInput::capture(&self.font.project, None) {
            Ok(input) => input,
            Err(error) => {
                self.jobs.qa.report = Some((revision, Err(error)));
                return;
            }
        };
        let finished = Arc::new(Mutex::new(None));
        let worker = finished.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let notifications = self.notifications.clone();
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let result = QaInput::capture(&snapshot, None).map(|input| input.run().0);
            *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
            notifications.ready(crate::application::workspace::notifications::BackgroundJob::Qa);
        });
        #[cfg(target_arch = "wasm32")]
        {
            let input = match serde_json::to_vec(&input) {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.jobs.qa.report = Some((revision, Err(error.to_string())));
                    return;
                }
            };
            wasm_bindgen_futures::spawn_local(async move {
                use super::font_worker;
                let report = font_worker::check_google_fonts(input)
                    .await
                    .map_err(|error| error.as_string().unwrap_or_else(|| format!("{error:?}")))
                    .and_then(|bytes| {
                        serde_json::from_slice(&bytes.to_vec()).map_err(|error| error.to_string())
                    });
                *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(report);
                font_worker::preview_finished();
            });
        }
        self.jobs.qa.pending = Some(QaJob { revision, finished });
    }

    pub(crate) fn finish_google_fonts_qa(&mut self) {
        let Some(job) = &self.jobs.qa.pending else {
            return;
        };
        let finished = job
            .finished
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(result) = finished {
            self.jobs.qa.report = Some((job.revision, result));
            self.jobs.qa.pending = None;
        }
    }
}
