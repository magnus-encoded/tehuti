//! Command-line boundary for session control.
use crate::ctl::{
    Audio, Command, Percentage, Record, Settings, Update, Volume, Wallpaper, send, socket_path,
};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct UsageError(String);

pub const USAGE: &str = "usage: tehuti ctl [--json] [--socket PATH] COMMAND
status | windows | workspaces | outputs | events [--snapshot]
layout ACTION | focus ID | close [ID] | launch APP | launch --command PROGRAM [ARGS...]
notice TEXT | display mode WIDTHxHEIGHT[@HZ] | display mode --restore | display scale N
shot [output|window] [PATH] | context list|active|reload|check [PATH] | plugin list|restart ID | session restart
volume [PCT|mute|unmute] | brightness [PCT] | record start|stop|status | settings open|close
volume toggle | record toggle | audio inputs
audio outputs|set-output ID|next-output | wallpaper list|set NAME|next
update status|check|apply|rollback
Omit PCT to read the value. PCT is an integer from 0 to 100. Brightness stays at or above 1%.
Every command accepts --help and --json. Events always emit NDJSON.
";

/// # Errors
/// Reports invalid arguments, unavailable commands and session errors.
pub fn run(arguments: Vec<OsString>, output: &mut impl Write) -> Result<(), Box<dyn core::error::Error>> {
    let json = arguments.iter().any(|argument| argument == "--json");
    let result = run_inner(arguments, output);
    if let Err(error) = &result
        && json
    {
        writeln!(
            output,
            "{}",
            serde_json::json!({"v": 1, "error": error.to_string()})
        )?;
    }
    result
}

fn run_inner(arguments: Vec<OsString>, output: &mut impl Write) -> Result<(), Box<dyn core::error::Error>> {
    let mut words = arguments
        .into_iter()
        .map(|word| word.into_string().map_err(|_| "ctl requires UTF-8 arguments"))
        .collect::<Result<Vec<_>, _>>()?;
    if words.iter().any(|word| word == "--help" || word == "-h") || words.is_empty() {
        output.write_all(USAGE.as_bytes())?;
        return Ok(());
    }
    words.retain(|word| word != "--json");
    let path = if let Some(index) = words.iter().position(|word| word == "--socket") {
        let _flag = words.remove(index);
        if index >= words.len() {
            return Err("--socket requires a path".into());
        }
        Some(PathBuf::from(words.remove(index)))
    } else {
        None
    };
    let command = parse(&words).map_err(UsageError)?;
    let path = path.map_or_else(socket_path, Ok)?;
    send(&path, command, output)?;
    Ok(())
}

/// # Errors
/// Rejects malformed commands before connecting to the session.
pub fn parse(words: &[String]) -> Result<Command, String> {
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["status"] => Ok(Command::Status),
        ["audio", _, ..] => parse_audio(&words),
        ["volume" | "brightness" | "record" | "settings" | "wallpaper", ..] | ["update", _, ..] => {
            parse_controls(&words)
        }
        ["windows"] => Ok(Command::Windows),
        ["workspaces"] => Ok(Command::Workspaces),
        ["outputs"] => Ok(Command::Outputs),
        ["events"] => Ok(Command::Events),
        ["events", "--snapshot"] => Ok(Command::EventsSnapshot),
        ["layout", action] => serde_json::from_value(serde_json::json!(action))
            .map(|action| Command::Layout { action })
            .map_err(|error| error.to_string()),
        ["focus", identity] => identity
            .parse()
            .map(|identity| Command::Focus { identity })
            .map_err(|_| "focus requires a window id".into()),
        ["close"] => Ok(Command::Close { identity: None }),
        ["close", identity] => identity
            .parse()
            .map(|identity| Command::Close {
                identity: Some(identity),
            })
            .map_err(|_| "close requires a window id".into()),
        ["launch", "--command", program, arguments @ ..] if !program.is_empty() => {
            Ok(Command::LaunchCommand {
                program: (*program).into(),
                arguments: arguments.iter().map(|word| (*word).to_owned()).collect(),
            })
        }
        ["launch", app] if !app.starts_with('-') => Ok(Command::Launch { app: (*app).into() }),
        ["notice", text] => Ok(Command::Notice { text: (*text).into() }),
        ["display", "mode", mode] if crate::output_mode::Request::parse(mode).is_some() => {
            Ok(Command::DisplayMode { mode: (*mode).into() })
        }
        ["display", "scale", scale] => scale
            .parse::<u32>()
            .ok()
            .filter(|scale| (1..=8).contains(scale))
            .map(|scale| Command::DisplayScale { scale })
            .ok_or_else(|| "scale must be an integer from 1 to 8".into()),
        ["shot", arguments @ ..] => parse_shot(arguments),
        ["context", "list"] => Ok(Command::ContextList),
        ["context", "active"] => Ok(Command::ContextActive),
        ["context", "reload"] => Ok(Command::ContextReload),
        ["context", "check"] => Ok(Command::ContextCheck { path: None }),
        ["context", "check", path] => Ok(Command::ContextCheck {
            path: Some(caller_path(path)?),
        }),
        ["plugin", "list"] => Ok(Command::PluginList),
        ["plugin", "restart", plugin] => Ok(Command::PluginRestart {
            plugin: (*plugin).into(),
        }),
        ["session", "restart"] => Ok(Command::SessionRestart),
        [group, ..] => Err(not_yet(group)),
        [] => Err(USAGE.into()),
    }
}

fn parse_audio(words: &[&str]) -> Result<Command, String> {
    match words {
        ["audio", "inputs"] => Ok(Command::Audio {
            action: Audio::Inputs,
        }),
        ["audio", "outputs"] => Ok(Command::Audio {
            action: Audio::Outputs,
        }),
        ["audio", "set-output", node_id] => Ok(Command::Audio {
            action: Audio::SetOutput(node_id.parse().map_err(|_| "set-output requires an output id")?),
        }),
        ["audio", "next-output"] => Ok(Command::Audio {
            action: Audio::NextOutput,
        }),
        _ => Err(USAGE.into()),
    }
}

fn parse_controls(words: &[&str]) -> Result<Command, String> {
    match words {
        ["wallpaper", "list"] => Ok(Command::Wallpaper {
            action: Wallpaper::List,
        }),
        ["wallpaper", "set", name] => Ok(Command::Wallpaper {
            action: Wallpaper::Set((*name).into()),
        }),
        ["wallpaper", "next"] => Ok(Command::Wallpaper {
            action: Wallpaper::Next,
        }),
        ["volume"] => Ok(Command::Volume { action: Volume::Read }),
        ["volume", value] => Ok(Command::Volume {
            action: match *value {
                "mute" => Volume::Mute,
                "unmute" => Volume::Unmute,
                "toggle" => Volume::Toggle,
                _ => Volume::Set(percentage(value)?),
            },
        }),
        ["brightness"] => Ok(Command::Brightness { percent: None }),
        ["brightness", value] => Ok(Command::Brightness {
            percent: Some(percentage(value)?),
        }),
        ["update", action] => Ok(Command::Update {
            action: match *action {
                "status" => Update::Status,
                "check" => Update::Check,
                "apply" => Update::Apply,
                "rollback" => Update::Rollback,
                _ => return Err(USAGE.into()),
            },
        }),
        ["record", action] => Ok(Command::Record {
            action: match *action {
                "start" => Record::Start,
                "stop" => Record::Stop,
                "toggle" => Record::Toggle,
                "status" => Record::Status,
                _ => return Err(USAGE.into()),
            },
        }),
        ["settings", "open"] => Ok(Command::Settings {
            action: Settings::Open,
        }),
        ["settings", "close"] => Ok(Command::Settings {
            action: Settings::Close,
        }),
        _ => Err(USAGE.into()),
    }
}

fn percentage(value: &str) -> Result<Percentage, String> {
    value
        .parse::<u8>()
        .ok()
        .and_then(|value| Percentage::try_from(value).ok())
        .ok_or_else(|| "usage: PCT must be an integer from 0 to 100".into())
}

fn parse_shot(arguments: &[&str]) -> Result<Command, String> {
    match arguments {
        [] | ["output"] => Ok(Command::Shot {
            path: default_shot()?,
        }),
        ["window"] => Ok(Command::ShotWindow {
            path: default_shot()?,
        }),
        ["window", path] => Ok(Command::ShotWindow {
            path: caller_path(path)?,
        }),
        [path] | ["output", path] => Ok(Command::Shot {
            path: caller_path(path)?,
        }),
        _ => Err(not_yet("shot")),
    }
}

fn caller_path(path: &str) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|error| error.to_string())
}

fn default_shot() -> Result<PathBuf, String> {
    caller_path("tehuti-shot.png")
}

fn not_yet(group: &str) -> String {
    let issue = match group {
        "audio" => 918,
        "update" => 923,
        "help-overlay" => 924,
        "toggle" | "toggles" | "bar" => 925,
        "session" => 341,
        _ => 928,
    };
    format!("invalid or not yet available ctl command {group}; see #{issue}")
}

/// # Errors
/// Writes help or one command's result to stdout.
pub fn stdout(arguments: Vec<OsString>) -> Result<(), Box<dyn core::error::Error>> {
    run(arguments, &mut io::stdout().lock())
}
