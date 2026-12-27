// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! One root subscription for native background results and progress.

use std::collections::BTreeMap;

use tokio::time::Instant;
use xilem::WidgetView;
use xilem::core::{MessageProxy, fork};
use xilem::view::task_raw;

use crate::application::services::reference_fonts;
use crate::application::state::workspace::notifications::{
    BackgroundEvent, BackgroundJob, Notifications,
};
use crate::application::state::workspace::watch::WatchRequest;
use crate::application::state::workspace::{AppState, Workspace};

#[derive(Debug)]
enum Wake {
    Documents,
    Theme(&'static str),
    Workspace(Notifications),
}

pub(super) fn with_events<V: WidgetView<AppState>>(
    view: V,
    app: &mut AppState,
) -> impl WidgetView<AppState> + use<V> {
    if let Some(workspace) = &mut app.workspace {
        workspace.notifications.bind(&app.background_inbox);
        attach(workspace);
    }
    fork(
        view,
        task_raw(
            |proxy: MessageProxy<Wake>, app: &mut AppState| {
                let receiver = app.background_inbox.receiver.take();
                async move {
                    let Some(mut receiver) = receiver else {
                        return;
                    };
                    let theme_proxy = proxy.clone();
                    let _theme_watch =
                        crate::application::services::themes::catalog().watch(move |id| {
                            let _ = theme_proxy.message(Wake::Theme(id));
                        });
                    let mut scheduled =
                        BTreeMap::<(usize, BackgroundJob), (Instant, Notifications)>::new();
                    loop {
                        let next = scheduled.values().map(|(deadline, _)| *deadline).min();
                        tokio::select! {
                            message = receiver.recv() => {
                                match message {
                                    Some(BackgroundEvent::Ready(workspace)) => {
                                        if proxy.message(Wake::Workspace(workspace)).is_err() {
                                            return;
                                        }
                                    }
                                    Some(BackgroundEvent::Schedule(workspace, job, deadline)) => {
                                        scheduled.insert((workspace.identity(), job), (deadline, workspace));
                                    }
                                    None => return,
                                }
                            }
                            () = crate::application::state::font_model::document_job_ready().notified() => {
                                if proxy.message(Wake::Documents).is_err() {
                                    return;
                                }
                            }
                            () = wait_until(next) => {
                                let now = Instant::now();
                                scheduled.retain(|(_, job), (deadline, workspace)| {
                                    if *deadline > now {
                                        return true;
                                    }
                                    if let Some(next) = workspace.expire(*job, now) {
                                        *deadline = next;
                                        true
                                    } else {
                                        false
                                    }
                                });
                            }
                        }
                    }
                }
            },
            |app: &mut AppState, event: Wake| match event {
                Wake::Theme(id) => {
                    if app.active_palette().id == id {
                        app.dispatch(crate::application::command::AppAction::Theme(id));
                    }
                }
                Wake::Documents => app.poll_document_jobs(),
                Wake::Workspace(notifications) => {
                    let jobs = notifications.take();
                    if let Some(workspace) = app.workspace.as_mut()
                        && workspace.notifications.same_document(&notifications)
                    {
                        for job in jobs {
                            update(workspace, job);
                        }
                    }
                }
            },
        ),
    )
}

async fn wait_until(next: Option<Instant>) {
    if let Some(deadline) = next {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn attach(workspace: &mut Workspace) {
    let notifications = workspace.notifications.clone();
    workspace
        .font
        .project
        .set_preview_notifications(move |delay| {
            if let Some(delay) = delay {
                notifications.schedule(BackgroundJob::Preview, delay);
            } else {
                notifications.ready(BackgroundJob::Preview);
            }
        });
    let references = workspace.preview.proof_view;
    let has_proof = references
        || (matches!(
            workspace.mode,
            crate::application::state::workspace::Mode::Editor(_)
        ) && !workspace
            .collapsed
            .contains(crate::application::views::panels::live_proof::KEY));
    workspace.disk_watch.set_request(
        WatchRequest {
            sources: if workspace.untitled {
                Vec::new()
            } else {
                workspace.source_roots.clone()
            },
            proof_document: (has_proof && !workspace.untitled)
                .then(|| workspace.font.document_source().to_owned()),
            references,
        },
        &workspace.notifications,
        reference_fonts::project_root,
    );
    #[cfg(unix)]
    crate::application::controller::features::graph::controls::schedule_live_autorun(workspace);
}

fn update(workspace: &mut Workspace, job: BackgroundJob) {
    match job {
        BackgroundJob::Ai => workspace.ai_pump(),
        BackgroundJob::Chat => workspace.chat_pump(),
        BackgroundJob::Debt => workspace.debt_eval_pump(),
        BackgroundJob::Export => workspace.export_pump(),
        BackgroundJob::Graph => workspace.graph_pump(),
        #[cfg(unix)]
        BackgroundJob::Live => workspace.service_live_events(),
        #[cfg(feature = "neural")]
        BackgroundJob::Model => workspace.model_pump(),
        BackgroundJob::Preview => {
            if workspace.font.project.preview_pending() {
                let _ = workspace.font.project.request_preview();
            }
            workspace.pump_preview_cells();
        }
        BackgroundJob::Proof => {}
        BackgroundJob::ProofFiles => {
            workspace.disk_watch.refresh_paths();
            workspace.refresh_proof_files();
        }
        BackgroundJob::Qa => workspace.finish_google_fonts_qa(),
        BackgroundJob::Script => workspace.script_pump(),
        BackgroundJob::Shapes => workspace.shapes_pump(),
        BackgroundJob::Specimen => workspace.specimen_pump(),
        BackgroundJob::Sources => {
            workspace.disk_watch.refresh_paths();
            workspace.reload_from_disk();
        }
        BackgroundJob::Training => workspace.train_pump(),
        #[cfg(feature = "voice")]
        BackgroundJob::Voice => workspace.voice_pump(),
    }
}
