#[cfg(test)]
mod tests {
    use core::time::Duration;
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        os::unix::{fs::PermissionsExt, net::UnixStream},
        path::Path,
        process::{Command, Output},
        time::Instant,
    };

    #[derive(Debug)]
    struct EventStream(std::process::Child);

    impl Drop for EventStream {
        fn drop(&mut self) {
            let _killed = self.0.kill();
            let _waited = self.0.wait();
        }
    }

    fn await_events(path: &Path, needle: &str) -> String {
        let deadline = Instant::now().checked_add(Duration::from_secs(5)).unwrap();
        loop {
            let text = std::fs::read_to_string(path).unwrap();
            if text.ends_with('\n') && text.contains(needle) {
                return text;
            }
            assert!(Instant::now() < deadline, "event stream did not produce {needle}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn drive(socket: &Path, words: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
            .arg("--socket")
            .arg(socket)
            .args(words)
            .output()
            .unwrap()
    }

    fn ctl(socket: &Path, words: &[&str]) -> Output {
        ctl_from(socket, words, &std::env::current_dir().unwrap())
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn ctl_from(socket: &Path, words: &[&str], directory: &Path) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tehuti"))
            .current_dir(directory)
            .args(["ctl", "--json", "--socket"])
            .arg(socket)
            .args(words)
            .output()
            .unwrap()
    }

    fn query(socket: &Path, words: &[&str]) -> Value {
        let result = ctl(socket, words);
        assert!(
            result.status.success(),
            "{words:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let reply: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(reply["v"], 1);
        reply["ok"].clone()
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one integration scenario owns the isolated session and its cleanup"
    )]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn every_phase_one_command_reaches_an_isolated_session() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("contexts");
        std::fs::create_dir(&config).unwrap();
        std::fs::write(
            config.join("context.toml"),
            "app_id = '*'\nbuttons = {}\nspeech = {}\n",
        )
        .unwrap();
        let runtime = root.path().join("runtime");
        let applications = root.path().join("data/applications");
        std::fs::create_dir_all(&applications).unwrap();
        std::fs::write(
            applications.join("org.example.Editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Example Editor\nExec=true\n",
        )
        .unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let launcher = bin.join("gtk-launch");
        std::fs::write(
            &launcher,
            "#!/bin/sh\nexec /usr/bin/touch \"$(dirname \"$0\")/desktop-launched\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        let driver = runtime.join("tehuti-drive.sock");
        let socket = runtime.join("tehuti-control/ctl");
        let start = Command::new(env!("CARGO_BIN_EXE_tehuti-drive"))
            .arg("--socket")
            .arg(&driver)
            .args([
                "start",
                config.to_str().unwrap(),
                "--headless",
                "--size",
                "320x240",
            ])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("XDG_DATA_DIRS", root.path().join("data"))
            .env("TEHUTI_TEST_DATA_ROOT", root.path())
            .output()
            .unwrap();
        assert!(
            start.status.success(),
            "{}",
            String::from_utf8_lossy(&start.stderr)
        );
        let checked = std::panic::catch_unwind(|| {
            assert!(query(&socket, &["status"])["pid"].as_u64().is_some());
            assert_eq!(query(&socket, &["windows"]), json!([]));
            assert_eq!(query(&socket, &["workspaces"])[0]["focused"], true);
            assert_eq!(query(&socket, &["outputs"])[0]["mode"]["width"], 320);
            let _workspace_change = query(&socket, &["layout", "focus-workspace-down"]);
            let _notice = query(&socket, &["notice", "ctl test"]);
            let scene: Value = serde_json::from_slice(&drive(&driver, &["scene", "--json"]).stdout).unwrap();
            assert_eq!(scene["notice"], "ctl test");
            let _scale_up = query(&socket, &["display", "scale", "2"]);
            assert_eq!(query(&socket, &["outputs"])[0]["scale"], 2.0);
            let _scale_restore = query(&socket, &["display", "scale", "1"]);
            let _mode_change = query(&socket, &["display", "mode", "640x480@60"]);
            let _mode_restore = query(&socket, &["display", "mode", "--restore"]);
            assert_eq!(query(&socket, &["outputs"])[0]["mode"]["width"], 320);
            let caller = root.path().join("caller");
            std::fs::create_dir(&caller).unwrap();
            for words in [&["shot", "shot.png"][..], &["shot", "output", "output.png"]] {
                assert!(ctl_from(&socket, words, &caller).status.success());
                assert_eq!(
                    image::image_dimensions(caller.join(words.last().unwrap())).unwrap(),
                    (320, 240)
                );
            }
            let caller_contexts = caller.join("contexts");
            std::fs::create_dir(&caller_contexts).unwrap();
            std::fs::write(
                caller_contexts.join("context.toml"),
                "app_id = '*'\nbuttons = {}\nspeech = {}\n",
            )
            .unwrap();
            assert!(
                ctl_from(&socket, &["context", "check", "contexts"], &caller)
                    .status
                    .success()
            );
            for path in [
                "contexts/context.toml".to_owned(),
                caller_contexts.to_str().unwrap().to_owned(),
                caller_contexts.join("context.toml").to_str().unwrap().to_owned(),
            ] {
                let result = ctl_from(&socket, &["context", "check", &path], &caller);
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            assert!(
                !ctl_from(&socket, &["context", "check", "missing.toml"], &caller)
                    .status
                    .success()
            );
            std::fs::write(caller_contexts.join("context.toml"), "invalid = '").unwrap();
            assert!(
                !ctl_from(&socket, &["context", "check", "contexts/context.toml"], &caller)
                    .status
                    .success()
            );
            assert!(
                !ctl_from(&socket, &["context", "check", "contexts"], &caller)
                    .status
                    .success()
            );
            assert_eq!(query(&socket, &["context", "list"])[0]["app_id"], "*");
            assert_eq!(query(&socket, &["context", "active"])["global"], true);
            assert_eq!(query(&socket, &["context", "check"])["valid"], true);
            std::fs::write(
                config.join("context.toml"),
                "app_id = 'org.example.Editor'\nbuttons = {}\nspeech = {}\n",
            )
            .unwrap();
            assert_eq!(
                query(&socket, &["context", "reload"])[0]["app_id"],
                "org.example.Editor"
            );
            std::fs::write(config.join("context.toml"), "invalid = '").unwrap();
            assert!(!ctl(&socket, &["context", "check"]).status.success());
            assert!(!ctl(&socket, &["context", "reload"]).status.success());
            assert_eq!(
                query(&socket, &["context", "list"])[0]["app_id"],
                "org.example.Editor"
            );
            assert_eq!(query(&socket, &["plugin", "list"]), json!([]));
            let _desktop_launch = query(&socket, &["launch", "Example Editor"]);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !bin.join("desktop-launched").exists() {
                assert!(Instant::now() < deadline, "desktop application did not launch");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!ctl(&socket, &["launch", "/bin/true"]).status.success());
            assert!(!ctl(&socket, &["launch", "missing.desktop"]).status.success());
            let marker = root.path().join("launched");
            let _command_launch = query(
                &socket,
                &["launch", "--command", "/usr/bin/touch", marker.to_str().unwrap()],
            );
            let launch_deadline = Instant::now() + Duration::from_secs(3);
            while !marker.exists() {
                assert!(Instant::now() < launch_deadline);
                std::thread::sleep(Duration::from_millis(10));
            }
            for words in [
                &["focus", "999"][..],
                &["close", "999"],
                &["close"],
                &["shot", "window"],
                &["plugin", "restart", "org.example.absent"],
            ] {
                assert!(!ctl(&socket, words).status.success());
            }
            let event_path = root.path().join("events.ndjson");
            let event_process = EventStream(
                Command::new(env!("CARGO_BIN_EXE_tehuti"))
                    .args(["ctl", "--json", "--socket"])
                    .arg(&socket)
                    .arg("events")
                    .stdout(std::fs::File::create(&event_path).unwrap())
                    .spawn()
                    .unwrap(),
            );
            let initial = await_events(&event_path, "\"event\":\"state\"");
            assert_eq!(
                serde_json::from_str::<Value>(initial.lines().next().unwrap()).unwrap()["v"],
                1
            );
            // A scale change, unlike a notice, is never replaced by the context watcher's late
            // reload of the invalid file written above.
            let _stream_scale_up = query(&socket, &["display", "scale", "2"]);
            let changed = await_events(&event_path, "\"scale\":2.0");
            let _stream_scale_restore = query(&socket, &["display", "scale", "1"]);
            let records: Vec<Value> = changed
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            for pair in records.windows(2) {
                assert_eq!(
                    pair[1]["sequence"].as_u64().unwrap(),
                    pair[0]["sequence"].as_u64().unwrap() + 1
                );
            }
            let first = records.first().unwrap();
            assert_eq!(first["event"], "state");
            assert!(
                first["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|event| serde_json::from_value::<tehuti::ctl::Event>(event.clone()).is_ok())
            );
            assert!(
                records.len() >= 2,
                "a scale change should arrive as its own event"
            );
            assert!(records[1..].iter().all(|record| {
                record["event"] != "state"
                    && record["event"] == record["data"]["kind"]
                    && serde_json::from_value::<tehuti::ctl::Event>(record["data"].clone()).is_ok()
            }));
            drop(event_process);
            malformed_requests_do_not_block(&socket);
            let _restart = query(&socket, &["session", "restart"]);
        });
        let _stopped = drive(&driver, &["stop"]);
        if let Err(panic) = checked {
            std::panic::resume_unwind(panic);
        }
    }

    fn malformed_requests_do_not_block(socket: &Path) {
        let _idle = UnixStream::connect(socket).unwrap();
        for request in [
            b"{\"v\":2,\"command\":{\"name\":\"status\"}}\n".as_slice(),
            b"{\"v\":1,\"command\":{\"name\":\"key\",\"key\":\"A\"}}\n",
            b"{\"v\":1,\"command\":{\"name\":\"status\",\"secret\":\"hidden\"}}\n",
        ] {
            let mut stream = UnixStream::connect(socket).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            stream.write_all(request).unwrap();
            let mut reply = String::new();
            let _read = stream.read_to_string(&mut reply).unwrap();
            assert!(
                serde_json::from_str::<Value>(&reply)
                    .unwrap()
                    .get("error")
                    .is_some()
            );
            assert!(!reply.contains("hidden"));
        }
        let _status = query(socket, &["status"]);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one integration scenario owns the isolated session and its cleanup"
    )]
    fn pad_input_is_streamed_and_keyboard_input_yields_only_a_summary() {
        let directory = tempfile::tempdir().unwrap();
        let display =
            smithay::reexports::wayland_server::Display::<tehuti::state::Compositor>::new().unwrap();
        let mut compositor = tehuti::state::Compositor::new(&display.handle()).unwrap();
        let mut driver =
            tehuti::driver::Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let initial = compositor
            .control(tehuti::ctl::Command::Events, directory.path())
            .unwrap()
            .ready()
            .unwrap();
        let _pad_button = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Press {
                    button: tehuti_protocol::ButtonName::South,
                },
            )
            .unwrap();
        let _stick_sample = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Stick {
                    left: (500, -500),
                    right: (-500, 500),
                },
            )
            .unwrap();
        let outside = compositor
            .control(tehuti::ctl::Command::Events, directory.path())
            .unwrap()
            .ready()
            .unwrap();
        let outside_events = outside.as_array().unwrap();
        assert_eq!(outside_events.len(), initial.as_array().unwrap().len() + 3);
        assert_eq!(outside_events[outside_events.len() - 3]["kind"], "button");
        assert_eq!(outside_events[outside_events.len() - 2]["kind"], "button");
        assert_eq!(outside_events[outside_events.len() - 1]["kind"], "sticks");
        let _keyboard_open = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Say {
                    text: "keyboard".into(),
                },
            )
            .unwrap();
        assert!(compositor.on_screen_keyboard().is_open());
        let opened = compositor
            .control(tehuti::ctl::Command::Events, directory.path())
            .unwrap()
            .ready()
            .unwrap();
        for button in [
            tehuti_protocol::ButtonName::DpadRight,
            tehuti_protocol::ButtonName::South,
        ] {
            let _keyboard_button = driver
                .execute(&mut compositor, tehuti::driver::Request::Press { button })
                .unwrap();
        }
        for _ in 0..2 {
            let _layer = driver
                .execute(
                    &mut compositor,
                    tehuti::driver::Request::Press {
                        button: tehuti_protocol::ButtonName::LeftStick,
                    },
                )
                .unwrap();
        }
        let _rest = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Stick {
                    left: (0, 0),
                    right: (0, 0),
                },
            )
            .unwrap();
        let _word = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Stick {
                    left: (-1000, 0),
                    right: (0, 0),
                },
            )
            .unwrap();
        let _delete_word = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Press {
                    button: tehuti_protocol::ButtonName::West,
                },
            )
            .unwrap();
        let _text_entry = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Text {
                    text: "private test text".into(),
                },
            )
            .unwrap();
        assert_eq!(
            compositor
                .control(tehuti::ctl::Command::Events, directory.path())
                .unwrap()
                .ready()
                .unwrap(),
            opened
        );
        let _close = driver
            .execute(
                &mut compositor,
                tehuti::driver::Request::Press {
                    button: tehuti_protocol::ButtonName::East,
                },
            )
            .unwrap();
        assert!(!compositor.on_screen_keyboard().is_open());
        let closed = compositor
            .control(tehuti::ctl::Command::Events, directory.path())
            .unwrap()
            .ready()
            .unwrap();
        let closed_events = closed.as_array().unwrap();
        assert_eq!(closed_events.len(), opened.as_array().unwrap().len() + 1);
        assert_eq!(
            closed_events.last().unwrap(),
            &json!({
                "kind": "keyboard_summary", "sequence": 4,
                "inputs": {"letters": 11, "capitals": 0, "symbols": 2},
                "character_edits": 1, "word_edits": 1,
            })
        );
        assert!(!closed.to_string().contains("private test text"));
        for kind in ["key", "text", "speech"] {
            assert!(serde_json::from_value::<tehuti::ctl::Event>(json!({"kind": kind})).is_err());
        }
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn headless_session_answers_control_without_a_host_display() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("contexts");
        std::fs::create_dir(&config).unwrap();
        let mut session = EventStream(
            Command::new(env!("CARGO_BIN_EXE_tehuti"))
                .arg("--test-driver")
                .arg(&config)
                .env("XDG_RUNTIME_DIR", root.path())
                .env("XDG_CONFIG_HOME", root.path().join("config"))
                .env("XDG_DATA_HOME", root.path().join("data"))
                .env("XDG_STATE_HOME", root.path().join("state"))
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("DISPLAY")
                .env_remove("TEHUTI_SAY")
                .env_remove("TEHUTI_SPEECH_SIDECAR")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let socket = root.path().join("tehuti-control/ctl");
        let deadline = Instant::now().checked_add(Duration::from_secs(5)).unwrap();
        while !socket.exists() {
            assert!(session.0.try_wait().unwrap().is_none(), "headless session exited");
            assert!(Instant::now() < deadline, "headless session did not bind control");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(query(&socket, &["status"])["pid"], session.0.id());
        assert!(query(&socket, &["outputs"])[0]["mode"]["width"].as_i64().unwrap() > 0);
    }

    #[test]
    fn help_is_available_at_every_command_without_a_session() {
        for command in [
            "status",
            "windows",
            "workspaces",
            "outputs",
            "events",
            "events --snapshot",
            "layout",
            "focus",
            "close",
            "launch",
            "notice",
            "display mode",
            "display scale",
            "shot",
            "context list",
            "context active",
            "context reload",
            "context check",
            "plugin list",
            "plugin restart",
            "session restart",
            "volume",
            "record",
            "brightness",
            "settings",
            "update",
            "help-overlay",
            "toggle",
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut words: Vec<_> = command.split_whitespace().collect();
            words.push("--help");
            assert!(
                ctl(&root.path().join("absent"), &words).status.success(),
                "{command}"
            );
        }
        for (command, issue) in [
            ("audio", "918"),
            ("update", "923"),
            ("help-overlay", "924"),
            ("toggle", "925"),
        ] {
            let words = vec![command.to_owned()];
            assert!(tehuti::ctl_cli::parse(&words).unwrap_err().contains(issue));
        }
    }
}

#[cfg(test)]
#[path = "recording_client/mod.rs"]
mod recording_client;

#[cfg(test)]
mod windows {
    use super::recording_client::Client;
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        driver::{Driver, Request},
        state::Compositor,
    };

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn invoke(
        server: &mut tehuti::ctl::Server,
        compositor: &mut Compositor,
        directory: &std::path::Path,
        words: &[&str],
    ) -> serde_json::Value {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_tehuti"))
            .args(["ctl", "--json", "--socket"])
            .arg(directory.join("control/ctl"))
            .current_dir(directory)
            .args(words)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now()
            .checked_add(core::time::Duration::from_secs(5))
            .unwrap();
        while child.try_wait().unwrap().is_none() && std::time::Instant::now() < deadline {
            server.poll(|command| compositor.control(command, directory));
            std::thread::sleep(core::time::Duration::from_millis(1));
        }
        let _killed = child.kill();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{words:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn open_keyboard(driver: &mut Driver, compositor: &mut Compositor) {
        let _opened = driver
            .execute(
                compositor,
                Request::Say {
                    text: "keyboard".into(),
                },
            )
            .unwrap();
        assert!(compositor.on_screen_keyboard().is_open());
    }

    fn keyboard_summaries(
        compositor: &mut Compositor,
        directory: &std::path::Path,
    ) -> Vec<serde_json::Value> {
        compositor
            .control(tehuti::ctl::Command::Events, directory)
            .unwrap()
            .ready()
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "keyboard_summary")
            .cloned()
            .collect()
    }

    fn keyboard_summary_on_hide(hide: impl FnOnce(&mut Compositor, &std::path::Path)) {
        let directory = tempfile::tempdir().unwrap();
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let client = Client::new(&display, false);
        client.paint(&mut display, &mut compositor, [10, 20, 30, 255]);
        open_keyboard(&mut driver, &mut compositor);
        let _typed = driver
            .execute(
                &mut compositor,
                Request::Press {
                    button: tehuti_protocol::ButtonName::South,
                },
            )
            .unwrap();
        hide(&mut compositor, directory.path());
        assert!(!compositor.on_screen_keyboard().is_open());
        assert_eq!(compositor.on_screen_keyboard().edit_counts(), (0, 0));
        let first = keyboard_summaries(&mut compositor, directory.path());
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["character_edits"], 1);
        assert_eq!(first[0]["word_edits"], 0);
        assert_eq!(first[0]["inputs"]["letters"], 2);
        open_keyboard(&mut driver, &mut compositor);
        let _closed = driver
            .execute(
                &mut compositor,
                Request::Press {
                    button: tehuti_protocol::ButtonName::East,
                },
            )
            .unwrap();
        let both = keyboard_summaries(&mut compositor, directory.path());
        assert_eq!(both.len(), 2);
        assert_eq!(both[1]["character_edits"], 0);
        assert_eq!(both[1]["word_edits"], 0);
        assert_eq!(both[1]["inputs"]["letters"], 1);
        let _tick = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 100 })
            .unwrap();
        assert_eq!(keyboard_summaries(&mut compositor, directory.path()), both);
        client.finish();
    }

    #[test]
    fn focus_loss_emits_one_keyboard_summary_and_resets_counts() {
        keyboard_summary_on_hide(|compositor, _| {
            compositor.handle(&tehuti_protocol::Event::Focus {
                app_id: None,
                title: String::new(),
            });
        });
    }

    #[test]
    fn window_close_emits_one_keyboard_summary_and_resets_counts() {
        keyboard_summary_on_hide(|compositor, directory| {
            let _closed = compositor
                .control(tehuti::ctl::Command::Close { identity: None }, directory)
                .unwrap();
        });
    }

    #[test]
    fn session_end_emits_one_keyboard_summary_and_resets_counts() {
        keyboard_summary_on_hide(|compositor, directory| {
            let _ended = compositor
                .control(tehuti::ctl::Command::SessionRestart, directory)
                .unwrap();
        });
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one integration scenario owns the isolated session and its cleanup"
    )]
    fn window_ids_support_focus_layout_capture_and_close() {
        let directory = tempfile::tempdir().unwrap();
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let first = Client::new(&display, false);
        first.paint(&mut display, &mut compositor, [10, 20, 30, 255]);
        let second = Client::new(&display, false);
        second.paint(&mut display, &mut compositor, [30, 20, 10, 255]);
        let scene = driver.execute(&mut compositor, Request::Scene).unwrap();
        let identity = scene["windows"][0]["id"].as_u64().unwrap();
        let mut server = tehuti::ctl::Server::bind(directory.path().join("control/ctl")).unwrap();
        let windows = invoke(&mut server, &mut compositor, directory.path(), &["windows"]);
        assert!(
            windows["ok"]
                .as_array()
                .unwrap()
                .iter()
                .all(|window| window["app_id"] == "org.example.Game")
        );
        let _focused = invoke(
            &mut server,
            &mut compositor,
            directory.path(),
            &["focus", &identity.to_string()],
        );
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["focus"],
            identity
        );
        let _layout = invoke(
            &mut server,
            &mut compositor,
            directory.path(),
            &["layout", "toggle-fullscreen"],
        );
        let status = invoke(&mut server, &mut compositor, directory.path(), &["status"]);
        assert_eq!(status["ok"]["id"], identity);
        assert_eq!(status["ok"]["focused"], true);
        assert!(status["ok"].get("focus").is_none());
        let path = directory.path().join("window.png");
        let _capture = invoke(
            &mut server,
            &mut compositor,
            directory.path(),
            &["shot", "window", "window.png"],
        );
        assert!(image::image_dimensions(path).unwrap().0 > 0);
        let closed_window = invoke(
            &mut server,
            &mut compositor,
            directory.path(),
            &["close", &identity.to_string()],
        );
        assert!(closed_window.get("ok").is_some());
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["focus"],
            identity
        );
        first.finish();
        let _first_disconnect = display.dispatch_clients(&mut compositor).unwrap();
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["windows"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let closed_focused = invoke(&mut server, &mut compositor, directory.path(), &["close"]);
        assert!(closed_focused.get("ok").is_some());
        second.finish();
        let _second_disconnect = display.dispatch_clients(&mut compositor).unwrap();
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["windows"],
            serde_json::json!([])
        );
    }

    #[derive(Debug)]
    struct StreamChild(std::process::Child);

    impl Drop for StreamChild {
        fn drop(&mut self) {
            let _killed = self.0.kill();
            let _waited = self.0.wait();
        }
    }

    mod lifecycle_client {
        use core::time::Duration;
        use std::{
            io::Write,
            os::{fd::AsFd, unix::net::UnixStream},
            path::Path,
            sync::{Arc, mpsc},
            thread,
            time::Instant,
        };

        use smithay::reexports::wayland_server::Display;
        use tehuti::state::{ClientState, Compositor};
        use wayland_client::{
            Connection, Dispatch, QueueHandle, delegate_noop,
            globals::{GlobalListContents, registry_queue_init},
            protocol::{
                wl_buffer::WlBuffer,
                wl_compositor::WlCompositor,
                wl_output::WlOutput,
                wl_registry::WlRegistry,
                wl_shm::{self, WlShm},
                wl_shm_pool::WlShmPool,
                wl_surface::WlSurface,
            },
        };
        use wayland_protocols::xdg::shell::client::{
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::{self, XdgToplevel},
            xdg_wm_base::{self, XdgWmBase},
        };

        #[derive(Default)]
        struct App {
            configures: Vec<(i32, i32)>,
            acked: usize,
        }

        impl Dispatch<WlRegistry, GlobalListContents> for App {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: <WlRegistry as wayland_client::Proxy>::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        impl Dispatch<XdgWmBase, ()> for App {
            fn event(
                _: &mut Self,
                wm_base: &XdgWmBase,
                event: xdg_wm_base::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_wm_base::Event::Ping { serial } = event {
                    wm_base.pong(serial);
                }
            }
        }
        impl Dispatch<XdgSurface, ()> for App {
            fn event(
                app: &mut Self,
                surface: &XdgSurface,
                event: xdg_surface::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_surface::Event::Configure { serial } = event {
                    surface.ack_configure(serial);
                    app.acked = app.acked.saturating_add(1);
                }
            }
        }
        impl Dispatch<XdgToplevel, ()> for App {
            fn event(
                app: &mut Self,
                _: &XdgToplevel,
                event: xdg_toplevel::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_toplevel::Event::Configure { width, height, .. } = event {
                    app.configures.push((width, height));
                }
            }
        }
        delegate_noop!(App: ignore WlSurface);
        delegate_noop!(App: ignore WlCompositor);
        delegate_noop!(App: ignore WlOutput);
        delegate_noop!(App: ignore WlShm);
        delegate_noop!(App: ignore WlShmPool);
        delegate_noop!(App: ignore WlBuffer);

        fn draw(shm: &WlShm, surface: &WlSurface, handle: &QueueHandle<App>, size: (i32, i32)) {
            let (width, height) = (size.0.max(1), size.1.max(1));
            let bytes = width.saturating_mul(height).saturating_mul(4);
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(&vec![0x80; usize::try_from(bytes).unwrap()])
                .unwrap();
            let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
            let buffer = pool.create_buffer(
                0,
                width,
                height,
                width.saturating_mul(4),
                wl_shm::Format::Argb8888,
                handle,
                (),
            );
            surface.attach(Some(&buffer), 0, 0);
            surface.damage_buffer(0, 0, width, height);
            surface.commit();
        }

        enum Step {
            DrawConfigured,
            DrawCurrent,
            Unmap,
        }

        #[derive(Debug)]
        pub(super) struct LifecycleClient {
            commands: mpsc::Sender<Step>,
            replies: mpsc::Receiver<(i32, i32)>,
            thread: thread::JoinHandle<()>,
        }

        impl LifecycleClient {
            pub(super) fn connect(display: &Display<Compositor>, app_id: &str, title: &str) -> Self {
                let (server, stream) = UnixStream::pair().unwrap();
                let _client = display
                    .handle()
                    .insert_client(server, Arc::new(ClientState::default()))
                    .unwrap();
                let (commands, receive) = mpsc::channel();
                let (reply, replies) = mpsc::channel();
                let app_id = app_id.to_owned();
                let title = title.to_owned();
                let thread = thread::spawn(move || run_client(stream, app_id, title, &receive, &reply));
                Self {
                    commands,
                    replies,
                    thread,
                }
            }

            pub(super) fn await_mapped(
                &self,
                display: &mut Display<Compositor>,
                compositor: &mut Compositor,
                server: &mut tehuti::ctl::Server,
                directory: &Path,
            ) -> (i32, i32) {
                self.pump(display, compositor, server, directory)
            }

            pub(super) fn draw_configured(
                &self,
                display: &mut Display<Compositor>,
                compositor: &mut Compositor,
                server: &mut tehuti::ctl::Server,
                directory: &Path,
            ) -> (i32, i32) {
                self.commands.send(Step::DrawConfigured).unwrap();
                self.pump(display, compositor, server, directory)
            }

            pub(super) fn draw_current(
                &self,
                display: &mut Display<Compositor>,
                compositor: &mut Compositor,
                server: &mut tehuti::ctl::Server,
                directory: &Path,
            ) -> (i32, i32) {
                self.commands.send(Step::DrawCurrent).unwrap();
                self.pump(display, compositor, server, directory)
            }

            pub(super) fn unmap(
                self,
                display: &mut Display<Compositor>,
                compositor: &mut Compositor,
                server: &mut tehuti::ctl::Server,
                directory: &Path,
            ) {
                self.commands.send(Step::Unmap).unwrap();
                let _unmapped = self.pump(display, compositor, server, directory);
                drop(self.commands);
                self.thread.join().unwrap();
            }

            fn pump(
                &self,
                display: &mut Display<Compositor>,
                compositor: &mut Compositor,
                server: &mut tehuti::ctl::Server,
                directory: &Path,
            ) -> (i32, i32) {
                let started = Instant::now();
                loop {
                    let _events = display.dispatch_clients(compositor).unwrap();
                    display.flush_clients().unwrap();
                    server.poll(|command| compositor.control(command, directory));
                    if let Ok(size) = self.replies.try_recv() {
                        compositor.space.refresh();
                        return size;
                    }
                    assert!(started.elapsed() < Duration::from_secs(5), "client timed out");
                    thread::sleep(Duration::from_millis(1));
                }
            }
        }

        fn run_client(
            stream: UnixStream,
            app_id: String,
            title: String,
            receive: &mpsc::Receiver<Step>,
            reply: &mpsc::Sender<(i32, i32)>,
        ) {
            let connection = Connection::from_socket(stream).unwrap();
            let (globals, mut queue) = registry_queue_init::<App>(&connection).unwrap();
            let handle = queue.handle();
            let compositor: WlCompositor = globals.bind(&handle, 1..=4, ()).unwrap();
            let wm_base: XdgWmBase = globals.bind(&handle, 2..=6, ()).unwrap();
            let shm: WlShm = globals.bind(&handle, 1..=1, ()).unwrap();
            let surface = compositor.create_surface(&handle, ());
            let xdg = wm_base.get_xdg_surface(&surface, &handle, ());
            let toplevel = xdg.get_toplevel(&handle, ());
            toplevel.set_app_id(app_id);
            toplevel.set_title(title);
            surface.commit();
            let mut app = App::default();
            while app.acked == 0 {
                let _initial_events = queue.roundtrip(&mut app).unwrap();
            }
            let mut drawn_configure = app.acked;
            let initial = *app.configures.last().unwrap();
            draw(&shm, &surface, &handle, initial);
            let _mapped = queue.roundtrip(&mut app).unwrap();
            reply.send(initial).unwrap();
            for step in receive {
                match step {
                    Step::DrawConfigured => {
                        let target = drawn_configure.saturating_add(1);
                        while app.acked < target {
                            let _configure = queue.roundtrip(&mut app).unwrap();
                        }
                        drawn_configure = app.acked;
                        let size = *app.configures.last().unwrap();
                        draw(&shm, &surface, &handle, size);
                        let _resized = queue.roundtrip(&mut app).unwrap();
                        reply.send(size).unwrap();
                    }
                    Step::DrawCurrent => {
                        let size = *app.configures.last().unwrap();
                        draw(&shm, &surface, &handle, size);
                        let _current = queue.roundtrip(&mut app).unwrap();
                        reply.send(size).unwrap();
                    }
                    Step::Unmap => {
                        toplevel.destroy();
                        xdg.destroy();
                        surface.destroy();
                        let _destroyed = queue.roundtrip(&mut app).unwrap();
                        reply.send((0, 0)).unwrap();
                        break;
                    }
                }
            }
        }
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn spawn_stream(socket: &std::path::Path, args: &[&str], path: &std::path::Path) -> StreamChild {
        StreamChild(
            std::process::Command::new(env!("CARGO_BIN_EXE_tehuti"))
                .args(["ctl", "--json", "--socket"])
                .arg(socket)
                .args(args)
                .stdout(std::fs::File::create(path).unwrap())
                .spawn()
                .unwrap(),
        )
    }

    fn await_stream(
        path: &std::path::Path,
        needle: &str,
        display: &mut Display<Compositor>,
        compositor: &mut Compositor,
        server: &mut tehuti::ctl::Server,
        directory: &std::path::Path,
    ) -> String {
        let deadline = std::time::Instant::now()
            .checked_add(core::time::Duration::from_secs(5))
            .unwrap();
        loop {
            let _events = display.dispatch_clients(compositor).unwrap();
            display.flush_clients().unwrap();
            server.poll(|command| compositor.control(command, directory));
            let text = std::fs::read_to_string(path).unwrap();
            if text.ends_with('\n') && text.contains(needle) {
                return text;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "event stream did not produce {needle}; got: {text}"
            );
            std::thread::sleep(core::time::Duration::from_millis(5));
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one integration scenario drives map, resize and unmap through live streams"
    )]
    fn window_events_report_map_configure_commit_resize_and_unmap_in_order() {
        let directory = tempfile::tempdir().unwrap();
        let mut display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let socket = directory.path().join("control/ctl");
        let mut server = tehuti::ctl::Server::bind(socket.clone()).unwrap();
        let events_path = directory.path().join("events.ndjson");
        let snapshot_path = directory.path().join("snapshot.ndjson");
        let events_child = spawn_stream(&socket, &["events"], &events_path);
        let snapshot_child = spawn_stream(&socket, &["events", "--snapshot"], &snapshot_path);
        let _initial = await_stream(
            &events_path,
            "\"event\":\"state\"",
            &mut display,
            &mut compositor,
            &mut server,
            directory.path(),
        );
        let _initial_snapshot = await_stream(
            &snapshot_path,
            "\"event\":\"state\"",
            &mut display,
            &mut compositor,
            &mut server,
            directory.path(),
        );
        let client = lifecycle_client::LifecycleClient::connect(
            &display,
            "org.example.WindowEvents",
            "Lifecycle Test",
        );
        let initial_size = client.await_mapped(&mut display, &mut compositor, &mut server, directory.path());
        assert!(initial_size.0 > 0 && initial_size.1 > 0);
        let _fullscreen = compositor
            .control(
                tehuti::ctl::Command::Layout {
                    action: tehuti_protocol::LayoutAction::ToggleFullscreen,
                },
                directory.path(),
            )
            .unwrap();
        let resized_size =
            client.draw_configured(&mut display, &mut compositor, &mut server, directory.path());
        assert_ne!(resized_size, initial_size);
        let repeated_size = client.draw_current(&mut display, &mut compositor, &mut server, directory.path());
        assert_eq!(repeated_size, resized_size);
        client.unmap(&mut display, &mut compositor, &mut server, directory.path());
        let events_text = await_stream(
            &events_path,
            "\"event\":\"window_removed\"",
            &mut display,
            &mut compositor,
            &mut server,
            directory.path(),
        );
        let snapshot_text = await_stream(
            &snapshot_path,
            "\"sequence\":1",
            &mut display,
            &mut compositor,
            &mut server,
            directory.path(),
        );
        drop(events_child);
        drop(snapshot_child);
        let records: Vec<serde_json::Value> = events_text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records[0]["v"], 1);
        assert_eq!(records[0]["event"], "state");
        assert_eq!(records[0]["sequence"], 0);
        for pair in records.windows(2) {
            assert_eq!(
                pair[1]["sequence"].as_u64().unwrap(),
                pair[0]["sequence"].as_u64().unwrap().saturating_add(1)
            );
        }
        for record in &records[1..] {
            assert_eq!(record["v"], 1);
            assert_ne!(record["event"], "state");
            assert_eq!(record["event"], record["data"]["kind"]);
            assert!(serde_json::from_value::<tehuti::ctl::Event>(record["data"].clone()).is_ok());
        }
        let window_events: Vec<&serde_json::Value> = records[1..]
            .iter()
            .filter(|record| {
                matches!(
                    record["event"].as_str(),
                    Some("window_added" | "window_configured" | "window_committed" | "window_removed")
                )
            })
            .collect();
        assert_eq!(window_events.len(), 6, "window events: {window_events:?}");
        let window_id = window_events[0]["data"]["id"].as_u64().unwrap();
        let kinds: Vec<&str> = window_events
            .iter()
            .map(|record| record["event"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            vec![
                "window_added",
                "window_configured",
                "window_committed",
                "window_configured",
                "window_committed",
                "window_removed",
            ]
        );
        assert_eq!(window_events[0]["data"]["app_id"], "org.example.WindowEvents");
        assert_eq!(window_events[0]["data"]["title"], "Lifecycle Test");
        assert_eq!(
            window_events[1]["data"]["size"],
            serde_json::json!({"width": initial_size.0, "height": initial_size.1})
        );
        assert_eq!(
            window_events[2]["data"]["size"],
            serde_json::json!({"width": initial_size.0, "height": initial_size.1})
        );
        assert_eq!(
            window_events[3]["data"]["size"],
            serde_json::json!({"width": resized_size.0, "height": resized_size.1})
        );
        assert_eq!(
            window_events[4]["data"]["size"],
            serde_json::json!({"width": resized_size.0, "height": resized_size.1})
        );
        assert_eq!(window_events[5]["data"]["id"], window_id);
        assert_eq!(window_events[5]["data"]["app_id"], "org.example.WindowEvents");
        assert_eq!(window_events[5]["data"]["title"], "Lifecycle Test");
        for event in &window_events {
            assert_eq!(event["data"]["id"], window_id);
        }
        let snapshots: Vec<serde_json::Value> = snapshot_text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(snapshots.len() >= 2);
        assert!(snapshots.iter().all(|record| {
            record["v"] == 1
                && record["event"] == "state"
                && record["data"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|event| serde_json::from_value::<tehuti::ctl::Event>(event.clone()).is_ok())
        }));
    }
}

#[cfg(test)]
mod credentials {
    use core::time::Duration;
    use std::{os::unix::fs::PermissionsExt, process::Command, time::Instant};

    #[test]
    #[expect(clippy::print_stderr, reason = "a skipped run says why it proved nothing")]
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn a_different_uid_is_rejected_even_with_filesystem_access() {
        // Unprivileged sandboxes, such as a FoundryKit run, cannot switch users; CI can.
        if !Command::new("sudo")
            .args(["-n", "-u", "nobody", "true"])
            .status()
            .is_ok_and(|status| status.success())
        {
            eprintln!("skipped: sudo -n -u nobody is unavailable, so no other uid can connect");
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let private = directory.path().join("control");
        let path = private.join("ctl");
        let mut server = tehuti::ctl::Server::bind(path.clone()).unwrap();
        for (accessible, mode) in [
            (directory.path(), 0o755),
            (private.as_path(), 0o755),
            (path.as_path(), 0o666),
        ] {
            std::fs::set_permissions(accessible, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let script = r#"import os,socket,sys
assert os.getuid() != int(sys.argv[2])
stream=socket.socket(socket.AF_UNIX)
stream.settimeout(3)
stream.connect(sys.argv[1])
try:
    stream.sendall(b'{"v":1,"command":{"name":"status"}}\n')
    data=stream.recv(1024)
except (ConnectionResetError,BrokenPipeError):
    data=b''
assert data == b'', data
"#;
        let mut child = Command::new("sudo")
            .args(["-n", "-u", "nobody", "python3", "-c", script])
            .arg(&path)
            .arg(rustix::process::getuid().as_raw().to_string())
            .spawn()
            .unwrap();
        let deadline = Instant::now().checked_add(Duration::from_secs(5)).unwrap();
        let mut called = false;
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            server.poll(|_| {
                called = true;
                Ok(tehuti::ctl::Response::Ready(serde_json::json!({})))
            });
            std::thread::sleep(Duration::from_millis(1));
        }
        let _killed = child.kill();
        assert!(child.wait().unwrap().success());
        assert!(!called, "foreign uid must never reach command dispatch");
    }
}
