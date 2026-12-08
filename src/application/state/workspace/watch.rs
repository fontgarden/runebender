// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Filesystem events for open sources, proof text, and the visible reference fonts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::application::state::workspace::notifications::{BackgroundJob, Notifications};

const SETTLE: Duration = Duration::from_millis(400);

/// Input paths as they appear in the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WatchRequest {
    pub(crate) sources: Vec<PathBuf>,
    pub(crate) proof_document: Option<PathBuf>,
    pub(crate) references: bool,
}

#[derive(Default)]
struct Interests {
    sources: Vec<PathBuf>,
    proof_files: Vec<PathBuf>,
    references: Option<PathBuf>,
    retarget: bool,
}

impl Interests {
    fn from_request(
        request: &WatchRequest,
        project_root: impl FnOnce(&Path) -> Option<PathBuf>,
    ) -> Self {
        let sources = request
            .sources
            .iter()
            .filter_map(|path| absolute(path))
            .collect();
        let mut proof_files = Vec::new();
        let mut references = None;
        if let Some(document) = request.proof_document.as_deref() {
            if let Some(parent) = absolute(document).as_deref().and_then(Path::parent) {
                proof_files.push(parent.join("proof-samples.toml"));
            }
            if let Some(root) = project_root(document) {
                proof_files.push(root.join("sources").join("proof-samples.toml"));
                references = request.references.then(|| root.join("reference-fonts"));
            }
        }
        Self {
            sources,
            proof_files,
            references,
            retarget: false,
        }
    }

    fn paths(&self) -> BTreeMap<PathBuf, RecursiveMode> {
        let mut paths = BTreeMap::new();
        for target in self
            .sources
            .iter()
            .chain(&self.proof_files)
            .chain(&self.references)
        {
            // The parent reports creation, deletion, and atomic replacements of the target.
            if let Some(parent) = target.ancestors().skip(1).find(|p| p.is_dir()) {
                paths
                    .entry(parent.to_owned())
                    .or_insert(RecursiveMode::NonRecursive);
            }
        }
        for directory in self
            .sources
            .iter()
            .chain(&self.references)
            .filter(|p| p.is_dir())
        {
            paths.insert(directory.clone(), RecursiveMode::Recursive);
        }
        paths
    }

    fn notify(&mut self, event: &Event, notifications: &Notifications) {
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let changed = |target: &Path| {
            event.need_rescan()
                || event.paths.iter().any(|path| {
                    // Creation or removal of a containing directory can also change a target.
                    path.starts_with(target) || target.starts_with(path)
                })
        };
        if matches!(
            event.kind,
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        ) && self
            .sources
            .iter()
            .chain(&self.references)
            .any(|target| event.paths.iter().any(|path| target.starts_with(path)))
        {
            // Inode-based watches can be lost when a directory is replaced at the same path.
            self.retarget = true;
        }
        if self.sources.iter().any(|p| changed(p)) {
            notifications.schedule(BackgroundJob::Sources, SETTLE);
        }
        if self
            .proof_files
            .iter()
            .chain(&self.references)
            .any(|p| changed(p))
        {
            notifications.schedule(BackgroundJob::ProofFiles, SETTLE);
        }
    }
}

fn absolute(path: &Path) -> Option<PathBuf> {
    let full = std::path::absolute(path).ok()?;
    // New sources or proof directories may not exist. Resolve the watched ancestor
    // so a path under /tmp and its macOS event under /private/tmp compare equal.
    full.ancestors().find_map(|path| {
        let existing = path.canonicalize().ok()?;
        let suffix = full.strip_prefix(path).ok()?;
        Some(existing.join(suffix))
    })
}

/// Watches the current document for as long as its workspace is mounted.
#[derive(Default)]
pub(crate) struct DiskWatch {
    watcher: Option<RecommendedWatcher>,
    interests: Arc<Mutex<Interests>>,
    paths: BTreeMap<PathBuf, RecursiveMode>,
    request: WatchRequest,
}

impl DiskWatch {
    pub(crate) fn set_request(
        &mut self,
        request: WatchRequest,
        notifications: &Notifications,
        project_root: impl FnOnce(&Path) -> Option<PathBuf>,
    ) {
        if self.request == request {
            return;
        }
        let refresh_proof_files = self.request.proof_document != request.proof_document
            || self.request.references != request.references;
        self.request = request;
        *self
            .interests
            .lock()
            .unwrap_or_else(|error| error.into_inner()) =
            Interests::from_request(&self.request, project_root);
        if self.watcher.is_none() {
            let interests = self.interests.clone();
            let notifications = notifications.clone();
            self.watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
                if let Ok(event) = result {
                    interests
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .notify(&event, &notifications);
                }
            })
            .ok();
        }
        self.refresh_paths();
        if refresh_proof_files && self.request.proof_document.is_some() {
            notifications.ready(BackgroundJob::ProofFiles);
        }
    }

    pub(crate) fn refresh_paths(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        let (paths, retarget) = {
            let mut interests = self
                .interests
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            (interests.paths(), std::mem::take(&mut interests.retarget))
        };
        if !retarget && paths == self.paths {
            return;
        }
        let mut registrations = watcher.paths_mut();
        self.paths.retain(|path, mode| {
            if !retarget && paths.get(path) == Some(mode) {
                true
            } else {
                let _ = registrations.remove(path);
                false
            }
        });
        for (path, mode) in paths {
            if !self.paths.contains_key(&path) && registrations.add(&path, mode).is_ok() {
                self.paths.insert(path, mode);
            }
        }
        if registrations.commit().is_err() {
            self.paths.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::state::workspace::notifications::{BackgroundEvent, BackgroundInbox};

    #[test]
    fn replacing_a_source_directory_invalidates_its_watch() {
        use notify::event::RemoveKind;

        let source = PathBuf::from("font.ufo");
        let mut interests = Interests {
            sources: vec![source.clone()],
            ..Interests::default()
        };
        let notifications = Notifications::default();
        let removal = |path| Event::new(EventKind::Remove(RemoveKind::Any)).add_path(path);
        interests.notify(&removal(source.join("glyphs/A.glif")), &notifications);
        assert!(!interests.retarget);
        interests.notify(&removal(source), &notifications);
        assert!(interests.retarget);
    }

    #[test]
    fn watches_replaced_paths_and_reports_through_the_window_inbox() {
        let root = std::env::temp_dir().join(format!(
            "runebender-watch-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let notifications = Notifications::default();
        let mut inbox = BackgroundInbox::default();
        notifications.bind(&inbox);
        let mut watcher = DiskWatch::default();
        for source in [first, second.clone()] {
            watcher.set_request(
                WatchRequest {
                    sources: vec![source],
                    ..WatchRequest::default()
                },
                &notifications,
                |_| None,
            );
        }
        let writer = std::thread::spawn(move || {
            // FSEvents starts its run loop asynchronously after registration.
            std::thread::sleep(Duration::from_millis(300));
            std::fs::write(second.join("changed.glif"), b"<glyph/>").unwrap();
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let receiver = inbox.receiver.as_mut().unwrap();
        let event = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(20), receiver.recv()).await
        });
        assert!(matches!(
            event,
            Ok(Some(BackgroundEvent::Schedule(
                _,
                BackgroundJob::Sources,
                _
            )))
        ));
        writer.join().unwrap();
        drop(watcher);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
