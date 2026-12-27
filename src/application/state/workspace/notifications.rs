// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Signals from background jobs to the native window.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::Instant;

/// Workspace state to refresh after a worker publishes its result or progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum BackgroundJob {
    Ai,
    Chat,
    Debt,
    Export,
    Graph,
    #[cfg(unix)]
    Live,
    #[cfg(feature = "neural")]
    Model,
    Preview,
    Proof,
    ProofFiles,
    #[allow(
        dead_code,
        reason = "retained while the Google Fonts QA panel is relocated in the inspector"
    )]
    Qa,
    Script,
    Shapes,
    Specimen,
    Sources,
    Training,
    #[cfg(feature = "voice")]
    Voice,
}

pub(crate) enum BackgroundEvent {
    Ready(Notifications),
    Schedule(Notifications, BackgroundJob, Instant),
}

/// The window has one native background event receiver for all documents.
pub(crate) struct BackgroundInbox {
    sender: UnboundedSender<BackgroundEvent>,
    pub(crate) receiver: Option<UnboundedReceiver<BackgroundEvent>>,
}

impl Default for BackgroundInbox {
    fn default() -> Self {
        let (sender, receiver) = unbounded_channel();
        Self {
            sender,
            receiver: Some(receiver),
        }
    }
}

#[derive(Default)]
struct Pending {
    ready: BTreeSet<BackgroundJob>,
    deadlines: BTreeMap<BackgroundJob, Instant>,
    sender: Option<UnboundedSender<BackgroundEvent>>,
}

/// Clones send or schedule wakes for one document, including before it is mounted.
#[derive(Clone, Default)]
pub(crate) struct Notifications(Arc<Mutex<Pending>>);

impl std::fmt::Debug for Notifications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notifications").finish_non_exhaustive()
    }
}

impl Notifications {
    pub(crate) fn bind(&self, inbox: &BackgroundInbox) {
        let mut pending = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if pending.sender.is_some() {
            return;
        }
        pending.sender = Some(inbox.sender.clone());
        if !pending.ready.is_empty() {
            let _ = inbox.sender.send(BackgroundEvent::Ready(self.clone()));
        }
        for (&job, &deadline) in &pending.deadlines {
            let _ = inbox
                .sender
                .send(BackgroundEvent::Schedule(self.clone(), job, deadline));
        }
    }

    pub(crate) fn ready(&self, job: BackgroundJob) {
        let mut pending = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let first = pending.ready.is_empty();
        pending.ready.insert(job);
        if first && let Some(sender) = &pending.sender {
            let _ = sender.send(BackgroundEvent::Ready(self.clone()));
        }
    }

    /// Debounce a job and keep only one queued timer for this kind of work.
    pub(crate) fn schedule(&self, job: BackgroundJob, delay: Duration) {
        let mut pending = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let deadline = Instant::now() + delay;
        if pending.deadlines.insert(job, deadline).is_none()
            && let Some(sender) = &pending.sender
        {
            let _ = sender.send(BackgroundEvent::Schedule(self.clone(), job, deadline));
        }
    }

    /// Complete one expired timer, or return its new deadline if it was extended.
    pub(crate) fn expire(&self, job: BackgroundJob, now: Instant) -> Option<Instant> {
        let mut pending = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let deadline = *pending.deadlines.get(&job)?;
        if now < deadline {
            return Some(deadline);
        }
        pending.deadlines.remove(&job);
        drop(pending);
        self.ready(job);
        None
    }

    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.0).addr()
    }

    pub(crate) fn same_document(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn take(&self) -> BTreeSet<BackgroundJob> {
        std::mem::take(
            &mut self
                .0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .ready,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_survive_mounting_and_coalesce_until_read() {
        let ready = Notifications::default();
        ready.ready(BackgroundJob::Qa);
        ready.ready(BackgroundJob::Qa);
        ready.ready(BackgroundJob::Export);
        let mut inbox = BackgroundInbox::default();
        ready.bind(&inbox);
        let receiver = inbox.receiver.as_mut().unwrap();
        let BackgroundEvent::Ready(wake) = receiver.try_recv().unwrap() else {
            panic!("expected one coalesced event");
        };
        assert!(wake.same_document(&ready));
        assert_eq!(
            wake.take(),
            BTreeSet::from([BackgroundJob::Export, BackgroundJob::Qa])
        );
        assert!(receiver.try_recv().is_err());
        ready.ready(BackgroundJob::Qa);
        assert!(matches!(receiver.try_recv(), Ok(BackgroundEvent::Ready(_))));
    }

    #[test]
    fn repeated_changes_extend_one_timer_without_queuing_events() {
        let notifications = Notifications::default();
        let mut inbox = BackgroundInbox::default();
        notifications.bind(&inbox);
        notifications.schedule(BackgroundJob::Preview, Duration::from_secs(1));
        notifications.schedule(BackgroundJob::Preview, Duration::from_secs(2));
        let receiver = inbox.receiver.as_mut().unwrap();
        let BackgroundEvent::Schedule(wake, kind, initial) = receiver.try_recv().unwrap() else {
            panic!("expected one initial timer");
        };
        assert!(receiver.try_recv().is_err());
        let extended = wake
            .expire(kind, initial)
            .expect("the second change extended the deadline");
        assert!(extended > initial);
        assert!(wake.expire(kind, extended).is_none());
        assert!(matches!(receiver.try_recv(), Ok(BackgroundEvent::Ready(_))));
        assert!(receiver.try_recv().is_err());
    }
}
