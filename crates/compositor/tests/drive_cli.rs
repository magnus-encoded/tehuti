use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Output},
};

#[expect(clippy::disallowed_methods, reason = "test subprocess")]
fn run_drive(socket: &Path, arguments: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
        .arg("--socket")
        .arg(socket)
        .args(arguments)
        .output()
}

fn drive_ok(socket: &Path, arguments: &[&str]) -> Result<Output, Box<dyn core::error::Error>> {
    let output = run_drive(socket, arguments)?;
    if !output.status.success() {
        return Err(format!(
            "tehuti-drive {arguments:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(output)
}

fn scene_json(socket: &Path) -> Result<Value, Box<dyn core::error::Error>> {
    let output = drive_ok(socket, &["scene", "--json"])?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn open_updates_and_trigger_install(socket: &Path) -> Result<Value, Box<dyn core::error::Error>> {
    for step in [
        &["hold", "guide"][..],
        &["clock", "advance", "500"][..],
        &["release", "guide"][..],
        &["wait-for", "/overlays/menu", "true"][..],
    ] {
        let _output = drive_ok(socket, step)?;
    }
    assert_eq!(
        scene_json(socket)?.pointer("/update/menu_settings_marker"),
        Some(&Value::Bool(true)),
        "scene reports the system menu SETTINGS marker while the menu is open"
    );
    for step in [
        &["menu-select", "SETTINGS"][..],
        &["press", "A"][..],
        &["wait-for", "/overlays/settings", "true"][..],
    ] {
        let _output = drive_ok(socket, step)?;
    }
    let settings_scene = scene_json(socket)?;
    assert_eq!(
        settings_scene.pointer("/update/menu_settings_marker"),
        Some(&Value::Null),
        "menu SETTINGS marker clears from the scene once the menu closes"
    );
    assert_eq!(
        settings_scene.pointer("/update/updates_tab_marker"),
        Some(&Value::Bool(true)),
        "scene reports the Updates tab marker while Settings is open"
    );
    for step in [
        &["press", "dpad_down"][..],
        &["press", "dpad_down"][..],
        &["press", "dpad_down"][..],
        &["press", "A"][..],
        &["press", "dpad_down"][..],
        &["press", "A"][..],
    ] {
        let _output = drive_ok(socket, step)?;
    }
    scene_json(socket)
}

fn verify_install_confirmation_and_rejections(socket: &Path) -> Result<(), Box<dyn core::error::Error>> {
    let confirming = open_updates_and_trigger_install(socket)?;
    assert!(
        confirming
            .pointer("/update_confirmation")
            .and_then(Value::as_str)
            .is_some_and(|prompt| prompt.contains("UPDATE TO 9.9.9?")),
        "expected update confirmation prompt: {confirming}"
    );
    let _cancelled = drive_ok(socket, &["press", "B"])?;
    assert_eq!(
        scene_json(socket)?.pointer("/update_confirmation"),
        Some(&Value::Null),
        "Back cancels the update confirmation prompt"
    );

    for bad in [
        &["fixture", "update"][..],
        &["fixture", "update", " "][..],
        &["fixture", "display", "9.9.9"][..],
    ] {
        assert!(
            !run_drive(socket, bad)?.status.success(),
            "expected {bad:?} to fail"
        );
    }
    Ok(())
}

fn assert_update_scene_before_fixture(initial: &Value) {
    assert_eq!(
        initial.pointer("/update/available"),
        Some(&Value::Null),
        "no release is available before the fixture"
    );
    assert_eq!(
        initial.pointer("/update/bar_marker"),
        Some(&Value::Bool(false)),
        "bar update marker starts off"
    );
    assert_eq!(
        initial.pointer("/update/menu_settings_marker"),
        Some(&Value::Null),
        "menu SETTINGS marker is absent while the menu is closed"
    );
    assert_eq!(
        initial.pointer("/update/updates_tab_marker"),
        Some(&Value::Bool(false)),
        "Updates tab marker starts off"
    );
    assert_eq!(
        initial.pointer("/update/install_enabled"),
        Some(&Value::Bool(false)),
        "Install row starts disabled"
    );
}

fn assert_update_scene_after_fixture(scene: &Value) {
    assert_eq!(
        scene.pointer("/update/available"),
        Some(&Value::String("9.9.9".into())),
        "scene reports the available fixture version"
    );
    assert_eq!(
        scene.pointer("/update/bar_marker"),
        Some(&Value::Bool(true)),
        "bar update marker turns on after the fixture"
    );
    assert_eq!(
        scene.pointer("/update/menu_settings_marker"),
        Some(&Value::Null),
        "menu SETTINGS marker stays absent while the menu is closed"
    );
    assert_eq!(
        scene.pointer("/update/updates_tab_marker"),
        Some(&Value::Bool(true)),
        "Updates tab marker turns on after the fixture"
    );
    assert_eq!(
        scene.pointer("/update/install_enabled"),
        Some(&Value::Bool(true)),
        "Install row is enabled after the fixture"
    );
    assert_eq!(
        scene.pointer("/update/restart_ready"),
        Some(&Value::Bool(false)),
        "Restart row stays disabled"
    );
    assert_eq!(
        scene.pointer("/update/previous"),
        Some(&Value::Null),
        "Previous version stays absent"
    );
}

fn exercise_update_fixture(socket: &Path, root: &Path) -> Result<(), Box<dyn core::error::Error>> {
    assert_update_scene_before_fixture(&scene_json(socket)?);

    let before = root.join("before.png");
    let _shot = drive_ok(socket, &["shot", before.to_str().ok_or("non-utf8 path")?])?;
    let _applied = drive_ok(socket, &["fixture", "update", "9.9.9"])?;

    assert_update_scene_after_fixture(&scene_json(socket)?);

    let after = root.join("after.png");
    let _shot_after = drive_ok(socket, &["shot", after.to_str().ok_or("non-utf8 path")?])?;
    assert_ne!(
        std::fs::read(&before)?,
        std::fs::read(&after)?,
        "bar capture reflects the amber update marker"
    );
    verify_install_confirmation_and_rejections(socket)
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check runs it by its exact top-level name"
)]
fn fixture_update_marks_a_release_available() -> Result<(), Box<dyn core::error::Error>> {
    let root = tempfile::tempdir()?;
    let config = root.path().join("config");
    std::fs::create_dir(&config)?;
    let socket = root.path().join("runtime/tehuti-drive.sock");
    let _started = drive_ok(
        &socket,
        &[
            "start",
            config.to_str().ok_or("non-utf8 config path")?,
            "--headless",
            "--size",
            "1280x720",
        ],
    )?;
    let result = std::panic::catch_unwind(|| exercise_update_fixture(&socket, root.path()));
    let stop = drive_ok(&socket, &["stop"]);
    match result {
        Ok(inner) => inner?,
        Err(panic) => std::panic::resume_unwind(panic),
    }
    let _stopped = stop?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::run_drive;
    use serde_json::Value;
    use std::{
        path::Path,
        process::{Command, Output},
    };

    fn drive(socket: &Path, arguments: &[&str]) -> Output {
        run_drive(socket, arguments).unwrap()
    }

    fn malformed_clients_do_not_block_the_session(socket: &Path) {
        use std::{
            io::{Read, Write},
            os::unix::net::UnixStream,
        };
        let _idle = UnixStream::connect(socket).unwrap();
        for request in [
            serde_json::json!({"action": "unknown"}),
            serde_json::json!({"action": "fixture", "name": "unknown"}),
            serde_json::json!({"action": "fixture", "name": "display", "version": "9.9.9"}),
            serde_json::json!({"action": "fixture", "name": "update"}),
        ] {
            let mut malformed = UnixStream::connect(socket).unwrap();
            malformed
                .set_read_timeout(Some(core::time::Duration::from_secs(2)))
                .unwrap();
            writeln!(malformed, "{request}").unwrap();
            let mut reply = String::new();
            let _count = malformed.read_to_string(&mut reply).unwrap();
            let reply = serde_json::from_str::<Value>(&reply).unwrap();
            assert!(reply.get("error").is_some(), "{request}: {reply}");
        }
        assert!(drive(socket, &["scene", "--json"]).status.success());
        assert!(!drive(socket, &["stick", "1001", "0", "0", "0"]).status.success());
        assert!(!drive(socket, &["key", "unknown"]).status.success());
    }

    fn wait_for_scene(child: &mut std::process::Child, socket: &Path, log_path: &Path) {
        let deadline = std::time::Instant::now()
            .checked_add(core::time::Duration::from_secs(10))
            .unwrap();
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "{}",
                std::fs::read_to_string(log_path).unwrap()
            );
            if drive(socket, &["scene", "--json"]).status.success() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "session did not start");
            std::thread::sleep(core::time::Duration::from_millis(10));
        }
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn typed_speech_startup_recovers_stale_fifos_and_preserves_other_files() {
        use std::os::unix::fs::FileTypeExt as _;
        for stale_fifo in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let config = root.path().join("config");
            std::fs::create_dir(&config).unwrap();
            let path = root.path().join(tehuti::say::FIFO_NAME);
            if stale_fifo {
                rustix::fs::mkfifoat(rustix::fs::CWD, &path, rustix::fs::Mode::RUSR).unwrap();
            } else {
                std::fs::write(&path, b"keep").unwrap();
            }
            let log_path = root.path().join("session.log");
            let log = std::fs::File::create(&log_path).unwrap();
            let mut child = Command::new(env!("CARGO_BIN_EXE_tehuti"))
                .arg("--test-driver")
                .arg(&config)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", root.path())
                .env("XDG_RUNTIME_DIR", root.path())
                .env("XDG_CONFIG_HOME", &config)
                .env("XDG_DATA_HOME", root.path().join("data"))
                .env("XDG_STATE_HOME", root.path().join("state"))
                .env("TEHUTI_SAY", "1")
                .env("TEHUTI_TEST_SIZE", "320x240")
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap();
            let socket = root.path().join("tehuti-drive.sock");
            let checked = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                wait_for_scene(&mut child, &socket, &log_path);
                if stale_fifo {
                    assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_fifo());
                } else {
                    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
                    assert!(
                        std::fs::read_to_string(&log_path)
                            .unwrap()
                            .contains("typed speech FIFO unavailable")
                    );
                }
            }));
            let _stopped = drive(&socket, &["stop"]);
            let _killed = child.kill();
            let _waited = child.wait();
            if let Err(panic) = checked {
                std::panic::resume_unwind(panic);
            }
        }
    }

    #[test]
    fn headless_session_can_be_inspected_advanced_captured_and_stopped() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let socket = root.path().join("runtime/tehuti-drive.sock");
        let start = drive(
            &socket,
            &[
                "start",
                config.to_str().unwrap(),
                "--headless",
                "--size",
                "320x240",
            ],
        );
        assert!(
            start.status.success(),
            "{}",
            String::from_utf8_lossy(&start.stderr)
        );
        let result = || {
            malformed_clients_do_not_block_the_session(&socket);
            let scene = drive(&socket, &["scene", "--json"]);
            assert!(scene.status.success());
            let scene: Value = serde_json::from_slice(&scene.stdout).unwrap();
            assert_eq!(scene["windows"], serde_json::json!([]));
            assert!(drive(&socket, &["clock", "advance", "5000"]).status.success());
            assert!(
                drive(&socket, &["wait-for", "/windows", "[]", "100"])
                    .status
                    .success()
            );
            assert!(
                !drive(&socket, &["wait-for", "/windows", "[1]", "0"])
                    .status
                    .success()
            );
            let image = root.path().join("shot.png");
            let capture = drive(&socket, &["shot", image.to_str().unwrap()]);
            assert!(
                capture.status.success(),
                "{}",
                String::from_utf8_lossy(&capture.stderr)
            );
            assert_eq!(image::image_dimensions(image).unwrap(), (320, 240));
        };
        let checked = std::panic::catch_unwind(result);
        assert!(drive(&socket, &["stop"]).status.success());
        if let Err(panic) = checked {
            std::panic::resume_unwind(panic);
        }
    }

    fn capture(socket: &Path, path: &Path) {
        let reply = drive(socket, &["shot", path.to_str().unwrap()]);
        assert!(
            reply.status.success(),
            "{}",
            String::from_utf8_lossy(&reply.stderr)
        );
    }

    fn assert_no_brightness_level(socket: &Path) {
        let scene: Value = serde_json::from_slice(&drive(socket, &["scene", "--json"]).stdout).unwrap();
        assert!(
            !scene["bar"]
                .as_array()
                .unwrap()
                .iter()
                .any(|text| text.as_str().unwrap().starts_with("brightness "))
        );
    }

    fn wait_for_device_reply(socket: &Path, pointer: &str, expected: &str) {
        let expected: Value = serde_json::from_str(expected).unwrap();
        let deadline = std::time::Instant::now()
            .checked_add(core::time::Duration::from_secs(5))
            .unwrap();
        loop {
            assert!(drive(socket, &["clock", "advance", "0"]).status.success());
            let scene: Value = serde_json::from_slice(&drive(socket, &["scene", "--json"]).stdout).unwrap();
            if scene.pointer(pointer) == Some(&expected) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{pointer} != {expected}: {scene}"
            );
            std::thread::sleep(core::time::Duration::from_millis(10));
        }
    }

    fn exercise_brightness_fixture(socket: &Path, panel: &Path, shots: &Path) {
        assert!(drive(socket, &["say", "brightness"]).status.success());
        wait_for_device_reply(socket, "/bar/1", "\"brightness 40\"");
        let before = shots.join("pr934-brightness-40.png");
        capture(socket, &before);
        assert!(drive(socket, &["press", "dpad_up"]).status.success());
        wait_for_device_reply(socket, "/bar/1", "\"brightness 45\"");
        let deadline = std::time::Instant::now()
            .checked_add(core::time::Duration::from_secs(2))
            .unwrap();
        while std::fs::read_to_string(panel.join("brightness")).unwrap() != "225"
            && std::time::Instant::now() < deadline
        {
            std::thread::yield_now();
        }
        assert_eq!(std::fs::read_to_string(panel.join("brightness")).unwrap(), "225");
        let after = shots.join("pr934-brightness-45.png");
        capture(socket, &after);
        assert_eq!(image::image_dimensions(&after).unwrap(), (640, 480));
        assert_ne!(std::fs::read(before).unwrap(), std::fs::read(after).unwrap());
        std::fs::remove_file(panel.join("brightness")).unwrap();
        std::fs::create_dir(panel.join("brightness")).unwrap();
        assert!(drive(socket, &["say", "brightness 65"]).status.success());
        wait_for_device_reply(socket, "/notice", "\"BRIGHTNESS UNAVAILABLE\"");
        assert_no_brightness_level(socket);
        let failed = shots.join("pr934-brightness-failed.png");
        capture(socket, &failed);
        std::fs::remove_dir_all(panel).unwrap();
        assert!(drive(socket, &["say", "brightness 65"]).status.success());
        wait_for_device_reply(socket, "/notice", "\"NO BACKLIGHT DEVICE\"");
        assert_no_brightness_level(socket);
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn headless_brightness_fixture_drives_and_captures_the_gauge() {
        let help = Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
            .arg("--help")
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&help.stdout).contains("TEHUTI_TEST_BACKLIGHT_ROOT"));
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let panel = root.path().join("backlight/panel0");
        std::fs::create_dir_all(&panel).unwrap();
        for (name, value) in [
            ("type", "raw"),
            ("max_brightness", "500"),
            ("actual_brightness", "200"),
            ("brightness", "200"),
        ] {
            std::fs::write(panel.join(name), value).unwrap();
        }
        let socket = root.path().join("runtime/tehuti-drive.sock");
        let start = Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
            .arg("--socket")
            .arg(&socket)
            .args([
                "start",
                config.to_str().unwrap(),
                "--headless",
                "--size",
                "640x480",
            ])
            .env("TEHUTI_TEST_BACKLIGHT_ROOT", root.path().join("backlight"))
            .output()
            .unwrap();
        assert!(
            start.status.success(),
            "{}",
            String::from_utf8_lossy(&start.stderr)
        );
        let shots =
            std::env::var_os("SHOT_DIR").map_or_else(|| root.path().to_path_buf(), std::path::PathBuf::from);
        std::fs::create_dir_all(&shots).unwrap();
        let checked = std::panic::catch_unwind(|| {
            exercise_brightness_fixture(&socket, &panel, &shots);
        });
        assert!(drive(&socket, &["stop"]).status.success());
        if let Err(panic) = checked {
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    fn menu_select_moves_the_selection_to_the_entry_with_that_label() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let socket = root.path().join("runtime/tehuti-drive.sock");
        let start = drive(
            &socket,
            &[
                "start",
                config.to_str().unwrap(),
                "--headless",
                "--size",
                "320x240",
            ],
        );
        assert!(
            start.status.success(),
            "{}",
            String::from_utf8_lossy(&start.stderr)
        );
        let selected = || {
            let scene = drive(&socket, &["scene", "--json"]);
            let scene: Value = serde_json::from_slice(&scene.stdout).unwrap();
            scene["menu_text"]
                .as_str()
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("> ").map(str::to_owned))
                .unwrap_or_default()
        };
        let result = || {
            assert!(drive(&socket, &["hold", "guide"]).status.success());
            assert!(drive(&socket, &["clock", "advance", "500"]).status.success());
            assert!(drive(&socket, &["release", "guide"]).status.success());
            assert!(
                drive(&socket, &["wait-for", "/overlays/menu", "true"])
                    .status
                    .success()
            );
            for label in ["SETTINGS", "SCREENSHOT", "TASK MONITOR", "SETTINGS"] {
                let output = drive(&socket, &["menu-select", label]);
                assert!(
                    output.status.success(),
                    "menu-select {label}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(selected(), label);
            }
            let missing = drive(&socket, &["menu-select", "NO SUCH ENTRY"]);
            assert!(!missing.status.success());
            assert!(String::from_utf8_lossy(&missing.stderr).contains("NO SUCH ENTRY"));
            assert_eq!(selected(), "SETTINGS");
        };
        let checked = std::panic::catch_unwind(result);
        assert!(drive(&socket, &["stop"]).status.success());
        if let Err(panic) = checked {
            std::panic::resume_unwind(panic);
        }
    }
}
