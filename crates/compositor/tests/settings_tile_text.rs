use smithay::reexports::wayland_server::Display;
use tehuti::{
    settings::{ellipsize_tile_text, tile_text_width, wrap_tile_text},
    state::Compositor,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

const SCREEN: [u8; 4] = [20, 14, 8, 255];
const CYAN: [u8; 4] = [240, 218, 64, 255];

fn tile_font_sizes(side: usize) -> Vec<usize> {
    let mut sizes = vec![
        side.checked_div(14).unwrap_or(8).max(8),
        side.checked_div(10).unwrap_or(8).max(8),
        side.checked_div(7).unwrap_or(8).max(8),
        8,
    ];
    if side == 192 {
        sizes.push(24);
    }
    sizes.sort_unstable();
    sizes.dedup();
    sizes
}

fn tap(compositor: &mut Compositor, name: ButtonName) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        compositor.handle(&Event::Button { name, state });
    }
}

fn render_settings(compositor: &Compositor, size: (i32, i32)) -> TestResult<Vec<[u8; 4]>> {
    let mut buffer = compositor
        .settings_buffer(size)
        .ok_or("missing settings artwork")?;
    let mut pixels = Vec::new();
    buffer.render().draw(|bytes| {
        pixels = bytes.as_chunks::<4>().0.to_vec();
        Ok::<_, core::convert::Infallible>(Vec::new())
    })?;
    Ok(pixels)
}

fn assert_focused_tile_clear(pixels: &[[u8; 4]], row: usize, col: usize, origin: (usize, usize)) {
    let (tile_x, tile_y) = origin;
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        pixels
            .get(y.saturating_mul(1280).saturating_add(x))
            .copied()
            .unwrap_or(SCREEN)
    };
    for y in tile_y.saturating_add(14)..tile_y.saturating_add(86) {
        for x in tile_x..tile_x.saturating_add(4) {
            assert_eq!(
                pixel(x, y),
                CYAN,
                "left 4px border of focused tile ({row},{col}) touched at ({x},{y})"
            );
        }
        for x in tile_x.saturating_add(96)..tile_x.saturating_add(100) {
            assert_eq!(
                pixel(x, y),
                CYAN,
                "right 4px border of focused tile ({row},{col}) touched at ({x},{y})"
            );
        }
    }
    for y in tile_y..tile_y.saturating_add(100) {
        for x in [
            tile_x.saturating_sub(2),
            tile_x.saturating_sub(1),
            tile_x.saturating_add(100),
            tile_x.saturating_add(101),
        ] {
            assert_eq!(
                pixel(x, y),
                SCREEN,
                "outside focused tile ({row},{col}) inked at ({x},{y})"
            );
        }
    }
}

fn assert_input_fixture_tiles_clear_of_edges() -> TestResult {
    let display = Display::<Compositor>::new()?;
    let mut compositor = Compositor::new(&display.handle())?;
    compositor.handle(&Event::Speech {
        text: Text::new("Pop the hood.".into())?,
    });
    tap(&mut compositor, ButtonName::DpadDown);
    tap(&mut compositor, ButtonName::South);
    compositor.show_fixture("input")?;

    let tiles: [(usize, usize, (usize, usize)); 3] =
        [(0, 3, (422, 222)), (2, 5, (650, 506)), (2, 7, (878, 506))];
    for (row, col, origin) in tiles {
        for _ in 0..4 {
            tap(&mut compositor, ButtonName::DpadUp);
        }
        for _ in 0..row {
            tap(&mut compositor, ButtonName::DpadDown);
        }
        for _ in 0..8 {
            tap(&mut compositor, ButtonName::DpadLeft);
        }
        for _ in 0..col {
            tap(&mut compositor, ButtonName::DpadRight);
        }
        assert_eq!(
            compositor.settings().input.focus,
            tehuti_core::tiles::Focus { row, col },
            "focus must reach tile ({row},{col})"
        );
        let pixels = render_settings(&compositor, (1280, 720))?;
        assert_focused_tile_clear(&pixels, row, col, origin);
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn wide_device_names_stay_inside_their_tiles() -> TestResult {
    let forty_w = "W".repeat(40);
    let names = [
        "DUALSENSE WIRELESS CONTROLLER #4",
        "NETWORK RTP STREAM",
        forty_w.as_str(),
    ];
    for side in 60_usize..=200 {
        let limit = side.saturating_sub(8);
        for points in tile_font_sizes(side) {
            for name in names {
                let lines = wrap_tile_text(name, side, points, 3);
                assert!(
                    !lines.is_empty(),
                    "{name:?} produced no lines at side {side} points {points}"
                );
                assert!(
                    lines.len() <= 3,
                    "{name:?} produced {} lines at side {side} points {points}",
                    lines.len()
                );
                for line in &lines {
                    let measured = tile_text_width(line, points);
                    assert!(
                        measured <= limit,
                        "{name:?} line {line:?} measured {measured}px > {limit}px at side {side} points {points}"
                    );
                }
            }
        }
    }

    let rtp_lines = wrap_tile_text("NETWORK RTP STREAM", 100, 8, 3);
    assert_eq!(
        rtp_lines.join(" "),
        "NETWORK RTP STREAM",
        "NETWORK RTP STREAM breaks at spaces without dropping characters at side 100"
    );
    let wide_word_lines = wrap_tile_text(&forty_w, 100, 8, 3);
    assert!(
        wide_word_lines.last().is_some_and(|line| line.ends_with("..")),
        "a 40-letter W word truncated to 3 lines ends in two dots at side 100"
    );

    assert_input_fixture_tiles_clear_of_edges()
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn the_bottom_line_of_a_tile_is_cut_by_its_measured_width() {
    let long_m = "M".repeat(40);
    let foot_labels = ["STREAMED: SUNSHINE", long_m.as_str()];
    let mut saw_cut_streamed = false;
    for side in 60_usize..=200 {
        let limit = side.saturating_sub(8);
        let foot_sizes = [
            side.checked_div(14).unwrap_or(8).max(8),
            side.checked_div(10).unwrap_or(8).max(8),
            8,
        ];
        for points in foot_sizes {
            for text in foot_labels {
                let fitted = ellipsize_tile_text(text, side, points);
                let measured = tile_text_width(&fitted, points);
                assert!(
                    measured <= limit,
                    "{text:?} bottom line {fitted:?} measured {measured}px > {limit}px at side {side} points {points}"
                );
                if fitted != text {
                    assert!(
                        fitted.ends_with(".."),
                        "cut bottom line {fitted:?} from {text:?} must end in two dots at side {side} points {points}"
                    );
                    if text == "STREAMED: SUNSHINE" {
                        saw_cut_streamed = true;
                    }
                }
            }
            let cut_m = ellipsize_tile_text(&long_m, side, points);
            assert!(
                cut_m != long_m && cut_m.ends_with(".."),
                "40-letter M run must be cut and end in two dots at side {side} points {points}"
            );
        }
    }
    assert!(
        saw_cut_streamed,
        "STREAMED: SUNSHINE must be cut when wider than the tile interior"
    );
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn short_tile_names_are_drawn_whole() {
    let side = 100_usize;
    let points = side.checked_div(14).unwrap_or(8).max(8);
    let limit = side.saturating_sub(8);
    for name in ["ALL", "AUTO", "GENERIC PAD #7"] {
        let lines = wrap_tile_text(name, side, points, 3);
        assert_eq!(
            lines.join(" "),
            name,
            "{name:?} must keep all its characters at the 100-pixel tile size"
        );
        for line in &lines {
            assert!(
                tile_text_width(line, points) <= limit,
                "{name:?} line {line:?} must stay within {limit}px"
            );
        }
    }
    for short_foot in ["ALL", "AUTO", "USB", "OFF", "ENABLED"] {
        assert_eq!(
            ellipsize_tile_text(short_foot, side, points),
            short_foot,
            "short bottom label {short_foot:?} must stay whole at side {side}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{TestResult, render_settings, tap};
    use smithay::reexports::wayland_server::Display;
    use tehuti::state::Compositor;
    use tehuti_core::dispatch::{ControllerInfo, Origin, Page, Settings};
    use tehuti_protocol::{ButtonName, Event, Text};

    const FACE: [u8; 4] = [36, 26, 14, 255];
    const FACE_FOCUSED: [u8; 4] = [65, 43, 12, 255];

    fn inked_row_runs(
        pixels: &[[u8; 4]],
        size: (usize, usize),
        tile_origin: (usize, usize),
        background: [u8; 4],
    ) -> Vec<(usize, usize)> {
        let (width, height) = size;
        let (tile_x, tile_y) = tile_origin;
        let x_start = tile_x.saturating_add(12).saturating_mul(width) / 1280;
        let x_end = tile_x.saturating_add(88).saturating_mul(width) / 1280;
        let y_start = tile_y.saturating_add(55).saturating_mul(height) / 720;
        let y_end = tile_y.saturating_add(96).saturating_mul(height) / 720;
        let tile_top = tile_y.saturating_mul(height) / 720;
        let mut runs = Vec::new();
        let mut run_start: Option<usize> = None;
        for row in y_start..y_end {
            let lit = (x_start..x_end).any(|column| {
                let pixel = pixels
                    .get(row.saturating_mul(width).saturating_add(column))
                    .copied()
                    .unwrap_or(background);
                pixel[0].abs_diff(background[0]) > 15
                    || pixel[1].abs_diff(background[1]) > 15
                    || pixel[2].abs_diff(background[2]) > 15
            });
            if lit {
                if run_start.is_none() {
                    run_start = Some(row);
                }
            } else if let Some(start) = run_start.take() {
                runs.push((start.saturating_sub(tile_top), row.saturating_sub(tile_top)));
            }
        }
        if let Some(start) = run_start {
            runs.push((start.saturating_sub(tile_top), y_end.saturating_sub(tile_top)));
        }
        runs
    }

    #[test]
    fn three_line_controller_names_stay_clear_of_their_icon_and_bottom_line() -> TestResult {
        let display = Display::<Compositor>::new()?;
        let mut compositor = Compositor::new(&display.handle())?;
        compositor.handle(&Event::Speech {
            text: Text::new("Pop the hood.".into())?,
        });
        tap(&mut compositor, ButtonName::DpadDown);
        tap(&mut compositor, ButtonName::South);
        compositor.show_fixture("input")?;
        for _ in 0..4 {
            tap(&mut compositor, ButtonName::DpadUp);
        }
        for _ in 0..3 {
            tap(&mut compositor, ButtonName::DpadRight);
        }

        let expected_bands: [(usize, usize); 7] = [(0, 4), (1, 3), (2, 3), (3, 5), (4, 4), (5, 4), (6, 2)];
        for (width, height) in [(1280_i32, 720_i32), (1920, 1080), (2560, 1440), (3840, 2160)] {
            let pixels = render_settings(&compositor, (width, height))?;
            let size = (usize::try_from(width)?, usize::try_from(height)?);
            for (col, min_bands) in expected_bands {
                let origin = (80_usize.saturating_add(col.saturating_mul(114)), 222);
                let background = if col == 3 { FACE_FOCUSED } else { FACE };
                let runs = inked_row_runs(&pixels, size, origin, background);
                assert!(
                    runs.len() >= min_bands,
                    "controller tile (0,{col}) at {width}x{height} merged vertical bands: {runs:?}"
                );
            }
        }

        let mut settings = Settings::default();
        settings.open = true;
        settings.page = Page::Input;
        settings.input.controllers = vec![ControllerInfo {
            origin: Origin::VirtualOther,
            name: "DualSense Wireless Controller".into(),
            key: "dualsense-4".into(),
            label: "DUALSENSE WIRELESS CONTROLLER #4".into(),
        }];
        for (width, height) in [(1280_i32, 720_i32), (2560, 1440), (3840, 2160)] {
            let mut buffer = tehuti::settings::buffer(&settings, "OFF", (width, height))
                .ok_or("missing settings artwork")?;
            let mut pixels = Vec::new();
            buffer.render().draw(|bytes| {
                pixels = bytes.as_chunks::<4>().0.to_vec();
                Ok::<_, core::convert::Infallible>(Vec::new())
            })?;
            let size = (usize::try_from(width)?, usize::try_from(height)?);
            let runs = inked_row_runs(&pixels, size, (80, 222), FACE_FOCUSED);
            assert!(
                runs.len() >= 5,
                "three-line controller name with VirtualOther caption merged at {width}x{height}: {runs:?}"
            );
        }
        Ok(())
    }
}
