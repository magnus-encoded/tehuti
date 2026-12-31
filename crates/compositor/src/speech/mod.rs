//! Nonblocking, bounded speech process transport.

use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{self, Read, Write},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio},
};
use tehuti_core::dispatch::SpeechEngine;
use tehuti_core::speech::{SpeechEffect, SpeechFailure, SpeechInput};
use tehuti_protocol::{MAX_MESSAGE_BYTES, Text};

pub mod check;
mod page;
mod trial;
pub use page::SpeechScreen;
pub use trial::{Expectation, Sample, SpeechTrial};

#[derive(Debug, Default)]
pub(crate) struct Testing {
    pub guide_directory: Option<std::path::PathBuf>,
    pub ready: bool,
    samples: Option<Vec<(Sample, core::time::Duration)>>,
    run: Option<(u64, SpeechRun)>,
    pub trial: Option<SpeechTrial>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct SpeechRun {
    pub engine: String,
    pub location: String,
    pub compute: String,
    pub decode_ms: u64,
    pub fallback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechReply {
    pub input: SpeechInput,
    pub run: Option<SpeechRun>,
}

impl SpeechReply {
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let fields = value.as_object_mut()?;
        let run = if fields.contains_key("text") || fields.contains_key("error") {
            fields
                .remove("run")
                .map(serde_json::from_value)
                .transpose()
                .ok()?
        } else {
            None
        };
        Some(Self {
            input: parse_input(&value)?,
            run,
        })
    }

    const fn unavailable() -> Self {
        Self {
            input: SpeechInput::Unavailable,
            run: None,
        }
    }
}

#[derive(Debug)]
struct Running {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
    error_tail: Vec<u8>,
    output: VecDeque<u8>,
    input: Vec<u8>,
    ready: bool,
    program_failures: Vec<String>,
    source_missing: bool,
    engine_unavailable: bool,
    device: Option<SpeechDevice>,
    vocabulary: Option<Vec<u8>>,
    age: core::time::Duration,
}

impl Drop for Running {
    fn drop(&mut self) {
        terminate(&mut self.child);
    }
}

fn terminate(child: &mut Child) {
    crate::shutdown::terminate(child, true);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Supervision {
    Starting { tries_left: u8 },
    Stopped,
    Retrying,
    Ready,
    Restarting,
}

#[derive(Debug)]
pub struct SpeechProcess {
    command: Vec<OsString>,
    engine: SpeechEngine,
    private_root: Option<std::path::PathBuf>,
    running: Option<Running>,
    restart: crate::child_process::Restart,
    supervision: Supervision,
    notices: VecDeque<String>,
    shown: crate::outside::Shown,
    vocabulary: Vec<u8>,
}

impl SpeechProcess {
    #[must_use]
    pub fn new(command: Vec<OsString>) -> Self {
        Self {
            command,
            engine: SpeechEngine::default(),
            private_root: None,
            running: None,
            restart: crate::child_process::Restart::default(),
            supervision: Supervision::Starting { tries_left: 3 },
            notices: VecDeque::new(),
            shown: crate::outside::Shown::new(),
            vocabulary: Vec::new(),
        }
    }

    pub(crate) fn set_engine(&mut self, engine: SpeechEngine) {
        if engine != self.engine {
            self.engine = engine;
            self.running = None;
            self.restart = crate::child_process::Restart::default();
            self.supervision = Supervision::Starting { tries_left: 3 };
            self.notices.clear();
        }
    }

    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.running.as_ref().is_some_and(|running| running.ready)
    }

    /// The device and compute type the running sidecar chose.
    #[must_use]
    pub fn device(&self) -> Option<&SpeechDevice> {
        self.running.as_ref().and_then(|running| running.device.as_ref())
    }

    fn gave_up(&self) -> bool {
        self.supervision == Supervision::Stopped
    }

    fn sidecar_command(&self, program: &std::ffi::OsStr) -> crate::outside::Invocation {
        let mut command = crate::outside::Program::Speech.at_path(program);
        if let Some(root) = &self.private_root {
            let _private = command
                .env("XDG_CONFIG_HOME", root.join("config"))
                .env("XDG_STATE_HOME", root.join("state"))
                .env_remove("TEHUTI_SPEECH_SOURCE");
        }
        command
    }

    fn start(&self) -> io::Result<Running> {
        let (program, arguments) = self
            .command
            .split_first()
            .ok_or_else(|| io::Error::other("empty speech command"))?;
        let mut command = self.sidecar_command(program);
        let _configured = command
            .args(arguments)
            .env("TEHUTI_SPEECH_ENGINE", self.engine.name())
            .env("TEHUTI_SPEECH_RUN_DETAILS", "1")
            .env("TEHUTI_PROGRAM_NOTICES", "1")
            .own_group();
        let mut child = command.start(Stdio::piped(), Stdio::piped(), Stdio::piped())?;
        let pipes = (|| {
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| io::Error::other("speech stdin missing"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("speech stdout missing"))?;
            let stderr = child
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("speech stderr missing"))?;
            rustix::fs::fcntl_setfl(&stderr, rustix::fs::OFlags::NONBLOCK)?;
            rustix::fs::fcntl_setfl(&stdin, rustix::fs::OFlags::NONBLOCK)?;
            rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)?;
            Ok((stdin, stdout, stderr))
        })();
        match pipes {
            Ok((stdin, stdout, stderr)) => Ok(Running {
                child,
                stdin,
                stdout,
                stderr,
                error_tail: Vec::new(),
                output: VecDeque::new(),
                input: Vec::new(),
                ready: false,
                program_failures: Vec::new(),
                source_missing: false,
                engine_unavailable: false,
                device: None,
                vocabulary: (!self.vocabulary.is_empty()).then(|| self.vocabulary.clone()),
                age: core::time::Duration::ZERO,
            }),
            Err(error) => {
                terminate(&mut child);
                Err(error)
            }
        }
    }

    /// Replaces the vocabulary and replays it to each restarted sidecar.
    ///
    /// # Errors
    /// The encoded vocabulary exceeds half the bounded output queue.
    pub fn set_vocabulary(&mut self, words: &[String]) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&serde_json::json!({"vocabulary": words}))?;
        bytes.push(b'\n');
        if bytes.len() > MAX_MESSAGE_BYTES / 2 {
            return Err(io::Error::other("speech vocabulary exceeds limit"));
        }
        if bytes != self.vocabulary {
            if let Some(running) = &mut self.running {
                running.vocabulary = Some(bytes.clone());
            }
            self.vocabulary = bytes;
        }
        Ok(())
    }

    /// Queues a capture command without waiting for the child.
    ///
    /// # Errors
    /// The child is absent or its bounded output queue is full.
    pub fn send(&mut self, effect: &SpeechEffect) -> io::Result<()> {
        self.send_with_prompt(effect, "")
    }

    /// Queues a capture command with the focused context prompt.
    ///
    /// # Errors
    /// The child is absent or its bounded output queue is full.
    pub fn send_with_prompt(&mut self, effect: &SpeechEffect, prompt: &str) -> io::Result<()> {
        self.send_with_language(effect, prompt, None)
    }

    /// Queues a capture command with the focused context prompt and the plugin's dictation
    /// language. Without a language the sidecar uses its default, "en".
    ///
    /// # Errors
    /// The child is absent or its bounded output queue is full.
    pub fn send_with_language(
        &mut self,
        effect: &SpeechEffect,
        prompt: &str,
        language: Option<&str>,
    ) -> io::Result<()> {
        self.send_with_verbs(effect, prompt, language, &[])
    }

    /// Queues a capture with a snapshot of the ready plugins' verb definitions.
    ///
    /// # Errors
    /// The child is absent or its bounded output queue is full.
    pub fn send_with_verbs(
        &mut self,
        effect: &SpeechEffect,
        prompt: &str,
        language: Option<&str>,
        verbs: &[tehuti_protocol::Verb],
    ) -> io::Result<()> {
        self.send_capture(effect, prompt, language, verbs, None)
    }

    fn send_capture(
        &mut self,
        effect: &SpeechEffect,
        prompt: &str,
        language: Option<&str>,
        verbs: &[tehuti_protocol::Verb],
        sample: Option<&str>,
    ) -> io::Result<()> {
        let value = match effect {
            SpeechEffect::Start { session } => {
                let mut fields = serde_json::Map::new();
                fields.extend([("start".to_owned(), serde_json::json!(session))]);
                if let Some(sample) = sample {
                    fields.extend([("sample".to_owned(), sample.into())]);
                }
                if !prompt.is_empty() {
                    fields.extend([("prompt".to_owned(), prompt.into())]);
                }
                if let Some(language) = language {
                    fields.extend([("language".to_owned(), language.into())]);
                }
                if !verbs.is_empty() {
                    fields.extend([("verbs".into(), serde_json::to_value(verbs)?)]);
                }
                serde_json::Value::Object(fields)
            }
            SpeechEffect::Stop { session, transcribe } => {
                serde_json::json!({"stop": session, "transcribe": transcribe})
            }
            SpeechEffect::Interim { .. } | SpeechEffect::Speech { .. } | SpeechEffect::Failed { .. } => {
                return Ok(());
            }
        };
        let bytes = serde_json::to_vec(&value)?;
        let running = self
            .running
            .as_mut()
            .filter(|running| running.ready)
            .ok_or_else(|| io::Error::other("speech unavailable"))?;
        running.queue_vocabulary()?;
        if running.output.len().saturating_add(bytes.len()).saturating_add(1) > MAX_MESSAGE_BYTES {
            return Err(io::Error::other("speech output queue full"));
        }
        running.output.extend(bytes);
        running.output.push_back(b'\n');
        Ok(())
    }

    /// Takes the next outage or recovery notice for the compositor notice path.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notices.pop_front()
    }

    pub(crate) fn retry(&mut self) {
        if self.supervision == Supervision::Stopped {
            self.supervision = Supervision::Retrying;
            self.restart = crate::child_process::Restart::default();
        }
    }

    fn failed(&mut self, error: &io::Error, detail: Option<&str>) {
        tracing::warn!(%error, detail, "speech process failed");
        self.restart.failed();
        self.supervision = match self.supervision {
            Supervision::Starting { tries_left } if tries_left > 1 => Supervision::Starting {
                tries_left: tries_left.saturating_sub(1),
            },
            Supervision::Starting { .. } | Supervision::Retrying => {
                let notice = match detail {
                    Some(line) => format!("Speech could not start: {line}"),
                    None if error.kind() == io::ErrorKind::NotFound => "Speech program not found".into(),
                    None => format!("Speech could not start: {error}"),
                };
                self.notices.push_back(notice);
                Supervision::Stopped
            }
            Supervision::Ready => {
                self.notices.push_back("Speech is down, restarting".into());
                Supervision::Restarting
            }
            Supervision::Stopped | Supervision::Restarting => self.supervision,
        };
    }

    /// Polls bounded pipe work and supervises children with capped restart backoff.
    pub fn poll(&mut self, elapsed: core::time::Duration) -> Vec<SpeechInput> {
        self.poll_replies(elapsed)
            .into_iter()
            .map(|reply| reply.input)
            .collect()
    }

    pub fn poll_replies(&mut self, elapsed: core::time::Duration) -> Vec<SpeechReply> {
        if self.supervision == Supervision::Stopped {
            return Vec::new();
        }
        self.restart.advance(elapsed, self.running.is_some());
        if self.running.is_none() && self.restart.ready() {
            match self.start() {
                Ok(running) => {
                    self.running = Some(running);
                    return Vec::new();
                }
                Err(error) => {
                    self.failed(&error, None);
                    return vec![SpeechReply::unavailable()];
                }
            }
        }
        let Some(running) = self.running.as_mut() else {
            return Vec::new();
        };
        running.age = running.age.saturating_add(elapsed);
        running.drain_stderr();
        let result = running.poll();
        for reason in core::mem::take(&mut running.program_failures) {
            if self.shown.admits(&reason, std::time::Instant::now()) {
                self.notices.push_back(reason);
            }
        }
        if running.ready {
            if result.is_ok() && matches!(self.supervision, Supervision::Restarting | Supervision::Retrying) {
                self.notices.push_back("Speech is back".into());
            }
            self.supervision = Supervision::Ready;
        }
        match result {
            Ok(inputs) => {
                if core::mem::take(&mut running.engine_unavailable) {
                    self.notices
                        .push_back("tinyasr unavailable, using Whisper".into());
                }
                if core::mem::take(&mut running.source_missing) {
                    self.notices.push_back("Saved mic missing, using another".into());
                }
                inputs
            }
            Err(error) => {
                running.drain_stderr();
                let tail = String::from_utf8_lossy(&running.error_tail);
                let detail = tail
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .map(str::to_owned);
                self.running = None;
                self.failed(&error, detail.as_deref());
                vec![SpeechReply::unavailable()]
            }
        }
    }
}

impl Running {
    fn drain_stderr(&mut self) {
        let mut bytes = [0; 4096];
        for _attempt in 0..16 {
            match self.stderr.read(&mut bytes) {
                Ok(0) => break,
                Ok(count) => {
                    let chunk = bytes.get(..count).unwrap_or_default();
                    let _logged = io::stderr().write_all(chunk);
                    self.error_tail.extend_from_slice(chunk);
                    let excess = self.error_tail.len().saturating_sub(bytes.len());
                    let _discarded = self.error_tail.drain(..excess);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    tracing::warn!(%error, "speech stderr unavailable");
                    break;
                }
            }
        }
    }

    fn queue_vocabulary(&mut self) -> io::Result<()> {
        if let Some(bytes) = &self.vocabulary {
            if self.output.len().saturating_add(bytes.len()) > MAX_MESSAGE_BYTES {
                return Err(io::Error::other("speech output queue full"));
            }
            self.output.extend(bytes);
            self.vocabulary = None;
        }
        Ok(())
    }

    /// Interprets one complete reply line from the sidecar.
    fn handle_line(&mut self) -> Option<SpeechReply> {
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&self.input)
            && value.get("warning").and_then(serde_json::Value::as_str) == Some("program failed")
            && let Some(reason) = value.get("reason").and_then(serde_json::Value::as_str)
        {
            self.program_failures.push(reason.chars().take(256).collect());
            return None;
        }
        if is_warning(&self.input, "engine unavailable") {
            self.engine_unavailable = true;
            return None;
        }
        if is_warning(&self.input, "source missing") {
            tracing::warn!("saved microphone is missing; speech captures from another source");
            self.source_missing = true;
            return None;
        }
        let Some(reply) = SpeechReply::parse(&self.input) else {
            self.program_failures
                .push(crate::outside::Program::Speech.unreadable().to_string());
            tracing::warn!(
                reply = %String::from_utf8_lossy(&self.input),
                "speech reply ignored: unrecognized"
            );
            return None;
        };
        if reply.input == SpeechInput::Available {
            self.device = parse_ready_device(&self.input);
            tracing::info!(device = ?self.device, "speech sidecar ready");
            self.ready = true;
        }
        Some(reply)
    }

    fn poll(&mut self) -> io::Result<Vec<SpeechReply>> {
        let inputs = self.read_replies()?;
        if inputs.is_empty()
            && let Some(status) = self.child.try_wait()?
        {
            tracing::warn!(%status, "speech sidecar exited");
            return Err(io::Error::other(format!("speech exited: {status}")));
        }
        if !self.ready && self.age >= core::time::Duration::from_secs(120) {
            return Err(io::Error::other("speech readiness timed out"));
        }
        let _queued = self.queue_vocabulary();
        for _attempt in 0..16 {
            let (bytes, _) = self.output.as_slices();
            if bytes.is_empty() {
                break;
            }
            match self.stdin.write(bytes) {
                Ok(0) => return Err(io::Error::other("speech stdin closed")),
                Ok(count) => {
                    let _written = self.output.drain(..count);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(inputs)
    }

    fn read_replies(&mut self) -> io::Result<Vec<SpeechReply>> {
        let mut inputs = Vec::new();
        let mut bytes = [0; 4096];
        for _attempt in 0..16 {
            match self.stdout.read(&mut bytes) {
                Ok(0) if !inputs.is_empty() => break,
                Ok(0) => return Err(io::Error::other("speech stdout closed")),
                Ok(count) => {
                    for byte in bytes.get(..count).unwrap_or_default() {
                        if *byte == b'\n' {
                            inputs.extend(self.handle_line());
                            self.input.clear();
                        } else {
                            if self.input.len() >= MAX_MESSAGE_BYTES {
                                return Err(io::Error::other("speech line exceeds limit"));
                            }
                            self.input.push(*byte);
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(inputs)
    }
}

/// Where the sidecar runs inference, as reported in its ready reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechDevice {
    device: String,
    compute_type: String,
    pub(crate) cpu_forced: bool,
}

impl SpeechDevice {
    #[must_use]
    pub fn backend(&self) -> crate::speech_log::Backend {
        if self.device == "cpu" {
            crate::speech_log::Backend::Cpu
        } else {
            crate::speech_log::Backend::Gpu
        }
    }

    #[must_use]
    pub fn label(&self) -> String {
        format!("{} / {}", self.device, self.compute_type).to_uppercase()
    }
}

/// The Input page's speech line: off, starting, or the chosen device.
#[must_use]
pub fn speech_label(process: Option<&SpeechProcess>) -> String {
    let Some(process) = process else {
        return "OFF".to_owned();
    };
    if process.supervision == Supervision::Stopped {
        return "UNAVAILABLE".into();
    }
    process.device().map_or_else(
        || if process.is_ready() { "UNKNOWN" } else { "STARTING" }.to_owned(),
        SpeechDevice::label,
    )
}

fn device_token(value: &serde_json::Value) -> Option<String> {
    let token = value.as_str()?;
    (!token.is_empty()
        && token.len() <= 24
        && token
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'))
    .then(|| token.to_owned())
}

fn parse_ready_device(bytes: &[u8]) -> Option<SpeechDevice> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    Some(SpeechDevice {
        device: device_token(value.get("device")?)?,
        compute_type: device_token(value.get("compute_type")?)?,
        cpu_forced: value.get("cpu_forced").and_then(serde_json::Value::as_bool) == Some(true),
    })
}

fn is_warning(bytes: &[u8], warning: &str) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .is_ok_and(|value| value == serde_json::json!({ "warning": warning }))
}

fn parse_input(value: &serde_json::Value) -> Option<SpeechInput> {
    let fields = value.as_object()?;
    let ready_fields = if fields.contains_key("device") && fields.contains_key("compute_type") {
        if fields
            .get("cpu_forced")
            .is_some_and(serde_json::Value::is_boolean)
        {
            4
        } else {
            3
        }
    } else {
        1
    };
    if fields.len() == ready_fields && value.get("ready").and_then(serde_json::Value::as_bool) == Some(true) {
        return Some(SpeechInput::Available);
    }
    if fields.len() != 2 {
        return None;
    }
    let session = value.get("session")?.as_u64()?;
    if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
        let reason = match error {
            "silent" => SpeechFailure::Silent,
            "recorder failed" => SpeechFailure::Recorder,
            "no microphone" => SpeechFailure::NoMicrophone,
            _ => SpeechFailure::Transcription,
        };
        return Some(SpeechInput::Failed { session, reason });
    }
    if let Some(text) = value.get("interim").and_then(serde_json::Value::as_str) {
        return Some(SpeechInput::Interim {
            session,
            text: Text::new(text.to_owned()).ok()?,
        });
    }
    let text = Text::new(value.get("text")?.as_str()?.to_owned()).ok()?;
    Some(SpeechInput::Transcript { session, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_reply(bytes: &[u8]) -> Option<SpeechInput> {
        SpeechReply::parse(bytes).map(|reply| reply.input)
    }

    #[test]
    fn ready_reply_names_the_device_shown_in_settings() {
        let reply = br#"{"ready":true,"device":"cuda","compute_type":"int8_float16"}"#;
        assert_eq!(parse_reply(reply), Some(SpeechInput::Available));
        assert_eq!(
            parse_ready_device(reply).map(|device| device.label()),
            Some("CUDA / INT8_FLOAT16".to_owned())
        );
        assert_eq!(parse_ready_device(br#"{"ready":true}"#), None);
    }

    #[test]
    fn whisper_can_report_an_explicit_cpu_choice() {
        let reply = br#"{"ready":true,"device":"cpu","compute_type":"whisper_int8","cpu_forced":true}"#;
        assert_eq!(parse_reply(reply), Some(SpeechInput::Available));
        assert_eq!(
            parse_ready_device(reply).map(|device| device.cpu_forced),
            Some(true)
        );
    }

    #[test]
    fn ready_reply_with_an_invalid_device_is_ready_without_one() {
        let reply = br#"{"ready":true,"device":"cuda; rm","compute_type":"int8"}"#;
        assert_eq!(parse_reply(reply), Some(SpeechInput::Available));
        assert_eq!(parse_ready_device(reply), None);
        assert_eq!(parse_reply(br#"{"ready":true,"device":"cpu"}"#), None);
    }

    #[test]
    fn speech_label_reports_off_starting_and_the_chosen_device() {
        assert_eq!(speech_label(None), "OFF");
        let process = SpeechProcess::new(vec!["true".into()]);
        assert_eq!(speech_label(Some(&process)), "STARTING");
    }

    #[test]
    fn interim_reply_preserves_text_and_rejects_invalid_boundaries() {
        assert_eq!(
            parse_reply(br#"{"session":7,"interim":"Live Words"}"#),
            Some(SpeechInput::Interim {
                session: 7,
                text: Text::new("Live Words".into()).unwrap()
            })
        );
        assert_eq!(parse_reply(br#"{"session":7,"interim":"bad\u0000"}"#), None);
        assert_eq!(parse_reply(br#"{"session":7,"interim":"hi","extra":true}"#), None);
    }

    #[test]
    fn sidecar_error_reply_is_a_failed_transcript() {
        assert_eq!(
            parse_reply(br#"{"session": 4, "error": "boom"}"#),
            Some(SpeechInput::Failed {
                session: 4,
                reason: SpeechFailure::Transcription
            })
        );
    }

    #[test]
    fn source_missing_warning_is_recognised_and_is_not_a_speech_input() {
        assert!(is_warning(br#"{"warning":"source missing"}"#, "source missing"));
        assert!(!is_warning(br#"{"warning":"other"}"#, "source missing"));
        assert!(!is_warning(
            br#"{"session":1,"error":"silent"}"#,
            "source missing"
        ));
        assert_eq!(parse_reply(br#"{"warning":"source missing"}"#), None);
    }

    #[test]
    fn sidecar_silent_reply_is_a_silent_failure() {
        assert_eq!(
            parse_reply(br#"{"session": 5, "error": "silent"}"#),
            Some(SpeechInput::Failed {
                session: 5,
                reason: SpeechFailure::Silent
            })
        );
    }

    #[test]
    fn sidecar_recorder_failed_reply_is_a_recorder_failure() {
        assert_eq!(
            parse_reply(br#"{"session": 6, "error": "recorder failed"}"#),
            Some(SpeechInput::Failed {
                session: 6,
                reason: SpeechFailure::Recorder
            })
        );
    }
}

pub mod resolver;
pub mod resolver_worker;
