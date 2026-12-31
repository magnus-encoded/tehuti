#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
use core::error::Error;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt as _, process::Command};
use tehuti::speech::{SpeechReply, SpeechTrial};
use tehuti_core::{State, speech::SpeechInput};
use tehuti_protocol::Text;

type TestResult = Result<(), Box<dyn Error>>;

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn reply_without_run_details_still_works() -> TestResult {
    let old = SpeechReply::parse(br#"{"session":4,"text":"Open settings"}"#).ok_or("old reply")?;
    let new = SpeechReply::parse(br#"{"session":4,"text":"Open settings","run":{"engine":"whisper","location":"local","compute":"int8","decode_ms":240,"fallback":false}}"#)
        .ok_or("new reply")?;
    assert_eq!(
        old.input,
        SpeechInput::Transcript {
            session: 4,
            text: Text::new("Open settings".into())?
        },
        "legacy transcript"
    );
    assert_eq!(new.input, old.input, "run details preserve the transcript");
    assert_eq!(old.run, None, "older replies have no run details");
    let trial = SpeechTrial::new(&State::default(), None, &new);
    assert_eq!(trial.transcript, "Open settings", "live transcript");
    assert_eq!(trial.run.map(|run| run.decode_ms), Some(240), "live timing");
    Ok(())
}

const SIDECAR: &str = r#"#!/usr/bin/env python3
import json, os, pathlib, sys

config = pathlib.Path(os.environ.get("XDG_CONFIG_HOME")) / "tehuti"
state = pathlib.Path(os.environ.get("XDG_STATE_HOME")) / "tehuti"
assert config.is_dir() and state.is_dir() and config != state
assert not (config / "outside").exists() and not (state / "outside").exists()
assert (config / "speech-location").read_text().strip() == os.getenv("LOCATION")
engine = os.getenv("TEHUTI_SPEECH_ENGINE")
assert engine in os.getenv("ENGINE").split()
assert os.getenv("TEHUTI_SPEECH_RUN_DETAILS") == "1"
print(json.dumps({"ready": True}), flush=True)
for line in sys.stdin:
    command = json.loads(line)
    if "start" in command:
        session = command.get("start")
        name = command.get("sample")
        assert name and command.get("language") == "en"
        print(json.dumps({"session": session, "interim": "wait"}), flush=True)
    elif "stop" in command:
        assert command.get("stop") == session and command.get("transcribe")
        reply = json.loads(os.getenv("REPLIES").replace("OWN", engine)).get(name)
        print(json.dumps({"session": session, **reply}), flush=True)
"#;

fn sample(name: &str, expect: &Value) -> Value {
    json!({"name":name, "file":"take.wav", "language":"en", "text":"one two three",
           "source":"fixture CC0", "expect":expect})
}

fn heard(text: &str) -> Value {
    json!({"text": text, "run":{"engine":"whisper","location":"local","compute":"int8","decode_ms":24,"fallback":false}})
}

fn fixture(
    root: &std::path::Path,
    cases: &[Value],
    listed: &[&str],
) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let samples = root.join("samples");
    fs::create_dir(&samples)?;
    let mut manifest = cases.to_vec();
    manifest.push(sample("unselected", &json!({"kind":"nothing"})));
    fs::write(
        samples.join("samples.json"),
        json!({"version":1,"samples":manifest}).to_string(),
    )?;
    fs::write(
        samples.join("known-misses.json"),
        json!({"whisper":listed,"tinyasr":[]}).to_string(),
    )?;
    fs::write(samples.join("take.wav"), b"RIFF")?;
    for folder in ["config", "state"] {
        let outside = root.join(folder).join("tehuti");
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("outside"), "")?;
    }
    let program = root.join("speech");
    fs::write(&program, SIDECAR)?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700))?;
    Ok(program)
}

fn check(
    cases: &[Value],
    replies: &Value,
    listed: &[&str],
    engine: &str,
    location: &str,
    code: i32,
) -> Result<Vec<Value>, Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let program = fixture(root, cases, listed)?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_tehuti"));
    let _configured = command
        .env_clear()
        .env("TEHUTI_SPEECH_SIDECAR", program)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TMPDIR", root)
        .env("REPLIES", replies.to_string())
        .env("ENGINE", engine)
        .env("LOCATION", location)
        .args(["speech-check", "--location", location]);
    for name in engine.split(' ') {
        let _chosen = command.args(["--engine", name]);
    }
    for case in cases {
        let name = case
            .get("name")
            .and_then(Value::as_str)
            .ok_or("missing sample name")?;
        let _selected = command.args(["--sample", name]);
    }
    let output = command.output()?;
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let rows: Vec<Value> = core::str::from_utf8(&output.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let takes = cases.len().saturating_mul(engine.split(' ').count());
    assert_eq!(rows.len(), takes.saturating_add(1), "{output:?}");
    assert!(
        rows.last().is_some_and(|row| row.get("summary").is_some()),
        "{rows:?}"
    );
    Ok(rows)
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_check_contract_passes_and_fails_by_intent() -> TestResult {
    let runs = json!({"kind":"runs","phrase":"pop the hood"});
    let cases = [
        sample("alias", &runs),
        sample("context", &json!({"kind":"runs","phrase":"reload"})),
        sample("words", &json!({"kind":"text","max_word_errors":0.35})),
    ];
    let rows = check(
        &cases,
        &json!({"alias":heard("Open settings!"),"context":heard("Reload!"),"words":heard("One more three.")}),
        &[],
        "whisper",
        "local",
        0,
    )?;
    assert_eq!(
        rows.first().and_then(|row| row.get("passed")),
        Some(&Value::Bool(true)),
        "{rows:?}"
    );
    let wrong = json!({"alias":heard("keyboard"),"context":heard("reload"),"words":heard("one")});
    let failed = check(&cases, &wrong, &[], "whisper", "local", 1)?;
    assert_eq!(
        failed.last().and_then(|row| row.pointer("/summary/unexpected")),
        Some(&json!(2)),
        "{failed:?}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_check_contract_rejects_text_from_silence() -> TestResult {
    let cases = [sample("quiet", &json!({"kind":"nothing"}))];
    let rows = check(
        &cases,
        &json!({"quiet":heard("unmapped noise")}),
        &["quiet"],
        "whisper",
        "local",
        1,
    )?;
    assert_eq!(
        rows.first().and_then(|row| row.get("passed")),
        Some(&Value::Bool(false)),
        "{rows:?}"
    );
    let silent = json!({"error":"silent"});
    let _passed = check(&cases, &json!({"quiet":silent}), &[], "whisper", "local", 0)?;
    let _unproven = check(&cases, &json!({"quiet":{"text":""}}), &[], "whisper", "local", 1)?;
    let spoken = [sample("command", &json!({"kind":"runs","phrase":"settings"}))];
    let _unheard = check(
        &spoken,
        &json!({"command":silent}),
        &["command"],
        "whisper",
        "local",
        1,
    )?;
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_check_contract_rejects_the_wrong_engine() -> TestResult {
    let cases = [sample("command", &json!({"kind":"runs","phrase":"settings"}))];
    for (engine, location, expected) in [("tinyasr", "local", "tinyasr"), ("whisper", "remote", "remote")] {
        let mut reply = heard("settings");
        let fallback = reply.pointer_mut("/run/fallback").ok_or("missing fallback")?;
        *fallback = Value::Bool(location == "remote");
        let rows = check(
            &cases,
            &json!({"command":reply}),
            &["command"],
            engine,
            location,
            1,
        )?;
        let error = rows
            .first()
            .and_then(|row| row.get("error"))
            .and_then(Value::as_str)
            .ok_or("no reason")?;
        assert!(
            error.contains(expected) && error.contains("whisper") && error.contains("local"),
            "{error}"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_check_contract_reports_known_misses_and_recoveries() -> TestResult {
    let runs = json!({"kind":"runs","phrase":"settings"});
    let cases = [sample("miss", &runs), sample("fixed", &runs)];
    let rows = check(
        &cases,
        &json!({"miss":heard("keyboard"),"fixed":heard("open settings")}),
        &["miss", "fixed"],
        "whisper",
        "local",
        0,
    )?;
    let summary = rows
        .last()
        .and_then(|row| row.get("summary"))
        .ok_or("no summary")?;
    assert_eq!(summary.get("known_misses"), Some(&json!(["miss"])), "{summary}");
    assert_eq!(
        summary.get("unexpected_passes"),
        Some(&json!(["fixed"])),
        "{summary}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_check_contract_remote_reports_only_the_route() -> TestResult {
    let cases = [sample("command", &json!({"kind":"runs","phrase":"settings"}))];
    let remote = json!({"text":"open settings", "run":{"engine":"remote","location":"remote","compute":"remote","decode_ms":45,"fallback":false}});
    let rows = check(
        &cases,
        &json!({"command":remote}),
        &["command"],
        "whisper",
        "remote",
        0,
    )?;
    assert_eq!(
        rows.first().and_then(|row| row.pointer("/run/engine")),
        Some(&json!("remote")),
        "{rows:?}"
    );
    assert_eq!(
        rows.last()
            .and_then(|row| row.pointer("/summary/unexpected_passes")),
        Some(&json!([])),
        "local misses do not apply to a remote server"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn speech_check_contract_switches_engines_between_takes() -> TestResult {
    let cases = [sample("command", &json!({"kind":"runs","phrase":"settings"}))];
    let own = json!({"text":"open settings", "run":{"engine":"OWN","location":"local","compute":"int8","decode_ms":24,"fallback":false}});
    let rows = check(
        &cases,
        &json!({"command":own}),
        &[],
        "whisper tinyasr",
        "local",
        0,
    )?;
    let ran: Vec<_> = rows.iter().filter_map(|row| row.pointer("/run/engine")).collect();
    assert_eq!(ran, ["whisper", "tinyasr"], "{rows:?}");
    Ok(())
}
