#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        driver::{Driver, Request},
        state::Compositor,
    };

    #[test]
    fn scene_reports_the_current_bar_font_and_speech_readiness() {
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let scene = driver.execute(&mut compositor, Request::Scene).unwrap();
        assert_eq!(scene["bar_font"], "Liberation Mono");
        assert_eq!(scene["speech_ready"], false);
    }

    #[test]
    fn driver_speech_records_the_routed_outcome_in_the_private_log() {
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let log = directory.path().join("modality.jsonl");
        let switch = tehuti::display_mode_store::Store::new(directory.path().join("modality-log"));
        compositor.load_modality_log(switch, log.clone());
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let _reply = driver
            .execute(
                &mut compositor,
                Request::Say {
                    text: "keyboard".into(),
                },
            )
            .unwrap();
        let records = std::fs::read_to_string(log).unwrap();
        assert!(records.lines().any(|line| {
            let record: serde_json::Value = serde_json::from_str(line).unwrap();
            record["name"] == "speech" && record["outcome"] == "matched"
        }));
    }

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

    #[test]
    fn fixture_requests_reject_invalid_names_and_versions() {
        for request in [
            serde_json::json!({"action": "fixture", "name": "unknown"}),
            serde_json::json!({"action": "fixture", "name": "display", "version": "9.9.9"}),
            serde_json::json!({"action": "fixture", "name": "input", "version": "9.9.9"}),
            serde_json::json!({"action": "fixture", "name": "update"}),
            serde_json::json!({"action": "fixture", "name": "update", "version": ""}),
            serde_json::json!({"action": "fixture", "name": "update", "version": "9.9.9 beta"}),
        ] {
            assert!(serde_json::from_value::<Request>(request).is_err());
        }
        for name in ["display", "input"] {
            let request = serde_json::json!({"action": "fixture", "name": name});
            assert!(serde_json::from_value::<Request>(request).is_ok());
        }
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
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let fixture = serde_json::from_value(serde_json::json!({
            "action": "fixture", "name": "update", "version": "9.9.9"
        }))
        .unwrap();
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
            compositor
                .visible_notice_text()
                .is_some_and(|text| text.contains("TEHUTI-UPDATE NOT CONFIGURED"))
        );
    }
}
