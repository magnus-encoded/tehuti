use core::time::Duration;
use std::{
    env,
    io::{self, Read},
    os::unix::process::CommandExt as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};

use serde_json::Value;
use tehuti_core::dispatch::MicrophoneChoice;

use crate::input_choice_store::{Store, capture_sources};

use super::installed;

const SILENCE_PEAK: u16 = 64;

pub(super) fn check(directories: &[PathBuf]) -> Result<(), &'static str> {
    let recorder = Recorder::select(directories)
        .ok_or("no supported recorder. Install pw-record with --raw support or parec.")?;
    let sources = sources()
        .map_err(|_| "cannot read microphone settings. Check microphones-disabled.json and speech-source.")?;
    if sources.is_empty() {
        return Err("no enabled capture source. Enable a microphone in Input settings.");
    }
    let mut silent = false;
    for source in sources {
        if let Ok(audio) = probe(recorder.command(source.as_deref()), Probe::Audio) {
            if audio
                .as_chunks::<2>()
                .0
                .iter()
                .any(|bytes| i16::from_le_bytes(*bytes).unsigned_abs() > SILENCE_PEAK)
            {
                return Ok(());
            }
            silent = true;
        }
    }
    if silent {
        Err("microphone silent. Unmute the microphone and speak while running the check.")
    } else {
        Err("recorder failed. Check that the audio server is running and the microphone is connected.")
    }
}

#[derive(Clone, Copy)]
enum Recorder {
    PipeWire,
    Pulse,
}

impl Recorder {
    fn select(directories: &[PathBuf]) -> Option<Self> {
        let mut fallback = None;
        if installed(Path::new("pw-record"), directories) {
            let mut help = Command::new("pw-record");
            let _command = help.arg("--help");
            match probe(help, Probe::Help) {
                Ok(text) => {
                    if String::from_utf8_lossy(&text)
                        .split(|character: char| character.is_whitespace() || character == ',')
                        .any(|word| word == "--raw" || word.starts_with("--raw="))
                    {
                        return Some(Self::PipeWire);
                    }
                }
                Err(_) => fallback = Some(Self::PipeWire),
            }
        }
        if installed(Path::new("parec"), directories) {
            Some(Self::Pulse)
        } else {
            fallback
        }
    }

    fn command(self, source: Option<&str>) -> Command {
        match self {
            Self::PipeWire => {
                let mut command = Command::new("pw-record");
                if let Some(source) = source {
                    let _target = command.args(["--target", source]);
                }
                let _args = command.args([
                    "--raw",
                    "--format",
                    "s16",
                    "--rate",
                    "16000",
                    "--channels",
                    "1",
                    "-",
                ]);
                command
            }
            Self::Pulse => {
                let mut command = Command::new("parec");
                if let Some(source) = source {
                    let _device = command.arg(format!("--device={source}"));
                }
                let _args = command.args([
                    "--raw",
                    "--format=s16le",
                    "--rate=16000",
                    "--channels=1",
                    "--latency-msec=50",
                ]);
                command
            }
        }
    }
}

fn sources() -> io::Result<Vec<Option<String>>> {
    if let Ok(name) = env::var("TEHUTI_SPEECH_SOURCE")
        && !name.is_empty()
    {
        return Ok(vec![Some(name)]);
    }
    let (choice, off) = match Store::from_env() {
        Ok(store) => (store.microphone()?, store.disabled_microphones()?),
        Err(_) => (MicrophoneChoice::All, Vec::new()),
    };
    if choice == MicrophoneChoice::Auto && off.is_empty() {
        return Ok(vec![None]);
    }
    let listing = probe(Command::new("pw-dump"), Probe::Sources)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    if choice == MicrophoneChoice::Auto {
        return Ok(default_source(&listing)
            .filter(|name| !off.iter().any(|disabled| disabled == name))
            .map_or_else(Vec::new, |_| vec![None]));
    }
    let microphones = capture_sources(&listing);
    if microphones.is_empty() && off.is_empty() {
        return Ok(vec![None]);
    }
    let mut enabled = Vec::new();
    for microphone in microphones {
        if !off.contains(&microphone.name) {
            if matches!(&choice, MicrophoneChoice::Named(name) if *name == microphone.name) {
                return Ok(vec![Some(microphone.name)]);
            }
            enabled.push(Some(microphone.name));
        }
    }
    Ok(enabled)
}

fn default_source(listing: &Value) -> Option<&str> {
    listing
        .as_array()?
        .iter()
        .filter(|node| node.get("type").and_then(Value::as_str) == Some("PipeWire:Interface:Metadata"))
        .filter_map(|node| node.get("metadata")?.as_array())
        .flatten()
        .find(|entry| entry.get("key").and_then(Value::as_str) == Some("default.audio.source"))
        .and_then(|entry| {
            let value = entry.get("value")?;
            value
                .get("name")
                .unwrap_or(value)
                .as_str()
                .filter(|name| !name.is_empty())
        })
}

#[derive(Clone, Copy)]
enum Probe {
    Help,
    Sources,
    Audio,
}

fn probe(mut command: Command, kind: Probe) -> io::Result<Vec<u8>> {
    let (mut reader, writer) = io::pipe()?;
    rustix::fs::fcntl_setfl(&reader, rustix::fs::OFlags::NONBLOCK)?;
    let stderr = match kind {
        Probe::Help => Stdio::from(writer.try_clone()?),
        Probe::Audio | Probe::Sources => Stdio::null(),
    };
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(stderr)
        .spawn()?;
    drop(command);
    let start = Instant::now();
    let (timeout, limit): (Duration, usize) = match kind {
        Probe::Audio => (Duration::from_secs(1), 64_000),
        Probe::Help => (Duration::from_secs(2), 65_536),
        Probe::Sources => (Duration::from_secs(2), 4_194_304),
    };
    let mut bytes = Vec::new();
    let result = (|| loop {
        let status = child.try_wait()?;
        let remaining = limit.saturating_sub(bytes.len());
        match reader
            .by_ref()
            .take(u64::try_from(remaining).unwrap_or_default())
            .read_to_end(&mut bytes)
        {
            Err(error) if error.kind() != io::ErrorKind::WouldBlock => return Err(error),
            _ => {}
        }
        if let Some(status) = status {
            return Ok(Some(status));
        }
        if start.elapsed() >= timeout || bytes.len() == limit {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(5));
    })();
    match result {
        Ok(Some(status)) if status.success() && (!matches!(kind, Probe::Audio) || !bytes.is_empty()) => {
            Ok(bytes)
        }
        Ok(Some(_)) => Err(io::Error::other("probe failed")),
        Ok(None) => {
            crate::shutdown::terminate(&mut child, true);
            match kind {
                Probe::Audio => Ok(bytes),
                Probe::Help | Probe::Sources => Err(io::ErrorKind::TimedOut.into()),
            }
        }
        Err(error) => {
            crate::shutdown::terminate(&mut child, true);
            Err(error)
        }
    }
}
