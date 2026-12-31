#![cfg(test)]

use std::{ffi::OsString, process::Command};
use tehuti::cli::{Invocation, parse_with};

#[test]
#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn config_commands_is_parsed_like_config_share_and_starts_no_session() {
    for exists in [true, false] {
        for command in ["commands", "share"] {
            assert_eq!(
                parse_with(["config", command].map(OsString::from), |_| exists),
                Ok(Invocation::Config(vec![command.into()])),
            );
        }
    }
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir(directory.path().join("config")).unwrap();
    let runtime = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .env_clear()
        .current_dir(directory.path())
        .env("XDG_RUNTIME_DIR", runtime.path())
        .args(["config", "commands"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read_dir(runtime.path()).unwrap().count(), 0);
}

#[test]
#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn config_commands_prints_name_phrases_reserved_flag_and_surface() {
    let output = Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .env_clear()
        .args(["config", "commands"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let listing = String::from_utf8(output.stdout).unwrap();
    for row in [
        "close_window\tclose\twhole phrase\tno\tcommand overlay",
        "keyboard\tkeyboard\twhole phrase\tno\tcommand overlay",
        "screenshot\tscreenshot\twhole phrase\tyes\tsystem menu entry",
        "pop_the_hood\tpop the hood, up the hood, open settings, settings\twhole phrase\tyes\tcommand overlay",
        "invoke\tinvoke\tfixed words then tail\tyes\tnowhere",
    ] {
        assert!(listing.lines().any(|line| line == row), "{row}");
    }
    assert_eq!(
        listing.lines().next(),
        Some("name\tphrases\tmatch\treserved\tsurface")
    );
    assert!(listing.contains("\tstart recording\twhole phrase\tyes\tsystem menu entry"));
    assert!(listing.contains("\t<name> on\tname then fixed words\tno\tsettings title"));
    assert!(listing.contains("\tclose\twhole phrase\tno\tcommand overlay"));
}

const RESERVED: &[&str] = &[
    "open notes",
    "åpne notes",
    "work on notes",
    "work notes",
    "new",
    "Scratch that!",
    "invoke help",
    "Invoce review",
    "configure",
    "configure this app",
    "configure context",
    "configure microphone",
    "konfigurer",
    "konfigurer denne appen",
    "konfigurer kontekst",
    "konfigurer mikrofon",
    "screenshot",
    "screenshot window",
    "start recording",
    "stop recording",
    "mute",
    "unmute",
    "microphone on",
    "microphone mute",
    "speaker",
    "speaker desk",
    "brightness",
    "brightness 27",
    "previous version",
    "what can i say",
    "pop the hood",
    "Up the hood.",
    "Open settings?",
    "SETTINGS!",
];

#[test]
#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn check_config_checks_context_phrases_against_every_reserved_entry_in_one_pass() {
    let mut reserved = RESERVED.to_vec();
    let reachable = [
        "invoke",
        "open",
        "work on",
        "new file",
        "close",
        "brightness of the page",
        "update",
        "pop the food",
        "settings menu",
    ];
    let speech = reserved
        .iter()
        .chain(&reachable)
        .map(|phrase| format!("'{phrase}' = {{ key = 'a' }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("context.toml"),
        format!("app_id = '*'\n[buttons]\n[speech]\n{speech}"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .env_clear()
        .arg("--check-config")
        .arg(directory.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let report = String::from_utf8(output.stdout).unwrap();
    let conflicts: Vec<_> = report
        .lines()
        .filter_map(|line| {
            let (_, warning) = line.split_once("warning: [speech] \"")?;
            Some(warning.split_once("\" never fires")?.0)
        })
        .collect();
    reserved.sort_unstable();
    assert_eq!(conflicts, reserved, "{report}");
}
