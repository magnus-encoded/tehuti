#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        driver::{Driver, Request},
        state::Compositor,
    };

    #[test]
    fn nested_framebuffer_captures_have_the_same_orientation_as_headless_captures() {
        use smithay::utils::Transform;
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let output = compositor.output.clone().unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let normal = directory.path().join("normal.png");
        let nested = directory.path().join("nested.png");
        let _normal_capture = driver
            .execute(&mut compositor, Request::Shot { path: normal.clone() })
            .unwrap();
        output.change_current_state(None, Some(Transform::Flipped180), None, None);
        let _nested_capture = driver
            .execute(&mut compositor, Request::Shot { path: nested.clone() })
            .unwrap();
        assert!(
            image::open(normal).unwrap().to_rgba8() == image::open(nested).unwrap().to_rgba8(),
            "nested captures retain the upright scene"
        );
    }

    #[test]
    fn live_sessions_cannot_create_a_driver() {
        let directory = tempfile::tempdir().unwrap();
        assert!(Driver::bind(directory.path(), tehuti::backend::Backend::Tty).is_err());
        assert!(!directory.path().join("tehuti-drive.sock").exists());
    }

    #[test]
    fn socket_is_private_and_owned_until_drop() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tehuti-drive.sock");
        let driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Driver::bind(directory.path(), tehuti::backend::Backend::Nested).is_err());
        assert!(path.exists());
        drop(driver);
        assert!(!path.exists());
    }

    #[test]
    fn held_buttons_use_only_the_advanced_test_clock() {
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        for button in [
            tehuti_protocol::ButtonName::Guide,
            tehuti_protocol::ButtonName::Start,
        ] {
            let _held = driver.execute(&mut compositor, Request::Hold { button }).unwrap();
        }
        let _before = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 2999 })
            .unwrap();
        assert!(!compositor.quit_requested());
        let _released = driver
            .execute(
                &mut compositor,
                Request::Release {
                    button: tehuti_protocol::ButtonName::Start,
                },
            )
            .unwrap();
        let _after_release = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 1 })
            .unwrap();
        assert!(!compositor.quit_requested());
        let _held_again = driver
            .execute(
                &mut compositor,
                Request::Hold {
                    button: tehuti_protocol::ButtonName::Start,
                },
            )
            .unwrap();
        let _after = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 3000 })
            .unwrap();
        assert!(compositor.quit_requested());
    }

    #[test]
    fn driver_routes_speech_and_confirm_through_the_launcher() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("destinations.toml"),
            r#"
[[destinations]]
name = "Library"
[[destinations.routes]]
steps = [{ icon = "book", target = { kind = "action", value = { type = "notice", text = "Route reached" } } }]
"#,
        )
        .unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.configure_destinations(tehuti::destinations::Paths {
            config: directory.path().into(),
            projects: directory.path().join("projects"),
            data: vec![],
        });
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["windows"],
            serde_json::json!([])
        );
        let _reply = driver
            .execute(
                &mut compositor,
                Request::Say {
                    text: "open library".into(),
                },
            )
            .unwrap();
        assert_eq!(
            driver.execute(&mut compositor, Request::Scene).unwrap()["launcher"]["rows"][0]["name"],
            "Library"
        );
        let _confirmation = driver
            .execute(
                &mut compositor,
                Request::Press {
                    button: tehuti_protocol::ButtonName::South,
                },
            )
            .unwrap();
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("Route reached"));
        let _expired = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 3000 })
            .unwrap();
        assert_eq!(compositor.visible_notice_text(), None);
    }

    #[test]
    fn fixture_parse_validates_names_and_update_versions() {
        use tehuti::driver::{Fixture, ReleaseVersion};
        assert_eq!(Fixture::parse("display", None), Ok(Fixture::Display));
        assert_eq!(Fixture::parse("input", None), Ok(Fixture::Input));
        assert_eq!(
            Fixture::parse("update", Some("9.9.9".into())),
            Ok(Fixture::Update {
                version: ReleaseVersion::new("9.9.9".into()).unwrap(),
            })
        );
        assert!(Fixture::parse("update", None).is_err());
        assert!(Fixture::parse("display", Some("9.9.9".into())).is_err());
        assert!(Fixture::parse("input", Some("9.9.9".into())).is_err());
        assert!(Fixture::parse("update", Some(String::new())).is_err());
        assert!(Fixture::parse("update", Some("9.9.9 beta".into())).is_err());
        assert!(Fixture::parse("update", Some("9.9.9\n".into())).is_err());
        assert!(Fixture::parse("unknown", None).is_err());
    }

    fn stub_update_manager(
        directory: &std::path::Path,
        marker_file: &std::path::Path,
    ) -> tehuti::update::Manager {
        use std::os::unix::fs::PermissionsExt as _;
        let script = directory.join("tehuti-update");
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker_file.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        tehuti::update::Manager::new(tehuti::update::Config {
            script: Some(script),
            lib_dir: directory.join("lib"),
            state_dir: directory.join("state"),
            channel: None,
            check_interval: tehuti::update::DEFAULT_CHECK_INTERVAL,
        })
    }

    fn run_requests(
        driver: &mut Driver,
        compositor: &mut Compositor,
        requests: impl IntoIterator<Item = Request>,
    ) {
        for request in requests {
            let _reply = driver.execute(compositor, request).unwrap();
        }
    }

    fn assert_menu_scene_markers(scene: &serde_json::Value) {
        assert_eq!(
            scene.pointer("/update/bar_marker"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            scene.pointer("/update/menu_settings_marker"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            scene.pointer("/update/updates_tab_marker"),
            Some(&serde_json::Value::Bool(true))
        );
    }

    #[test]
    fn update_fixture_sets_markers_and_never_runs_an_update_script() {
        use tehuti_protocol::ButtonName;
        let directory = tempfile::tempdir().unwrap();
        let marker_file = directory.path().join("ran");
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_update_manager(stub_update_manager(directory.path(), &marker_file));
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let fixture = Request::Fixture {
            name: "update".into(),
            version: Some("9.9.9".into()),
        };
        let _applied = driver.execute(&mut compositor, fixture).unwrap();
        assert!(compositor.voice_bar().update_marker());
        assert!(compositor.settings().updates.marked());
        assert!(!compositor.settings().updates.restart_ready);
        assert_eq!(compositor.settings().updates.available.as_deref(), Some("9.9.9"));

        let hold = Request::Hold {
            button: ButtonName::Guide,
        };
        let advance = Request::Advance { milliseconds: 500 };
        let release = Request::Release {
            button: ButtonName::Guide,
        };
        run_requests(&mut driver, &mut compositor, [hold, advance, release]);
        assert_menu_scene_markers(&driver.execute(&mut compositor, Request::Scene).unwrap());
        assert!(
            compositor
                .system_menu()
                .is_some_and(|menu| menu.settings_marker_line().is_some()),
            "system menu SETTINGS row shows the update marker"
        );
        let back = Request::Press {
            button: ButtonName::East,
        };
        let open_updates = Request::Say {
            text: "update".into(),
        };
        let confirm = Request::Press {
            button: ButtonName::South,
        };
        run_requests(
            &mut driver,
            &mut compositor,
            [back, open_updates, confirm.clone(), confirm],
        );
        assert!(
            !marker_file.exists(),
            "update fixture must never execute tehuti-update"
        );
        assert!(
            compositor
                .visible_notice_text()
                .is_some_and(|text| text.contains("TEHUTI-UPDATE NOT CONFIGURED"))
        );
    }

    fn wait_for_file(path: &std::path::Path) {
        let start = std::time::Instant::now();
        while !path.exists() {
            assert!(
                start.elapsed() < core::time::Duration::from_secs(5),
                "timed out waiting for {}",
                path.display()
            );
            std::thread::sleep(core::time::Duration::from_millis(10));
        }
    }

    struct BlockingUpdateFixture {
        directory: tempfile::TempDir,
        state_dir: std::path::PathBuf,
        pid_file: std::path::PathBuf,
        runs_file: std::path::PathBuf,
        gate_file: std::path::PathBuf,
        done_file: std::path::PathBuf,
    }

    impl BlockingUpdateFixture {
        fn new() -> (Self, tehuti::update::Manager) {
            use std::os::unix::fs::PermissionsExt as _;
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let state_dir = root.join("state");
            let pid_file = root.join("pid");
            let runs_file = root.join("runs");
            let gate_file = root.join("gate");
            let done_file = root.join("done");
            std::fs::write(&gate_file, "hold\n").unwrap();
            let script = root.join("tehuti-update");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\necho $$ > '{}'\necho run >> '{}'\ni=0\nwhile [ -f '{}' ] && [ $i -lt 500 ]; do sleep 0.01; i=$((i+1)); done\ntouch '{}'\n",
                    pid_file.display(),
                    runs_file.display(),
                    gate_file.display(),
                    done_file.display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let manager = tehuti::update::Manager::new(tehuti::update::Config {
                script: Some(script),
                lib_dir: root.join("lib"),
                state_dir: state_dir.clone(),
                channel: None,
                check_interval: tehuti::update::DEFAULT_CHECK_INTERVAL,
            });
            (
                Self {
                    directory,
                    state_dir,
                    pid_file,
                    runs_file,
                    gate_file,
                    done_file,
                },
                manager,
            )
        }

        fn assert_script_terminated(&self) {
            let pid = std::fs::read_to_string(&self.pid_file).unwrap();
            let alive = std::process::Command::new("kill")
                .args(["-0", pid.trim()])
                .output()
                .unwrap();
            assert!(
                !alive.status.success(),
                "in-flight update script must be terminated before the fixture returns"
            );
            std::fs::remove_file(&self.gate_file).unwrap();
            std::thread::sleep(core::time::Duration::from_millis(50));
            assert!(
                !self.done_file.exists(),
                "terminated update script must never run to completion"
            );
        }
    }

    #[test]
    fn update_fixture_terminates_inflight_update_and_keeps_health_marking() {
        use tehuti_protocol::ButtonName;
        let (blocking, manager) = BlockingUpdateFixture::new();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_update_manager(manager);
        let attempts_file = blocking.state_dir.join("start-attempts");
        assert!(attempts_file.exists(), "manager records the start attempt");
        compositor.set_release_info(tehuti_core::update::ReleaseInfo {
            installed: Some("v0.1.0".into()),
            previous: None,
            available: Some("v0.2.0".into()),
        });

        let mut driver = Driver::bind(blocking.directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let open_updates = Request::Say {
            text: "update".into(),
        };
        let confirm = Request::Press {
            button: ButtonName::South,
        };
        run_requests(
            &mut driver,
            &mut compositor,
            [open_updates.clone(), confirm.clone(), confirm.clone()],
        );
        wait_for_file(&blocking.runs_file);
        assert!(compositor.update_state().running());

        let fixture = Request::Fixture {
            name: "update".into(),
            version: Some("9.9.9".into()),
        };
        let _applied = driver.execute(&mut compositor, fixture).unwrap();
        assert!(!compositor.update_state().running());
        assert_eq!(compositor.update_state().available(), Some("9.9.9"));
        assert!(compositor.voice_bar().update_marker());
        assert!(compositor.settings().updates.marked());

        blocking.assert_script_terminated();
        let _advanced = driver
            .execute(&mut compositor, Request::Advance { milliseconds: 50 })
            .unwrap();
        assert_eq!(compositor.update_state().available(), Some("9.9.9"));

        compositor.mark_session_healthy();
        assert!(!attempts_file.exists());

        run_requests(
            &mut driver,
            &mut compositor,
            [open_updates, confirm.clone(), confirm],
        );
        assert_eq!(
            std::fs::read_to_string(&blocking.runs_file)
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert!(
            compositor
                .visible_notice_text()
                .is_some_and(|text| text.contains("TEHUTI-UPDATE NOT CONFIGURED"))
        );
    }
}
