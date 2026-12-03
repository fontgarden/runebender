// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Private diagnostics and cancellable startup for editor-managed local model processes.

use std::fs::OpenOptions;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::process::ProcessCancellation;
use crate::helper_process::TemporaryDirectory;

pub(super) fn random_token() -> Result<String, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| format!("system random generator: {error}"))?;
        Ok(super::digest::hex_digest(bytes))
    }
    #[cfg(target_arch = "wasm32")]
    Err("local model processes require a native host".into())
}

/// Read only the HTTP status line within the startup polling interval.
pub(super) fn status(address: SocketAddr, request: &[u8]) -> Option<u16> {
    let timeout = Duration::from_millis(250);
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&address, timeout).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    stream.write_all(request).ok()?;
    let mut head = [0_u8; 64];
    let mut len = 0;
    while len < head.len() {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining)).ok()?;
        let n = stream.read(&mut head[len..]).ok()?;
        len += n;
        if n == 0 || head[..len].contains(&b'\n') {
            break;
        }
    }
    let line = std::str::from_utf8(&head[..len]).ok()?.lines().next()?;
    let mut words = line.split_ascii_whitespace();
    if !matches!(words.next()?, "HTTP/1.1" | "HTTP/1.0") {
        return None;
    }
    words.next()?.parse().ok()
}

pub(super) struct ServerProcess {
    pub child: Child,
    pub log: PathBuf,
    _directory: TemporaryDirectory,
}

impl ServerProcess {
    pub(super) fn start(
        command: &mut Command,
        name: &str,
        timeout: Duration,
        cancel: &ProcessCancellation,
        ready: impl Fn() -> bool,
    ) -> Result<Self, String> {
        let cancelled = || format!("{name} startup cancelled");
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let directory =
            TemporaryDirectory::new("runebender-model").map_err(|error| error.to_string())?;
        let log = directory.path().join(format!("{name}.log"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let output = options
            .open(&log)
            .map_err(|error| format!("server log {}: {error}", log.display()))?;
        let errors = output.try_clone().map_err(|error| error.to_string())?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors)
            .spawn()
            .map_err(|error| format!("start {name}: {error}"))?;
        let started = Instant::now();
        let reason = loop {
            if cancel.is_cancelled() {
                break cancelled();
            }
            match child.try_wait() {
                Ok(Some(status)) => break format!("{name} exited before it was ready ({status})"),
                Err(error) => break format!("{name} status: {error}"),
                Ok(None) => {}
            }
            if ready() && !cancel.is_cancelled() {
                return Ok(Self {
                    child,
                    log,
                    _directory: directory,
                });
            }
            if started.elapsed() >= timeout {
                break format!("{name} did not become ready within {} s", timeout.as_secs());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let _ = child.kill();
        let _ = child.wait();
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        directory.keep();
        Err(format!("{reason}; see {}", log.display()))
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
