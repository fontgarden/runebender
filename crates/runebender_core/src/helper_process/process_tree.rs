// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Native process ownership for the bounded subprocess supervisor.

use std::io;
use std::process::{Command, ExitStatus};

/// One root child and the native process tree that was created with it.
pub(crate) struct ProcessTree {
    #[cfg(not(windows))]
    child: std::process::Child,
    #[cfg(windows)]
    child: Box<dyn process_wrap::std::ChildWrapper>,
    #[cfg(unix)]
    group: rustix::process::Pid,
    finished: Option<ExitStatus>,
}

impl ProcessTree {
    pub(crate) fn spawn(command: &mut Command) -> io::Result<Self> {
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
            finished: None,
        })
    }

    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.finished {
            return Ok(Some(status));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // Keep the leader waitable until signaling the group, so its ID cannot be reused.
            if root_exited(self.group)? {
                self.stop().map(Some)
            } else {
                Ok(None)
            }
        }
        #[cfg(windows)]
        {
            if self.child.inner_mut().try_wait()?.is_some() {
                self.stop().map(Some)
            } else {
                Ok(None)
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            self.finished = self.child.try_wait()?;
            Ok(self.finished)
        }
    }

    /// Terminate the tree and reap the root, including when the group signal fails.
    pub(crate) fn stop(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.finished {
            return Ok(status);
        }
        #[cfg(unix)]
        let signal = kill_group(self.group);
        #[cfg(windows)]
        let signal = self.child.start_kill();
        #[cfg(not(any(unix, windows)))]
        let signal = self.child.kill();

        #[cfg(windows)]
        let root = self.child.inner_mut();
        #[cfg(not(windows))]
        let root = &mut self.child;
        if signal.is_err() {
            let _ = root.kill();
        }
        let status = root.wait()?;
        self.finished = Some(status);

        #[cfg(target_os = "macos")]
        if let Err(error) = &signal
            && error.raw_os_error() == Some(rustix::io::Errno::PERM.raw_os_error())
        {
            // Darwin excludes zombies from group signals but holds their group until wait.
            // A signal-zero probe after reaping distinguishes a vanished group from a
            // permission failure. Never terminate a group by this potentially reused ID.
            if rustix::process::test_kill_process_group(self.group) == Err(rustix::io::Errno::SRCH)
            {
                return Ok(status);
            }
        }
        signal.map(|()| status)
    }
}

#[cfg(unix)]
fn kill_group(group: rustix::process::Pid) -> io::Result<()> {
    use rustix::process::{Signal, kill_process_group};

    let result = kill_process_group(group, Signal::KILL);
    #[cfg(target_os = "macos")]
    let result = {
        let mut result = result;
        let started = std::time::Instant::now();
        while result == Err(rustix::io::Errno::PERM) {
            if root_exited(group)? {
                // Retry even after waitid observes exit: there can still be live descendants.
                result = kill_process_group(group, Signal::KILL);
                break;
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
        let _ = self.stop();
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::io::Read as _;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn reaping_an_exited_leader_stops_its_sleeping_child() {
        let (mut reader, output) = UnixStream::pair().unwrap();
        reader
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "sleep 8 & echo $!; exit 17"])
            .stdout(OwnedFd::from(output));
        let mut process = ProcessTree::spawn(&mut command).unwrap();
        drop(command);

        let start = Instant::now();
        let status = loop {
            if let Some(status) = process.try_wait().unwrap() {
                break status;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.code(), Some(17));
        // EOF requires the sleeping descendant to have closed its inherited descriptor.
        let mut pid = String::new();
        reader.read_to_string(&mut pid).unwrap();
        assert!(pid.trim().parse::<u32>().is_ok());
        assert_eq!(process.try_wait().unwrap(), Some(status));
    }
}
