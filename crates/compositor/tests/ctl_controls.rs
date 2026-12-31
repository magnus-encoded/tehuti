use serde_json::json;
use tests::isolated;

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_volume_toggle_mutes_and_restores() {
    isolated(|session| {
        let audible = json!({"volume":63, "muted":false});
        let muted = json!({"volume":63, "muted":true});
        assert_eq!(session.query(&["volume", "63"]), audible);
        assert_eq!(session.query(&["volume", "toggle"]), muted);
        assert_eq!(session.query(&["volume"]), muted);
        assert_eq!(session.query(&["volume", "toggle"]), audible);
        assert_eq!(session.query(&["volume"]), audible);
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_record_toggle_starts_and_stops() {
    isolated(|session| {
        let toggle = &["record", "toggle"];
        assert_eq!(session.query(&["record", "status"])["recording"], false);
        assert_eq!(session.query(toggle), json!({"recording":true}));
        assert_eq!(session.scene()["recording"], true);
        assert_eq!(session.query(toggle), json!({"recording":false}));
        assert_eq!(session.scene()["recording"], false);
        assert_eq!(
            std::fs::read_dir(session.root.join("Videos/Recordings"))
                .unwrap()
                .count(),
            1
        );
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_audio_inputs_lists_microphones() {
    use tehuti_core::dispatch::MicrophoneChoice;
    isolated(|session| {
        let store = tehuti::input_choice_store::Store::new(session.root.join("tehuti"));
        store.set_disabled_microphones(&["desk".into()]).unwrap();
        store
            .set_microphone(&MicrophoneChoice::Named("usb".into()))
            .unwrap();
        let list = &["audio", "inputs"];
        assert_eq!(
            session.query(list),
            json!({"inputs":[
                {"name":"desk","description":"Desk mic","disabled":true,"chosen":false},
                {"name":"usb","description":"USB mic","disabled":false,"chosen":true}
            ]})
        );
        for choice in [MicrophoneChoice::All, MicrophoneChoice::Auto] {
            store.set_microphone(&choice).unwrap();
            let listed = session.query(list);
            assert_eq!(listed["inputs"][0]["chosen"], false);
            assert_eq!(listed["inputs"][1]["chosen"], false);
        }
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_audio_inputs_reports_a_failed_listing() {
    isolated(|session| {
        let list = &["audio", "inputs"];
        let script = session.root.join("pw-dump");
        std::fs::write(&script, "#!/bin/sh\necho '[]'\nexit 7\n").unwrap();
        session.error(list, "pw-dump: exit status: 7");

        for invalid in ["invalid", "{}"] {
            std::fs::write(&script, format!("#!/bin/sh\necho '{invalid}'\n")).unwrap();
            session.error(list, "pw-dump");
        }

        std::fs::write(&script, "#!/bin/sh\necho '[]'\n").unwrap();
        assert_eq!(session.query(list), json!({"inputs":[]}));

        std::fs::remove_file(script).unwrap();
        session.error(list, "pw-dump");
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn a_failed_program_is_never_an_empty_answer() {
    isolated(|session| {
        let list = &["audio", "inputs"];
        let script = session.root.join("pw-dump");
        for (body, reason) in [
            (
                "echo '[]'; echo offline >&2; echo second >&2; exit 7",
                "pw-dump: exit status: 7: offline",
            ),
            ("echo nonsense", "pw-dump: unreadable reply"),
            ("echo '[42]'", "pw-dump: unreadable reply"),
            ("exec /bin/sleep 60", "pw-dump timed out"),
        ] {
            std::fs::write(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
            session.error(list, reason);
        }
        std::fs::write(&script, "#!/bin/sh\necho '[]'\n").unwrap();
        assert_eq!(session.query(list), json!({"inputs":[]}));
        std::fs::remove_file(script).unwrap();
        session.error(list, "pw-dump not found");
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_toggles_wait_for_an_open_prompt() {
    use tehuti_core::choice::{Choice, Entry};
    isolated(|session| {
        session
            .desktop
            .open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
        let approval = session.desktop.choice().unwrap().clone();
        session.check_toggles_blocked();
        assert_eq!(session.desktop.choice(), Some(&approval));
    });
}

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
fn ctl_update_status_reports_the_releases() {
    isolated(|session| {
        session.fake_updates();
        for action in ["status", "check", "apply", "rollback"] {
            let help = session.run(&["update", action, "--help"]);
            assert!(help.status.success());
            assert!(String::from_utf8_lossy(&help.stdout).contains("update status|check|apply|rollback"));
        }
        assert_eq!(
            session.query(&["update", "status"]),
            json!({
                "installed": null, "previous": null, "available": null, "channel": "prerelease", "running": false
            })
        );
        session.known_releases();
        assert_eq!(
            session.query(&["update", "status"]),
            json!({
                "installed": "v2", "previous": "v1", "available": "v3", "channel": "prerelease", "running": false
            })
        );
        assert!(!session.root.join("calls").exists());
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_update_check_waits_for_the_answer() {
    isolated(|session| {
        session.fake_updates();
        let checked = session.query(&["update", "check"]);
        assert_eq!(
            checked,
            json!({
                "installed": "v2", "previous": null, "available": "v3", "channel": "prerelease", "running": false
            })
        );
        assert_eq!(session.scene()["update"]["available"], "v3");
        assert!(session.desktop.voice_bar().update_marker());
        std::fs::write(session.root.join("fail"), "").unwrap();
        session.error(
            &["update", "check"],
            "check failed: tehuti-update: exit status: 1",
        );
        assert_eq!(session.query(&["update", "status"]), checked);
        assert!(session.desktop.voice_bar().update_marker());
        assert_eq!(
            std::fs::read_to_string(session.root.join("calls")).unwrap(),
            "--check\n--check\n"
        );
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_update_apply_only_opens_the_prompt() {
    use tehuti_protocol::{ButtonName, Event, Text};
    isolated(|session| {
        session.fake_updates();
        session.error(&["update", "apply"], "no update");
        session.error(&["update", "rollback"], "no previous");
        assert!(!session.desktop.settings().open);
        assert!(session.scene()["update_confirmation"].is_null());
        for (action, phrase, expected) in [
            ("apply", "update", "apply\n"),
            ("rollback", "previous version", "apply\n--rollback\n"),
        ] {
            session.known_releases();
            session.desktop.handle(&Event::Speech {
                text: Text::new(phrase.into()).unwrap(),
            });
            session.tap(ButtonName::South);
            let prompt = session.scene()["update_confirmation"].clone();
            let updates = session.desktop.settings().updates.clone();
            assert!(prompt.is_string() || updates.pending.is_some());
            session.tap(ButtonName::East);
            assert_eq!(session.query(&["settings", "close"])["open"], false);

            let before = std::fs::read_to_string(session.root.join("calls")).unwrap_or_default();
            assert_eq!(session.query(&["update", action]), json!({"open":true}));
            assert!(session.desktop.settings().open);
            assert_eq!(session.desktop.settings().updates, updates);
            assert_eq!(session.scene()["update_confirmation"], prompt);
            session.error(&["update", action], "approval");
            assert_eq!(session.query(&["update", "status"])["running"], false);
            assert_eq!(
                std::fs::read_to_string(session.root.join("calls")).unwrap_or_default(),
                before
            );
            session.tap(ButtonName::South);
            assert_eq!(session.query(&["update", "status"])["running"], true);
            session.wait_for_update();
            assert_eq!(
                std::fs::read_to_string(session.root.join("calls")).unwrap(),
                expected
            );
            assert_eq!(session.query(&["settings", "close"])["open"], false);
        }
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_update_waits_for_an_open_prompt() {
    use tehuti_core::choice::{Choice, Entry};
    isolated(|session| {
        session.fake_updates();
        session.known_releases();
        session
            .desktop
            .open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
        let approval = session.desktop.choice().unwrap().clone();
        session.error(&["update", "apply"], "approval");
        session.error(&["update", "rollback"], "approval");
        assert_eq!(session.query(&["update", "status"])["available"], "v3");
        assert_eq!(session.desktop.choice(), Some(&approval));
        assert!(!session.root.join("calls").exists());
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_new_commands_print_help_and_json() {
    isolated(|session| {
        for (group, action) in [("volume", "toggle"), ("record", "toggle"), ("audio", "inputs")] {
            let help = session.run(&[group, action, "--help"]);
            assert!(help.status.success());
            assert!(String::from_utf8_lossy(&help.stdout).contains(&format!("{group} {action}")));
        }
        for (words, syntax) in [
            (&["volume"][..], "volume [PCT|mute|unmute]"),
            (&["brightness"], "brightness [PCT]"),
            (&["record", "status"], "record start|stop|status"),
            (&["settings", "close"], "settings open|close"),
            (&["audio", "outputs"], "audio outputs|set-output ID|next-output"),
            (&["wallpaper", "list"], "wallpaper list|set NAME|next"),
        ] {
            let help = session.run(&[words[0], "--help"]);
            assert!(help.status.success());
            assert!(String::from_utf8_lossy(&help.stdout).contains(syntax));
            assert!(session.query(words).is_object());
        }
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_audio_lists_and_sets_outputs() {
    isolated(|session| {
        let list = &["audio", "outputs"];
        let initial = session.query(list);
        assert_eq!(
            initial,
            json!({"outputs":[
                {"id":42,"name":"Desk","current":true},
                {"id":7,"name":"Headphones","current":false},
                {"id":23,"name":"Monitor","current":false}
            ]})
        );
        let node_id = initial["outputs"][1]["id"].to_string();
        assert_eq!(
            session.query(&["audio", "set-output", &node_id]),
            json!({"id":7,"changed":true})
        );
        let selected = session.query(list);
        assert_eq!(selected["outputs"][0]["current"], false);
        assert_eq!(selected["outputs"][1]["current"], true);
        assert_eq!(selected["outputs"][2]["current"], false);
        session.error(&["audio", "set-output", "99"], "disconnected");
        assert_eq!(session.query(list), selected);
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_next_output_follows_the_chord() {
    isolated(|session| {
        let next = &["audio", "next-output"];
        for node_id in [7, 23, 42] {
            assert_eq!(session.query(next), json!({"id":node_id,"changed":true}));
            let listed = session.query(&["audio", "outputs"]);
            let current: Vec<_> = listed["outputs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| entry["current"].as_bool().unwrap())
                .map(|entry| entry["id"].as_u64().unwrap())
                .collect();
            assert_eq!(current, [node_id]);
        }
        session.desktop.set_volume_backend(
            tehuti::volume::Backend::with_command(|args| {
                if args == ["status"] {
                    Ok("Audio\n  Sinks:\n  * 42. Desk".into())
                } else {
                    Err("unexpected audio change".into())
                }
            })
            .unwrap(),
        );
        assert_eq!(session.query(next), json!({"id":42,"changed":false}));
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_wallpaper_sets_and_saves() {
    isolated(|session| {
        session.map_output();
        let list = &["wallpaper", "list"];
        let initial = session.query(list);
        assert_eq!(initial["wallpapers"][0]["current"], true);
        let name = initial["wallpapers"][2]["name"].as_str().unwrap();
        assert_eq!(name, "Paper Kite");
        assert_eq!(session.query(&["wallpaper", "set", name]), json!({"name":name}));
        session.check_wallpaper(name, 2, 120);
        assert_eq!(session.query(&["wallpaper", "next"])["name"], "Glass Pond");
        session.check_wallpaper("Glass Pond", 3, 200);
        let before = session.query(list);
        session.error(&["wallpaper", "set", "missing"], "unknown wallpaper");
        assert_eq!(session.query(list), before);
        session.check_wallpaper("Glass Pond", 3, 200);
        assert_eq!(session.query(&["wallpaper", "next"])["name"], "Clay Moon");
        session.check_wallpaper("Clay Moon", 0, 40);
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_wallpaper_never_names_or_picks_a_locked_one() {
    isolated(|session| {
        let list = &["wallpaper", "list"];
        let initial = session.query(list);
        assert_eq!(
            initial,
            json!({"wallpapers":[
                {"name":"Clay Moon","current":true,"locked":false},
                {"locked":true},
                {"name":"Paper Kite","current":false,"locked":false},
                {"name":"Glass Pond","current":false,"locked":false}
            ]})
        );
        let denied = session.run(&["wallpaper", "set", "Tin Cloud", "--json"]);
        let absent = session.run(&["wallpaper", "set", "missing", "--json"]);
        assert!(!denied.status.success());
        assert_eq!(denied.status, absent.status);
        assert_eq!(denied.stdout, absent.stdout);
        assert_eq!(denied.stderr, absent.stderr);
        assert_eq!(session.query(list), initial);
        assert!(!session.root.join("tehuti/wallpaper").exists());
        assert_eq!(session.query(&["wallpaper", "next"])["name"], "Paper Kite");
        assert_eq!(session.query(list)["wallpapers"][2]["current"], true);
    });
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "acceptance runs the exact top-level name"
)]
fn ctl_audio_and_wallpaper_wait_for_an_open_prompt() {
    use tehuti_core::choice::{Choice, Entry, Outcome};
    isolated(|session| {
        session
            .desktop
            .open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
        session.check_read_only();
        assert_eq!(session.desktop.choice().unwrap().outcome(), Outcome::Pending);
    });
}

#[cfg(test)]
mod tests {
    use core::{fmt::Write as _, time::Duration};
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
        let mut selected = String::from("42");
        volume::Backend::with_command(move |args| {
            match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                ["status"] => {
                    let mut status = String::from("Audio\n  Sinks:\n");
                    for (node_id, name) in [("42", "Desk"), ("7", "Headphones"), ("23", "Monitor")] {
                        let mark = if node_id == selected { "*" } else { " " };
                        writeln!(status, "    {mark} {node_id}. {name}").unwrap();
                    }
                    Ok(status)
                }
                ["set-default", node_id] => {
                    (*node_id).clone_into(&mut selected);
                    Ok(String::new())
                }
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
                    muted = if *mode == "toggle" { !muted } else { *mode == "1" };
                    Ok(String::new())
                }
                _ => Err("unknown audio command".into()),
            }
        })
        .unwrap()
    }

    fn fake_microphones(root: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let source = |name: &str, description: &str| {
            serde_json::json!({
                "type": "PipeWire:Interface:Node",
                "info": {"props": {
                    "media.class": "Audio/Source",
                    "node.name": name,
                    "node.description": description
                }}
            })
        };
        let listing = serde_json::json!([
            source("desk", "Desk mic"),
            source("speakers.monitor", "Speaker monitor"),
            source("usb", "USB mic")
        ]);
        let script = root.join("pw-dump");
        fs::write(&script, format!("#!/bin/sh\necho '{listing}'\n")).unwrap();
        fs::set_permissions(script, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn wallpapers(root: &std::path::Path) {
        let images = [
            ("Clay Moon", 40, false),
            ("Tin Cloud", 80, true),
            ("Paper Kite", 120, false),
            ("Glass Pond", 200, false),
        ]
        .into_iter()
        .map(|(name, shade, locked)| {
            let image = image::RgbaImage::from_pixel(16, 9, image::Rgba([shade, shade, shade, 255]));
            (name.to_owned(), image.into(), locked)
        })
        .collect();
        assert!(tehuti::wallpaper::initialize(
            tehuti::display_mode_store::Store::new(root.join("tehuti/wallpaper")),
            images
        ));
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
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    pub(super) fn isolated(check: impl FnOnce(&mut Session)) {
        if std::env::var_os("TEHUTI_CTL_CONTROLS_TEST").is_none() {
            let root = tempfile::tempdir().unwrap();
            fake_microphones(root.path());
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env("TEHUTI_CTL_CONTROLS_TEST", root.path())
                .env("HOME", root.path())
                .env("PATH", root.path())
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
        wallpapers(&path);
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
        pub(super) fn fake_updates(&mut self) {
            use std::os::unix::fs::PermissionsExt as _;
            use tehuti::update::{Config, DEFAULT_CHECK_INTERVAL, Manager};
            let script = self.root.join("fake-update");
            fs::write(
                &script,
                r#"#!/bin/sh
set -eu
cd "$TEHUTI_LIB"
[ $# -gt 0 ] || set -- apply
echo "$1" >> calls
if [ "$1" = --check ]; then
    [ ! -f fail ] || exit 1
    echo "channel $TEHUTI_CHANNEL: installed v2, fallback unknown, newest v3"
fi
"#,
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
            self.desktop.set_update_manager(Manager::new(Config {
                script: Some(script),
                lib_dir: self.root.clone(),
                state_dir: self.root.join("state"),
                channel: Some("prerelease".into()),
                check_interval: DEFAULT_CHECK_INTERVAL,
            }));
        }

        pub(super) fn known_releases(&mut self) {
            self.desktop.set_release_info(tehuti_core::update::ReleaseInfo {
                installed: Some("v2".into()),
                previous: Some("v1".into()),
                available: Some("v3".into()),
            });
        }

        pub(super) fn tap(&mut self, name: tehuti_protocol::ButtonName) {
            use tehuti_protocol::{ButtonState, Event};
            for state in [ButtonState::Pressed, ButtonState::Released] {
                self.desktop.handle(&Event::Button { name, state });
            }
        }

        fn poll_updates(&mut self) {
            self.desktop.handle(&tehuti_protocol::Event::Tick {
                elapsed: Duration::from_millis(1),
            });
        }

        pub(super) fn wait_for_update(&mut self) {
            let start = Instant::now();
            while self.desktop.update_state().running() {
                assert!(start.elapsed() < Duration::from_secs(5));
                self.poll_updates();
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        pub(super) fn map_output(&mut self) {
            use smithay::output::{Mode, Output as Screen, PhysicalProperties, Subpixel};
            self.desktop.clear_capture_source();
            let screen = Screen::new(
                "test".into(),
                PhysicalProperties {
                    size: (0, 0).into(),
                    subpixel: Subpixel::Unknown,
                    make: "Example".into(),
                    model: "Test".into(),
                },
            );
            tehuti::scale::apply(
                &screen,
                Mode {
                    size: (640, 360).into(),
                    refresh: 60_000,
                },
                1,
            );
            self.desktop.space.map_output(&screen, (0, 0));
            self.desktop.output = Some(screen);
            self.desktop.fill_output();
        }

        pub(super) fn check_wallpaper(&mut self, name: &str, index: usize, shade: u8) {
            assert_eq!(
                fs::read_to_string(self.root.join("tehuti/wallpaper")).unwrap(),
                name
            );
            assert_eq!(
                self.query(&["wallpaper", "list"])["wallpapers"][index]["current"],
                true
            );
            let path = self.root.join("frame.png");
            let _shot = self.query(&["shot", "output", path.to_str().unwrap()]);
            let frame = image::open(path).unwrap().to_rgba8();
            assert_eq!(frame.get_pixel(160, 180).0, [shade, shade, shade, 255]);
        }

        pub(super) fn check_toggles_blocked(&mut self) {
            self.error(&["volume", "toggle"], "approval");
            self.error(&["record", "toggle"], "approval");
            assert_eq!(
                self.query(&["volume"]),
                serde_json::json!({"volume":25,"muted":false})
            );
            assert_eq!(self.query(&["record", "status"])["recording"], false);
            assert!(!self.root.join("Videos").exists());
            assert_eq!(self.query(&["audio", "inputs"])["inputs"][0]["name"], "desk");
        }

        pub(super) fn check_read_only(&mut self) {
            for words in [
                &["audio", "set-output", "7"][..],
                &["audio", "next-output"],
                &["wallpaper", "set", "Paper Kite"],
                &["wallpaper", "next"],
            ] {
                self.error(words, "approval");
            }
            assert_eq!(self.query(&["audio", "outputs"])["outputs"][0]["current"], true);
            assert_eq!(
                self.query(&["wallpaper", "list"])["wallpapers"][0]["current"],
                true
            );
            assert!(!self.root.join("tehuti/wallpaper").exists());
        }

        #[expect(clippy::disallowed_methods, reason = "test subprocess")]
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
                if words.starts_with(&["update", "check"]) {
                    self.poll_updates();
                }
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
    fn an_open_menu_keeps_audio_and_wallpaper_read_only() {
        use tehuti_protocol::{ButtonName, ButtonState, Event};
        isolated(|session| {
            let name = ButtonName::Guide;
            session.desktop.handle(&Event::Button {
                name,
                state: ButtonState::Pressed,
            });
            session.desktop.handle(&Event::Tick {
                elapsed: Duration::from_millis(500),
            });
            session.desktop.handle(&Event::Button {
                name,
                state: ButtonState::Released,
            });
            assert!(session.desktop.system_menu().is_some());
            session.check_read_only();
            session.check_toggles_blocked();
            session.known_releases();
            session.error(&["update", "apply"], "menu");
            session.error(&["update", "rollback"], "menu");
            assert_eq!(session.query(&["update", "status"])["available"], "v3");
            assert!(session.desktop.system_menu().is_some());
        });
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
    fn an_open_approval_refuses_changes_but_not_reading() {
        use tehuti_core::choice::{Choice, Entry, Outcome};
        isolated(|session| {
            let before = session.events();
            session
                .desktop
                .open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
            for words in [
                &["settings", "open"][..],
                &["settings", "close"],
                &["record", "start"],
                &["record", "stop"],
                &["volume", "mute"],
                &["volume", "unmute"],
                &["volume", "40"],
                &["brightness", "25"],
            ] {
                session.error(words, "approval");
            }
            assert_eq!(
                session.query(&["volume"]),
                serde_json::json!({"volume":25,"muted":false})
            );
            assert_eq!(session.query(&["brightness"])["brightness"], 55);
            assert_eq!(session.query(&["record", "status"])["recording"], false);
            assert_eq!(session.query(&["context", "list"]), serde_json::json!([]));
            assert!(!session.desktop.settings().open);
            assert_eq!(session.desktop.choice().unwrap().outcome(), Outcome::Pending);
            assert_eq!(session.events(), before);
            assert!(!session.root.join("Videos").exists());
        });
    }

    #[test]
    fn an_open_approval_leaves_window_commands_working() {
        use tehuti_core::choice::{Choice, Entry};
        isolated(|session| {
            session
                .desktop
                .open_choice(Choice::yes_no("Approve?", Entry::new("Yes"), Entry::new("No")));
            let _shown = session.query(&["notice", "hello"]);
        });
    }
}
