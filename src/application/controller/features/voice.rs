// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Spoken requests for the Chat panel.
//!
//! Talk starts the microphone; Done stops it and sends what was heard to a
//! supervised `whisper-server`, which runs the speech model on this
//! machine. The words land in the chat's text field, not in the
//! conversation, so a misheard one is fixed before it reaches the model.
//! Nothing listens until Talk is pressed, and the recording is dropped
//! once it is transcribed.

#[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
use std::time::Duration;

#[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
use runebender::workflows::whisper_server;
#[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
use runebender::workflows::whisper_server::WhisperServer;

use crate::application::controller::features::chat::ChatJob;
use crate::application::state::workspace::Workspace;

/// The longest one recording may run before it stops on its own.
#[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
const MAX_RECORDING: Duration = Duration::from_secs(90);

/// Words the speech model should expect, so it spells them as a type
/// designer would. The open font's family name is added to it.
#[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
const VOCABULARY: &str = "Runebender. Glyph, glyphs, outline, contour, stem, bowl, counter, \
    serif, terminal, overshoot, sidebearing, sidebearings, advance width, kerning, kern pair, \
    baseline, x-height, cap height, ascender, descender, master, interpolation, units. \
    Eszett, ampersand, lowercase, uppercase, figures, zero, oh.";

/// A microphone capture in progress, owned by its own thread.
#[derive(Debug, Default)]
pub(crate) struct Capture {
    #[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
    samples: Arc<Mutex<Vec<f32>>>,
    stop: Arc<AtomicBool>,
    /// The device's rate and channel count, set once the stream is open.
    #[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
    format: Arc<Mutex<Option<(u32, u16)>>>,
    #[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
    error: Arc<Mutex<Option<String>>>,
    /// Where the thread reports that samples are flowing.
    #[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
    events: Arc<Mutex<Vec<serde_json::Value>>>,
    /// Samples have arrived: the device takes a moment to start, and the
    /// panel says so until then.
    pub(crate) started: bool,
}

impl Capture {
    /// A capture with samples flowing and no thread behind it, for
    /// headless renders of the listening state.
    pub(crate) fn sample() -> Self {
        Self {
            started: true,
            ..Self::default()
        }
    }

    #[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
    fn thread_view(&self) -> Self {
        Self {
            samples: self.samples.clone(),
            stop: self.stop.clone(),
            format: self.format.clone(),
            error: self.error.clone(),
            events: self.events.clone(),
            started: false,
        }
    }
}

/// Everything the Chat panel keeps for voice input.
#[derive(Debug, Default)]
pub(crate) struct VoiceState {
    /// The microphone is open.
    pub(crate) capture: Option<Capture>,
    /// The thread behind the current phase: the capture while the
    /// microphone is open, then the transcription, whose `heard` event
    /// carries the text.
    pub(crate) job: Option<ChatJob>,
    /// The `whisper-server` child, kept across requests so the model loads once.
    #[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
    server: Arc<Mutex<Option<WhisperServer>>>,
}

impl VoiceState {
    /// Whether the microphone is open or a transcription is in flight.
    pub(crate) fn active(&self) -> bool {
        self.capture.is_some() || self.job.is_some()
    }
}

impl Drop for VoiceState {
    fn drop(&mut self) {
        if let Some(capture) = &self.capture {
            capture.stop.store(true, Ordering::Release);
        }
        if let Some(job) = &self.job {
            job.cancellation.cancel();
        }
    }
}

/// Whether a transcription is only the model's note about non-speech,
/// such as `(audience mumbling)` or `[BLANK_AUDIO]`.
#[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
fn is_placeholder(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with('(') && text.ends_with(')')) || (text.starts_with('[') && text.ends_with(']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn done_waits_for_the_final_buffer_on_the_worker() {
        let font = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core-Regular.ufo");
        let mut app = Workspace::open(&font).unwrap();
        let job = ChatJob::default();
        let capture = Capture {
            events: job.events.clone(),
            ..Capture::default()
        };
        let worker_capture = capture.thread_view();
        app.ai_tools.voice.capture = Some(capture);
        app.ai_tools.voice.job = Some(job.clone());
        let (release, held) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            run_voice_job(
                &worker_capture,
                &job,
                |capture| {
                    held.recv().unwrap();
                    assert!(capture.stop.load(Ordering::Acquire));
                    *capture.format.lock().unwrap() = Some((whisper_server::SAMPLE_RATE, 1));
                    *capture.samples.lock().unwrap() = vec![0.5; 8_000];
                    Ok(())
                },
                |samples| {
                    assert_eq!(samples.len(), 8_000);
                    Ok("wider".into())
                },
            );
        });
        app.voice_stop();
        app.voice_pump();
        assert!(app.ai_tools.voice.capture.is_none() && app.ai_tools.voice.job.is_some());
        release.send(()).unwrap();
        worker.join().unwrap();
        app.voice_pump();
        assert!(!app.ai_tools.voice.active());
        assert!(app.ai_tools.chat.prompt.ends_with("wider"));
    }

    #[test]
    fn silence_notes_are_placeholders_and_speech_is_not() {
        assert!(is_placeholder("(audience mumbling)"));
        assert!(is_placeholder(" [BLANK_AUDIO] "));
        assert!(!is_placeholder("Make the zero (the figure) wider."));
        assert!(!is_placeholder(""));
    }
}

/// Open the default input device and collect its samples until `stop` is
/// set or [`MAX_RECORDING`] passes. Runs on its own thread, which owns the
/// stream.
#[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
fn record(capture: &Capture, job: &ChatJob) -> Result<(), String> {
    use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or("no microphone found")?;
    let supported = device
        .default_input_config()
        .map_err(|error| format!("microphone: {error}"))?;
    let config = supported.config();
    *capture.format.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((config.sample_rate, config.channels));
    let samples = capture.samples.clone();
    let failed = capture.error.clone();
    let on_error = move |error: cpal::Error| {
        *failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("microphone: {error}"));
    };
    let (callback_owner, callback_closed) = std::sync::mpsc::channel::<()>();
    fn collect<T>(
        samples: Arc<Mutex<Vec<f32>>>,
        callback_owner: std::sync::mpsc::Sender<()>,
    ) -> impl FnMut(&[T], &cpal::InputCallbackInfo)
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        move |data: &[T], _| {
            // The receiver disconnects when CPAL releases this callback after its last buffer.
            let _owner = &callback_owner;
            samples.lock().unwrap_or_else(|e| e.into_inner()).extend(
                data.iter()
                    .map(|&s| <f32 as cpal::FromSample<T>>::from_sample_(s)),
            );
        }
    }
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config,
            collect::<f32>(samples, callback_owner),
            on_error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            config,
            collect::<i16>(samples, callback_owner),
            on_error,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            config,
            collect::<u16>(samples, callback_owner),
            on_error,
            None,
        ),
        cpal::SampleFormat::I32 => device.build_input_stream(
            config,
            collect::<i32>(samples, callback_owner),
            on_error,
            None,
        ),
        other => return Err(format!("microphone sample format {other} is not supported")),
    }
    .map_err(|error| format!("microphone: {error}"))?;
    stream
        .play()
        .map_err(|error| format!("microphone: {error}"))?;
    let started = std::time::Instant::now();
    let mut flowing = false;
    while !capture.stop.load(Ordering::Acquire) && started.elapsed() < MAX_RECORDING {
        if capture
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            break;
        }
        if !flowing
            && !capture
                .samples
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            flowing = true;
            capture
                .events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(serde_json::json!({"event": "started"}));
            job.signal();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(stream);
    let _ = callback_closed.recv();
    Ok(())
}

/// Run on the microphone worker. Only a finished capture can hand samples to transcription.
#[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
fn run_voice_job(
    capture: &Capture,
    job: &ChatJob,
    record: impl FnOnce(&Capture) -> Result<(), String>,
    transcribe: impl FnOnce(&[f32]) -> Result<String, String>,
) {
    let recording = record(capture);
    capture
        .events
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(serde_json::json!({"event": "ended"}));
    job.signal();
    let result = recording.and_then(|()| {
        if job.cancellation.is_cancelled() {
            return Ok(());
        }
        if let Some(error) = capture
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            return Err(error);
        }
        let (rate, channels) = capture
            .format
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ok_or_else(|| "The microphone did not open".to_owned())?;
        let samples =
            std::mem::take(&mut *capture.samples.lock().unwrap_or_else(|e| e.into_inner()));
        let samples = whisper_server::to_mono_16k(&samples, channels, rate);
        if samples.len() < whisper_server::SAMPLE_RATE as usize / 2 {
            return Err("Nothing heard".into());
        }
        let text = transcribe(&samples)?;
        if !job.cancellation.is_cancelled() {
            job.events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(serde_json::json!({"event": "heard", "text": text}));
        }
        Ok(())
    });
    *job.finished.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
    job.signal();
}

impl Workspace {
    /// Whether a speech model and server are on this machine.
    #[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
    pub(crate) fn voice_available(&self) -> bool {
        whisper_server::find_binary().is_some() && self.voice_model().is_some()
    }

    /// Voice input is disabled unless built with the optional `voice` feature on desktop.
    #[cfg(any(target_arch = "wasm32", not(feature = "voice")))]
    pub(crate) fn voice_available(&self) -> bool {
        false
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
    fn voice_model(&self) -> Option<PathBuf> {
        let roots = runebender::workflows::graph_run::model_roots(Self::models_dir().as_deref());
        whisper_server::find_model(&roots)
    }

    /// Talk: open the microphone.
    #[cfg(any(target_arch = "wasm32", not(feature = "voice")))]
    pub(crate) fn voice_start(&mut self) {
        if self.ai_tools.voice.active() {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.note = "The browser cannot record audio yet".into();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.note =
                "Voice input is disabled in this build; rebuild with --features voice".into();
        }
    }

    /// Talk: open the microphone.
    #[cfg(all(not(target_arch = "wasm32"), feature = "voice"))]
    pub(crate) fn voice_start(&mut self) {
        if self.ai_tools.voice.active() {
            return;
        }
        let Some(binary) = whisper_server::find_binary() else {
            self.note = "Install whisper.cpp (brew install whisper.cpp) or set \
                         RUNEBENDER_WHISPER_SERVER to use voice input"
                .into();
            return;
        };
        let Some(model) = self.voice_model() else {
            self.note = "Put a whisper.cpp model in a models folder named whisper-… as \
                         model.bin to use voice input"
                .into();
            return;
        };
        let job = ChatJob {
            #[cfg(not(target_arch = "wasm32"))]
            wake: Some((
                self.notifications.clone(),
                crate::application::state::workspace::notifications::BackgroundJob::Voice,
            )),
            ..ChatJob::default()
        };
        let capture = Capture {
            events: job.events.clone(),
            ..Capture::default()
        };
        let thread_view = capture.thread_view();
        self.ai_tools.voice.capture = Some(capture);
        self.ai_tools.voice.job = Some(job.clone());
        let family = self
            .font
            .font_info()
            .names
            .family_name
            .clone()
            .unwrap_or_default();
        let prompt = format!("{family}. {VOCABULARY}");
        let server = self.ai_tools.voice.server.clone();
        std::thread::spawn(move || {
            run_voice_job(
                &thread_view,
                &job,
                |capture| record(capture, &job),
                |samples| {
                    let mut slot = server.lock().unwrap_or_else(|e| e.into_inner());
                    let reuse = slot
                        .as_mut()
                        .is_some_and(|current| current.model() == model && current.is_running());
                    if !reuse {
                        *slot = None;
                        *slot = Some(WhisperServer::start_cancellable(
                            &binary,
                            &model,
                            &job.cancellation,
                        )?);
                    }
                    slot.as_ref()
                        .expect("server just checked or started")
                        .transcribe_cancellable(samples, &prompt, &job.cancellation)
                },
            );
        });
    }

    /// Done: ask the capture worker to finish its last buffer before it transcribes.
    pub(crate) fn voice_stop(&mut self) {
        if let Some(capture) = self.ai_tools.voice.capture.take() {
            capture.stop.store(true, Ordering::Release);
        }
    }

    /// Follow the microphone, then put a finished transcription into the
    /// chat's text field.
    #[cfg(any(test, all(not(target_arch = "wasm32"), feature = "voice")))]
    pub(crate) fn voice_pump(&mut self) {
        let Some(job) = self.ai_tools.voice.job.clone() else {
            return;
        };
        let finished = job.drain_events(|event| {
            match event.get("event").and_then(serde_json::Value::as_str) {
                Some("started") => {
                    if let Some(capture) = &mut self.ai_tools.voice.capture {
                        capture.started = true;
                    }
                }
                Some("ended") => self.ai_tools.voice.capture = None,
                Some("heard") => {
                    let text = event
                        .get("text")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    // Silence comes back as a bracketed note such as
                    // "(audience mumbling)" or "[BLANK_AUDIO]".
                    if text.is_empty() || is_placeholder(text) {
                        self.note = "Nothing heard".into();
                        return;
                    }
                    tracing::debug!(
                        characters = text.chars().count(),
                        "Voice transcription received"
                    );
                    if !self.ai_tools.chat.prompt.is_empty()
                        && !self.ai_tools.chat.prompt.ends_with(' ')
                    {
                        self.ai_tools.chat.prompt.push(' ');
                    }
                    self.ai_tools.chat.prompt.push_str(text);
                }
                _ => {}
            }
        });
        if let Some(result) = finished {
            self.ai_tools.voice.job = None;
            if let Err(error) = result {
                self.note = error;
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), feature = "voice"))]
mod real_microphone {
    //! Runs only with `RUNEBENDER_REAL_MICROPHONE=1`: records two seconds
    //! from the default input and checks that samples arrived.
    use super::*;

    #[test]
    #[ignore = "opens the microphone; set RUNEBENDER_REAL_MICROPHONE=1"]
    fn two_seconds_of_microphone_arrive_as_samples() {
        if std::env::var_os("RUNEBENDER_REAL_MICROPHONE").is_none() {
            return;
        }
        let capture = Capture::default();
        let stop = capture.stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            stop.store(true, Ordering::Release);
        });
        record(&capture, &ChatJob::default()).unwrap();
        let format = capture.format.lock().unwrap().unwrap();
        let samples = capture.samples.lock().unwrap();
        let mono = whisper_server::to_mono_16k(&samples, format.1, format.0);
        eprintln!(
            "{} Hz, {} channels, {} samples, {:.1} s, peak {:.3}",
            format.0,
            format.1,
            samples.len(),
            mono.len() as f64 / f64::from(whisper_server::SAMPLE_RATE),
            mono.iter().fold(0.0_f32, |m, s| m.max(s.abs()))
        );
        assert!(!mono.is_empty(), "samples arrived");
        assert!(capture.error.lock().unwrap().is_none());
        assert!(
            capture.events.lock().unwrap()[0]["event"] == "started",
            "the thread reported that samples were flowing"
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), feature = "voice"))]
mod real_voice {
    //! Runs only with `RUNEBENDER_REAL_VOICE=<designspace>`, a microphone,
    //! `whisper-server` and a speech model: Talk, five seconds, Done, and
    //! the pump until the words arrive. This is the whole path the panel
    //! drives, including the hand-over from the microphone thread to the
    //! transcription.
    use super::*;

    #[test]
    #[ignore = "opens the microphone and runs whisper-server; set RUNEBENDER_REAL_VOICE"]
    fn talk_then_done_puts_words_in_the_field() {
        let Some(font) = std::env::var_os("RUNEBENDER_REAL_VOICE").map(PathBuf::from) else {
            return;
        };
        let mut app = Workspace::open(&font).unwrap();
        assert!(
            app.voice_available(),
            "whisper-server and a model are needed"
        );
        app.voice_start();
        assert!(
            app.ai_tools.voice.capture.is_some() && app.ai_tools.voice.job.is_some(),
            "{}",
            app.note
        );
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(5) {
            app.voice_pump();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            app.ai_tools
                .voice
                .capture
                .as_ref()
                .is_some_and(|c| c.started),
            "samples flow within five seconds"
        );
        app.voice_stop();
        assert!(
            app.ai_tools.voice.capture.is_none() && app.ai_tools.voice.job.is_some(),
            "{}",
            app.note
        );
        let started = std::time::Instant::now();
        while app.ai_tools.voice.job.is_some() && started.elapsed() < Duration::from_secs(60) {
            app.voice_pump();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            app.ai_tools.voice.job.is_none(),
            "the transcription ends; note: {}",
            app.note
        );
        eprintln!(
            "field: {:?}; note: {:?}",
            app.ai_tools.chat.prompt, app.note
        );
    }
}
