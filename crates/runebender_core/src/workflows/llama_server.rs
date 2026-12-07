// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A supervised `llama-server` child for the Chat panel.
//!
//! The editor starts one server per selected GGUF, on a loopback port it
//! picks, with the model's own chat template driving tool calls, and talks
//! to it through [`LocalChatEndpoint`](crate::workflows::local_chat::LocalChatEndpoint). The server lives across turns and
//! is killed when the model changes, the panel closes, or the editor
//! quits. No model is downloaded or loaded here without a running server
//! request; this module only runs what is already on disk.
//!
//! The binary comes from the app bundle first (`scripts/release/bundle_llama.py`
//! puts a pinned llama.cpp release in `Resources/llama/`), then from
//! `RUNEBENDER_LLAMA_SERVER`, then from PATH and Homebrew's folders.
//!
//! If llama.cpp ever becomes the problem (a model family it does not
//! parse, a template it mishandles, a crash we cannot work around), the
//! alternative to try is mistral.rs (<https://github.com/EricLBuehler/mistral.rs>):
//! a Rust server with Metal, GGUF loading and OpenAI-style tool calling,
//! usable as a library in this process or as the same kind of child. It
//! lags llama.cpp on new model families, which is why it is not the
//! default. Everything above `LlamaServer::start` speaks the OpenAI chat
//! API, so swapping the child is the whole change.

use std::fmt;
#[cfg(test)]
use std::io::{Read as _, Write as _};
#[cfg(test)]
use std::net::TcpStream;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

use super::local_chat::LocalChatEndpoint;
use super::model_server::{self, ServerProcess};
use super::process::ProcessCancellation;

/// How a server is started for one model.
#[derive(Debug, Clone, PartialEq)]
pub struct LlamaSettings {
    /// Prompt context in tokens.
    pub context: u32,
    /// Whether the model may think before answering. Off is faster.
    pub thinking: bool,
    /// Layers offloaded to the GPU; 99 means all of them.
    pub gpu_layers: u32,
    /// How long to wait for the server to report healthy.
    pub ready_timeout: Duration,
    /// The server's default sampling, where the model's folder sets it.
    pub sampling: Sampling,
    /// Extra values for the chat template, as a JSON object, such as
    /// `{"reasoning_effort":"low"}` for gpt-oss.
    pub template_kwargs: Option<String>,
}

/// Sampling defaults for a model. Each family publishes its own, and they
/// differ enough that one set for all of them is wrong for most.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sampling {
    /// `--temp`: how far from the likeliest token the model may stray.
    pub temperature: Option<f64>,
    /// `--top-p`: nucleus sampling cutoff.
    pub top_p: Option<f64>,
    /// `--top-k`: how many candidates are kept at each step.
    pub top_k: Option<u32>,
    /// `--min-p`: the least likelihood a candidate may have, as a share of the top.
    pub min_p: Option<f64>,
    /// `--presence-penalty`: discourages repeating what is already said.
    pub presence_penalty: Option<f64>,
}

impl Default for LlamaSettings {
    fn default() -> Self {
        Self {
            context: 32768,
            thinking: false,
            gpu_layers: 99,
            ready_timeout: Duration::from_secs(180),
            sampling: Sampling::default(),
            template_kwargs: None,
        }
    }
}

/// The name of the settings file in a chat model's folder.
pub const SETTINGS_FILE: &str = "model.json";

impl LlamaSettings {
    /// The settings for the model in `folder`: the defaults, overridden by
    /// the folder's `model.json` where it has one. Its keys are `context`,
    /// `thinking`, `temperature`, `top_p`, `top_k`, `min_p`,
    /// `presence_penalty` and `template_kwargs` (an object); any other key
    /// is ignored. A file that is not a JSON object is an error, so a typo
    /// shows in the chat instead of silently running the defaults.
    pub fn for_folder(folder: &Path) -> Result<Self, String> {
        let path = folder.join(SETTINGS_FILE);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Ok(Self::default());
        };
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        let Some(object) = value.as_object() else {
            return Err(format!("{}: expected a JSON object", path.display()));
        };
        let mut settings = Self::default();
        let number = |key: &str| object.get(key).and_then(serde_json::Value::as_f64);
        if let Some(context) = object.get("context").and_then(serde_json::Value::as_u64) {
            settings.context = u32::try_from(context)
                .map_err(|_| format!("{}: context is too large", path.display()))?;
        }
        if let Some(thinking) = object.get("thinking").and_then(serde_json::Value::as_bool) {
            settings.thinking = thinking;
        }
        settings.sampling = Sampling {
            temperature: number("temperature"),
            top_p: number("top_p"),
            top_k: object
                .get("top_k")
                .and_then(serde_json::Value::as_u64)
                .map(|k| u32::try_from(k).unwrap_or(u32::MAX)),
            min_p: number("min_p"),
            presence_penalty: number("presence_penalty"),
        };
        settings.template_kwargs = object
            .get("template_kwargs")
            .filter(|kwargs| kwargs.is_object())
            .map(serde_json::Value::to_string);
        Ok(settings)
    }

    /// The sampling and template arguments for `llama-server`.
    fn extra_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        let Sampling {
            temperature,
            top_p,
            top_k,
            min_p,
            presence_penalty,
        } = &self.sampling;
        if let Some(t) = temperature {
            args.extend(["--temp".to_owned(), t.to_string()]);
        }
        if let Some(p) = top_p {
            args.extend(["--top-p".to_owned(), p.to_string()]);
        }
        if let Some(k) = top_k {
            args.extend(["--top-k".to_owned(), k.to_string()]);
        }
        if let Some(p) = min_p {
            args.extend(["--min-p".to_owned(), p.to_string()]);
        }
        if let Some(p) = presence_penalty {
            args.extend(["--presence-penalty".to_owned(), p.to_string()]);
        }
        if let Some(kwargs) = &self.template_kwargs {
            args.extend(["--chat-template-kwargs".to_owned(), kwargs.clone()]);
        }
        args
    }
}

/// A running server and the endpoint that reaches it.
pub struct LlamaServer {
    process: ServerProcess,
    endpoint: LocalChatEndpoint,
    model: PathBuf,
    settings: LlamaSettings,
}

impl fmt::Debug for LlamaServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LlamaServer")
            .field("pid", &self.process.child.id())
            .field("endpoint", &self.endpoint.url())
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

/// The `llama-server` binary this editor uses: beside the executable or in
/// the bundle's resources, then `RUNEBENDER_LLAMA_SERVER`, then PATH.
pub fn find_binary() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        for candidate in [
            dir.join(name),
            dir.join("..").join("Resources").join(name),
            dir.join("..").join("Resources").join("llama").join(name),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(path) = std::env::var_os("RUNEBENDER_LLAMA_SERVER").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    // An app opened from the Finder has a PATH without Homebrew's folders,
    // so those are tried after it: a `brew install llama.cpp` serves the
    // DMG build too.
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(
            ["/opt/homebrew/bin", "/usr/local/bin"]
                .into_iter()
                .map(PathBuf::from),
        )
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn is_projector(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().starts_with("mmproj"))
}

fn is_gguf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
        && path.is_file()
}

/// The vision projector beside a model: the first `mmproj*.gguf` in its
/// folder, which lets the server take images. None for a text-only model.
pub fn projector_in(model: &Path) -> Option<PathBuf> {
    let folder = model.parent()?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_projector(path) && is_gguf(path))
        .collect();
    files.sort();
    files.into_iter().next()
}

/// The GGUF file a chat model folder holds: `model.gguf` when present,
/// else the first non-projector `.gguf` by name.
pub fn gguf_in(folder: &Path) -> Option<PathBuf> {
    let preferred = folder.join("model.gguf");
    if preferred.is_file() {
        return Some(preferred);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| !is_projector(path) && is_gguf(path))
        .collect();
    files.sort();
    files.into_iter().next()
}

fn free_port() -> Result<u16, String> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| format!("no free loopback port: {error}"))?;
    Ok(listener
        .local_addr()
        .map_err(|error| format!("no free loopback port: {error}"))?
        .port())
}

impl LlamaServer {
    /// Start a server for `model` on a free loopback port and wait until it
    /// answers `/health`. The alias is the model name the endpoint sends.
    pub fn start(
        binary: &Path,
        model: &Path,
        alias: &str,
        settings: LlamaSettings,
    ) -> Result<Self, String> {
        Self::start_cancellable(
            binary,
            model,
            alias,
            settings,
            &ProcessCancellation::default(),
        )
    }

    /// Start a child and stop loading the model if the requesting chat turn is cancelled.
    pub fn start_cancellable(
        binary: &Path,
        model: &Path,
        alias: &str,
        settings: LlamaSettings,
        cancel: &ProcessCancellation,
    ) -> Result<Self, String> {
        Self::start_on_cancellable(binary, model, alias, settings, free_port()?, cancel)
    }

    /// [`Self::start`] on a chosen port. Tests use this with a stand-in.
    pub fn start_on(
        binary: &Path,
        model: &Path,
        alias: &str,
        settings: LlamaSettings,
        port: u16,
    ) -> Result<Self, String> {
        Self::start_on_cancellable(
            binary,
            model,
            alias,
            settings,
            port,
            &ProcessCancellation::default(),
        )
    }

    fn start_on_cancellable(
        binary: &Path,
        model: &Path,
        alias: &str,
        settings: LlamaSettings,
        port: u16,
        cancel: &ProcessCancellation,
    ) -> Result<Self, String> {
        if !model.is_file() {
            return Err(format!("model file not found: {}", model.display()));
        }
        let endpoint = LocalChatEndpoint::parse(&format!("http://127.0.0.1:{port}/v1"), alias)
            .map_err(|error| error.to_string())?;
        let key = model_server::random_token()?;
        let mut command = crate::helper_process::command(binary, &[]);
        command.env("LLAMA_API_KEY", &key);
        let endpoint = endpoint.with_api_key(key);
        command
            .arg("-m")
            .arg(model)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--alias", alias, "--jinja", "--no-webui"])
            .args(["-c", &settings.context.to_string()])
            .args(["-ngl", &settings.gpu_layers.to_string()])
            .args(["--reasoning", if settings.thinking { "on" } else { "off" }])
            .args(settings.extra_args());
        // A vision projector beside the model lets the chat send images.
        if let Some(projector) = projector_in(model) {
            command.arg("--mmproj").arg(projector);
        }
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let process = ServerProcess::start(
            &mut command,
            "llama-server",
            settings.ready_timeout,
            cancel,
            || {
                model_server::status(
                    address,
                    b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                ) == Some(200)
            },
        )?;
        Ok(Self {
            process,
            endpoint,
            model: model.to_path_buf(),
            settings,
        })
    }

    /// The endpoint the Chat panel sends requests to.
    pub fn endpoint(&self) -> &LocalChatEndpoint {
        &self.endpoint
    }

    /// The GGUF this server loaded.
    pub fn model(&self) -> &Path {
        &self.model
    }

    /// The settings it was started with.
    pub fn settings(&self) -> &LlamaSettings {
        &self.settings
    }

    /// Where the server's own output goes.
    pub fn log(&self) -> &Path {
        &self.process.log
    }

    /// Whether this server would serve `model` with `settings` as is.
    pub fn serves(&self, model: &Path, settings: &LlamaSettings) -> bool {
        self.model == model && self.settings == *settings
    }

    /// False once the child has exited, for whatever reason.
    pub fn is_running(&mut self) -> bool {
        matches!(self.process.child.try_wait(), Ok(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!(
            "runebender-llama-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join("fake-llama-server");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn fake_model(dir: &Path) -> PathBuf {
        let model = dir.join("model.gguf");
        std::fs::File::create(&model)
            .unwrap()
            .write_all(b"GGUF")
            .unwrap();
        model
    }

    /// A thread answering `/health` with 200 on the given listener until it
    /// is told to stop by a connection to the same port after the flag flips.
    fn health_server(listener: TcpListener) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if flag.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = stream else {
                    break;
                };
                let mut buf = [0_u8; 512];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                );
            }
        });
        stop
    }

    #[test]
    fn a_projector_beside_the_model_is_found_by_its_name() {
        let dir = scratch("projector");
        let model = fake_model(&dir.0);
        assert_eq!(projector_in(&model), None);
        std::fs::write(dir.0.join("MMPROJ-F16.gguf"), b"x").unwrap();
        assert_eq!(projector_in(&model), Some(dir.0.join("MMPROJ-F16.gguf")));
    }

    #[test]
    fn gguf_in_prefers_model_gguf_then_first_by_name() {
        let dir = scratch("gguf");
        assert_eq!(gguf_in(&dir.0), None);
        std::fs::write(dir.0.join("MMPROJ-F16.gguf"), b"x").unwrap();
        assert_eq!(gguf_in(&dir.0), None);
        let gemma = dir.0.join("gemma-4-E4B-Q4_K_M.gguf");
        std::fs::write(&gemma, b"x").unwrap();
        assert_eq!(gguf_in(&dir.0), Some(gemma));
        std::fs::write(dir.0.join("b.gguf"), b"x").unwrap();
        std::fs::write(dir.0.join("a.gguf"), b"x").unwrap();
        assert_eq!(gguf_in(&dir.0), Some(dir.0.join("a.gguf")));
        std::fs::write(dir.0.join("model.gguf"), b"x").unwrap();
        assert_eq!(gguf_in(&dir.0), Some(dir.0.join("model.gguf")));
    }

    #[cfg(unix)]
    #[test]
    fn start_waits_for_health_passes_flags_and_kills_on_drop() {
        let dir = scratch("start");
        let model = fake_model(&dir.0);
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = health_server(listener);
        let args = dir.0.join("args.txt");
        let pidfile = dir.0.join("pid.txt");
        let keyfile = dir.0.join("api-key.txt");
        let binary = script(
            &dir.0,
            &format!(
                "printf '%s\n' \"$@\" > '{}'\nprintf '%s' \"$LLAMA_API_KEY\" > '{}'\necho $$ > '{}'\nexec sleep 300",
                args.display(),
                keyfile.display(),
                pidfile.display()
            ),
        );
        let settings = LlamaSettings {
            context: 4096,
            thinking: false,
            ready_timeout: Duration::from_secs(10),
            ..LlamaSettings::default()
        };
        let mut server =
            LlamaServer::start_on(&binary, &model, "qwen", settings.clone(), port).unwrap();
        assert!(server.is_running());
        assert_eq!(
            server.endpoint().url(),
            format!("http://127.0.0.1:{port}/v1")
        );
        assert_eq!(server.endpoint().model(), "qwen");
        assert!(server.serves(&model, &settings));
        assert!(!server.serves(&model, &LlamaSettings::default()));
        // The stand-in is healthy before the script reaches its writes.
        let started = Instant::now();
        while !(args.is_file() && keyfile.is_file() && pidfile.is_file())
            && started.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(50));
        let recorded = std::fs::read_to_string(&args).unwrap();
        let recorded: Vec<&str> = recorded.lines().collect();
        assert!(
            recorded
                .windows(2)
                .any(|w| w == ["-m", model.to_str().unwrap()])
        );
        assert!(
            recorded
                .windows(2)
                .any(|w| w == ["--port", &port.to_string()])
        );
        let key = std::fs::read_to_string(&keyfile).unwrap();
        assert_eq!(key.len(), 64);
        assert!(!recorded.contains(&"--api-key"));
        assert!(!recorded.contains(&key.as_str()));
        assert!(!format!("{:?}", server.endpoint()).contains(&key));
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            server.log().metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            server
                .log()
                .parent()
                .unwrap()
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert!(recorded.windows(2).any(|w| w == ["-c", "4096"]));
        assert!(recorded.windows(2).any(|w| w == ["--reasoning", "off"]));
        assert!(recorded.contains(&"--jinja") && recorded.contains(&"--no-webui"));
        assert!(
            !recorded.contains(&"--mmproj"),
            "no projector file, no flag"
        );
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let log = server.log().to_path_buf();
        drop(server);
        stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", port));
        let alive = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the child must die with the server");
        assert!(!log.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_without_a_settings_file_runs_the_defaults() {
        let dir = scratch("defaults");
        assert_eq!(
            LlamaSettings::for_folder(&dir.0).unwrap(),
            LlamaSettings::default()
        );
    }

    #[test]
    fn a_settings_file_sets_thinking_sampling_and_template_values() {
        let dir = scratch("settings");
        std::fs::write(
            dir.0.join(SETTINGS_FILE),
            r#"{"thinking":true,"context":16384,"temperature":0.7,"top_p":0.8,"top_k":20,
                "min_p":0,"presence_penalty":1.5,"template_kwargs":{"reasoning_effort":"low"},
                "unknown":"ignored"}"#,
        )
        .unwrap();
        let settings = LlamaSettings::for_folder(&dir.0).unwrap();
        assert!(settings.thinking, "thinking is read");
        assert_eq!(settings.context, 16384);
        assert_eq!(settings.sampling.temperature, Some(0.7));
        assert_eq!(settings.sampling.top_k, Some(20));
        assert_eq!(settings.sampling.min_p, Some(0.0));
        assert_eq!(
            settings.template_kwargs.as_deref(),
            Some(r#"{"reasoning_effort":"low"}"#)
        );
        let args = settings.extra_args();
        assert_eq!(
            args,
            [
                "--temp",
                "0.7",
                "--top-p",
                "0.8",
                "--top-k",
                "20",
                "--min-p",
                "0",
                "--presence-penalty",
                "1.5",
                "--chat-template-kwargs",
                r#"{"reasoning_effort":"low"}"#
            ]
        );
        assert!(
            LlamaSettings::default().extra_args().is_empty(),
            "the defaults add no flags"
        );
        std::fs::write(dir.0.join(SETTINGS_FILE), "[1,2]").unwrap();
        let error = LlamaSettings::for_folder(&dir.0).unwrap_err();
        assert!(error.contains("expected a JSON object"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_model_readiness_reaps_both_kinds_of_child() {
        use crate::workflows::whisper_server::WhisperServer;
        for name in ["llama", "whisper"] {
            let dir = scratch(&format!("cancel-{name}"));
            let model = fake_model(&dir.0);
            let pidfile = dir.0.join("pid");
            let binary = script(
                &dir.0,
                &format!("echo $$ > '{}'\nexec sleep 30", pidfile.display()),
            );
            let cancel = ProcessCancellation::default();
            let request = cancel.clone();
            let worker = std::thread::spawn(move || match name {
                "llama" => LlamaServer::start_cancellable(
                    &binary,
                    &model,
                    "m",
                    LlamaSettings::default(),
                    &request,
                )
                .unwrap_err(),
                _ => WhisperServer::start_cancellable(&binary, &model, &request).unwrap_err(),
            });
            let started = Instant::now();
            let pid = loop {
                if let Ok(pid) = std::fs::read_to_string(&pidfile)
                    && !pid.trim().is_empty()
                {
                    break pid;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(5),
                    "stand-in did not start"
                );
                std::thread::sleep(Duration::from_millis(10));
            };
            cancel.cancel();
            assert!(worker.join().unwrap().contains("cancelled"));
            assert!(
                !Command::new("kill")
                    .args(["-0", pid.trim()])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn early_exit_and_silence_are_errors_with_the_log_named() {
        let dir = scratch("fail");
        let model = fake_model(&dir.0);
        let exits = script(&dir.0, "echo boom >&2\nexit 3");
        let error =
            LlamaServer::start_on(&exits, &model, "m", LlamaSettings::default(), 1).unwrap_err();
        assert!(error.contains("exited before it was ready"), "{error}");
        let silent = script(&dir.0, "exec sleep 300");
        let settings = LlamaSettings {
            ready_timeout: Duration::from_millis(700),
            ..LlamaSettings::default()
        };
        let port = free_port().unwrap();
        let error = LlamaServer::start_on(&silent, &model, "m", settings, port).unwrap_err();
        assert!(error.contains("did not become ready"), "{error}");
        assert!(
            LlamaServer::start_on(
                &silent,
                &dir.0.join("none.gguf"),
                "m",
                LlamaSettings::default(),
                port
            )
            .unwrap_err()
            .contains("not found")
        );
    }
}

#[cfg(test)]
mod real_server {
    //! Runs only with `RUNEBENDER_REAL_LLAMA=<gguf>` and a `llama-server`
    //! on PATH: starts the real server, asks one question, stops it.
    use super::*;
    use crate::workflows::local_chat::LocalChatLimits;
    use crate::workflows::process::ProcessCancellation;

    #[test]
    #[ignore = "needs llama-server and a GGUF; set RUNEBENDER_REAL_LLAMA"]
    fn real_llama_server_answers_one_question() {
        let Some(gguf) = std::env::var_os("RUNEBENDER_REAL_LLAMA").map(PathBuf::from) else {
            return;
        };
        let binary = find_binary().expect("llama-server on PATH");
        let started = Instant::now();
        let server = LlamaServer::start(&binary, &gguf, "test", LlamaSettings::default()).unwrap();
        let load = started.elapsed();
        let request = serde_json::json!({
            "messages": [{"role": "user", "content": "Reply with the single word: ready"}],
            "max_tokens": 16,
        });
        let answer = server
            .endpoint()
            .complete(
                &request,
                LocalChatLimits::default(),
                &ProcessCancellation::default(),
            )
            .unwrap();
        let text = answer["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default();
        assert!(
            text.to_lowercase().contains("ready"),
            "loaded in {load:?}; answered in {:?}: {answer}",
            started.elapsed() - load
        );
    }
}
