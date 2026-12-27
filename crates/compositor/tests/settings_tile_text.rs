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
