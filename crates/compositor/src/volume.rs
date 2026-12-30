//! Audio commands run away from the compositor event loop.

use core::time::Duration;
use std::{
    io,
    process::{Command, Stdio},
    sync::mpsc,
    time::Instant,
};

use crate::ctl::{Audio, Reply as ControlReply};
use tehuti_core::sound::{AudioOutput, match_output, next_output};

const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
const DEFAULT_SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Read,
    Set(u8),
    SetMute(bool),
    ToggleMute,
    SetMicrophoneMute(bool),
    ToggleMicrophoneMute,
    ListOutputs,
    SelectOutputId(u32),
    SelectOutput(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Read(Result<u8, String>),
    Set(Result<(), String>),
    Mute(Result<bool, String>),
    MicrophoneMute(Result<bool, String>),
    OutputSelected(Result<AudioOutput, String>),
    Outputs(Result<Vec<AudioOutput>, String>),
}

#[derive(Debug)]
enum Work {
    Command(Request, Option<crate::ctl::Responder>),
    ControlAudio(Audio, crate::ctl::Responder),
    SampleMute(&'static str, mpsc::Sender<Option<bool>>),
}

#[derive(Debug)]
pub struct Backend {
    requests: mpsc::Sender<Work>,
    replies: mpsc::Receiver<Reply>,
}

impl Backend {
    /// # Errors
    /// The worker thread could not be started.
    pub fn start() -> io::Result<Self> {
        Self::with_command(command)
    }

    /// # Errors
    /// The worker thread could not be started.
    pub fn with_command(
        mut run: impl FnMut(&[String]) -> Result<String, String> + Send + 'static,
    ) -> io::Result<Self> {
        let (requests, input) = mpsc::channel();
        let (output, replies) = mpsc::channel();
        let _worker = std::thread::Builder::new().name("volume".into()).spawn(move || {
            while let Ok(request) = input.recv() {
                let reply = match request {
                    Work::Command(command, responder) => handle_request(&mut run, command, responder),
                    Work::ControlAudio(action, sender) => {
                        let _sent = sender.send(control_audio(&mut run, action));
                        continue;
                    }
                    Work::SampleMute(target, sender) => {
                        let _sent = sender.send(read_level(&mut run, target).ok().map(|(_, muted)| muted));
                        continue;
                    }
                };
                if output.send(reply).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { requests, replies })
    }

    /// # Errors
    /// The audio worker exited.
    pub fn request(&self, request: Request) -> Result<(), String> {
        self.submit(request, None)
    }

    pub(crate) fn submit(
        &self,
        request: Request,
        responder: Option<crate::ctl::Responder>,
    ) -> Result<(), String> {
        self.requests
            .send(Work::Command(request, responder))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn control_audio(&self, action: Audio, sender: crate::ctl::Responder) -> Result<(), String> {
        self.requests
            .send(Work::ControlAudio(action, sender))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn sample_mute(
        &self,
        microphone: bool,
        sender: mpsc::Sender<Option<bool>>,
    ) -> Result<(), String> {
        let target = if microphone { DEFAULT_SOURCE } else { DEFAULT_SINK };
        self.requests
            .send(Work::SampleMute(target, sender))
            .map_err(|error| error.to_string())
    }

    pub fn poll(&self) -> impl Iterator<Item = Reply> + '_ {
        self.replies.try_iter()
    }
}

fn report_level(sender: &crate::ctl::Responder, result: Result<(u8, bool), String>) -> Reply {
    let bar = result.as_ref().map(|(_, muted)| *muted).map_err(Clone::clone);
    let _sent = sender.send(result.and_then(|(level, muted)| {
        Ok(crate::ctl::Reply::Volume {
            volume: level.try_into()?,
            muted,
        })
    }));
    Reply::Mute(bar)
}

fn set_volume(run: &mut impl FnMut(&[String]) -> Result<String, String>, value: u8) -> Result<(), String> {
    run(&[
        "set-volume".into(),
        DEFAULT_SINK.into(),
        format!("{}%", value.min(100)),
    ])
    .map(|_| ())
}

fn handle_request(
    run: &mut impl FnMut(&[String]) -> Result<String, String>,
    request: Request,
    responder: Option<crate::ctl::Responder>,
) -> Reply {
    match request {
        Request::Read => {
            let result = read_level(run, DEFAULT_SINK);
            match responder {
                Some(sender) => report_level(&sender, result),
                None => Reply::Read(result.map(|(level, _)| level)),
            }
        }
        Request::Set(value) => {
            let result = set_volume(run, value);
            match responder {
                Some(sender) => report_level(&sender, result.and_then(|()| read_level(run, DEFAULT_SINK))),
                None => Reply::Set(result),
            }
        }
        Request::SetMute(muted) => {
            let mode = if muted { "1" } else { "0" };
            report_mute(responder.as_ref(), set_mute(run, DEFAULT_SINK, mode))
        }
        Request::ToggleMute => report_mute(responder.as_ref(), set_mute(run, DEFAULT_SINK, "toggle")),
        Request::SetMicrophoneMute(muted) => Reply::MicrophoneMute(
            set_mute(run, DEFAULT_SOURCE, if muted { "1" } else { "0" }).map(|(_, muted)| muted),
        ),
        Request::ToggleMicrophoneMute => {
            Reply::MicrophoneMute(set_mute(run, DEFAULT_SOURCE, "toggle").map(|(_, muted)| muted))
        }
        Request::ListOutputs => Reply::Outputs(list_outputs(run)),
        Request::SelectOutputId(node_id) => {
            Reply::OutputSelected(switch_output(run, Target::Node(node_id)).map(|(output, _)| output))
        }
        Request::SelectOutput(query) => {
            Reply::OutputSelected(switch_output(run, Target::Name(&query)).map(|(output, _)| output))
        }
    }
}

fn report_mute(sender: Option<&crate::ctl::Responder>, result: Result<(u8, bool), String>) -> Reply {
    match sender {
        Some(sender) => report_level(sender, result),
        None => Reply::Mute(result.map(|(_, muted)| muted)),
    }
}

fn set_mute(
    run: &mut impl FnMut(&[String]) -> Result<String, String>,
    target: &str,
    mode: &str,
) -> Result<(u8, bool), String> {
    let _applied = run(&["set-mute".into(), target.into(), mode.into()])?;
    read_level(run, target)
}

fn read_level(
    run: &mut impl FnMut(&[String]) -> Result<String, String>,
    target: &str,
) -> Result<(u8, bool), String> {
    let reply = run(&["get-volume".into(), target.into()])?;
    Ok((
        parse_volume(&reply)?,
        reply.split_whitespace().any(|token| token == "[MUTED]"),
    ))
}

fn list_outputs(
    run: &mut impl FnMut(&[String]) -> Result<String, String>,
) -> Result<Vec<AudioOutput>, String> {
    run(&["status".into()]).map(|status| parse_sinks(&status))
}

fn control_inputs() -> io::Result<ControlReply> {
    use crate::input_choice_store::{Store, list_microphones};
    use tehuti_core::dispatch::MicrophoneChoice;

    let store = Store::from_env()?;
    let disabled = store.disabled_microphones()?;
    let choice = store.microphone()?;
    let inputs = list_microphones()
        .recv_timeout(Duration::from_secs(4))
        .map_err(io::Error::other)?
        .into_iter()
        .map(|microphone| {
            let chosen = matches!(&choice, MicrophoneChoice::Named(name) if name == &microphone.name);
            serde_json::json!({
                "name": microphone.name,
                "description": microphone.description,
                "disabled": disabled.contains(&microphone.name),
                "chosen": chosen
            })
        })
        .collect();
    Ok(ControlReply::Inputs { inputs })
}

fn control_audio(
    run: &mut impl FnMut(&[String]) -> Result<String, String>,
    action: Audio,
) -> Result<ControlReply, String> {
    let target = match action {
        Audio::Inputs => return control_inputs().map_err(|error| error.to_string()),
        Audio::Outputs => {
            let outputs = list_outputs(run)?.into_iter().map(|output| {
                serde_json::json!({"id": output.node_id, "name": output.name, "current": output.default})
            }).collect();
            return Ok(ControlReply::Outputs { outputs });
        }
        Audio::SetOutput(node_id) => Target::Node(node_id),
        Audio::NextOutput => Target::Next,
    };
    let (output, changed) = switch_output(run, target)?;
    Ok(ControlReply::Output {
        node_id: output.node_id,
        changed,
    })
}

#[derive(Clone, Copy)]
enum Target<'name> {
    Node(u32),
    Name(&'name str),
    Next,
}

fn switch_output(
    run: &mut impl FnMut(&[String]) -> Result<String, String>,
    target: Target<'_>,
) -> Result<(AudioOutput, bool), String> {
    let sinks = list_outputs(run)?;
    let chosen = match target {
        Target::Node(node_id) => sinks
            .iter()
            .find(|output| output.node_id == node_id)
            .ok_or("Audio output disconnected")?,
        Target::Name(name) => match_output(&sinks, name).ok_or("No matching speaker")?,
        Target::Next => next_output(&sinks).ok_or("No audio output")?,
    };
    if matches!(target, Target::Next) && sinks.len() == 1 {
        return Ok((chosen.clone(), false));
    }
    let _applied = run(&["set-default".into(), chosen.node_id.to_string()])?;
    Ok((
        AudioOutput {
            default: true,
            ..chosen.clone()
        },
        !chosen.default,
    ))
}

fn command(args: &[String]) -> Result<String, String> {
    let mut child = Command::new("wpctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_millis(500) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => {
                let _killed = child.kill();
                let _reaped = child.wait();
                return Err(result
                    .err()
                    .map_or_else(|| "audio command timed out".into(), |error| error.to_string()));
            }
        }
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("audio command failed".into());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

fn parse_volume(text: &str) -> Result<u8, String> {
    let number = text
        .strip_prefix("Volume: ")
        .and_then(|text| text.split_whitespace().next())
        .ok_or("invalid volume reply")?;
    let (whole, fraction) = number.split_once('.').ok_or("invalid volume number")?;
    if whole.is_empty()
        || fraction.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return Err("invalid volume number".into());
    }
    let whole: u32 = whole.parse().map_err(|_| "invalid volume number")?;
    let digits = format!("{fraction}00");
    let percent: u32 = digits
        .get(..2)
        .ok_or("invalid volume precision")?
        .parse()
        .map_err(|_| "invalid volume precision")?;
    Ok(u8::try_from(whole.saturating_mul(100).saturating_add(percent).min(100)).unwrap_or(100))
}

/// Parses the `Audio` -> `Sinks:` section of `wpctl status` output.
#[must_use]
pub fn parse_sinks(text: &str) -> Vec<AudioOutput> {
    let mut in_audio = false;
    let mut in_sinks = false;
    let mut sinks = Vec::new();
    for raw_line in text.lines() {
        if raw_line.starts_with(|character: char| character.is_ascii_alphabetic()) {
            in_audio = raw_line.trim() == "Audio";
            in_sinks = false;
            continue;
        }
        if !in_audio {
            continue;
        }
        let content = raw_line
            .trim_start_matches(|character: char| {
                character.is_whitespace() || matches!(character, '│' | '├' | '└' | '─' | '|' | '+' | '-')
            })
            .trim();
        if content == "Sinks:" {
            in_sinks = true;
        } else if content.ends_with(':') {
            in_sinks = false;
        } else if in_sinks && let Some(sink) = parse_sink_line(content) {
            sinks.push(sink);
        }
    }
    sinks
}

fn parse_sink_line(content: &str) -> Option<AudioOutput> {
    let (default, rest) = content
        .strip_prefix('*')
        .map_or((false, content), |after| (true, after.trim_start()));
    let (id_text, after_dot) = rest.split_once('.')?;
    let node_id = id_text.trim().parse::<u32>().ok()?;
    let name = strip_volume_suffix(after_dot).trim();
    (!name.is_empty()).then(|| AudioOutput {
        node_id,
        name: name.into(),
        default,
    })
}

fn strip_volume_suffix(text: &str) -> &str {
    let trimmed = text.trim_end();
    if trimmed.ends_with(']')
        && let Some((head, _tail)) = trimmed.rsplit_once("[vol:")
    {
        return head;
    }
    trimmed
}
