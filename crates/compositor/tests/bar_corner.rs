use core::time::Duration;
use std::{fs, path::Path, time::Instant};

use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::wayland_server::Display,
    utils::Transform,
};
use tehuti::{
    backend::Backend,
    bar::Buffer,
    brightness,
    driver::{Driver, Request, headless_output},
    input_choice_store::Store,
    quick_info::Source,
    state::Compositor,
    volume,
};
use tehuti_core::{
    bar::Font,
    bar_corner::{Item, Reading, Symbol},
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const BAR_BG_RGBA: [u8; 4] = [20, 24, 30, 255];
const CORNER_BG_RGBA: [u8; 4] = [47, 65, 88, 255];
const NORMAL_FG_RGBA: [u8; 4] = [229, 235, 239, 255];
const DIVIDER_RGBA: [u8; 4] = [128, 142, 160, 255];

const CORNER_BG_BGRA: [u8; 4] = [88, 65, 47, 255];
const DIVIDER_BGRA: [u8; 4] = [160, 142, 128, 255];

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

fn wait_for_corner(desktop: &mut Compositor, expected: &[Reading]) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        tick(desktop, Duration::ZERO);
        if desktop.bar_corner_readings("14:35") == expected {
            return;
        }
        std::thread::yield_now();
    }
    assert_eq!(
        desktop.bar_corner_readings("14:35"),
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

fn backlight(root: &Path, value: &str, max: &str) -> std::io::Result<()> {
    let panel = root.join("backlight/panel");
    fs::create_dir_all(&panel)?;
    fs::write(panel.join("max_brightness"), max)?;
    fs::write(panel.join("brightness"), value)
}

fn mutable_audio_backend(speaker_muted: bool, mic_muted: bool) -> std::io::Result<volume::Backend> {
    let mut speaker = speaker_muted;
    let mut mic = mic_muted;
    volume::Backend::with_command(move |args| {
        let muted = match args.get(1).map(String::as_str) {
            Some("@DEFAULT_AUDIO_SINK@") => &mut speaker,
            Some("@DEFAULT_AUDIO_SOURCE@") => &mut mic,
            _ => return Err("no device".into()),
        };
        if args.first().map(String::as_str) == Some("set-mute") {
            *muted = args.get(2).map(String::as_str) == Some("1");
        }
        Ok(if *muted {
            "Volume: 0.70 [MUTED]"
        } else {
            "Volume: 0.70"
        }
        .into())
    })
}

fn capture_bar(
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
    Ok(image::imageops::crop_imm(&image, 0, bottom, image.width(), 32).to_image())
}

fn corner_start_rgba(bar: &image::RgbaImage) -> Option<u32> {
    let last = bar.width().checked_sub(1)?;
    if bar.get_pixel(last, 0).0 != CORNER_BG_RGBA {
        return None;
    }
    let mut start = last;
    while let Some(previous) = start.checked_sub(1) {
        if bar.get_pixel(previous, 0).0 != CORNER_BG_RGBA {
            break;
        }
        start = previous;
    }
    Some(start)
}

fn corner_start_bgra(pixels: &[u8], width: usize) -> Option<usize> {
    let last = width.checked_sub(1)?;
    if pixel_bgra(pixels, width, last, 0) != CORNER_BG_BGRA {
        return None;
    }
    let mut start = last;
    while let Some(previous) = start.checked_sub(1) {
        if pixel_bgra(pixels, width, previous, 0) != CORNER_BG_BGRA {
            break;
        }
        start = previous;
    }
    Some(start)
}

const fn is_red(pixel: [u8; 4]) -> bool {
    pixel[0] > 200 && pixel[1] < 120 && pixel[2] < 120
}

fn lit_coords(bar: &image::RgbaImage, start_x: u32, end_x: u32) -> Vec<(u32, u32)> {
    let mut coords = Vec::new();
    for y in 0..bar.height() {
        for x in start_x..end_x {
            if bar.get_pixel(x, y).0 != CORNER_BG_RGBA {
                coords.push((x, y));
            }
        }
    }
    coords
}

fn has_diagonal_slash(coords: &[(u32, u32)]) -> bool {
    let Some(min_x) = coords.iter().map(|(x, _)| *x).min() else {
        return false;
    };
    let Some(min_y) = coords.iter().map(|(_, y)| *y).min() else {
        return false;
    };
    let mut run = 0usize;
    for step in 0..16u32 {
        if coords.contains(&(min_x.saturating_add(step), min_y.saturating_add(step))) {
            run = run.saturating_add(1);
        }
    }
    run >= 12
}

fn divider_runs_rgba(bar: &image::RgbaImage, corner_start: u32) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut active = None;
    for x in corner_start..bar.width() {
        let has_divider = (0..bar.height()).any(|y| bar.get_pixel(x, y).0 == DIVIDER_RGBA);
        match (active, has_divider) {
            (None, true) => active = Some(x),
            (Some(start), false) => {
                runs.push((start, x));
                active = None;
            }
            _ => {}
        }
    }
    if let Some(start) = active {
        runs.push((start, bar.width()));
    }
    runs
}

fn output_at(width: i32, height: i32, scale: i32) -> Output {
    let output = Output::new(
        "corner-test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Tehuti".into(),
            model: "Test".into(),
        },
    );
    output.change_current_state(
        Some(Mode {
            size: (width, height).into(),
            refresh: 60_000,
        }),
        Some(Transform::Normal),
        Some(Scale::Integer(scale)),
        None,
    );
    output
}

fn render_corner_bgra(
    output: &Output,
    font: Font,
    readings: &[Reading],
) -> Result<(usize, usize, Vec<u8>), Box<dyn core::error::Error>> {
    let mut bar = tehuti_core::bar::Bar::new();
    bar.font = font;
    let mut buffer = Buffer::default();
    let (memory, _) = buffer
        .update_corner(output, &bar, readings)
        .ok_or("missing bar buffer")?;
    let mut copy = memory.clone();
    let mut pixels = Vec::new();
    copy.render().draw(|bytes| {
        pixels.extend_from_slice(bytes);
        Ok::<_, core::convert::Infallible>(Vec::new())
    })?;
    let scale = usize::try_from(output.current_scale().integer_scale().max(1))?;
    let mode = output.current_mode().ok_or("missing output mode")?;
    let width = usize::try_from(mode.size.w)?;
    Ok((width, 32usize.saturating_mul(scale), pixels))
}

fn pixel_bgra(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let offset = y.saturating_mul(width).saturating_add(x).saturating_mul(4);
    pixels
        .get(offset..offset.saturating_add(4))
        .and_then(|slice| slice.try_into().ok())
        .unwrap_or_default()
}

fn column_is_pure_bg_bgra(pixels: &[u8], width: usize, height: usize, x: usize) -> bool {
    (0..height).all(|y| pixel_bgra(pixels, width, x, y) == CORNER_BG_BGRA)
}

fn box_pixels_bgra(pixels: &[u8], width: usize, left: usize, right: usize, height: usize) -> Vec<[u8; 4]> {
    let mut result = Vec::new();
    for y in 0..height {
        for x in left..right {
            result.push(pixel_bgra(pixels, width, x, y));
        }
    }
    result
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn corner_sound_and_mic_draw_symbols_without_words() -> TestResult {
    let config = tempfile::tempdir()?;
    let shot = config.path().join("frame.png");
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    desktop.set_volume_backend(mutable_audio_backend(false, false)?);
    headless_output(&display.handle(), &mut desktop)?;
    let mut driver = Driver::bind(config.path(), Backend::Nested)?;

    fs::write(config.path().join("bar-corner.json"), "[]")?;
    tick(&mut desktop, Duration::from_secs(1));
    let empty_bar = capture_bar(&mut driver, &mut desktop, &shot)?;

    fs::write(config.path().join("bar-corner.json"), r#"["sound","mic"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    let expected = [Reading::Sound { muted: false }, Reading::Mic { muted: false }];
    wait_for_corner(&mut desktop, &expected);
    assert_eq!(expected[0].symbol(), Some(Symbol::Speaker { muted: false }));
    assert_eq!(expected[1].symbol(), Some(Symbol::Mic { muted: false }));
    assert!(expected.iter().all(|reading| reading.text().is_none()));

    let both_bar = capture_bar(&mut driver, &mut desktop, &shot)?;
    assert_ne!(both_bar, empty_bar, "symbols change the bar pixels");
    let start = corner_start_rgba(&both_bar).ok_or("missing corner chip")?;
    assert!(
        both_bar.width() - start < 100,
        "two symbols stay compact instead of drawing words"
    );
    assert_eq!(both_bar.get_pixel(start - 1, 16).0, BAR_BG_RGBA);

    let output = output_at(1280, 720, 1);
    let (width, height, mono) = render_corner_bgra(&output, Font::LiberationMono, &expected)?;
    let (_, _, bitmap) = render_corner_bgra(&output, Font::Bitmap, &expected)?;
    let corner_start = corner_start_bgra(&mono, width).ok_or("missing rendered corner")?;
    assert_eq!(
        box_pixels_bgra(&mono, width, corner_start, width, height),
        box_pixels_bgra(&bitmap, width, corner_start, width, height),
        "sound and mic draw code symbols without font words"
    );

    fs::write(config.path().join("bar-corner.json"), r#"["sound"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    wait_for_corner(&mut desktop, &[Reading::Sound { muted: false }]);
    let sound_only = capture_bar(&mut driver, &mut desktop, &shot)?;

    fs::write(config.path().join("bar-corner.json"), r#"["mic"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    wait_for_corner(&mut desktop, &[Reading::Mic { muted: false }]);
    let mic_only = capture_bar(&mut driver, &mut desktop, &shot)?;
    assert_ne!(
        sound_only, mic_only,
        "speaker and microphone have distinct shapes"
    );
    Ok(())
}

fn assert_mute_roundtrip(
    driver: &mut Driver,
    desktop: &mut Compositor,
    config_dir: &Path,
    shot: &Path,
    spec: (&str, &str, &str, &Reading, &Reading),
) -> TestResult {
    let (json, mute_phrase, unmute_phrase, unmuted_reading, muted_reading) = spec;
    fs::write(config_dir.join("bar-corner.json"), json)?;
    tick(desktop, Duration::from_secs(1));
    wait_for_corner(desktop, core::slice::from_ref(unmuted_reading));
    let unmuted_bar = capture_bar(driver, desktop, shot)?;
    let start = corner_start_rgba(&unmuted_bar).ok_or("missing corner")?;
    let unmuted_lit = lit_coords(&unmuted_bar, start, unmuted_bar.width());
    assert!(!unmuted_lit.is_empty(), "unmuted symbol has visible pixels");
    assert!(
        unmuted_lit
            .iter()
            .all(|&(x, y)| unmuted_bar.get_pixel(x, y).0 == NORMAL_FG_RGBA),
        "unmuted symbol uses normal bar text colour"
    );

    desktop.handle(&Event::Speech {
        text: Text::new(mute_phrase.into())?,
    });
    wait_for_corner(desktop, core::slice::from_ref(muted_reading));
    let muted_bar = capture_bar(driver, desktop, shot)?;
    let muted_lit = lit_coords(&muted_bar, start, muted_bar.width());
    assert!(
        muted_lit
            .iter()
            .all(|&(x, y)| is_red(muted_bar.get_pixel(x, y).0)),
        "muted symbol is red"
    );
    assert_ne!(unmuted_lit, muted_lit, "muting changes the symbol shape");
    assert!(has_diagonal_slash(&muted_lit), "muted symbol has a slash");

    desktop.handle(&Event::Speech {
        text: Text::new(unmute_phrase.into())?,
    });
    wait_for_corner(desktop, core::slice::from_ref(unmuted_reading));
    let restored = capture_bar(driver, desktop, shot)?;
    let restored_lit = lit_coords(&restored, start, restored.width());
    assert_eq!(restored_lit, unmuted_lit, "unmuting restores the symbol shape");
    assert!(
        restored_lit
            .iter()
            .all(|&(x, y)| restored.get_pixel(x, y).0 == NORMAL_FG_RGBA),
        "unmuting restores the normal bar text colour"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn corner_muted_symbols_are_red_and_slashed() -> TestResult {
    let config = tempfile::tempdir()?;
    let shot = config.path().join("frame.png");
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    desktop.set_volume_backend(mutable_audio_backend(false, false)?);
    headless_output(&display.handle(), &mut desktop)?;
    let mut driver = Driver::bind(config.path(), Backend::Nested)?;

    let cases = [
        (
            r#"["sound"]"#,
            "mute",
            "unmute",
            Reading::Sound { muted: false },
            Reading::Sound { muted: true },
        ),
        (
            r#"["mic"]"#,
            "microphone mute",
            "microphone on",
            Reading::Mic { muted: false },
            Reading::Mic { muted: true },
        ),
    ];
    for (json, mute_phrase, unmute_phrase, unmuted_reading, muted_reading) in &cases {
        assert_mute_roundtrip(
            &mut driver,
            &mut desktop,
            config.path(),
            &shot,
            (json, mute_phrase, unmute_phrase, unmuted_reading, muted_reading),
        )?;
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn corner_battery_and_brightness_pair_a_symbol_with_a_percentage() -> TestResult {
    let config = tempfile::tempdir()?;
    let shot = config.path().join("frame.png");
    battery(config.path())?;
    backlight(config.path(), "82", "100")?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    headless_output(&display.handle(), &mut desktop)?;
    let mut driver = Driver::bind(config.path(), Backend::Nested)?;

    fs::write(config.path().join("bar-corner.json"), r#"["battery"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    wait_for_corner(&mut desktop, &[Reading::Battery(82)]);
    assert_eq!(Reading::Battery(82).symbol(), Some(Symbol::Battery));
    assert_eq!(Reading::Battery(82).text().as_deref(), Some("82%"));
    let battery_bar = capture_bar(&mut driver, &mut desktop, &shot)?;

    fs::write(config.path().join("bar-corner.json"), r#"["brightness"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    wait_for_corner(&mut desktop, &[Reading::Brightness(82)]);
    assert_eq!(Reading::Brightness(82).symbol(), Some(Symbol::Sun));
    assert_eq!(Reading::Brightness(82).text().as_deref(), Some("82%"));
    let brightness_bar = capture_bar(&mut driver, &mut desktop, &shot)?;

    let start = corner_start_rgba(&battery_bar).ok_or("missing battery corner")?;
    assert_eq!(corner_start_rgba(&brightness_bar), Some(start));
    assert!(
        battery_bar.width() - start < 110,
        "symbol and percentage stay narrower than BAT/BRT words"
    );
    let symbol_left = start + 16;
    let symbol_right = symbol_left + 20;
    let text_left = symbol_right + 6;
    assert_ne!(
        image::imageops::crop_imm(&battery_bar, symbol_left, 0, 20, 32).to_image(),
        image::imageops::crop_imm(&brightness_bar, symbol_left, 0, 20, 32).to_image(),
        "battery and brightness draw distinct symbols"
    );
    assert_eq!(
        image::imageops::crop_imm(&battery_bar, text_left, 0, battery_bar.width() - text_left, 32).to_image(),
        image::imageops::crop_imm(
            &brightness_bar,
            text_left,
            0,
            brightness_bar.width() - text_left,
            32
        )
        .to_image(),
        "both draw the same 82% percentage text"
    );

    backlight(config.path(), "40", "100")?;
    tick(&mut desktop, Duration::from_secs(6));
    wait_for_corner(&mut desktop, &[Reading::Brightness(40)]);
    let dimmer_bar = capture_bar(&mut driver, &mut desktop, &shot)?;
    assert_ne!(dimmer_bar, brightness_bar, "percentage change updates the bar");
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn corner_date_is_short_while_the_spoken_date_is_unchanged() -> TestResult {
    let config = tempfile::tempdir()?;
    let shot = config.path().join("frame.png");
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    desktop.set_quick_info_source(Source::with_paths_and_clock(config.path().join("power"), || {
        ("10:18".into(), "Fri 2026-12-25".into())
    }));
    headless_output(&display.handle(), &mut desktop)?;
    let mut driver = Driver::bind(config.path(), Backend::Nested)?;

    fs::write(config.path().join("bar-corner.json"), r#"["date"]"#)?;
    tick(&mut desktop, Duration::from_secs(1));
    assert_eq!(
        desktop.bar_corner_readings("10:18"),
        [Reading::Date("Fri 25 Dec".into())]
    );
    let date_bar = capture_bar(&mut driver, &mut desktop, &shot)?;
    let start = corner_start_rgba(&date_bar).ok_or("missing date corner")?;
    assert_eq!(
        date_bar.width() - start,
        10 * 16 + 24,
        "corner draws the 10-character short date"
    );

    desktop.handle(&Event::Speech {
        text: Text::new("date".into())?,
    });
    assert_eq!(
        desktop.visible_notice_text().as_deref(),
        Some("date: Fri 2026-12-25"),
        "spoken date keeps the full format"
    );

    desktop.set_quick_info_source(Source::with_paths_and_clock(config.path().join("power"), || {
        ("09:05".into(), "Mon 2026-01-05".into())
    }));
    assert_eq!(
        desktop.bar_corner_readings("09:05"),
        [Reading::Date("Mon 5 Jan".into())]
    );
    desktop.handle(&Event::Speech {
        text: Text::new("date".into())?,
    });
    assert_eq!(
        desktop.visible_notice_text().as_deref(),
        Some("date: Mon 2026-01-05")
    );
    Ok(())
}

fn assert_dividers_between_groups(bar: &image::RgbaImage, expected_dividers: usize) -> TestResult {
    let start = corner_start_rgba(bar).ok_or("missing corner chip")?;
    let divs = divider_runs_rgba(bar, start);
    assert_eq!(divs.len(), expected_dividers, "divider count matches gaps");
    let mut boundaries = vec![start];
    for (div_left, div_right) in &divs {
        assert!(
            lit_coords(bar, div_left.saturating_sub(1), *div_left).is_empty(),
            "gap before divider"
        );
        assert!(
            lit_coords(bar, *div_right, div_right.saturating_add(1)).is_empty(),
            "gap after divider"
        );
        boundaries.push(*div_left);
        boundaries.push(*div_right);
    }
    boundaries.push(bar.width());
    for pair in boundaries.as_chunks::<2>().0 {
        assert!(
            !lit_coords(bar, pair[0], pair[1]).is_empty(),
            "each group between dividers holds a reading"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn corner_readings_are_separated_by_dividers() -> TestResult {
    let config = tempfile::tempdir()?;
    let shot = config.path().join("frame.png");
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    headless_output(&display.handle(), &mut desktop)?;
    let mut driver = Driver::bind(config.path(), Backend::Nested)?;

    for (json, expected, dividers) in [
        (r#"["clock"]"#, vec![Reading::Clock("14:35".into())], 0),
        (
            r#"["clock","sound"]"#,
            vec![Reading::Clock("14:35".into()), Reading::Sound { muted: false }],
            1,
        ),
        (
            r#"["clock","mic","date","sound"]"#,
            vec![
                Reading::Clock("14:35".into()),
                Reading::Mic { muted: true },
                Reading::Date("Wed 25 Nov".into()),
                Reading::Sound { muted: false },
            ],
            3,
        ),
    ] {
        fs::write(config.path().join("bar-corner.json"), json)?;
        tick(&mut desktop, Duration::from_secs(1));
        wait_for_corner(&mut desktop, &expected);
        let bar = capture_bar(&mut driver, &mut desktop, &shot)?;
        assert_dividers_between_groups(&bar, dividers)?;
    }
    Ok(())
}

fn check_scaled_corner(
    output: &Output,
    font: Font,
    readings: &[Reading],
    unit: usize,
) -> Result<Vec<Vec<[u8; 4]>>, Box<dyn core::error::Error>> {
    let (width, height, pixels) = render_corner_bgra(output, font, readings)?;
    let corner_start = corner_start_bgra(&pixels, width).ok_or("missing corner chip")?;
    for row in [0, height.saturating_sub(1)] {
        assert!(
            (corner_start..width).all(|x| pixel_bgra(&pixels, width, x, row) == CORNER_BG_BGRA),
            "nothing touches the top or bottom bar edge"
        );
    }
    for x in width.saturating_sub(8usize.saturating_mul(unit))..width {
        assert!(
            column_is_pure_bg_bgra(&pixels, width, height, x),
            "right margin stays clear"
        );
    }
    let divider_columns = (corner_start..width)
        .filter(|&x| (0..height).any(|y| pixel_bgra(&pixels, width, x, y) == DIVIDER_BGRA))
        .count();
    assert_eq!(
        divider_columns,
        readings.len().saturating_sub(1).saturating_mul(unit),
        "every neighbouring pair has a scaled divider"
    );
    let mut cursor = corner_start.saturating_add(16usize.saturating_mul(unit));
    let mut boxes = Vec::new();
    for (index, reading) in readings.iter().enumerate() {
        if index > 0 {
            let before = cursor..cursor.saturating_add(8usize.saturating_mul(unit));
            let after = cursor.saturating_add(9usize.saturating_mul(unit))
                ..cursor.saturating_add(17usize.saturating_mul(unit));
            assert!(
                before
                    .chain(after)
                    .all(|x| column_is_pure_bg_bgra(&pixels, width, height, x)),
                "gaps around dividers stay clear"
            );
            cursor = cursor.saturating_add(17usize.saturating_mul(unit));
        }
        cursor = check_reading_span(&pixels, width, height, cursor, unit, reading, &mut boxes);
    }
    Ok(boxes)
}

fn check_reading_span(
    pixels: &[u8],
    width: usize,
    height: usize,
    cursor: usize,
    unit: usize,
    reading: &Reading,
    boxes: &mut Vec<Vec<[u8; 4]>>,
) -> usize {
    let symbol_end = cursor.saturating_add(20usize.saturating_mul(unit));
    match reading {
        Reading::Clock(text) | Reading::Date(text) => {
            cursor.saturating_add(text.chars().count().saturating_mul(16).saturating_mul(unit))
        }
        Reading::Sound { .. } | Reading::Mic { .. } => {
            let span = box_pixels_bgra(pixels, width, cursor, symbol_end, height);
            assert!(
                span.iter().any(|pixel| *pixel != CORNER_BG_BGRA),
                "symbol is visible"
            );
            boxes.push(span);
            symbol_end
        }
        Reading::Battery(_) | Reading::Brightness(_) => {
            let span = box_pixels_bgra(pixels, width, cursor, symbol_end, height);
            assert!(
                span.iter().any(|pixel| *pixel != CORNER_BG_BGRA),
                "symbol is visible"
            );
            boxes.push(span);
            let gap_end = symbol_end.saturating_add(6usize.saturating_mul(unit));
            assert!(
                (symbol_end..gap_end).all(|x| column_is_pure_bg_bgra(pixels, width, height, x)),
                "gap between symbol and percentage stays clear"
            );
            gap_end.saturating_add(48usize.saturating_mul(unit))
        }
    }
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn corner_symbols_fit_the_bar_at_scale_one_and_two() -> TestResult {
    let readings = [
        Reading::Clock("10:18".into()),
        Reading::Mic { muted: true },
        Reading::Date("Fri 25 Dec".into()),
        Reading::Sound { muted: false },
        Reading::Battery(82),
        Reading::Brightness(40),
    ];
    for scale in [1i32, 2] {
        let unit = usize::try_from(scale)?;
        let output = output_at(1920 * scale, 1080 * scale, scale);
        let mono = check_scaled_corner(&output, Font::LiberationMono, &readings, unit)?;
        let bitmap = check_scaled_corner(&output, Font::Bitmap, &readings, unit)?;
        assert_eq!(
            mono, bitmap,
            "symbols look identical in both bar fonts at scale {scale}"
        );
    }
    Ok(())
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
    assert_eq!(
        desktop.bar_corner_readings("14:35"),
        [Reading::Clock("14:35".into())]
    );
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
    backlight(config.path(), "80", "200")?;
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
        &[
            Reading::Mic { muted: true },
            Reading::Date("Wed 25 Nov".into()),
            Reading::Brightness(40),
            Reading::Clock("14:35".into()),
            Reading::Sound { muted: false },
            Reading::Battery(82),
        ],
    );
    fs::write(&path, "[]")?;
    tick(&mut desktop, Duration::from_secs(1));
    assert_eq!(desktop.settings().bar_corner.items(), []);
    assert_eq!(desktop.bar_corner_readings("14:35"), []);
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
    backlight(config.path(), "64", "100")?;
    fs::write(
        config.path().join("bar-corner.json"),
        r#"["battery","clock","brightness"]"#,
    )?;
    let display = Display::new()?;
    let mut desktop = desktop(&display, config.path())?;
    wait_for_corner(
        &mut desktop,
        &[
            Reading::Battery(82),
            Reading::Clock("14:35".into()),
            Reading::Brightness(64),
        ],
    );
    fs::remove_dir_all(config.path().join("backlight/panel"))?;
    fs::remove_dir_all(config.path().join("power"))?;
    tick(&mut desktop, Duration::from_secs(6));
    wait_for_corner(&mut desktop, &[Reading::Clock("14:35".into())]);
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
    wait_for_corner(&mut desktop, &[Reading::Brightness(30)]);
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
    assert_eq!(
        desktop.bar_corner_readings("14:35"),
        [Reading::Clock("14:35".into()), Reading::Date("Wed 25 Nov".into())]
    );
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
    assert_eq!(
        desktop.bar_corner_readings("14:35"),
        [Reading::Date("Wed 25 Nov".into())]
    );
    open_corner(&mut desktop);
    tap(&mut desktop, ButtonName::South);
    tap(&mut desktop, ButtonName::East);
    tap(&mut desktop, ButtonName::East);
    assert_eq!(
        desktop.bar_corner_readings("14:35"),
        [Reading::Date("Wed 25 Nov".into()), Reading::Clock("14:35".into())]
    );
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
        assert_eq!(desktop.bar_corner_readings("14:35"), []);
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
        desktop.set_volume_backend(mutable_audio_backend(false, true)?);
        fs::write(config.path().join("bar-corner.json"), r#"["sound","mic"]"#)?;
        tick(&mut desktop, Duration::from_secs(1));
        wait_for_corner(
            &mut desktop,
            &[Reading::Sound { muted: false }, Reading::Mic { muted: true }],
        );
        for (phrase, expected) in [
            (
                "mute",
                [Reading::Sound { muted: true }, Reading::Mic { muted: true }],
            ),
            (
                "microphone on",
                [Reading::Sound { muted: true }, Reading::Mic { muted: false }],
            ),
        ] {
            desktop.handle(&Event::Speech {
                text: Text::new(phrase.into())?,
            });
            wait_for_corner(&mut desktop, &expected);
        }
        desktop.set_volume_backend(volume::Backend::with_command(|_| Err("no device".into()))?);
        tick(&mut desktop, Duration::from_secs(6));
        wait_for_corner(&mut desktop, &[]);
        Ok(())
    }

    #[test]
    fn unknown_names_keep_recognised_items_and_settings_saves_them() -> TestResult {
        let config = tempfile::tempdir()?;
        let path = config.path().join("bar-corner.json");
        fs::write(&path, r#"["date","batery","mic"]"#)?;
        let display = Display::new()?;
        let mut desktop = desktop(&display, config.path())?;
        wait_for_corner(
            &mut desktop,
            &[Reading::Date("Wed 25 Nov".into()), Reading::Mic { muted: true }],
        );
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
        assert_eq!(
            desktop.bar_corner_readings("14:35"),
            [Reading::Clock("14:35".into())]
        );
        assert_eq!(desktop.settings().bar_corner.items(), [Item::Clock]);
        Ok(())
    }
}
