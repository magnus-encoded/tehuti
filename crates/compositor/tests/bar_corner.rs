//! Corner choices are read from config and changed with the synthetic pad.

#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{display_mode_store::Store, quick_info::Source, state::Compositor};
    use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

    fn press(compositor: &mut Compositor, name: ButtonName) {
        for state in [ButtonState::Released, ButtonState::Pressed] {
            compositor.handle(&Event::Button { name, state });
        }
    }

    #[test]
    fn corner_config_preserves_order_skips_missing_sources_and_can_be_empty() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bar-corner");
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.set_quick_info_source(Source::with_paths_and_clock(directory.path().into(), || {
            ("14:35".into(), "Wed 2026-11-25".into())
        }));
        compositor.load_bar_corner(Store::new(path.clone()));
        assert_eq!(compositor.bar_corner_text("09:12"), "09:12");
        std::fs::write(&path, r#"["date", "battery", "clock"]"#).unwrap();
        compositor.load_bar_corner(Store::new(path.clone()));
        assert_eq!(compositor.bar_corner_text("09:12"), "Wed 2026-11-25 | 09:12");
        let battery = directory.path().join("BAT0");
        std::fs::create_dir(&battery).unwrap();
        std::fs::write(battery.join("type"), "Battery").unwrap();
        std::fs::write(battery.join("capacity"), "82").unwrap();
        std::fs::write(battery.join("status"), "Charging").unwrap();
        assert_eq!(
            compositor.bar_corner_text("09:12"),
            "Wed 2026-11-25 | 82% charging | 09:12"
        );
        std::fs::write(&path, "[]").unwrap();
        compositor.load_bar_corner(Store::new(path.clone()));
        assert_eq!(compositor.bar_corner_text("09:12"), "");
        std::fs::write(&path, r#"["unknown"]"#).unwrap();
        compositor.load_bar_corner(Store::new(path));
        assert_eq!(compositor.bar_corner_text("09:12"), "09:12");
        compositor.handle(&Event::Speech {
            text: Text::new("battery".into()).unwrap(),
        });
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("battery: 82% charging")
        );
    }
    #[test]
    fn pad_choices_apply_only_on_confirm_reorder_and_survive_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bar-corner");
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.load_bar_corner(Store::new(path.clone()));
        compositor.handle(&Event::Speech {
            text: Text::new("pop the hood".into()).unwrap(),
        });
        press(&mut compositor, ButtonName::South);
        press(&mut compositor, ButtonName::DpadDown);
        press(&mut compositor, ButtonName::DpadDown);
        press(&mut compositor, ButtonName::DpadDown);
        assert_eq!(compositor.settings().display_focus.row, 4);
        assert_eq!(compositor.bar_corner_text("09:12"), "09:12");
        press(&mut compositor, ButtonName::South);
        assert_eq!(compositor.bar_corner_text("09:12"), "");
        press(&mut compositor, ButtonName::DpadRight);
        press(&mut compositor, ButtonName::South);
        press(&mut compositor, ButtonName::DpadRight);
        press(&mut compositor, ButtonName::South);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"["date","battery"]"#);
        press(&mut compositor, ButtonName::West);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"["battery","date"]"#);
        press(&mut compositor, ButtonName::North);
        let mut restarted = Compositor::new(&display.handle()).unwrap();
        restarted.load_bar_corner(Store::new(path.clone()));
        assert_eq!(restarted.settings().bar_corner, compositor.settings().bar_corner);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"["date","battery"]"#);
        for _ in 0..4 {
            press(&mut compositor, ButtonName::DpadRight);
        }
        press(&mut compositor, ButtonName::South);
        assert_eq!(compositor.bar_corner_text("09:12"), "");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]");
    }

    #[test]
    fn a_failed_corner_save_keeps_the_current_choice() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("file");
        std::fs::write(&file, "not a directory").unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        compositor.load_bar_corner(Store::new(file.join("bar-corner")));
        compositor.handle(&Event::Speech {
            text: Text::new("pop the hood".into()).unwrap(),
        });
        for button in [
            ButtonName::South,
            ButtonName::DpadDown,
            ButtonName::DpadDown,
            ButtonName::DpadDown,
            ButtonName::South,
        ] {
            press(&mut compositor, button);
        }
        assert_eq!(compositor.bar_corner_text("09:12"), "09:12");
        assert_eq!(
            compositor.visible_notice_text().as_deref(),
            Some("BAR CORNER WAS NOT SAVED")
        );
    }

    fn save_settings_shot(
        compositor: &mut Compositor,
        driver: &mut tehuti::driver::Driver,
        directory: &std::path::Path,
        destination: &std::ffi::OsStr,
    ) {
        compositor.handle(&Event::Speech {
            text: Text::new("pop the hood".into()).unwrap(),
        });
        for button in [ButtonName::South, ButtonName::DpadDown, ButtonName::DpadDown] {
            press(compositor, button);
        }
        let settings_shot = directory.join("corner-settings.png");
        let _settings_shot = driver
            .execute(
                compositor,
                tehuti::driver::Request::Shot {
                    path: settings_shot.clone(),
                },
            )
            .unwrap();
        std::fs::create_dir_all(destination).unwrap();
        let _settings_bytes = std::fs::copy(
            settings_shot,
            std::path::PathBuf::from(destination).join("corner-settings.png"),
        )
        .unwrap();
    }

    #[test]
    fn headless_screenshot_shows_date_and_battery_instead_of_clock() {
        use tehuti::driver::{Driver, Request};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bar-corner");
        let battery = directory.path().join("BAT0");
        std::fs::create_dir(&battery).unwrap();
        for (name, value) in [("type", "Battery"), ("capacity", "82"), ("status", "Charging")] {
            std::fs::write(battery.join(name), value).unwrap();
        }
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        compositor.set_quick_info_source(Source::with_paths_and_clock(directory.path().into(), || {
            ("14:35".into(), "Wed 2026-11-25".into())
        }));
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let before = directory.path().join("clock.png");
        let _before_shot = driver
            .execute(&mut compositor, Request::Shot { path: before.clone() })
            .unwrap();
        std::fs::write(&path, r#"["date","battery"]"#).unwrap();
        compositor.load_bar_corner(Store::new(path));
        assert_eq!(
            compositor.bar_corner_text("00:00"),
            "Wed 2026-11-25 | 82% charging"
        );
        let shot = directory.path().join("corner-date-battery.png");
        let _corner_shot = driver
            .execute(&mut compositor, Request::Shot { path: shot.clone() })
            .unwrap();
        let before = image::open(before).unwrap().to_rgba8();
        let after = image::open(&shot).unwrap().to_rgba8();
        let row = after.height() - 32;
        assert_ne!(
            image::imageops::crop_imm(&before, 0, row, before.width(), 32).to_image(),
            image::imageops::crop_imm(&after, 0, row, after.width(), 32).to_image()
        );
        if let Some(destination) = std::env::var_os("SHOT_DIR") {
            save_settings_shot(&mut compositor, &mut driver, directory.path(), &destination);
            let _corner_bytes = std::fs::copy(
                shot,
                std::path::PathBuf::from(destination).join("corner-date-battery.png"),
            )
            .unwrap();
        }
    }

    fn corner_brightness_backend(
        root: &std::path::Path,
        sysfs: bool,
        available: std::sync::Arc<core::sync::atomic::AtomicBool>,
    ) -> tehuti::brightness::Backend {
        use tehuti::brightness::{Backend, Error};
        std::fs::create_dir(root).unwrap();
        if sysfs {
            let panel = root.join("panel");
            std::fs::create_dir(&panel).unwrap();
            for (name, value) in [
                ("type", "raw"),
                ("max_brightness", "100"),
                ("actual_brightness", "60"),
                ("brightness", "60"),
            ] {
                std::fs::write(panel.join(name), value).unwrap();
            }
        }
        Backend::with_sysfs_and_ddc(root.into(), move |_| {
            if available.load(core::sync::atomic::Ordering::SeqCst) {
                Ok("VCP 10 C 60 100".into())
            } else {
                Err(Error::NoDevice)
            }
        })
        .unwrap()
    }

    fn wait_for_corner(compositor: &mut Compositor, expected: &str) {
        use core::time::Duration;
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_secs(3))
            .unwrap();
        while compositor.bar_corner_text("00:00") != expected && std::time::Instant::now() < deadline {
            compositor.handle(&Event::Tick {
                elapsed: Duration::from_secs(5),
            });
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(compositor.bar_corner_text("00:00"), expected);
    }

    #[test]
    fn live_corner_sources_include_sysfs_ddc_sound_and_microphone_and_skip_failures() {
        use tehuti::volume;
        for sysfs in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("backlight");
            let available = std::sync::Arc::new(core::sync::atomic::AtomicBool::new(true));
            let audio_available = available.clone();
            let display = Display::<Compositor>::new().unwrap();
            let mut compositor = Compositor::new(&display.handle()).unwrap();
            compositor.use_driver_clock();
            compositor.set_brightness_backend(corner_brightness_backend(&root, sysfs, available.clone()));
            compositor.set_volume_backend(
                volume::Backend::with_command(move |args| {
                    if !audio_available.load(core::sync::atomic::Ordering::SeqCst) {
                        return Err("no device".into());
                    }
                    assert_eq!(args[0], "get-volume", "corner sampling must never change audio");
                    Ok(if args[1] == "@DEFAULT_AUDIO_SOURCE@" {
                        "Volume: 0.80 [MUTED]"
                    } else {
                        "Volume: 0.60"
                    }
                    .into())
                })
                .unwrap(),
            );
            let path = directory.path().join("bar-corner");
            std::fs::write(&path, r#"["brightness","sound","microphone"]"#).unwrap();
            compositor.load_bar_corner(Store::new(path));
            wait_for_corner(&mut compositor, "60% | sound on | mic muted");
            assert!(
                compositor.adjuster().is_none(),
                "background readings never open a gauge"
            );
            assert!(compositor.visible_notice_text().is_none());
            available.store(false, core::sync::atomic::Ordering::SeqCst);
            std::fs::remove_dir_all(root).unwrap();
            wait_for_corner(&mut compositor, "");
            assert!(
                compositor.visible_notice_text().is_none(),
                "unavailable corner sources disappear quietly"
            );
        }
    }

    #[test]
    fn editing_corner_config_changes_the_running_corner_on_the_next_refresh() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bar-corner");
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        let time = std::rc::Rc::new(core::cell::Cell::new(std::time::Instant::now()));
        let clock = time.clone();
        compositor.set_clock(std::rc::Rc::new(move || clock.get()));
        compositor.load_bar_corner(Store::new(path.clone()));
        assert_eq!(compositor.bar_corner_text("09:12"), "09:12");
        std::fs::write(path, "[]").unwrap();
        time.set(
            time.get()
                .checked_add(core::time::Duration::from_secs(5))
                .unwrap(),
        );
        compositor.advance_time();
        assert_eq!(compositor.bar_corner_text("09:12"), "");
    }
}
