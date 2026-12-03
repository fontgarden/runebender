// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shared environment and private scratch files for installed helpers.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Launch an installed helper with an explicit environment allowlist.
pub(crate) fn command(program: impl AsRef<OsStr>, extra_environment: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    for name in ["PATH", "HOME", "TMPDIR"].iter().chain(extra_environment) {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

/// Create a new directory without opening an existing path, using mode `0o700` on Unix.
pub(crate) fn create_private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

/// An exclusively created scratch directory, removed on drop.
pub(crate) struct TemporaryDirectory {
    path: PathBuf,
}

impl TemporaryDirectory {
    pub(crate) fn new(prefix: &str) -> io::Result<Self> {
        Self::new_in(&std::path::absolute(std::env::temp_dir())?, prefix)
    }

    pub(crate) fn new_in(parent: &Path, prefix: &str) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..32 {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{prefix}-{}-{sequence}", std::process::id()));
            match create_private_directory(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a private helper directory",
        ))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Keep the directory and return its path for later inspection.
    pub(crate) fn keep(mut self) -> PathBuf {
        std::mem::take(&mut self.path)
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn temporary_directories_are_private_exclusive_and_removed() {
        let scratch = TemporaryDirectory::new("runebender-helper-test").unwrap();
        let path = scratch.path().to_path_buf();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(
            create_private_directory(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        drop(scratch);
        assert!(!path.exists());
    }

    #[test]
    fn helper_environment_discards_secret_and_injection_variables() {
        const SECRET: &str = "RUNEBENDER_SECRET_TEST_TOKEN";
        const TEST_VALUE: &str = "runebender helper environment fixture";
        if std::env::var(SECRET).as_deref() == Ok(TEST_VALUE) {
            let script = concat!(
                "test -z \"${RUNEBENDER_SECRET_TEST_TOKEN+x}\" && ",
                "test -z \"${PYTHONPATH+x}\" && ",
                "test \"${CARGO_HOME-unset}\" = \"$1\""
            );
            for (extra, expected) in [(&[][..], "unset"), (&["CARGO_HOME"][..], "/fixture")] {
                assert!(
                    command("/bin/sh", extra)
                        .args(["-c", script, "sh", expected])
                        .status()
                        .unwrap()
                        .success()
                );
            }
            return;
        }

        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "helper_process::tests::helper_environment_discards_secret_and_injection_variables",
            ])
            .env(SECRET, TEST_VALUE)
            .env("PYTHONPATH", "/fixture")
            .env("CARGO_HOME", "/fixture")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
    }
}
