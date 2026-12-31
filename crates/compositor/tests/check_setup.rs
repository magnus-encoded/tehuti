#![cfg(test)]

use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::Path,
    process::Command,
};

const COMPLETE: &str = "pad: ok\nmicrophone: ok\nspeech: ok\ndisplay: ok\nX11 applications: ok\n";

fn program(root: &Path, name: &str, body: &str) {
    let path = root.join("bin").join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn machine() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    for path in [
        "bin",
        "runtime",
        "dev/input",
        "dev/dri",
        "sys/class/input",
        "sys/bus/hid",
        "sys/devices/pad/input/input2/event2",
        "sys/devices/pad/input/input2/capabilities",
        "sys/class/drm/card0-HDMI-A-1",
    ] {
        fs::create_dir_all(root.join(path)).unwrap();
    }
    let pad = root.join("sys/devices/pad");
    let input = pad.join("input/input2");
    symlink(root.join("sys/bus/hid"), pad.join("subsystem")).unwrap();
    symlink(&input, input.join("event2/device")).unwrap();
    symlink(input.join("event2"), root.join("sys/class/input/event2")).unwrap();
    fs::write(input.join("name"), "My Pad\n").unwrap();
    let keys = if usize::BITS == 64 {
        "7fdb000000000000 0 0 0 0"
    } else {
        "7fdb0000 0 0 0 0 0 0 0 0 0"
    };
    fs::write(input.join("capabilities/key"), keys).unwrap();
    fs::write(root.join("dev/input/event2"), "").unwrap();
    fs::write(root.join("dev/dri/card0"), "").unwrap();
    fs::write(root.join("sys/class/drm/card0-HDMI-A-1/status"), "connected\n").unwrap();
    program(root, "pw-dump", "echo '[]'");
    program(root, "parec", r"printf '\000\001'");
    for name in ["tehuti-speech", "xwayland-satellite"] {
        program(root, name, r#"> "$HOME/started""#);
    }
    directory
}

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tehuti"));
    let _configured = command
        .args(["--test-driver", "--check-setup"])
        .env_clear()
        .env("PATH", root.join("bin"))
        .env("HOME", root)
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env("TEHUTI_TEST_SETUP_ROOT", root)
        .env("TEHUTI_SPEECH_SIDECAR", root.join("bin/tehuti-speech"));
    command
}

fn report(command: &mut Command, code: i32) -> String {
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 5, "{text}");
    text
}

fn problem(root: &Path, part: &str) -> String {
    let text = report(&mut command(root), 1);
    let line = text
        .lines()
        .find(|line| line.starts_with(&format!("{part}: ")))
        .unwrap();
    assert_ne!(line, format!("{part}: ok"));
    assert_eq!(text, COMPLETE.replace(&format!("{part}: ok"), line));
    line.to_owned()
}

#[test]
fn check_setup_names_each_missing_part_and_its_fix() {
    for (missing, part, fix) in [
        ("dev/input/event2", "pad", "Connect a gamepad"),
        ("bin/parec", "microphone", "Install pw-record"),
        ("bin/tehuti-speech", "speech", "set TEHUTI_SPEECH_SIDECAR"),
        ("dev/dri/card0", "display", "Connect a monitor"),
        (
            "bin/xwayland-satellite",
            "X11 applications",
            "Install xwayland-satellite",
        ),
    ] {
        let directory = machine();
        fs::remove_file(directory.path().join(missing)).unwrap();
        let line = problem(directory.path(), part);
        assert!(line.contains(fix), "{line}");
    }
}

#[test]
fn check_setup_succeeds_on_a_complete_machine() {
    let directory = machine();
    let root = directory.path();
    assert_eq!(report(&mut command(root), 0), COMPLETE);
    assert_eq!(fs::read_dir(root.join("runtime")).unwrap().count(), 0);
    for path in [".config", ".local", "started"] {
        assert!(!root.join(path).exists(), "created {path}");
    }
}

#[test]
fn check_setup_reports_a_pad_other_programs_can_read() {
    let directory = machine();
    let root = directory.path();
    let pad = root.join("sys/devices/pad");
    fs::create_dir_all(pad.join("hidraw/hidraw4")).unwrap();
    fs::write(pad.join("uevent"), "HID_PHYS=usb-1/input0\n").unwrap();
    fs::write(root.join("dev/hidraw4"), "").unwrap();
    let line = problem(root, "pad");
    assert!(
        line.contains("/dev/hidraw4") && line.contains("other programs can read"),
        "{line}"
    );
    assert!(
        line.contains(r#"KERNEL=="hidraw*", ENV{HID_PHYS}=="usb-1/input0", TAG-="uaccess", MODE="0600""#),
        "{line}"
    );
}

#[test]
fn check_setup_tells_a_failing_recorder_from_a_silent_one() {
    let directory = machine();
    let root = directory.path();
    program(root, "parec", "echo error >&2; exit 3");
    let failed = problem(root, "microphone");
    assert!(
        failed.contains("recorder failed")
            && failed.contains("audio server")
            && failed.contains("parec: exit status: 3: error"),
        "{failed}"
    );
    program(root, "parec", r"printf '\000\000\000\000'");
    let silent = problem(root, "microphone");
    assert!(silent.contains("silent") && silent.contains("Unmute"), "{silent}");
    assert_ne!(silent, failed);
}

#[test]
#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn check_setup_needs_no_runtime_directory_or_running_session() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let text = report(
        Command::new(env!("CARGO_BIN_EXE_tehuti"))
            .arg("--check-setup")
            .env_clear()
            .env("HOME", root)
            .env("PATH", root)
            .env("WAYLAND_DISPLAY", root.join("absent")),
        1,
    );
    assert!(text.contains("microphone: no supported recorder"), "{text}");
    assert!(text.contains("speech: no executable speech program"), "{text}");
    assert!(text.contains("display: no display socket"), "{text}");
    assert!(
        text.contains("X11 applications: missing xwayland-satellite"),
        "{text}"
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn check_setup_names_the_missing_gpu_card_file() {
    let directory = machine();
    let root = directory.path();
    fs::remove_file(root.join("dev/dri/card0")).unwrap();
    fs::write(root.join("dev/dri/renderD128"), "").unwrap();
    fs::create_dir_all(root.join("sys/class/drm/renderD128/device/drm/card3")).unwrap();

    let text = report(command(root).env("TEHUTI_OUTPUT", "headless"), 1);
    assert!(text.contains("display: missing /dev/dri/card3."), "{text}");
    assert!(
        text.contains("Applications may not be able to use the GPU"),
        "{text}"
    );
}

#[test]
fn check_setup_accepts_a_gpu_with_its_card_file() {
    let directory = machine();
    let root = directory.path();
    fs::write(root.join("dev/dri/renderD128"), "").unwrap();
    fs::create_dir_all(root.join("sys/class/drm/renderD128/device/drm/card0")).unwrap();
    let selected = root.join("dev/dri/renderD129");
    fs::write(&selected, "").unwrap();
    let devices = root.join("sys/class/drm/renderD129/device/drm");
    let mut check = command(root);
    let _configured = check
        .env("TEHUTI_OUTPUT", "headless")
        .env("TEHUTI_RENDER_NODE", selected);

    assert_eq!(report(&mut check, 0), COMPLETE);
    fs::create_dir_all(devices.join("renderD129")).unwrap();
    fs::create_dir(devices.join("card7-HDMI-A-1")).unwrap();
    assert_eq!(report(&mut check, 0), COMPLETE);
    fs::create_dir(devices.join("card7")).unwrap();
    let text = report(&mut check, 1);
    assert!(text.contains("display: missing /dev/dri/card7."), "{text}");
    fs::write(root.join("dev/dri/card7"), "").unwrap();
    assert_eq!(report(&mut check, 0), COMPLETE);
}

#[test]
fn check_setup_uses_a_nested_display_and_an_executable_on_path() {
    let directory = machine();
    let root = directory.path();
    fs::remove_file(root.join("dev/dri/card0")).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(root.join("runtime/wayland-2")).unwrap();
    assert_eq!(
        report(
            command(root)
                .env("WAYLAND_DISPLAY", "wayland-2")
                .env("TEHUTI_SPEECH_SIDECAR", "tehuti-speech"),
            0
        ),
        COMPLETE
    );
}

#[test]
fn check_setup_uses_raw_pipewire_when_supported_and_parec_otherwise() {
    let directory = machine();
    let root = directory.path();
    program(
        root,
        "pw-record",
        r#"if [ "$1" = --help ]; then echo --raw >&2; exit 0; fi
[ "$1" = --raw ] || exit 2
printf '\100\000'"#,
    );
    let line = problem(root, "microphone");
    assert!(line.contains("silent"), "{line}");
    program(root, "pw-record", "echo --raw-file");
    assert_eq!(report(&mut command(root), 0), COMPLETE);
}

#[test]
fn check_setup_skips_disabled_microphones_and_stops_a_streaming_recorder() {
    let directory = machine();
    let root = directory.path();
    let config = root.join(".config/tehuti");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("microphones-disabled.json"), r#"["private"]"#).unwrap();
    program(
        root,
        "pw-dump",
        r#"echo '[
        {"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"private","media.class":"Audio/Source"}}},
        {"type":"PipeWire:Interface:Node","info":{"props":{"node.name":"usb","media.class":"Audio/Source"}}}
    ]'"#,
    );
    program(
        root,
        "parec",
        r#"if [ "$1" != --device=usb ]; then > "$HOME/unexpected"; exit 1; fi
printf '\101\000'
exec /bin/sleep 30"#,
    );
    assert_eq!(report(&mut command(root), 0), COMPLETE);
    assert!(
        !root.join("unexpected").exists(),
        "only the enabled microphone may be recorded"
    );
}

#[test]
fn check_setup_names_the_setting_that_admits_a_streamed_pad() {
    let directory = machine();
    let root = directory.path();
    let event = root.join("sys/devices/virtual/input/input9/event9");
    fs::create_dir_all(&event).unwrap();
    symlink(root.join("sys/devices/pad/input/input2"), event.join("device")).unwrap();
    symlink(&event, root.join("sys/class/input/event9")).unwrap();
    fs::remove_file(root.join("dev/input/event2")).unwrap();
    fs::write(root.join("dev/input/event9"), "").unwrap();
    let line = problem(root, "pad");
    assert!(line.contains(r#"TEHUTI_VIRTUAL_PAD="My Pad""#), "{line}");
    assert_eq!(
        report(command(root).env("TEHUTI_VIRTUAL_PAD", "My Pad"), 0),
        COMPLETE
    );
}
