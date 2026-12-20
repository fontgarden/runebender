// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bounded native subprocess jobs for immutable Python recipe captures.
//!
//! This is a process boundary, not an operating-system sandbox.
//! The selected interpreter and user-authored code retain the user's filesystem privileges.
//! Jobs receive no font paths, live application bindings, sockets, authorization, or credentials
//! from this runner.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use runebender::automation::script_recipe::{
    ScriptOperation, ScriptRecipeInput, ScriptRecipeResult,
};

/// Maximum queued jobs accepted by one runner.
pub(crate) const MAX_SCRIPT_QUEUE_CAPACITY: usize = 8;
/// Maximum retained job records accepted by one runner.
pub(crate) const MAX_RETAINED_SCRIPT_JOBS: usize = 16;

const MAX_SCRIPT_BYTES: usize = 256 * 1024;
const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const MAX_DEADLINE: Duration = Duration::from_secs(300);

/// Explicit Python runtime and bounded worker configuration.
#[derive(Clone, Debug)]
pub(crate) struct ScriptJobConfig {
    /// Interpreter executable selected by the user or application.
    pub(crate) python_executable: PathBuf,
    /// Pending jobs accepted without blocking the caller.
    pub(crate) queue_capacity: usize,
    /// Queued, running, and terminal records retained until discarded.
    pub(crate) retained_capacity: usize,
    /// Wall-clock limit for each child process.
    pub(crate) deadline: Duration,
}

impl ScriptJobConfig {
    /// Use conservative defaults around one explicit interpreter.
    pub(crate) fn new(python_executable: impl Into<PathBuf>) -> Self {
        Self {
            python_executable: python_executable.into(),
            queue_capacity: 4,
            retained_capacity: 8,
            deadline: Duration::from_secs(10),
        }
    }
}

/// One immutable input and exact script content submitted together.
#[derive(Debug)]
pub(crate) struct ScriptJobRequest {
    /// Validated immutable document capture.
    pub(crate) input: ScriptRecipeInput,
    /// Exact saved or unsaved UTF-8 Python source copied into the fresh working directory.
    pub(crate) script: String,
}

/// Stable identities retained independently of a late result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ScriptJobIdentity {
    /// Host-generated recipe job identity.
    pub(crate) job_id: String,
    /// Hash of the immutable recipe input.
    pub(crate) input_hash: String,
    /// SHA-256 of the exact submitted script content.
    pub(crate) script_hash: String,
    /// Exact configured interpreter executable.
    pub(crate) python_executable: PathBuf,
}

/// Opaque identifier for one retained recipe job.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ScriptJobHandle(u64);

impl ScriptJobHandle {
    /// Return the monotonically increasing diagnostic identifier.
    pub(crate) fn get(self) -> u64 {
        self.0
    }
}

/// Current state of one retained recipe job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScriptJobStatus {
    /// The worker has not started the child process.
    Queued,
    /// The child process is starting or running.
    Running,
    /// A strict validated result is retained.
    Completed,
    /// The job failed without a proposal.
    Failed,
    /// Cancellation prevented a queued job from starting.
    CancelledBeforeStart,
    /// Cancellation killed and reaped the running child.
    CancelledWhileRunning,
}

/// Why a recipe job failed without returning a proposal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScriptJobFailure {
    /// The submitted input, script, or queue configuration is invalid.
    InvalidRequest(String),
    /// The selected interpreter could not be executed.
    PythonUnavailable(String),
    /// Child setup or I/O failed.
    Io(String),
    /// The child exceeded its wall-clock deadline and was killed.
    DeadlineExceeded,
    /// Standard output or standard error exceeded its byte limit.
    OutputLimitExceeded {
        /// Name of the stream that exceeded its limit.
        stream: &'static str,
    },
    /// Python exited unsuccessfully.
    NonZeroExit {
        /// Platform exit code when available.
        code: Option<i32>,
    },
    /// Standard output was not one strict valid result for the capture.
    InvalidResult(String),
    /// Native subprocess execution is unavailable in the browser build.
    BrowserUnavailable,
}

impl fmt::Display for ScriptJobFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(message) => write!(formatter, "invalid script job: {message}"),
            Self::PythonUnavailable(message) => {
                write!(formatter, "selected Python is unavailable: {message}")
            }
            Self::Io(message) => write!(formatter, "script process I/O failed: {message}"),
            Self::DeadlineExceeded => formatter.write_str("script exceeded its deadline"),
            Self::OutputLimitExceeded { stream } => {
                write!(formatter, "script {stream} exceeded its byte limit")
            }
            Self::NonZeroExit { code } => write!(formatter, "Python exited with status {code:?}"),
            Self::InvalidResult(message) => write!(formatter, "invalid script result: {message}"),
            Self::BrowserUnavailable => {
                formatter.write_str("native Python subprocesses are unavailable in the browser")
            }
        }
    }
}

/// Terminal result retained by the queue.
#[derive(Clone, Debug)]
pub(crate) enum ScriptJobOutcome {
    /// One validated immutable proposal plus bounded diagnostic standard error.
    Completed {
        /// Strict typed result.
        result: ScriptRecipeResult,
        /// Human-readable UTF-8-lossy diagnostics, never parsed as a proposal.
        stderr: String,
    },
    /// Failure plus any bounded diagnostics captured before termination.
    Failed {
        /// Structured failure kind.
        failure: ScriptJobFailure,
        /// Human-readable UTF-8-lossy diagnostics.
        stderr: String,
    },
    /// Cancellation with any diagnostics written before the child was reaped.
    Cancelled {
        /// Whether the child process had begun running.
        while_running: bool,
        /// Human-readable UTF-8-lossy diagnostics.
        stderr: String,
    },
}

/// One newly observed terminal recipe result.
#[derive(Clone, Debug)]
pub(crate) struct ScriptJobCompletion {
    /// Queue-local handle.
    pub(crate) handle: ScriptJobHandle,
    /// Immutable submitted identities.
    pub(crate) identity: ScriptJobIdentity,
    /// Terminal outcome.
    pub(crate) outcome: ScriptJobOutcome,
}

/// One coherent retained-job observation.
#[derive(Clone, Debug)]
pub(crate) struct ScriptJobInspection {
    /// Immutable submitted identities.
    pub(crate) identity: ScriptJobIdentity,
    /// Current state.
    pub(crate) status: ScriptJobStatus,
    /// Terminal result when available.
    pub(crate) outcome: Option<ScriptJobOutcome>,
    /// Validated font-level operations emitted by a completed script.
    pub(crate) font_operations: Vec<ScriptOperation>,
}

/// Why a queue could not be constructed or accept a request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScriptJobSubmitError {
    /// The configuration is outside documented bounds.
    InvalidConfiguration(String),
    /// The request failed bounded validation.
    InvalidRequest(String),
    /// The pending channel is full.
    QueueFull,
    /// The retained record limit is full.
    RetainedJobsFull,
    /// The runner no longer accepts work.
    Stopped,
    /// Native subprocess execution is unavailable on this target.
    BrowserUnavailable,
}

/// Result of requesting cancellation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScriptJobCancelOutcome {
    /// The queued job will never start.
    CancelledBeforeStart,
    /// The running child has been asked to stop and will be killed by the worker.
    CancellationRequested,
    /// The job is already terminal.
    TooLate,
    /// The handle is not retained.
    UnknownHandle,
}

/// Explicit interpreter availability check for status presentation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScriptRuntimeAvailability {
    /// The configured command ran and identified itself successfully.
    Available(String),
    /// The configured command could not run successfully.
    Unavailable(String),
    /// Browser builds retain recipe types but cannot spawn a native interpreter.
    BrowserUnavailable,
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::BTreeMap;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::Path;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use runebender::automation::script_recipe::ScriptRecipeOutput;
    use runebender::workflows::digest::hex_digest;
    use runebender::workflows::process::{
        OutputStream, ProcessCancellation, ProcessLimits, ProcessOutcome, run,
    };
    use sha2::{Digest, Sha256};

    use super::*;

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);
    const RUNTIME_CHECK_DEADLINE: Duration = Duration::from_secs(2);
    const MAX_RUNTIME_CHECK_OUTPUT_BYTES: usize = 4 * 1024;

    struct JobRecord {
        identity: ScriptJobIdentity,
        phase: JobPhase,
        font_operations: Vec<ScriptOperation>,
        cancel: ProcessCancellation,
        reported: bool,
    }

    enum JobPhase {
        Queued(Box<ScriptJobRequest>),
        Running,
        Terminal(ScriptJobOutcome),
    }

    impl JobPhase {
        fn status(&self) -> ScriptJobStatus {
            match self {
                Self::Queued(_) => ScriptJobStatus::Queued,
                Self::Running => ScriptJobStatus::Running,
                Self::Terminal(ScriptJobOutcome::Completed { .. }) => ScriptJobStatus::Completed,
                Self::Terminal(ScriptJobOutcome::Failed { .. }) => ScriptJobStatus::Failed,
                Self::Terminal(ScriptJobOutcome::Cancelled {
                    while_running: false,
                    ..
                }) => ScriptJobStatus::CancelledBeforeStart,
                Self::Terminal(ScriptJobOutcome::Cancelled {
                    while_running: true,
                    ..
                }) => ScriptJobStatus::CancelledWhileRunning,
            }
        }

        fn outcome(&self) -> Option<ScriptJobOutcome> {
            match self {
                Self::Terminal(outcome) => Some(outcome.clone()),
                Self::Queued(_) | Self::Running => None,
            }
        }
    }

    struct QueueState {
        accepting: bool,
        next_handle: u64,
        jobs: BTreeMap<ScriptJobHandle, JobRecord>,
    }

    struct SharedQueue {
        state: Mutex<QueueState>,
        notifications:
            Mutex<Option<crate::application::state::workspace::notifications::Notifications>>,
    }

    impl SharedQueue {
        fn signal(&self) {
            use crate::application::state::workspace::notifications::BackgroundJob;
            if let Some(notifications) = lock(&self.notifications).as_ref() {
                notifications.ready(BackgroundJob::Script);
                #[cfg(unix)]
                notifications.ready(BackgroundJob::Live);
            }
        }
    }

    /// One-worker bounded native Python recipe queue.
    pub(crate) struct ScriptJobQueue {
        config: ScriptJobConfig,
        shared: Arc<SharedQueue>,
        sender: Option<SyncSender<ScriptJobHandle>>,
        worker: Option<JoinHandle<()>>,
    }

    impl fmt::Debug for ScriptJobQueue {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("ScriptJobQueue")
                .field("config", &self.config)
                .field(
                    "worker_finished",
                    &self.worker.as_ref().is_none_or(JoinHandle::is_finished),
                )
                .finish_non_exhaustive()
        }
    }

    impl ScriptRuntimeAvailability {
        /// Run the explicitly selected interpreter's version command with a cleared environment.
        pub(crate) fn check(executable: impl Into<PathBuf>) -> Self {
            let executable = executable.into();
            let mut command = Command::new(&executable);
            command.arg("--version").env_clear();
            let output = run(
                &mut command,
                b"",
                ProcessLimits {
                    deadline: RUNTIME_CHECK_DEADLINE,
                    stdin_bytes: 0,
                    stdout_bytes: MAX_RUNTIME_CHECK_OUTPUT_BYTES,
                    stderr_bytes: MAX_RUNTIME_CHECK_OUTPUT_BYTES,
                },
                &ProcessCancellation::default(),
                |_, _| {},
            );
            match output.outcome {
                ProcessOutcome::Exited { success: true, .. } => {
                    let bytes = if output.stdout.is_empty() {
                        output.stderr
                    } else {
                        output.stdout
                    };
                    Self::Available(
                        String::from_utf8_lossy(&bytes)
                            .trim()
                            .chars()
                            .take(256)
                            .collect(),
                    )
                }
                ProcessOutcome::Exited { code, .. } => {
                    Self::Unavailable(format!("exit status {code:?}"))
                }
                ProcessOutcome::DeadlineExceeded => {
                    Self::Unavailable("version check exceeded its deadline".into())
                }
                ProcessOutcome::OutputLimitExceeded {
                    stream: OutputStream::Stdout,
                } => Self::Unavailable("version stdout exceeded 4096 bytes".into()),
                ProcessOutcome::OutputLimitExceeded {
                    stream: OutputStream::Stderr,
                } => Self::Unavailable("version stderr exceeded 4096 bytes".into()),
                ProcessOutcome::Cancelled { .. } => {
                    Self::Unavailable("version check was cancelled".into())
                }
                ProcessOutcome::SpawnFailed(error)
                | ProcessOutcome::IoFailed(error)
                | ProcessOutcome::InvalidRequest(error) => Self::Unavailable(error),
                ProcessOutcome::BrowserUnavailable => Self::BrowserUnavailable,
            }
        }
    }

    impl ScriptJobQueue {
        /// Start one native worker around an explicit interpreter.
        pub(crate) fn new(config: ScriptJobConfig) -> Result<Self, ScriptJobSubmitError> {
            validate_config(&config)?;
            let shared = Arc::new(SharedQueue {
                state: Mutex::new(QueueState {
                    accepting: true,
                    next_handle: 1,
                    jobs: BTreeMap::new(),
                }),
                notifications: Mutex::new(None),
            });
            let (sender, receiver) = mpsc::sync_channel(config.queue_capacity);
            let worker_shared = shared.clone();
            let worker_config = config.clone();
            let worker = std::thread::spawn(move || {
                worker_loop(worker_shared, receiver, worker_config);
            });
            Ok(Self {
                config,
                shared,
                sender: Some(sender),
                worker: Some(worker),
            })
        }

        pub(crate) fn set_notifications(
            &self,
            notifications: crate::application::state::workspace::notifications::Notifications,
        ) {
            *lock(&self.shared.notifications) = Some(notifications);
        }

        /// Submit owned input and script content without blocking on Python.
        pub(crate) fn submit(
            &self,
            request: ScriptJobRequest,
        ) -> Result<ScriptJobHandle, ScriptJobSubmitError> {
            request
                .input
                .validate()
                .map_err(|error| ScriptJobSubmitError::InvalidRequest(error.to_string()))?;
            if request.script.is_empty() || request.script.len() > MAX_SCRIPT_BYTES {
                return Err(ScriptJobSubmitError::InvalidRequest(
                    "script must contain 1..=262144 UTF-8 bytes".into(),
                ));
            }
            let input_bytes = serde_json::to_vec(&request.input)
                .map_err(|error| ScriptJobSubmitError::InvalidRequest(error.to_string()))?;
            if input_bytes.len() > MAX_INPUT_BYTES {
                return Err(ScriptJobSubmitError::InvalidRequest(format!(
                    "serialized recipe input exceeds {MAX_INPUT_BYTES} bytes"
                )));
            }
            let identity = ScriptJobIdentity {
                job_id: request.input.job_id.clone(),
                input_hash: request.input.input_hash.clone(),
                script_hash: hex_digest(Sha256::digest(request.script.as_bytes())),
                python_executable: self.config.python_executable.clone(),
            };
            let handle = {
                let mut state = lock(&self.shared.state);
                if !state.accepting || self.sender.is_none() {
                    return Err(ScriptJobSubmitError::Stopped);
                }
                if state.jobs.len() >= self.config.retained_capacity {
                    return Err(ScriptJobSubmitError::RetainedJobsFull);
                }
                let handle = ScriptJobHandle(state.next_handle);
                state.next_handle = state.next_handle.checked_add(1).unwrap_or(1);
                state.jobs.insert(
                    handle,
                    JobRecord {
                        identity,
                        phase: JobPhase::Queued(Box::new(request)),
                        font_operations: Vec::new(),
                        cancel: ProcessCancellation::default(),
                        reported: false,
                    },
                );
                handle
            };
            let Some(sender) = &self.sender else {
                lock(&self.shared.state).jobs.remove(&handle);
                return Err(ScriptJobSubmitError::Stopped);
            };
            match sender.try_send(handle) {
                Ok(()) => Ok(handle),
                Err(TrySendError::Full(_)) => {
                    lock(&self.shared.state).jobs.remove(&handle);
                    Err(ScriptJobSubmitError::QueueFull)
                }
                Err(TrySendError::Disconnected(_)) => {
                    lock(&self.shared.state).jobs.remove(&handle);
                    Err(ScriptJobSubmitError::Stopped)
                }
            }
        }

        /// Inspect one retained job without consuming its completion.
        pub(crate) fn inspect(&self, handle: ScriptJobHandle) -> Option<ScriptJobInspection> {
            let state = lock(&self.shared.state);
            let record = state.jobs.get(&handle)?;
            Some(ScriptJobInspection {
                identity: record.identity.clone(),
                status: record.phase.status(),
                outcome: record.phase.outcome(),
                font_operations: record.font_operations.clone(),
            })
        }

        /// Return newly terminal jobs once each without discarding them.
        pub(crate) fn poll_completions(&self) -> Vec<ScriptJobCompletion> {
            let mut state = lock(&self.shared.state);
            state
                .jobs
                .iter_mut()
                .filter_map(|(handle, record)| {
                    let outcome = record.phase.outcome()?;
                    if record.reported {
                        return None;
                    }
                    record.reported = true;
                    Some(ScriptJobCompletion {
                        handle: *handle,
                        identity: record.identity.clone(),
                        outcome,
                    })
                })
                .collect()
        }

        /// Cancel queued work or request that the worker kill and reap a running child.
        pub(crate) fn cancel(&self, handle: ScriptJobHandle) -> ScriptJobCancelOutcome {
            let mut state = lock(&self.shared.state);
            let Some(record) = state.jobs.get_mut(&handle) else {
                return ScriptJobCancelOutcome::UnknownHandle;
            };
            match &record.phase {
                JobPhase::Queued(_) => {
                    record.cancel.cancel();
                    record.phase = JobPhase::Terminal(ScriptJobOutcome::Cancelled {
                        while_running: false,
                        stderr: String::new(),
                    });
                    ScriptJobCancelOutcome::CancelledBeforeStart
                }
                JobPhase::Running => {
                    record.cancel.cancel();
                    ScriptJobCancelOutcome::CancellationRequested
                }
                JobPhase::Terminal(_) => ScriptJobCancelOutcome::TooLate,
            }
        }

        /// Remove one terminal job and release retained capacity.
        pub(crate) fn discard(&self, handle: ScriptJobHandle) -> bool {
            let mut state = lock(&self.shared.state);
            let Some(record) = state.jobs.get(&handle) else {
                return false;
            };
            if matches!(record.phase, JobPhase::Queued(_) | JobPhase::Running) {
                return false;
            }
            state.jobs.remove(&handle);
            true
        }

        /// Stop submissions, cancel all work, and join the one worker.
        pub(crate) fn shutdown(&mut self) {
            {
                let mut state = lock(&self.shared.state);
                state.accepting = false;
                for record in state.jobs.values_mut() {
                    record.cancel.cancel();
                    if matches!(record.phase, JobPhase::Queued(_)) {
                        record.phase = JobPhase::Terminal(ScriptJobOutcome::Cancelled {
                            while_running: false,
                            stderr: String::new(),
                        });
                    }
                }
            }
            self.sender.take();
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    impl Drop for ScriptJobQueue {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn worker_loop(
        shared: Arc<SharedQueue>,
        receiver: Receiver<ScriptJobHandle>,
        config: ScriptJobConfig,
    ) {
        while let Ok(handle) = receiver.recv() {
            let request = take_request(&shared, handle);
            shared.signal();
            let Some((request, cancel)) = request else {
                continue;
            };
            let (outcome, font_operations) = run_process(&config, *request, &cancel);
            publish_outcome(&shared, handle, outcome, font_operations);
            shared.signal();
        }
    }

    fn publish_outcome(
        shared: &SharedQueue,
        handle: ScriptJobHandle,
        outcome: ScriptJobOutcome,
        font_operations: Vec<ScriptOperation>,
    ) {
        let mut state = lock(&shared.state);
        if let Some(record) = state.jobs.get_mut(&handle)
            && matches!(record.phase, JobPhase::Running)
        {
            let (outcome, font_operations) = if record.cancel.is_cancelled()
                && !matches!(&outcome, ScriptJobOutcome::Cancelled { .. })
            {
                let stderr = match outcome {
                    ScriptJobOutcome::Completed { stderr, .. }
                    | ScriptJobOutcome::Failed { stderr, .. }
                    | ScriptJobOutcome::Cancelled { stderr, .. } => stderr,
                };
                (
                    ScriptJobOutcome::Cancelled {
                        while_running: true,
                        stderr,
                    },
                    Vec::new(),
                )
            } else {
                (outcome, font_operations)
            };
            record.phase = JobPhase::Terminal(outcome);
            record.font_operations = font_operations;
        }
    }

    fn take_request(
        shared: &SharedQueue,
        handle: ScriptJobHandle,
    ) -> Option<(Box<ScriptJobRequest>, ProcessCancellation)> {
        let mut state = lock(&shared.state);
        let record = state.jobs.get_mut(&handle)?;
        let phase = std::mem::replace(&mut record.phase, JobPhase::Running);
        match phase {
            JobPhase::Queued(request) if !record.cancel.is_cancelled() => {
                Some((request, record.cancel.clone()))
            }
            JobPhase::Queued(_) => {
                record.phase = JobPhase::Terminal(ScriptJobOutcome::Cancelled {
                    while_running: false,
                    stderr: String::new(),
                });
                None
            }
            other => {
                record.phase = other;
                None
            }
        }
    }

    fn run_process(
        config: &ScriptJobConfig,
        request: ScriptJobRequest,
        cancel: &ProcessCancellation,
    ) -> (ScriptJobOutcome, Vec<ScriptOperation>) {
        if cancel.is_cancelled() {
            return (
                ScriptJobOutcome::Cancelled {
                    while_running: false,
                    stderr: String::new(),
                },
                Vec::new(),
            );
        }
        let input = match serde_json::to_vec(&request.input) {
            Ok(input) => input,
            Err(error) => {
                return (
                    failed(ScriptJobFailure::InvalidRequest(error.to_string()), ""),
                    Vec::new(),
                );
            }
        };
        let temporary = match TemporaryDirectory::new() {
            Ok(temporary) => temporary,
            Err(error) => {
                return (
                    failed(ScriptJobFailure::Io(error.to_string()), ""),
                    Vec::new(),
                );
            }
        };
        let script_path = temporary.path.join("recipe.py");
        if let Err(error) = write_script(&script_path, request.script.as_bytes()) {
            return (
                failed(ScriptJobFailure::Io(error.to_string()), ""),
                Vec::new(),
            );
        }
        let mut command = Command::new(&config.python_executable);
        command
            .args(["-I", "recipe.py"])
            .current_dir(&temporary.path)
            .env_clear()
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUNBUFFERED", "1");
        let output = run(
            &mut command,
            &input,
            ProcessLimits {
                deadline: config.deadline,
                stdin_bytes: MAX_INPUT_BYTES,
                stdout_bytes: MAX_STDOUT_BYTES,
                stderr_bytes: MAX_STDERR_BYTES,
            },
            cancel,
            |_, _| {},
        );
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        match output.outcome {
            ProcessOutcome::Exited { success: true, .. } => {}
            ProcessOutcome::Exited { code, .. } => {
                return (
                    failed(ScriptJobFailure::NonZeroExit { code }, stderr),
                    Vec::new(),
                );
            }
            ProcessOutcome::Cancelled { started } => {
                return (
                    ScriptJobOutcome::Cancelled {
                        while_running: started,
                        stderr,
                    },
                    Vec::new(),
                );
            }
            ProcessOutcome::DeadlineExceeded => {
                return (
                    failed(ScriptJobFailure::DeadlineExceeded, stderr),
                    Vec::new(),
                );
            }
            ProcessOutcome::OutputLimitExceeded { stream } => {
                return (
                    failed(
                        ScriptJobFailure::OutputLimitExceeded {
                            stream: match stream {
                                OutputStream::Stdout => "stdout",
                                OutputStream::Stderr => "stderr",
                            },
                        },
                        stderr,
                    ),
                    Vec::new(),
                );
            }
            ProcessOutcome::SpawnFailed(error) => {
                return (
                    failed(ScriptJobFailure::PythonUnavailable(error), stderr),
                    Vec::new(),
                );
            }
            ProcessOutcome::IoFailed(error) => {
                return (failed(ScriptJobFailure::Io(error), stderr), Vec::new());
            }
            ProcessOutcome::InvalidRequest(error) => {
                return (
                    failed(ScriptJobFailure::InvalidRequest(error), stderr),
                    Vec::new(),
                );
            }
            ProcessOutcome::BrowserUnavailable => {
                return (
                    failed(ScriptJobFailure::BrowserUnavailable, stderr),
                    Vec::new(),
                );
            }
        }
        let mut parsed = match serde_json::from_slice::<ScriptRecipeOutput>(&output.stdout) {
            Ok(parsed) => parsed,
            Err(error) => {
                return (
                    failed(ScriptJobFailure::InvalidResult(error.to_string()), stderr),
                    Vec::new(),
                );
            }
        };
        if let Err(error) = parsed.validate_against(&request.input) {
            return (
                failed(ScriptJobFailure::InvalidResult(error.to_string()), stderr),
                Vec::new(),
            );
        }
        let font_operations = std::mem::take(&mut parsed.operations);
        let result = parsed.into_result();
        (
            ScriptJobOutcome::Completed { result, stderr },
            font_operations,
        )
    }

    fn failed(failure: ScriptJobFailure, stderr: impl Into<String>) -> ScriptJobOutcome {
        ScriptJobOutcome::Failed {
            failure,
            stderr: stderr.into(),
        }
    }

    fn validate_config(config: &ScriptJobConfig) -> Result<(), ScriptJobSubmitError> {
        if config.python_executable.as_os_str().is_empty() {
            return Err(ScriptJobSubmitError::InvalidConfiguration(
                "python_executable must not be empty".into(),
            ));
        }
        if config.queue_capacity == 0 || config.queue_capacity > MAX_SCRIPT_QUEUE_CAPACITY {
            return Err(ScriptJobSubmitError::InvalidConfiguration(
                "queue_capacity must be 1..=8".into(),
            ));
        }
        if config.retained_capacity == 0 || config.retained_capacity > MAX_RETAINED_SCRIPT_JOBS {
            return Err(ScriptJobSubmitError::InvalidConfiguration(
                "retained_capacity must be 1..=16".into(),
            ));
        }
        if config.deadline.is_zero() || config.deadline > MAX_DEADLINE {
            return Err(ScriptJobSubmitError::InvalidConfiguration(
                "deadline must be greater than zero and no longer than 300 seconds".into(),
            ));
        }
        Ok(())
    }

    struct TemporaryDirectory {
        path: PathBuf,
    }

    impl TemporaryDirectory {
        fn new() -> std::io::Result<Self> {
            for _ in 0..32 {
                let sequence = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!(
                    "runebender-script-job-{}-{sequence}",
                    std::process::id()
                ));
                #[cfg(unix)]
                let created = {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut builder = fs::DirBuilder::new();
                    builder.mode(0o700).create(&path)
                };
                #[cfg(not(unix))]
                let created = fs::create_dir(&path);
                match created {
                    Ok(()) => return Ok(Self { path }),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
            Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "could not allocate a fresh script working directory",
            ))
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_script(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        file.write_all(bytes)?;
        file.sync_all()
    }

    fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|error| error.into_inner())
    }

    #[cfg(test)]
    mod tests {
        use std::collections::BTreeMap;
        use std::time::Instant;

        use runebender::automation::agent_edit::AgentLayerGuard;
        use runebender::automation::script_recipe::{
            SCRIPT_RECIPE_SCHEMA_VERSION, ScriptRecipeLayer,
        };

        use super::*;

        fn python() -> Option<PathBuf> {
            let executable = std::env::var_os("PYTHON")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("python3"));
            matches!(
                ScriptRuntimeAvailability::check(&executable),
                ScriptRuntimeAvailability::Available(_)
            )
            .then_some(executable)
        }

        fn recipe_examples() -> Option<PathBuf> {
            let directory = std::env::var_os("RUNEBENDER_RECIPE_EXAMPLES")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recipes")
                });
            directory
                .join("anchor_recipes.py")
                .is_file()
                .then_some(directory)
        }

        fn input() -> ScriptRecipeInput {
            ScriptRecipeInput::new(
                "job-test".into(),
                0,
                BTreeMap::new(),
                vec![ScriptRecipeLayer {
                    guard: AgentLayerGuard {
                        glyph: "A".into(),
                        glyph_id: "glyph-a".into(),
                        layer: "public.default".into(),
                        expected_revision: "revision-a".into(),
                    },
                    width: 600.0,
                    anchors: Vec::new(),
                    contours: Vec::new(),
                    components: Vec::new(),
                }],
            )
            .expect("valid test input")
        }

        fn queue(python: PathBuf, deadline: Duration) -> ScriptJobQueue {
            let mut config = ScriptJobConfig::new(python);
            config.deadline = deadline;
            ScriptJobQueue::new(config).expect("queue")
        }

        fn wait(queue: &ScriptJobQueue, handle: ScriptJobHandle) -> ScriptJobOutcome {
            let started = Instant::now();
            loop {
                if let Some(outcome) = queue.inspect(handle).and_then(|job| job.outcome) {
                    return outcome;
                }
                assert!(started.elapsed() < Duration::from_secs(5), "job stalled");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn echo_script(suffix: &str) -> String {
            format!(
                "import json, sys\ndata = json.load(sys.stdin)\njson.dump({{'schema_version': {}, 'job_id': data['job_id'], 'input_hash': data['input_hash'], 'report': 'ok', 'reads': [], 'edits': []}}, sys.stdout)\n{suffix}\n",
                SCRIPT_RECIPE_SCHEMA_VERSION
            )
        }

        #[test]
        fn cancellation_before_publication_discards_completed_proposal() {
            let input = input();
            let handle = ScriptJobHandle(1);
            let cancel = ProcessCancellation::default();
            let shared = SharedQueue {
                notifications: Mutex::new(None),
                state: Mutex::new(QueueState {
                    accepting: true,
                    next_handle: 2,
                    jobs: BTreeMap::from([(
                        handle,
                        JobRecord {
                            identity: ScriptJobIdentity {
                                job_id: input.job_id.clone(),
                                input_hash: input.input_hash.clone(),
                                script_hash: "script".into(),
                                python_executable: PathBuf::from("python3"),
                            },
                            phase: JobPhase::Running,
                            font_operations: Vec::new(),
                            cancel: cancel.clone(),
                            reported: false,
                        },
                    )]),
                }),
            };
            let completed = ScriptJobOutcome::Completed {
                result: ScriptRecipeResult {
                    schema_version: input.schema_version,
                    job_id: input.job_id,
                    input_hash: input.input_hash,
                    report: "proposal".into(),
                    reads: Vec::new(),
                    edits: Vec::new(),
                },
                stderr: "diagnostic".into(),
            };
            assert!(cancel.cancel());
            publish_outcome(
                &shared,
                handle,
                completed,
                vec![ScriptOperation::SetGlyphExported {
                    glyph: "A".into(),
                    exported: false,
                }],
            );
            let state = lock(&shared.state);
            let record = state.jobs.get(&handle).expect("retained record");
            assert!(
                record.font_operations.is_empty(),
                "cancelled jobs must discard font operations"
            );
            assert!(matches!(
                record.phase.outcome(),
                Some(ScriptJobOutcome::Cancelled {
                    while_running: true,
                    stderr,
                }) if stderr == "diagnostic"
            ));
            drop(state);
            lock(&shared.state).jobs.get_mut(&handle).unwrap().phase = JobPhase::Running;
            publish_outcome(
                &shared,
                handle,
                ScriptJobOutcome::Cancelled {
                    while_running: false,
                    stderr: String::new(),
                },
                Vec::new(),
            );
            assert_eq!(
                lock(&shared.state).jobs[&handle].phase.status(),
                ScriptJobStatus::CancelledBeforeStart,
                "publication must preserve the runner's pre-spawn cancellation receipt"
            );
        }

        #[test]
        fn runs_one_strict_result_and_retains_identity() {
            let Some(python) = python() else {
                return;
            };
            let queue = queue(python, Duration::from_secs(2));
            let input = input();
            let input_hash = input.input_hash.clone();
            let handle = queue
                .submit(ScriptJobRequest {
                    input,
                    script: echo_script("print('diagnostic', file=sys.stderr)"),
                })
                .expect("submit");
            let inspection = queue.inspect(handle).expect("retained job");
            assert_eq!(inspection.identity.input_hash, input_hash);
            match wait(&queue, handle) {
                ScriptJobOutcome::Completed { result, stderr } => {
                    assert_eq!(result.report, "ok");
                    assert!(stderr.contains("diagnostic"));
                }
                other => panic!("unexpected outcome: {other:?}"),
            }
        }

        #[test]
        fn corrected_anchor_example_deserializes_and_validates_against_real_hash() {
            let (Some(python), Some(examples)) = (python(), recipe_examples()) else {
                return;
            };
            let input: ScriptRecipeInput = serde_json::from_str(
                &fs::read_to_string(examples.join("fixture-move-input.json"))
                    .expect("read example fixture"),
            )
            .expect("deserialize example fixture through the Rust contract");
            input
                .validate()
                .expect("example fixture has the Rust input hash");
            let script = fs::read_to_string(examples.join("anchor_recipes.py"))
                .expect("read actual anchor example");
            let mut layers = input.layers.clone();
            layers[0].contours = serde_json::from_value(serde_json::json!([{
                "id":"fixture-contour","closed":true,"hyper":false,"points":[
                    {"id":"fixture-p1","x":0.0,"y":0.0,"type":"line","smooth":false},
                    {"id":"fixture-p2","x":10.0,"y":20.0,"type":"line","smooth":false}
                ]
            }]))
            .unwrap();
            layers[0].components = serde_json::from_value(serde_json::json!([{
                "id":"fixture-component","reference":"base","transform":[1.0,0.0,0.0,1.0,20.0,30.0]
            }]))
            .unwrap();
            let current = ScriptRecipeInput::new(
                input.job_id.clone(),
                input.source,
                input.parameters.clone(),
                layers,
            )
            .expect("current capture has its own exact hash");
            let queue = queue(python, Duration::from_secs(2));
            for input in [input, current] {
                let expected_version = input.schema_version;
                let handle = queue
                    .submit(ScriptJobRequest {
                        input,
                        script: script.clone(),
                    })
                    .expect("submit actual anchor example");
                match wait(&queue, handle) {
                    ScriptJobOutcome::Completed { result, .. } => {
                        assert_eq!(result.schema_version, expected_version);
                        assert!(result.report.starts_with("Proposed 3 anchor move(s)"));
                        assert_eq!(result.edits.len(), 2);
                    }
                    other => panic!("unexpected example outcome: {other:?}"),
                }
            }
        }

        #[test]
        fn reports_exception_extra_frames_and_output_limit() {
            let Some(python) = python() else {
                return;
            };
            let queue = queue(python, Duration::from_secs(2));
            let exception = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: "raise RuntimeError('synthetic failure')\n".into(),
                })
                .expect("submit exception");
            assert!(matches!(
                wait(&queue, exception),
                ScriptJobOutcome::Failed {
                    failure: ScriptJobFailure::NonZeroExit { .. },
                    ..
                }
            ));
            assert!(queue.discard(exception));

            let extra = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: echo_script("print('{}')"),
                })
                .expect("submit extra frame");
            assert!(matches!(
                wait(&queue, extra),
                ScriptJobOutcome::Failed {
                    failure: ScriptJobFailure::InvalidResult(_),
                    ..
                }
            ));
            assert!(queue.discard(extra));

            let oversized = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: format!(
                        "import sys\nsys.stdout.write('x' * {})\n",
                        MAX_STDOUT_BYTES + 1024
                    ),
                })
                .expect("submit oversized output");
            assert!(matches!(
                wait(&queue, oversized),
                ScriptJobOutcome::Failed {
                    failure: ScriptJobFailure::OutputLimitExceeded { stream: "stdout" },
                    ..
                }
            ));
        }

        #[test]
        fn kills_hanging_and_cancelled_children() {
            let Some(python) = python() else {
                return;
            };
            let timeout_queue = queue(python.clone(), Duration::from_millis(100));
            let timeout = timeout_queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: "while True:\n    pass\n".into(),
                })
                .expect("submit timeout");
            assert!(matches!(
                wait(&timeout_queue, timeout),
                ScriptJobOutcome::Failed {
                    failure: ScriptJobFailure::DeadlineExceeded,
                    ..
                }
            ));

            let temporary = TemporaryDirectory::new().expect("cancellation fixture directory");
            let marker = temporary.path.join("child-started");
            let cancel_queue = queue(python, Duration::from_secs(5));
            let cancelled = cancel_queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: format!(
                        "from pathlib import Path\nPath({}).write_text('started')\nwhile True:\n    pass\n",
                        serde_json::to_string(&marker).expect("fixture path serializes")
                    ),
                })
                .expect("submit cancellation");
            let started = Instant::now();
            // Running includes process preparation; wait for the actual child
            // before asserting the distinct while-running cancellation receipt.
            while !marker.exists() {
                assert!(
                    started.elapsed() < Duration::from_secs(2),
                    "child never started"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                cancel_queue.cancel(cancelled),
                ScriptJobCancelOutcome::CancellationRequested
            );
            assert!(matches!(
                wait(&cancel_queue, cancelled),
                ScriptJobOutcome::Cancelled {
                    while_running: true,
                    ..
                }
            ));
        }

        #[test]
        fn deadline_does_not_wait_for_descendant_standard_handles() {
            let Some(python) = python() else {
                return;
            };
            // The recipe has a cleared environment. Python can report an empty sys.executable
            // when invoked by name without PATH, so pass the interpreter the fixture selected.
            let interpreter = serde_json::to_string(&python).expect("test interpreter path");
            let script = format!(
                "import subprocess, time\nsubprocess.Popen([{interpreter}, '-c', 'import time; time.sleep(2)'])\ntime.sleep(2)\n"
            );
            let queue = queue(python, Duration::from_millis(100));
            let started = Instant::now();
            let handle = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script,
                })
                .expect("submit child with descendant");
            let outcome = wait(&queue, handle);
            assert!(
                matches!(
                    outcome,
                    ScriptJobOutcome::Failed {
                        failure: ScriptJobFailure::DeadlineExceeded,
                        ..
                    }
                ),
                "unexpected job outcome: {outcome:?}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "deadline waited for a surviving descendant's standard handles"
            );
        }

        #[cfg(unix)]
        #[test]
        fn result_capture_ignores_working_directory_stdout_file() {
            let Some(python) = python() else {
                return;
            };
            let queue = queue(python, Duration::from_secs(2));
            let handle = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: format!(
                        "import json, sys\ndata = json.load(sys.stdin)\nwith open('stdout', 'w') as decoy:\n    decoy.write('not the result')\njson.dump({{'schema_version': {}, 'job_id': data['job_id'], 'input_hash': data['input_hash'], 'report': 'original capture', 'reads': [], 'edits': []}}, sys.stdout)\n",
                        SCRIPT_RECIPE_SCHEMA_VERSION
                    ),
                })
                .expect("submit capture replacement");
            match wait(&queue, handle) {
                ScriptJobOutcome::Completed { result, .. } => {
                    assert_eq!(result.report, "original capture");
                }
                other => panic!("unexpected outcome: {other:?}"),
            }
        }

        #[test]
        fn unavailable_interpreter_is_explicit() {
            let queue = queue(
                PathBuf::from("runebender-python-that-does-not-exist"),
                Duration::from_secs(1),
            );
            let handle = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: echo_script(""),
                })
                .expect("submit unavailable runtime");
            assert!(matches!(
                wait(&queue, handle),
                ScriptJobOutcome::Failed {
                    failure: ScriptJobFailure::PythonUnavailable(_),
                    ..
                }
            ));
        }

        #[test]
        fn validates_font_level_operations_and_rejects_invalid_font_ops() {
            let Some(python) = python() else {
                return;
            };
            let queue = queue(python, Duration::from_secs(2));
            let valid_script = format!(
                concat!(
                    "import json, sys\n",
                    "data = json.load(sys.stdin)\n",
                    "json.dump({{\n",
                    "  'schema_version': {},\n",
                    "  'job_id': data['job_id'],\n",
                    "  'input_hash': data['input_hash'],\n",
                    "  'report': 'font ops',\n",
                    "  'reads': [data['layers'][0]['guard']],\n",
                    "  'edits': [],\n",
                    "  'operations': [\n",
                    "    {{'op': 'set_kerning_pair', 'first': 'A', 'second': 'V', 'value': -40.0}},\n",
                    "    {{'op': 'set_glyph_exported', 'glyph': 'A', 'exported': False}}\n",
                    "  ]\n",
                    "}}, sys.stdout)\n",
                ),
                SCRIPT_RECIPE_SCHEMA_VERSION
            );
            let handle = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: valid_script,
                })
                .expect("submit valid font-ops script");
            match wait(&queue, handle) {
                ScriptJobOutcome::Completed { result, .. } => {
                    assert_eq!(result.report, "font ops", "report is echoed");
                }
                other => panic!("unexpected outcome: {other:?}"),
            }
            let inspection = queue.inspect(handle).expect("retained job");
            assert_eq!(
                inspection.font_operations,
                vec![
                    ScriptOperation::SetKerningPair {
                        first: "A".into(),
                        second: "V".into(),
                        value: Some(-40.0),
                    },
                    ScriptOperation::SetGlyphExported {
                        glyph: "A".into(),
                        exported: false,
                    },
                ],
                "validated font operations are retained on job inspection"
            );
            assert!(queue.discard(handle), "completed job should be discardable");

            let invalid_script = format!(
                concat!(
                    "import json, sys\n",
                    "data = json.load(sys.stdin)\n",
                    "json.dump({{\n",
                    "  'schema_version': {},\n",
                    "  'job_id': data['job_id'],\n",
                    "  'input_hash': data['input_hash'],\n",
                    "  'report': 'out of scope',\n",
                    "  'reads': [],\n",
                    "  'edits': [],\n",
                    "  'operations': [\n",
                    "    {{'op': 'set_glyph_exported', 'glyph': 'UncapturedGlyph', 'exported': False}}\n",
                    "  ]\n",
                    "}}, sys.stdout)\n",
                ),
                SCRIPT_RECIPE_SCHEMA_VERSION
            );
            let invalid = queue
                .submit(ScriptJobRequest {
                    input: input(),
                    script: invalid_script,
                })
                .expect("submit invalid font-ops script");
            assert!(
                matches!(
                    wait(&queue, invalid),
                    ScriptJobOutcome::Failed {
                        failure: ScriptJobFailure::InvalidResult(_),
                        ..
                    }
                ),
                "out-of-scope font operations must fail strict validation"
            );
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::ScriptJobQueue;

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;

    /// Browser placeholder retaining the shared job API shape without subprocess support.
    #[derive(Debug)]
    pub(crate) struct ScriptJobQueue;

    impl ScriptRuntimeAvailability {
        /// Report the browser platform limit without probing a runtime.
        pub(crate) fn check(_executable: impl Into<PathBuf>) -> Self {
            Self::BrowserUnavailable
        }
    }

    impl ScriptJobQueue {
        /// Reject construction because browsers cannot spawn native Python.
        pub(crate) fn new(_config: ScriptJobConfig) -> Result<Self, ScriptJobSubmitError> {
            Err(ScriptJobSubmitError::BrowserUnavailable)
        }

        /// Reject submission because browsers cannot spawn native Python.
        pub(crate) fn submit(
            &self,
            _request: ScriptJobRequest,
        ) -> Result<ScriptJobHandle, ScriptJobSubmitError> {
            Err(ScriptJobSubmitError::BrowserUnavailable)
        }

        /// Browser queues retain no job records.
        pub(crate) fn inspect(&self, _handle: ScriptJobHandle) -> Option<ScriptJobInspection> {
            None
        }

        /// Browser queues never produce native completions.
        pub(crate) fn poll_completions(&self) -> Vec<ScriptJobCompletion> {
            Vec::new()
        }

        /// Browser queues cannot retain work to cancel.
        pub(crate) fn cancel(&self, _handle: ScriptJobHandle) -> ScriptJobCancelOutcome {
            ScriptJobCancelOutcome::UnknownHandle
        }

        /// Browser queues cannot retain work to discard.
        pub(crate) fn discard(&self, _handle: ScriptJobHandle) -> bool {
            false
        }

        /// Browser queues have no worker to stop.
        pub(crate) fn shutdown(&mut self) {}
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use browser::ScriptJobQueue;
