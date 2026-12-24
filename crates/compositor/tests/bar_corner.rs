use core::time::Duration;
use std::{fs, path::Path, time::Instant};

use smithay::reexports::wayland_server::Display;
use tehuti::{
    backend::Backend,
    brightness,
    driver::{Driver, Request, headless_output},
    input_choice_store::Store,
    quick_info::Source,
    state::Compositor,
    volume,
};
use tehuti_core::bar_corner::Item;
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

fn desktop(display: &Display<Compositor>, root: &Path) -> Result<Compositor, Box<dyn core::error::Error>> {
    let mut desktop = Compositor::new(&display.handle())?;
    desktop.use_driver_clock();
    desktop.set_quick_info_source(Source::with_paths_and_clock(root.join("power"), || {
        ("14:35".into(), "Wed 2026-11-25".into())
    }));
    desktop.set_brightness_backend(brightness::Backend::with_sysfs_and_ddc(
        root.join("backlight"),
        |_| Err(brightness::Error::MonitorUnresponsive),
    )?);
    desktop.set_volume_backend(volume::Backend::with_command(|args| {
        match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["get-volume", "@DEFAULT_AUDIO_SINK@"] => Ok("Volume: 0.55".into()),
            ["get-volume", "@DEFAULT_AUDIO_SOURCE@"] => Ok("Volume: 0.72 [MUTED]".into()),
            _ => Err("unexpected audio request".into()),
        }
    })?);
    desktop.load_input_choices(Store::new(root.to_owned()));
    Ok(desktop)
}

fn tap(desktop: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        desktop.handle(&Event::Button { name, state });
    }
}

fn tick(desktop: &mut Compositor, elapsed: Duration) {
    desktop.handle(&Event::Tick { elapsed });
}

fn open_corner(desktop: &mut Compositor) {
    desktop.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Pressed,
    });
    tick(desktop, Duration::from_millis(500));
    desktop.handle(&Event::Button {
        name: ButtonName::Guide,
        state: ButtonState::Released,
    });
    for _ in 0..12 {
        if desktop
            .system_menu()
            .is_some_and(|menu| menu.text().contains("> SETTINGS"))
        {
            break;
        }
        tap(desktop, ButtonName::DpadDown);
    }
    assert!(
        desktop
            .system_menu()
            .is_some_and(|menu| menu.text().contains("> SETTINGS")),
        "the pad must highlight Settings before confirming"
    );
    tap(desktop, ButtonName::South);
    tap(desktop, ButtonName::South);
    for _ in 0..4 {
        tap(desktop, ButtonName::DpadDown);
    }
    assert_eq!(
        desktop.settings().display_focus.row,
        4,
        "corner follows the font row"
    );
}

fn wait_for_corner(desktop: &mut Compositor, expected: &str) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        tick(desktop, Duration::ZERO);
        if desktop.bar_corner("14:35") == expected {
            return;
        }
        std::thread::yield_now();
    }
    assert_eq!(
        desktop.bar_corner("14:35"),
        expected,
        "timed out waiting for readings"
    );
}

fn battery(root: &Path) -> std::io::Result<()> {
    let device = root.join("power/BAT0");
    fs::create_dir_all(&device)?;
    fs::write(device.join("type"), "Battery")?;
    fs::write(device.join("capacity"), "82")?;
    fs::write(device.join("status"), "Charging")
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn bar_corner_items_default_to_the_clock() -> TestResult {
    let config = tempfile::tempdir()?;
    let display = Display::new()?;
    let desktop = desktop(&display, config.path())?;
    assert_eq!(desktop.settings().bar_corner.items(), [Item::Clock]);
    assert_eq!(desktop.bar_corner("14:35"), "14:35");
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn bar_corner_items_parse_in_order() -> TestResult {
    let config = tempfile::tempdir()?;
    let path = config.path().join("bar-corner.json");
    battery(config.path())?;
    let panel = config.path().join("backlight/panel");
    fs::create_dir_all(&panel)?;
    fs::write(panel.join("max_brightness"), "200")?;
    fs::write(panel.join("brightness"), "80")?;
    fs::write(
        &path,
        r#"[
        "mic", "date", "brightness", "clock", "sound", "battery", "date", "mic"
    ]"#,
    )?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    assert_eq!(
        desktop.settings().bar_corner.items(),
        [
            Item::Mic,
            Item::Date,
            Item::Brightness,
            Item::Clock,
            Item::Sound,
            Item::Battery
        ]
    );
    wait_for_corner(
        &mut desktop,
        "MIC MUTED  Wed 2026-11-25  BRT 40%  14:35  SOUND ON  BAT 82%",
    );
    fs::write(&path, "[]")?;
    tick(&mut desktop, Duration::from_secs(1));
    assert_eq!(desktop.settings().bar_corner.items(), []);
    assert_eq!(desktop.bar_corner("14:35"), "");
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn bar_corner_skips_items_without_a_source() -> TestResult {
    let config = tempfile::tempdir()?;
    battery(config.path())?;
    let panel = config.path().join("backlight/panel");
    fs::create_dir_all(&panel)?;
    fs::write(panel.join("max_brightness"), "100")?;
    fs::write(panel.join("brightness"), "64")?;
    fs::write(
        config.path().join("bar-corner.json"),
        r#"["battery","clock","brightness"]"#,
    )?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    wait_for_corner(&mut desktop, "BAT 82%  14:35  BRT 64%");
    fs::remove_dir_all(panel)?;
    fs::remove_dir_all(config.path().join("power"))?;
    tick(&mut desktop, Duration::from_secs(6));
    wait_for_corner(&mut desktop, "14:35");
    assert_eq!(desktop.visible_notice_text(), None);
    assert!(desktop.adjuster().is_none());
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn bar_corner_brightness_counts_a_ddc_monitor_as_a_source() -> TestResult {
    let config = tempfile::tempdir()?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    desktop.set_brightness_backend(brightness::Backend::with_sysfs_and_ddc(
        config.path().join("backlight"),
        |args| {
            if args == ["getvcp", "10", "--terse", "--display", "1"] {
                Ok("VCP 10 C 45 150".into())
            } else {
                Err(brightness::Error::MonitorUnresponsive)
            }
        },
    )?);
    fs::write(config.path().join("bar-corner.json"), r#"["brightness"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    wait_for_corner(&mut desktop, "BRT 30%");
    assert!(desktop.adjuster().is_none());
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn settings_corner_row_picks_and_orders_items_with_the_pad() -> TestResult {
    let config = tempfile::tempdir()?;
    let path = config.path().join("bar-corner.json");
    fs::write(&path, r#"["clock","clock"]"#)?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    open_corner(&mut desktop);
    tap(&mut desktop, ButtonName::DpadRight);
    assert_eq!(fs::read_to_string(&path)?, r#"["clock","clock"]"#);
    tap(&mut desktop, ButtonName::South);
    assert_eq!(fs::read_to_string(&path)?.trim(), r#"["clock","date"]"#);
    tap(&mut desktop, ButtonName::LeftBumper);
    assert_eq!(fs::read_to_string(&path)?.trim(), r#"["date","clock"]"#);
    tap(&mut desktop, ButtonName::RightBumper);
    assert_eq!(desktop.bar_corner("14:35"), "14:35  Wed 2026-11-25");
    tap(&mut desktop, ButtonName::South);
    assert_eq!(fs::read_to_string(&path)?.trim(), r#"["clock"]"#);
    tap(&mut desktop, ButtonName::DpadLeft);
    tap(&mut desktop, ButtonName::South);
    assert_eq!(fs::read_to_string(&path)?.trim(), "[]");
    Ok(())
}

fn capture(
    driver: &mut Driver,
    desktop: &mut Compositor,
    path: &Path,
) -> Result<image::RgbaImage, Box<dyn core::error::Error>> {
    let _shot = driver.execute(
        desktop,
        Request::Shot {
            path: path.to_owned(),
        },
    )?;
    let image = image::open(path)?.to_rgba8();
    let bottom = image.height().saturating_sub(32);
    Ok(image::imageops::crop_imm(&image, image.width().saturating_sub(400), bottom, 400, 32).to_image())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn bar_corner_changes_live_with_config_and_settings() -> TestResult {
    let config = tempfile::tempdir()?;
    let path = config.path().join("bar-corner.json");
    let shot = config.path().join("frame.png");
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    headless_output(&display.handle(), &mut desktop)?;
    let mut driver = Driver::bind(config.path(), Backend::Nested)?;
    let clock = capture(&mut driver, &mut desktop, &shot)?;
    fs::write(&path, r#"["date"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    let date = capture(&mut driver, &mut desktop, &shot)?;
    assert!(clock != date, "file edit replaces the clock with the date");
    fs::write(&path, "[")?;
    tick(&mut desktop, Duration::from_secs(1));
    assert_eq!(desktop.bar_corner("14:35"), "Wed 2026-11-25");
    open_corner(&mut desktop);
    tap(&mut desktop, ButtonName::South);
    tap(&mut desktop, ButtonName::East);
    tap(&mut desktop, ButtonName::East);
    assert_eq!(desktop.bar_corner("14:35"), "Wed 2026-11-25  14:35");
    let added = capture(&mut driver, &mut desktop, &shot)?;
    assert_ne!(added, date);
    assert!(added.pixels().any(|pixel| pixel != added.get_pixel(0, 0)));
    fs::remove_file(path)?;
    tick(&mut desktop, Duration::from_secs(1));
    assert!(
        clock == capture(&mut driver, &mut desktop, &shot)?,
        "deleting the file restores the clock"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn voice_phrases_emit_show_info_for_each_unit() -> TestResult {
    let config = tempfile::tempdir()?;
    battery(config.path())?;
    fs::write(config.path().join("bar-corner.json"), "[]")?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    for (phrase, notice) in [
        ("what time is it", "what time is it: 14:35"),
        ("date", "date: Wed 2026-11-25"),
        ("battery", "battery: 82% charging"),
    ] {
        desktop.handle(&Event::Speech {
            text: Text::new(phrase.into())?,
        });
        assert_eq!(desktop.visible_notice_text().as_deref(), Some(notice));
        assert_eq!(desktop.bar_corner("14:35"), "");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_and_microphone_follow_mute_commands_independently() -> TestResult {
        let config = tempfile::tempdir()?;
        let display = Display::new()?;
        let mut desktop = desktop(&display, config.path())?;
        let mut speaker = false;
        let mut mic = true;
        desktop.set_volume_backend(volume::Backend::with_command(move |args| {
            let muted = match args.get(1).map(String::as_str) {
                Some("@DEFAULT_AUDIO_SINK@") => &mut speaker,
                Some("@DEFAULT_AUDIO_SOURCE@") => &mut mic,
                _ => return Err("no device".into()),
            };
            if args[0] == "set-mute" {
                *muted = args[2] == "1";
            }
            Ok(if *muted {
                "Volume: 0.70 [MUTED]"
            } else {
                "Volume: 0.70"
            }
            .into())
        })?);
        fs::write(config.path().join("bar-corner.json"), r#"["sound","mic"]"#)?;
        tick(&mut desktop, Duration::from_secs(1));
        wait_for_corner(&mut desktop, "SOUND ON  MIC MUTED");
        for (phrase, expected) in [
            ("mute", "SOUND MUTED  MIC MUTED"),
            ("microphone on", "SOUND MUTED  MIC ON"),
        ] {
            desktop.handle(&Event::Speech {
                text: Text::new(phrase.into())?,
            });
            wait_for_corner(&mut desktop, expected);
        }
        desktop.set_volume_backend(volume::Backend::with_command(|_| Err("no device".into()))?);
        tick(&mut desktop, Duration::from_secs(6));
        wait_for_corner(&mut desktop, "");
        Ok(())
    }

    #[test]
    fn unknown_names_keep_recognised_items_and_settings_saves_them() -> TestResult {
        let config = tempfile::tempdir()?;
        let path = config.path().join("bar-corner.json");
        fs::write(&path, r#"["date","batery","mic"]"#)?;
        let display = Display::new()?;
        let mut desktop = desktop(&display, config.path())?;
        wait_for_corner(&mut desktop, "Wed 2026-11-25  MIC MUTED");
        open_corner(&mut desktop);
        tap(&mut desktop, ButtonName::DpadRight);
        tap(&mut desktop, ButtonName::DpadRight);
        tap(&mut desktop, ButtonName::South);
        assert_eq!(fs::read_to_string(path)?.trim(), r#"["date","mic","battery"]"#);
        Ok(())
    }

    #[test]
    fn a_failed_save_keeps_the_active_corner() -> TestResult {
        let config = tempfile::tempdir()?;
        fs::create_dir(config.path().join("bar-corner.json"))?;
        let display = Display::new()?;
        let mut desktop = desktop(&display, config.path())?;
        open_corner(&mut desktop);
        tap(&mut desktop, ButtonName::South);
        assert_eq!(desktop.bar_corner("14:35"), "14:35");
        assert_eq!(desktop.settings().bar_corner.items(), [Item::Clock]);
        Ok(())
    }
}
