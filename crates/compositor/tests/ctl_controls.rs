use serde_json::json;
use tests::isolated;

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_volume_reads_sets_and_mutes() {
    isolated(|session| {
        let audible = json!({"volume":40, "muted":false});
        let muted = json!({"volume":40, "muted":true});
        assert_eq!(session.query(&["volume", "40"]), audible);
        assert_eq!(session.query(&["volume"]), audible);
        assert_eq!(session.query(&["volume", "mute"]), muted);
        assert_eq!(session.query(&["volume"]), muted);
        assert_eq!(session.query(&["volume", "unmute"]), audible);
        assert_eq!(session.query(&["volume"]), audible);
        assert_eq!(session.query(&["volume", "100"])["volume"], 100);
        assert_eq!(session.query(&["volume", "0"])["volume"], 0);
        assert_eq!(session.query(&["volume", "40"]), audible);
        session.error(&["volume", "101"], "usage");
        assert_eq!(session.run(&["volume", "101"]).status.code(), Some(2));
        assert_eq!(session.query(&["volume"]), audible);
        session
            .desktop
            .set_volume_backend(tehuti::volume::Backend::with_command(|_| Err("no sink".into())).unwrap());
        session.error(&["volume"], "no sink");
        session.error(&["volume", "40"], "no sink");
        session.error(&["volume", "mute"], "no sink");
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_brightness_reads_and_sets_or_reports_no_control() {
    isolated(|session| {
        assert_eq!(session.query(&["brightness"])["brightness"], 55);
        assert_eq!(session.query(&["brightness", "75"])["brightness"], 75);
        assert_eq!(session.query(&["brightness"])["brightness"], 75);
        session.error(&["brightness", "101"], "usage");
        assert_eq!(session.query(&["brightness", "0"])["brightness"], 1);
        assert_eq!(session.query(&["brightness"])["brightness"], 1);
        std::fs::remove_file(session.root.join("lights/panel/max_brightness")).unwrap();
        session.error(&["brightness"], "no backlight device");
        session.error(&["brightness", "60"], "no backlight device");
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_record_starts_stops_and_reports() {
    isolated(|session| {
        let status = &["record", "status"];
        assert_eq!(session.query(status)["recording"], false);
        assert_eq!(session.query(&["record", "start"])["recording"], true);
        assert_eq!(session.query(status)["recording"], true);
        session.error(&["record", "start"], "already recording");
        assert_eq!(session.query(status)["recording"], true);
        assert_eq!(session.scene()["recording"], true);
        assert_eq!(
            std::fs::read_dir(session.root.join("Videos/Recordings"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(session.query(&["record", "stop"])["recording"], false);
        assert_eq!(session.query(status)["recording"], false);
        assert_eq!(session.scene()["recording"], false);
        assert_eq!(session.query(&["record", "stop"])["recording"], false);
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_settings_opens_and_closes() {
    isolated(|session| {
        for (action, open) in [("open", true), ("open", true), ("close", false), ("close", false)] {
            assert_eq!(session.query(&["settings", action])["open"], open);
            assert_eq!(session.scene()["overlays"]["settings"], open);
        }
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_new_commands_print_help_and_json() {
    isolated(|session| {
        for (words, syntax) in [
            (&["volume"][..], "volume [PCT|mute|unmute]"),
            (&["brightness"], "brightness [PCT]"),
            (&["record", "status"], "record start|stop|status"),
            (&["settings", "close"], "settings open|close"),
        ] {
            let help = session.run(&[words[0], "--help"]);
            assert!(help.status.success());
            assert!(String::from_utf8_lossy(&help.stdout).contains(syntax));
            assert!(session.query(words).is_object());
        }
    });
}

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use serde_json::Value;
    use smithay::reexports::wayland_server::Display;
    use std::{
        fs, io,
        path::PathBuf,
        process::{Command, Output, Stdio},
        rc::Rc,
        time::Instant,
    };
    use tehuti::{
        backend::Backend,
        brightness,
        ctl::Server,
        driver::{Driver, Request},
        recording_encoder::{Runtime, Sink},
        state::Compositor,
        volume,
    };

    #[derive(Debug)]
    struct Recorder;

    impl Runtime for Recorder {
        fn now(&self) -> Duration {
            Duration::ZERO
        }
        fn audio_sources(&self, _: &tehuti_core::dispatch::MicrophoneChoice) -> io::Result<Vec<String>> {
            Ok(vec!["monitor".into()])
        }
        fn spawn(&self, _: &Command) -> io::Result<Box<dyn Sink>> {
            Ok(Box::new(Self))
        }
    }

    impl io::Write for Recorder {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Sink for Recorder {
        fn finish(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn audio() -> volume::Backend {
        let mut level = 25u8;
        let mut muted = false;
        volume::Backend::with_command(move |args| {
            match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                ["get-volume", "@DEFAULT_AUDIO_SINK@"] => Ok(format!(
                    "Volume: {}.{:02}{}",
                    level / 100,
                    level % 100,
                    if muted { " [MUTED]" } else { "" }
                )),
                ["set-volume", "@DEFAULT_AUDIO_SINK@", value] => {
                    level = value.strip_suffix('%').unwrap().parse().unwrap();
                    Ok(String::new())
                }
                ["set-mute", "@DEFAULT_AUDIO_SINK@", mode] => {
                    muted = *mode == "1";
                    Ok(String::new())
                }
                _ => Err("unknown audio command".into()),
            }
        })
        .unwrap()
    }

    #[expect(
        clippy::redundant_pub_crate,
        reason = "only the top-level acceptance tests share this fixture"
    )]
    pub(super) struct Session {
        pub(super) desktop: Compositor,
        pub(super) root: PathBuf,
        server: Server,
        driver: Driver,
    }

    #[expect(
        clippy::redundant_pub_crate,
        reason = "only the top-level acceptance tests share this fixture"
    )]
    pub(super) fn isolated(check: impl FnOnce(&mut Session)) {
        if std::env::var_os("TEHUTI_CTL_CONTROLS_TEST").is_none() {
            let root = tempfile::tempdir().unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("TEHUTI_CTL_CONTROLS_TEST", root.path())
                .env("HOME", root.path())
                .env("XDG_RUNTIME_DIR", root.path())
                .env("XDG_CONFIG_HOME", root.path())
                .env("XDG_DATA_HOME", root.path())
                .env("XKB_DEFAULT_LAYOUT", "us")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let path = PathBuf::from(std::env::var_os("TEHUTI_CTL_CONTROLS_TEST").unwrap());
        assert_eq!(path, PathBuf::from(std::env::var_os("HOME").unwrap()));
        let display = Display::<Compositor>::new().unwrap();
        let mut desktop = Compositor::new(&display.handle()).unwrap();
        let capture = Rc::new(core::cell::RefCell::new(()));
        desktop.set_capture_source(&capture, |(), _, _| Ok(image::RgbaImage::new(64, 64)));
        desktop.set_recording_runtime(Rc::new(Recorder));
        desktop.set_volume_backend(audio());
        let panel = path.join("lights/panel");
        fs::create_dir_all(&panel).unwrap();
        fs::write(panel.join("max_brightness"), "100").unwrap();
        fs::write(panel.join("brightness"), "55").unwrap();
        desktop.set_brightness_backend(
            brightness::Backend::with_sysfs_and_ddc(path.join("lights"), |_| {
                Err(brightness::Error::NoDevice)
            })
            .unwrap(),
        );
        let server = Server::bind(path.join("control/ctl")).unwrap();
        let driver = Driver::bind(&path, Backend::Nested).unwrap();
        check(&mut Session {
            desktop,
            root: path,
            server,
            driver,
        });
    }

    impl Session {
        pub(super) fn run(&mut self, words: &[&str]) -> Output {
            let mut child = Command::new(env!("CARGO_BIN_EXE_tehuti"))
                .args(["ctl", "--socket"])
                .arg(self.root.join("control/ctl"))
                .args(words)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(8) {
                self.server
                    .poll(|command| self.desktop.control(command, &self.root));
                std::thread::sleep(Duration::from_millis(1));
            }
            let _killed = child.kill();
            child.wait_with_output().unwrap()
        }

        fn events(&mut self) -> Value {
            self.desktop
                .control(tehuti::ctl::Command::Events, &self.root)
                .unwrap()
                .ready()
                .unwrap()
        }
        fn reply(&mut self, words: &[&str], success: bool) -> Value {
            let output = self.run(&[words, &["--json"]].concat());
            assert_eq!(output.status.success(), success, "{words:?}: {output:?}");
            let object: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(object["v"], 1);
            assert_eq!(object.as_object().unwrap().len(), 2);
            object
        }
        pub(super) fn query(&mut self, words: &[&str]) -> Value {
            self.reply(words, true)["ok"].clone()
        }
        pub(super) fn error(&mut self, words: &[&str], reason: &str) {
            let reply = self.reply(words, false);
            assert!(reply["error"].as_str().unwrap().contains(reason), "{reply}");
        }
        pub(super) fn scene(&mut self) -> Value {
            self.driver.execute(&mut self.desktop, Request::Scene).unwrap()
        }
    }

    #[test]
    fn wire_rejects_out_of_range_percentages() {
        for command in [
            serde_json::json!({"name":"volume","action":{"set":101}}),
            serde_json::json!({"name":"brightness","percent":101}),
        ] {
            assert!(serde_json::from_value::<tehuti::ctl::Command>(command).is_err());
        }
    }

    #[test]
    fn locked_session_and_approval_refuse_control_without_input() {
        use tehuti_core::choice::{Choice, Entry, Outcome};
        isolated(|session| {
            let before = session.events();
            for locked in [true, false] {
                session.server.set_session_locked(locked);
                if !locked {
                    assert_eq!(
                        session.query(&["volume"]),
                        serde_json::json!({"volume":25,"muted":false})
                    );
                    session.desktop.open_choice(Choice::yes_no(
                        "Approve?",
                        Entry::new("Yes"),
                        Entry::new("No"),
                    ));
                }
                for words in [
                    &["settings", "open"][..],
                    &["settings", "close"],
                    &["record", "start"],
                    &["record", "stop"],
                    &["record", "status"],
                    &["volume"],
                    &["volume", "mute"],
                    &["volume", "unmute"],
                    &["volume", "40"],
                    &["brightness"],
                    &["brightness", "25"],
                    &["launch", "--command", "false"],
                ] {
                    session.error(words, if locked { "locked" } else { "approval" });
                }
                assert!(!session.desktop.settings().open);
                assert_eq!(
                    fs::read_to_string(session.root.join("lights/panel/brightness")).unwrap(),
                    "55"
                );
                assert_eq!(session.scene()["recording"], false);
                assert!(session.desktop.adjuster().is_none());
            }
            assert_eq!(session.desktop.choice().unwrap().outcome(), Outcome::Pending);
            assert_eq!(session.events(), before);
            assert!(!session.root.join("Videos").exists());
        });
    }
}
