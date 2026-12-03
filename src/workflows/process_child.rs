// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native process ownership for the bounded subprocess supervisor.

use std::io;
use std::process::{Command, ExitStatus};

/// One root child and the native process tree that was created with it.
pub(super) struct ProcessTree {
    #[cfg(not(windows))]
    child: std::process::Child,
    #[cfg(windows)]
    child: Box<dyn process_wrap::std::ChildWrapper>,
    #[cfg(unix)]
    group: rustix::process::Pid,
    stopped: bool,
}

impl ProcessTree {
    pub(super) fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        #[cfg(not(windows))]
        let child = command.spawn()?;
        #[cfg(unix)]
        let group = i32::try_from(child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .expect("the operating system returned a positive process ID");
        #[cfg(windows)]
        let child = {
            use std::os::windows::process::CommandExt as _;

            use process_wrap::std::{CommandWrap, JobObject};

            let program = command.get_program().to_os_string();
            let mut wrapped = CommandWrap::from(std::mem::replace(command, Command::new(program)));
            // The wrapper assigns a Job Object before resuming the child's initial thread.
            let child = wrapped.wrap(JobObject).spawn();
            *command = wrapped.into_command();
            command.creation_flags(0);
            child?
        };
        Ok(Self {
            child,
            #[cfg(unix)]
            group,
            stopped: false,
        })
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // Leave the root waitable until group termination so a reused PID cannot be signaled.
            if root_exited(self.group)? {
                self.kill()?;
                self.wait().map(Some)
            } else {
                Ok(None)
            }
        }
        #[cfg(windows)]
        {
            let status = self.child.inner_mut().try_wait()?;
            if status.is_some() {
                self.kill()?;
            }
            Ok(status)
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let status = self.child.try_wait()?;
            self.stopped |= status.is_some();
            Ok(status)
        }
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        if self.stopped {
            return Ok(());
        }
        #[cfg(unix)]
        kill_group(self.group)?;
        #[cfg(windows)]
        self.child.start_kill()?;
        #[cfg(not(any(unix, windows)))]
        self.child.kill()?;
        self.stopped = true;
        Ok(())
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        #[cfg(windows)]
        let root = self.child.inner_mut();
        #[cfg(not(windows))]
        let root = &mut self.child;
        root.wait()
    }
}

#[cfg(unix)]
fn kill_group(group: rustix::process::Pid) -> io::Result<()> {
    use rustix::process::{Signal, kill_process_group};

    #[cfg(target_os = "macos")]
    let started = std::time::Instant::now();
    let result = kill_process_group(group, Signal::KILL);
    // Darwin can reject a signal once the leader starts exiting, before waitid
    // makes its status available. Keep the leader unreaped while retrying the group.
    #[cfg(target_os = "macos")]
    let result = {
        let mut result = result;
        while result == Err(rustix::io::Errno::PERM) {
            if root_exited(group)? {
                return Ok(());
            }
            if started.elapsed() >= std::time::Duration::from_millis(100) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            result = kill_process_group(group, Signal::KILL);
        }
        result
    };
    match result {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn root_exited(group: rustix::process::Pid) -> io::Result<bool> {
    use rustix::process::{WaitId, WaitIdOptions, waitid};

    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(group), options) {
        Ok(status) => Ok(status.is_some()),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        // A progress callback can unwind. The stack still owns termination and reaping.
        if self.kill().is_ok() {
            let _ = self.wait();
        }
    }
}
