use crate::outside::{Invocation, Program};
use std::{
    env, io,
    path::{Path, PathBuf},
};

use serde_json::Value;
use tehuti_core::dispatch::MicrophoneChoice;

use crate::input_choice_store::{Store, capture_sources};

use super::installed;

const SILENCE_PEAK: u16 = 64;

pub(super) fn check(directories: &[PathBuf]) -> Result<(), String> {
    let recorder = Recorder::select(directories)
        .ok_or("no supported recorder. Install pw-record with --raw support or parec.")?;
    let sources = sources().map_err(|error| {
        format!("cannot read microphone settings. Check microphones-disabled.json and speech-source. {error}")
    })?;
    if sources.is_empty() {
        return Err("no enabled capture source. Enable a microphone in Input settings.".into());
    }
    let mut failure = None;
    for source in sources {
        match recorder.command(source.as_deref()).sample() {
            Err(error) => failure = Some(error),
            Ok(audio) => {
                if audio
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|bytes| i16::from_le_bytes(*bytes).unsigned_abs() > SILENCE_PEAK)
                {
                    return Ok(());
                }
            }
        }
    }
    if let Some(error) = failure {
        Err(format!(
            "recorder failed. {error}. Check the audio server and microphone."
        ))
    } else {
        Err("microphone silent. Unmute the microphone and speak while running the check.".into())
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
            match Program::Record.invoke().help() {
                Ok(text) => {
                    if text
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

    fn command(self, source: Option<&str>) -> Invocation {
        match self {
            Self::PipeWire => {
                let mut command = Program::Record.invoke();
                if let Some(source) = source {
                    let _target = command.command.args(["--target", source]);
                }
                let _args = command.command.args([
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
                let mut command = Program::Parec.invoke();
                if let Some(source) = source {
                    let _device = command.command.arg(format!("--device={source}"));
                }
                let _args = command.command.args([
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
    let listing = crate::input_choice_store::node_listing()?;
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
