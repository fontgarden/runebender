// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Workstation and browser background jobs for the Google Fonts preparation panel.

#![allow(
    dead_code,
    reason = "retained while the Google Fonts QA panel is relocated in the inspector"
)]

use std::sync::{Arc, Mutex};

use runebender::analysis::google_fonts::QaInput;

#[cfg(target_arch = "wasm32")]
use crate::application::services::font_worker;
use crate::application::state::workspace::{QaJob, QaSettings, Workspace};

impl Workspace {
    pub(crate) fn start_google_fonts_qa(&mut self) {
        if self.jobs.qa.pending.is_some() {
            return;
        }
        let revision = self.font.project.document_revision();
        let settings = self.jobs.qa.settings;
        #[cfg(not(target_arch = "wasm32"))]
        let snapshot = self.font.project.snapshot_for_worker();
        #[cfg(target_arch = "wasm32")]
        let input = match capture(&self.font.project, settings) {
            Ok(input) => input,
            Err(error) => {
                self.jobs.qa.publish(revision, settings, Err(error));
                return;
            }
        };
        let finished = Arc::new(Mutex::new(None));
        let worker = finished.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let notifications = self.notifications.clone();
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let result = capture(&snapshot, settings).map(|input| input.run().0);
            *worker.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
            notifications
                .ready(crate::application::state::workspace::notifications::BackgroundJob::Qa);
        });
        #[cfg(target_arch = "wasm32")]
        {
            let input = match serde_json::to_vec(&input) {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.jobs
                        .qa
                        .publish(revision, settings, Err(error.to_string()));
                    return;
                }
            };
            wasm_bindgen_futures::spawn_local(async move {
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
        self.jobs.qa.pending = Some(QaJob {
            revision,
            settings,
            finished,
        });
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
            self.jobs.qa.publish(job.revision, job.settings, result);
            self.jobs.qa.pending = None;
        }
    }
}

fn capture(
    project: &runebender::font::project::Project,
    settings: QaSettings,
) -> Result<QaInput, String> {
    QaInput::capture(project, settings.glyphset.map(str::to_owned))
        .map(|input| input.with_profile(settings.profile))
}
