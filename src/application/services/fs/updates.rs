// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native Sparkle UI and update installation, confined to the `AppKit` main thread.
//!
//! The signed bundle supplies the feed and public verification key.
//! Sparkle verifies and installs updates; Runebender protects the unsaved document
//! before allowing an update-driven restart. Headless commands never start it.

#[cfg(feature = "macos-updater")]
mod native {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use sparkle_updater::{MainThreadMarker, RelaunchContinuation, SparkleUpdater, UpdaterConfig};

    use crate::application::state::workspace::AppState;

    thread_local! {
        static STARTED: Cell<bool> = const { Cell::new(false) };
        static UPDATER: RefCell<Option<SparkleUpdater>> = const { RefCell::new(None) };
        static RESTART: RefCell<Option<RelaunchContinuation>> = const { RefCell::new(None) };
        static PROMPT: Cell<bool> = const { Cell::new(false) };
    }

    fn start() {
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        if STARTED.replace(true) {
            return;
        }
        let defaults = objc2_foundation::NSUserDefaults::standardUserDefaults();
        if super::updates_disabled(
            std::env::var_os("RUNEBENDER_DISABLE_UPDATES").as_deref(),
            defaults.boolForKey(objc2_foundation::ns_string!("RunebenderDisableUpdates")),
        ) {
            return;
        }
        let config = UpdaterConfig {
            relaunch_handler: Some(Rc::new(|_, continuation| {
                // Do not open a modal prompt inside Sparkle's delegate callback.
                RESTART.with(|slot| *slot.borrow_mut() = Some(continuation));
                PROMPT.set(true);
            })),
            ..Default::default()
        };
        match SparkleUpdater::new(main_thread, config) {
            Ok(Some(updater)) => {
                // The plist supplies first-run defaults. Respect a user's later opt-out.
                if updater.automatically_checks_for_updates().unwrap_or(false)
                    && let Err(error) = updater.check_for_updates_in_background()
                {
                    tracing::warn!(%error, "Update check could not start");
                }
                UPDATER.with(|slot| *slot.borrow_mut() = Some(updater));
            }
            Ok(None) => {} // `cargo run` and standalone executables are not app bundles.
            Err(error) => tracing::warn!(%error, "Automatic updates are unavailable"),
        }
    }

    fn request_restart(app: &mut AppState) {
        if app.request_update_restart() {
            if std::mem::take(&mut app.update_restart_ready) {
                continue_restart();
            }
        } else {
            app.notice = Some(
                "Update postponed. Save your work, then choose Runebender > Check for Updates… to continue."
                    .into(),
            );
        }
    }

    fn continue_restart() {
        if let Some(main_thread) = MainThreadMarker::new()
            && let Some(continuation) = RESTART.with(|slot| slot.borrow_mut().take())
        {
            continuation.resume(main_thread);
        }
    }

    /// Start after the event loop begins and handle deferred restart prompts.
    pub(crate) fn poll(app: &mut AppState) {
        start();
        if std::mem::take(&mut app.update_restart_ready) {
            if !app.workspace.as_ref().is_some_and(|workspace| {
                workspace.modified
                    || workspace.inspector.features_edited
                    || workspace.session.gesture_in_progress()
            }) {
                continue_restart();
            }
        }
        if PROMPT.replace(false) {
            request_restart(app);
        }
    }

    /// Whether the menu can start a check or continue a postponed restart.
    pub(crate) fn can_check() -> bool {
        RESTART.with(|slot| slot.borrow().is_some())
            || UPDATER.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|updater| updater.can_check_for_updates().unwrap_or(false))
            })
    }

    /// Present Sparkle's native check UI, including offline and up-to-date results.
    pub(crate) fn check(app: &mut AppState) {
        start();
        if RESTART.with(|slot| slot.borrow().is_some()) {
            request_restart(app);
            return;
        }
        UPDATER.with(|slot| {
            if let Some(updater) = slot.borrow().as_ref()
                && let Err(error) = updater.check_for_updates()
            {
                app.notice = Some(format!("Could not check for updates: {error}"));
            }
        });
    }
}

#[cfg(feature = "macos-updater")]
pub(crate) use native::{can_check, check, poll};

#[cfg(not(feature = "macos-updater"))]
pub(crate) fn can_check() -> bool {
    false
}

#[cfg(not(feature = "macos-updater"))]
pub(crate) fn poll(_app: &mut crate::application::state::workspace::AppState) {}

#[cfg(not(feature = "macos-updater"))]
pub(crate) fn check(_app: &mut crate::application::state::workspace::AppState) {}

#[cfg(any(feature = "macos-updater", test))]
fn updates_disabled(environment: Option<&std::ffi::OsStr>, preference: bool) -> bool {
    preference || environment == Some(std::ffi::OsStr::new("1"))
}

#[cfg(test)]
mod tests {
    use super::updates_disabled;

    #[test]
    fn either_administrator_setting_disables_update_initialization() {
        assert!(updates_disabled(Some("1".as_ref()), false));
        assert!(updates_disabled(None, true));
        assert!(!updates_disabled(Some("0".as_ref()), false));
        assert!(!updates_disabled(None, false));
    }
}
