#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::Display;
    use tehuti::{
        driver::{Driver, Request},
        state::Compositor,
    };
    use tehuti_protocol::ButtonName;

    /// Runs `test` again in a child whose home, config and data directories are empty, so the
    /// process-wide wallpaper cache cannot pick up an installed wallpaper. True in the child.
    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn clean_environment(test: &str, wallpapers: Option<&[u8]>) -> bool {
        if std::env::var_os("SCREENSHOT_CLEAN").is_some() {
            return true;
        }
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("data");
        if let Some(png) = wallpapers {
            std::fs::create_dir_all(data.join("tehuti/wallpapers")).unwrap();
            std::fs::write(data.join("tehuti/wallpapers/apteribis.png"), png).unwrap();
        }
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env("SCREENSHOT_CLEAN", "1")
            .env("HOME", directory.path())
            .env("XDG_CONFIG_HOME", directory.path().join("config"))
            .env("XDG_DATA_HOME", data)
            .env("XDG_DATA_DIRS", directory.path().join("none"))
            .env("TEHUTI_TEST_DATA_ROOT", directory.path())
            .env_remove("TEHUTI_ALL_WALLPAPERS")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{test}: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        false
    }

    #[test]
    fn first_shot_shows_the_wallpaper() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(64, 36, image::Rgba([10, 120, 200, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        if !clean_environment("tests::first_shot_shows_the_wallpaper", Some(png.get_ref())) {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let path = directory.path().join("first.png");
        let _shot = driver
            .execute(&mut compositor, Request::Shot { path: path.clone() })
            .unwrap();
        let shot = image::open(&path).unwrap().to_rgba8();
        assert_eq!(*shot.get_pixel(40, 50), image::Rgba([10, 120, 200, 255]));
    }

    #[test]
    fn empty_nested_desktop_shot_has_no_favourite_icons() {
        if !clean_environment("tests::empty_nested_desktop_shot_has_no_favourite_icons", None) {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let path = directory.path().join("empty-desktop.png");
        let _shot = driver
            .execute(&mut compositor, Request::Shot { path: path.clone() })
            .unwrap();
        let shot = image::open(&path).unwrap().to_rgba8();
        assert_eq!(*shot.get_pixel(40, 50), image::Rgba([0, 0, 0, 255]));
        if let Some(destination) = std::env::var_os("TEHUTI_EMPTY_DESKTOP_SHOT") {
            let _bytes = std::fs::copy(path, destination).unwrap();
        }
    }

    #[test]
    fn mouse_sign_pulses_over_the_nested_desktop_without_covering_it() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(64, 36, image::Rgba([10, 120, 200, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        if !clean_environment(
            "tests::mouse_sign_pulses_over_the_nested_desktop_without_covering_it",
            Some(png.get_ref()),
        ) {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let _enabled = driver
            .execute(
                &mut compositor,
                Request::Say {
                    text: "mouse mode".into(),
                },
            )
            .unwrap();
        assert_eq!(compositor.visible_notice_text().as_deref(), Some("🖱"));
        let shots = mouse_sign_frames(&mut driver, &mut compositor, directory.path());
        assert_eq!(shots[0], shots[4], "the pulse repeats after two seconds");
        assert_eq!(shots[1], shots[3], "the pulse rises and falls symmetrically");
        assert_ne!(shots[0], shots[1]);
        assert_ne!(shots[1], shots[2]);
        // The dark mouse outline over blue retains the desktop even at peak opacity.
        for (phase, minimum, maximum) in [(0, 160, 166), (2, 70, 76)] {
            let blue = shots[phase].pixels().map(|pixel| pixel[2]).min().unwrap();
            assert!((minimum..=maximum).contains(&blue), "phase {phase}: {blue}");
        }
        for expected in ["MOUSE MODE OFF", "🖱"] {
            let _toggled = driver
                .execute(
                    &mut compositor,
                    Request::Say {
                        text: "mouse mode".into(),
                    },
                )
                .unwrap();
            assert_eq!(compositor.visible_notice_text().as_deref(), Some(expected));
        }
    }

    fn mouse_sign_frames(
        driver: &mut Driver,
        compositor: &mut Compositor,
        directory: &std::path::Path,
    ) -> Vec<image::RgbaImage> {
        let mut shots = Vec::new();
        for phase in 0..5 {
            if phase > 0 {
                let _advanced = driver
                    .execute(compositor, Request::Advance { milliseconds: 500 })
                    .unwrap();
            }
            let path = directory.join(format!("mouse-sign-{phase}.png"));
            let _captured = driver
                .execute(compositor, Request::Shot { path: path.clone() })
                .unwrap();
            let shot = image::open(&path).unwrap().to_rgba8();
            assert_eq!(*shot.get_pixel(16, 16), image::Rgba([10, 120, 200, 255]));
            assert_eq!(*shot.get_pixel(80, 30), image::Rgba([10, 120, 200, 255]));
            shots.push(image::imageops::crop_imm(&shot, 16, 16, 48, 48).to_image());
            if phase == 2
                && let Some(destination) = std::env::var_os("SHOT_DIR")
            {
                let destination = std::path::PathBuf::from(destination);
                std::fs::create_dir_all(&destination).unwrap();
                let _copied = std::fs::copy(path, destination.join("issue-979-mouse-sign.png")).unwrap();
            }
        }
        shots
    }

    #[test]
    fn screenshot_uses_the_current_output_capture_source() {
        use core::cell::RefCell;
        use std::rc::Rc;
        if !clean_environment("tests::screenshot_uses_the_current_output_capture_source", None) {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        let first = Rc::new(RefCell::new(image::Rgba([255, 0, 0, 255])));
        let second = Rc::new(RefCell::new(image::Rgba([0, 255, 0, 255])));
        let path = directory.path().join("shot.png");
        for device in [&first, &second] {
            compositor.set_capture_source(device, |colour, _, _| {
                Ok(image::RgbaImage::from_pixel(1280, 720, *colour))
            });
            let _shot = driver
                .execute(&mut compositor, Request::Shot { path: path.clone() })
                .unwrap();
            let image = image::open(&path).unwrap().to_rgba8();
            assert_eq!(*image.get_pixel(640, 360), *device.borrow());
        }
        assert_eq!(Rc::strong_count(&first), 1);
        assert_eq!(Rc::strong_count(&second), 1);
        let busy = second.borrow_mut();
        assert!(
            driver
                .execute(&mut compositor, Request::Shot { path: path.clone() })
                .is_err()
        );
        drop(busy);
        drop(second);
        assert!(
            driver
                .execute(&mut compositor, Request::Shot { path: path.clone() })
                .is_err()
        );
        compositor.clear_capture_source();
        let _shot = driver
            .execute(&mut compositor, Request::Shot { path: path.clone() })
            .unwrap();
        assert_eq!(
            *image::open(path).unwrap().to_rgba8().get_pixel(640, 360),
            image::Rgba([0, 0, 0, 255])
        );
    }

    #[test]
    fn screenshot_menu_saves_the_frame_without_the_menu() {
        if std::env::var_os("SCREENSHOT_PROBE").is_none() {
            for mode in ["explicit", "fallback", "configured", "failure"] {
                isolated_probe(mode);
            }
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let display = Display::<Compositor>::new().unwrap();
        let mut compositor = Compositor::new(&display.handle()).unwrap();
        tehuti::driver::headless_output(&display.handle(), &mut compositor).unwrap();
        let mut driver = Driver::bind(directory.path(), tehuti::backend::Backend::Nested).unwrap();
        compositor.set_contexts(vec![
            tehuti_protocol::parse_context(
                "app_id = '*'\nbuttons = {}\n[speech.frame]\nnotify = 'KNOWN FRAME'",
            )
            .unwrap(),
        ]);
        let _notice = driver
            .execute(&mut compositor, Request::Say { text: "frame".into() })
            .unwrap();
        let before = directory.path().join("before.png");
        let _capture = driver
            .execute(&mut compositor, Request::Shot { path: before.clone() })
            .unwrap();
        select_screenshot(&mut driver, &mut compositor);
        let mode = std::env::var("SCREENSHOT_PROBE").unwrap();
        if mode == "failure" {
            assert!(
                compositor
                    .visible_notice_text()
                    .unwrap()
                    .starts_with("SCREENSHOT FAILED:")
            );
            assert_eq!(
                driver.execute(&mut compositor, Request::Scene).unwrap()["overlays"]["menu"],
                false
            );
            assert!(!compositor.quit_requested());
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let folder = home
            .join(match mode.as_str() {
                "configured" => "Images",
                "explicit" => "Chosen",
                _ => "Pictures",
            })
            .join("Screenshots");
        let files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        assert_frame(&files[0], &before);
        assert!(
            compositor
                .visible_notice_text()
                .unwrap()
                .contains(&files[0].display().to_string())
        );
    }

    fn assert_frame(path: &std::path::Path, before: &std::path::Path) {
        let actual = image::open(path).unwrap().to_rgba8();
        let expected = image::open(before).unwrap().to_rgba8();
        assert_eq!(actual.dimensions(), (1280, 720));
        assert_eq!(*actual.get_pixel(640, 360), image::Rgba([0, 0, 0, 255]));
        assert_eq!(*actual.get_pixel(16, 16), image::Rgba([32, 32, 32, 255]));
        assert_eq!(*actual.get_pixel(16, 703), image::Rgba([47, 65, 88, 255]));
        assert_eq!(
            image::imageops::crop_imm(&actual, 0, 0, 1280, 650).to_image(),
            image::imageops::crop_imm(&expected, 0, 0, 1280, 650).to_image()
        );
        assert_eq!(path.extension().unwrap(), "png");
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("Screenshot-")
        );
    }

    #[expect(clippy::disallowed_methods, reason = "test subprocess")]
    fn isolated_probe(mode: &str) {
        let directory = tempfile::tempdir().unwrap();
        let pictures = directory.path().join("Chosen");
        let config = directory.path().join("config");
        std::fs::create_dir(&config).unwrap();
        if mode == "configured" {
            std::fs::write(
                config.join("user-dirs.dirs"),
                "XDG_PICTURES_DIR=\"$HOME/Images\"\n",
            )
            .unwrap();
        }
        if mode == "failure" {
            std::fs::write(&pictures, "occupied").unwrap();
        }
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        let _configured = command
            .args([
                "--exact",
                "tests::screenshot_menu_saves_the_frame_without_the_menu",
            ])
            .env("SCREENSHOT_PROBE", mode)
            .env("HOME", directory.path())
            .env("XDG_CONFIG_HOME", config)
            .env("XDG_DATA_HOME", directory.path().join("data"))
            .env("XDG_DATA_DIRS", directory.path().join("none"))
            .env("TEHUTI_TEST_DATA_ROOT", directory.path())
            .env("TEHUTI_TEST_SIZE", "1280x720")
            .env_remove("XDG_PICTURES_DIR");
        if matches!(mode, "explicit" | "failure") {
            let _pictures = command.env("XDG_PICTURES_DIR", pictures);
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success(),
            "{mode}: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    fn select_screenshot(driver: &mut Driver, compositor: &mut Compositor) {
        let _held = driver
            .execute(
                compositor,
                Request::Hold {
                    button: ButtonName::Guide,
                },
            )
            .unwrap();
        let _elapsed = driver
            .execute(compositor, Request::Advance { milliseconds: 500 })
            .unwrap();
        let _released = driver
            .execute(
                compositor,
                Request::Release {
                    button: ButtonName::Guide,
                },
            )
            .unwrap();
        // Screenshot is second from the bottom; Reboot and Shut Down may be hidden above it.
        let from_bottom = tehuti_core::menu::ITEMS
            .iter()
            .rev()
            .position(|item| item.key() == "screenshot")
            .expect("Screenshot menu item");
        for _ in 0..=from_bottom {
            let _moved = driver
                .execute(
                    compositor,
                    Request::Press {
                        button: ButtonName::DpadUp,
                    },
                )
                .unwrap();
        }
        let _selected = driver
            .execute(
                compositor,
                Request::Press {
                    button: ButtonName::South,
                },
            )
            .unwrap();
    }
}
