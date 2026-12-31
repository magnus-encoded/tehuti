#![expect(clippy::disallowed_methods, reason = "test harness starts isolated processes")]
#![cfg(test)]

use smithay::reexports::wayland_server::Display;
use std::{path::Path, process::Command};
use tehuti::{state::Compositor, system_menu};

fn menu_notice(directory: &Path, text: &str) -> String {
    let path = directory.join("menu.toml");
    std::fs::write(&path, text).unwrap();
    let display = Display::<Compositor>::new().unwrap();
    let mut compositor = Compositor::new(&display.handle()).unwrap();
    compositor.reload_menu_config(system_menu::load_from(&path));
    compositor.visible_notice_text().unwrap()
}

fn assert_suggestion(key: &str, value: &str, command: &str) {
    let directory = tempfile::tempdir().unwrap();
    let notice = menu_notice(directory.path(), &format!("{key} = {value}"));
    assert_eq!(
        notice,
        format!("unknown menu entry {key:?}. Did you mean {command:?}?")
    );
}

#[test]
fn menu_notice_suggests_the_closest_command_for_a_misspelt_key() {
    assert_suggestion("shutdown", "['poweroff']", "shut_down");
    assert_suggestion("reobot", "['restart']", "reboot");
}

#[test]
fn menu_notice_suggestion_ignores_case_and_underscores() {
    for (key, command) in [
        ("ShutDown", "shut_down"),
        ("LOGOUT", "log_out"),
        ("p_La_sm_A", "plasma"),
    ] {
        assert_suggestion(key, "['example']", command);
    }
    for (key, command) in [
        ("Task_Monitor", "task_monitor"),
        ("Reboot", "reboot"),
        ("LOG_OUT", "log_out"),
    ] {
        assert_eq!(
            check_config_notice(&format!("{key} = ['example']")),
            format!("unknown menu entry {key:?}. Use {command:?} in lowercase.")
        );
    }
}

#[test]
fn menu_notice_lists_valid_commands_for_an_unrelated_key() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(
        menu_notice(directory.path(), "banana = ['example']"),
        r#"unknown menu entry "banana". Valid commands are log_out, plasma, reboot, shut_down, task_monitor."#
    );
}

#[test]
fn menu_notice_names_unknown_key_even_when_the_value_is_the_wrong_type() {
    for value in ["5", "['example', false]"] {
        assert_suggestion("shutdown", value, "shut_down");
    }
}

proptest::proptest! {
    #[test]
    fn changing_the_value_preserves_the_unknown_key_notice(
        key in "_[a-zA-Z_]{1,32}",
        number in proptest::num::i64::ANY,
    ) {
        let command = system_menu::Config::parse(&format!("{key} = ['example']")).unwrap();
        let scalar = system_menu::Config::parse(&format!("{key} = {number}")).unwrap();
        proptest::prop_assert_eq!(command.notices().len(), 1);
        proptest::prop_assert_eq!(command.notices(), scalar.notices());
    }
}

fn check_config_notice(text: &str) -> String {
    let directory = tempfile::tempdir().unwrap();
    let notice = menu_notice(directory.path(), text);
    let output = Command::new(env!("CARGO_BIN_EXE_tehuti"))
        .arg("--check-config")
        .arg(directory.path())
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let path = directory.path().join("menu.toml");
    assert_eq!(
        stdout.lines().next().unwrap(),
        format!("{}: error: {notice}", path.display())
    );
    notice
}

#[test]
fn check_config_reports_the_same_unknown_key_text_as_the_menu_notice() {
    assert_eq!(
        check_config_notice("shutdown = ['poweroff']"),
        r#"unknown menu entry "shutdown". Did you mean "shut_down"?"#
    );
    assert!(check_config_notice("banana = 5").contains("Valid commands"));
}

#[test]
fn check_config_reports_wrong_value_type_for_a_known_command() {
    for text in ["reboot = 5", "reboot = ['example', 5]"] {
        assert_eq!(
            check_config_notice(text),
            r#"menu entry "reboot": expected a list of strings"#
        );
    }
}
