use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    utils::Transform,
};
use tehuti::bar::Buffer;
use tehuti_core::{
    Level, State,
    bar::{Bar, Tone},
    speech::{SpeechInput, SpeechState},
    step,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const CONTEXT_BG: [u8; 4] = [88, 65, 47, 255];
const UNFOCUSED_BG: [u8; 4] = [55, 43, 34, 255];
const LIVE_BG: [u8; 4] = [119, 88, 36, 255];
const RESULT_BG: [u8; 4] = [77, 96, 42, 255];
const ERROR_BG: [u8; 4] = [65, 53, 138, 255];
const CLOCK_WIDTH: usize = 104;
const OUTPUT_WIDTH: i32 = 1280;
const OUTPUT_HEIGHT: i32 = 720;

fn output_sized(logical_width: i32, scale: i32) -> Output {
    let output = Output::new(
        "bar-column-indicators-test".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Tehuti".into(),
            model: "Test".into(),
        },
    );
    output.change_current_state(
        Some(Mode {
            size: (
                logical_width.saturating_mul(scale),
                OUTPUT_HEIGHT.saturating_mul(scale),
            )
                .into(),
            refresh: 60_000,
        }),
        Some(Transform::Normal),
        Some(Scale::Integer(scale)),
        None,
    );
    output
}

fn output(scale: i32) -> Output {
    output_sized(OUTPUT_WIDTH, scale)
}

fn render(buffer: &mut Buffer, output: &Output, bar: &Bar) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    let (memory, _) = buffer
        .update(output, bar, "12:34")
        .ok_or("bar buffer produced no image")?;
    let mut copy = memory.clone();
    let mut pixels = Vec::new();
    copy.render().draw(|bytes| {
        pixels.extend_from_slice(bytes);
        Ok::<_, core::convert::Infallible>(Vec::new())
    })?;
    Ok(pixels)
}

fn bar_pixels(output: &Output, bar: &Bar) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    let mut buffer = Buffer::default();
    render(&mut buffer, output, bar)
}

fn switch_to_columns(mut state: State) -> State {
    for button_state in [ButtonState::Pressed, ButtonState::Released] {
        (state, _) = step(
            state,
            &Event::Button {
                name: ButtonName::Guide,
                state: button_state,
            },
        );
    }
    assert_eq!(
        state.bar().level(),
        Level::Columns,
        "Guide tap must switch the bar to column level"
    );
    state
}

fn twenty_windows(focused: usize) -> Vec<(String, bool)> {
    (0..20usize)
        .map(|index| (format!("Window {}", index.saturating_add(1)), index == focused))
        .collect()
}

fn two_windows() -> Vec<(String, bool)> {
    vec![("Notes".into(), true), ("Browser".into(), false)]
}

fn chip_width(text: &str, unit: usize) -> usize {
    text.chars()
        .count()
        .saturating_mul(16)
        .saturating_add(36)
        .saturating_mul(unit)
}

fn chip_span(
    pixels: &[u8],
    width: usize,
    colour: [u8; 4],
) -> Result<(usize, usize), Box<dyn core::error::Error>> {
    let row = pixels
        .get(..width.saturating_mul(4))
        .ok_or("bar image shorter than one scanline")?;
    let mut start = None;
    let mut end = None;
    for (column, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
        if *pixel == colour {
            if start.is_none() {
                start = Some(column);
            }
            end = Some(column.saturating_add(1));
        }
    }
    match (start, end) {
        (Some(left), Some(right)) => Ok((left, right)),
        _ => Err("chip colour not found on top scanline".into()),
    }
}

fn chip_span_in(
    pixels: &[u8],
    width: usize,
    range: core::ops::Range<usize>,
    colour: [u8; 4],
) -> Result<(usize, usize), Box<dyn core::error::Error>> {
    let row = pixels
        .get(..width.saturating_mul(4))
        .ok_or("bar image shorter than one scanline")?;
    let mut start = None;
    let mut end = None;
    for (column, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
        if range.contains(&column) && *pixel == colour {
            if start.is_none() {
                start = Some(column);
            }
            end = Some(column.saturating_add(1));
        }
    }
    match (start, end) {
        (Some(left), Some(right)) => Ok((left, right)),
        _ => Err("chip colour not found inside requested range".into()),
    }
}

fn column_slice(pixels: &[u8], width: usize, start_x: usize, end_x: usize) -> Vec<[u8; 4]> {
    let mut slice = Vec::new();
    let byte_start = start_x.saturating_mul(4);
    let byte_end = end_x.saturating_mul(4);
    for row in pixels.chunks_exact(width.saturating_mul(4)) {
        if let Some(span) = row.get(byte_start..byte_end) {
            for pixel in span.as_chunks::<4>().0 {
                slice.push(*pixel);
            }
        }
    }
    slice
}

fn assert_cumulative_indicators_at_scale(
    buffer: &mut Buffer,
    output: &Output,
    base: &Bar,
    plain: &[u8],
    scale: i32,
) -> TestResult {
    let unit = usize::try_from(scale)?;
    let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
    let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
    let recording_width = chip_width("RECORDING", unit);
    let muted_width = chip_width("Mute", unit);
    let mic_muted_width = chip_width("Microphone mute", unit);

    let stages = [
        ("recording", base.clone().with_recording(true), recording_width),
        (
            "speaker mute",
            base.clone().with_recording(true).with_muted(true),
            recording_width.saturating_add(muted_width),
        ),
        (
            "microphone mute",
            base.clone()
                .with_recording(true)
                .with_muted(true)
                .with_mic_muted(true),
            recording_width
                .saturating_add(muted_width)
                .saturating_add(mic_muted_width),
        ),
    ];

    let mut previous = plain.to_vec();
    for (label, bar, expected_width) in stages {
        let pixels = render(buffer, output, &bar)?;
        assert_ne!(
            previous, pixels,
            "turning on {label} must change bar pixels at scale {scale}"
        );
        assert_eq!(
            chip_span_in(&pixels, width, 0..chip_limit, ERROR_BG)?,
            (chip_limit.saturating_sub(expected_width), chip_limit),
            "{label} chip must end at the clock corner with full indicator width at scale {scale}"
        );
        assert_eq!(
            column_slice(plain, width, chip_limit, width),
            column_slice(&pixels, width, chip_limit, width),
            "{label} must not overwrite the clock corner at scale {scale}"
        );
        previous = pixels;
    }
    Ok(())
}

fn assert_indicators_at_scale(scale: i32) -> TestResult {
    let unit = usize::try_from(scale)?;
    let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
    let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
    let output = output(scale);
    let mut buffer = Buffer::default();
    let base = switch_to_columns(State::new())
        .bar()
        .clone()
        .with_windows(twenty_windows(0));

    let muted_width = chip_width("Mute", unit);
    let mic_muted_width = chip_width("Microphone mute", unit);
    let plain = render(&mut buffer, &output, &base)?;
    assert_cumulative_indicators_at_scale(&mut buffer, &output, &base, &plain, scale)?;

    let only_muted = render(&mut buffer, &output, &base.clone().with_muted(true))?;
    assert_ne!(
        plain, only_muted,
        "speaker mute alone must change bar pixels at scale {scale}"
    );
    assert_eq!(
        chip_span_in(&only_muted, width, 0..chip_limit, ERROR_BG)?,
        (chip_limit.saturating_sub(muted_width), chip_limit),
        "speaker mute alone must end at the clock corner at scale {scale}"
    );

    let only_mic_muted = render(&mut buffer, &output, &base.with_mic_muted(true))?;
    assert_ne!(
        plain, only_mic_muted,
        "microphone mute alone must change bar pixels at scale {scale}"
    );
    assert_eq!(
        chip_span_in(&only_mic_muted, width, 0..chip_limit, ERROR_BG)?,
        (chip_limit.saturating_sub(mic_muted_width), chip_limit),
        "microphone mute alone must end at the clock corner at scale {scale}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn recording_and_mute_are_visible_with_a_bar_full_of_windows() -> TestResult {
    for scale in [1i32, 2] {
        assert_indicators_at_scale(scale)?;
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn the_focused_window_stays_visible_beside_the_indicators() -> TestResult {
    for scale in [1i32, 2] {
        let unit = usize::try_from(scale)?;
        let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
        let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
        let recording_width = chip_width("RECORDING", unit);
        let window_limit = chip_limit.saturating_sub(recording_width);
        let output = output(scale);
        let base = switch_to_columns(State::new()).bar().clone().with_recording(true);

        for (first_title, second_title) in [
            ("Alpha window".to_owned(), "Blpha window".to_owned()),
            (
                format!("A{}", " long title".repeat(20)),
                format!("B{}", " long title".repeat(20)),
            ),
        ] {
            let mut first_windows = twenty_windows(19);
            let mut second_windows = twenty_windows(19);
            if let Some(last) = first_windows.last_mut() {
                last.0.clone_from(&first_title);
            }
            if let Some(last) = second_windows.last_mut() {
                last.0 = second_title;
            }

            let first_pixels = bar_pixels(&output, &base.clone().with_windows(first_windows))?;
            let second_pixels = bar_pixels(&output, &base.clone().with_windows(second_windows))?;

            assert_eq!(
                chip_span_in(&first_pixels, width, 0..chip_limit, ERROR_BG)?,
                (window_limit, chip_limit),
                "recording chip must stay visible at the clock corner beside the last focused window at scale {scale}"
            );
            let (_, focused_end) = chip_span_in(&first_pixels, width, 0..chip_limit, CONTEXT_BG)?;
            assert_eq!(
                focused_end, window_limit,
                "focused last window must end where the recording chip starts at scale {scale}"
            );
            assert_ne!(
                first_pixels, second_pixels,
                "differing first character of the focused last window must change pixels at scale {scale}"
            );
        }
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn indicators_beside_two_windows_keep_their_place() -> TestResult {
    let two = two_windows();
    let twenty = twenty_windows(0);

    for scale in [1i32, 2] {
        let unit = usize::try_from(scale)?;
        let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
        let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
        let recording_width = chip_width("RECORDING", unit);
        let output = output(scale);
        let base = switch_to_columns(State::new()).bar().clone();

        let two_plain = bar_pixels(&output, &base.clone().with_windows(two.clone()))?;
        let two_recording = bar_pixels(
            &output,
            &base.clone().with_windows(two.clone()).with_recording(true),
        )?;
        let (_, last_window_end) = chip_span_in(&two_plain, width, 0..chip_limit, UNFOCUSED_BG)?;
        let (recording_start, recording_end) = chip_span_in(&two_recording, width, 0..chip_limit, ERROR_BG)?;
        assert_eq!(
            recording_start, last_window_end,
            "with two windows, recording must start where the last window chip ends at scale {scale}"
        );
        assert_eq!(
            recording_end.saturating_sub(recording_start),
            recording_width,
            "with two windows, recording must keep its full width at scale {scale}"
        );
        assert!(
            recording_end < chip_limit,
            "with two windows, recording must stay beside the window chips rather than moving to the clock at scale {scale}"
        );
        assert_eq!(
            column_slice(&two_plain, width, 0, recording_start),
            column_slice(&two_recording, width, 0, recording_start),
            "with two windows, window chip pixels must stay unchanged when recording turns on at scale {scale}"
        );

        let full_recording = bar_pixels(&output, &base.with_windows(twenty.clone()).with_recording(true))?;
        assert_eq!(
            chip_span_in(&full_recording, width, 0..chip_limit, ERROR_BG)?,
            (chip_limit.saturating_sub(recording_width), chip_limit),
            "with twenty windows, recording must end at the clock corner at scale {scale}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_window_chip_never_covers_the_following_indicator() -> TestResult {
        for scale in [1i32, 2] {
            let unit = usize::try_from(scale)?;
            let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
            let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
            let recording_width = chip_width("RECORDING", unit);
            let window_limit = chip_limit.saturating_sub(recording_width);
            let output = output(scale);
            let base = switch_to_columns(State::new()).bar().clone().with_recording(true);

            let mut windows_a = twenty_windows(0);
            let mut windows_b = twenty_windows(0);
            windows_a[6].0 = "MMMMMM".into();
            windows_b[6].0 = "ZZZZZZ".into();
            let pixels_a = bar_pixels(&output, &base.clone().with_windows(windows_a))?;
            let pixels_b = bar_pixels(&output, &base.with_windows(windows_b))?;
            assert_eq!(
                column_slice(&pixels_a, width, window_limit, chip_limit),
                column_slice(&pixels_b, width, window_limit, chip_limit),
                "a cut window chip must never paint into the recording chip at scale {scale}"
            );
            assert_eq!(
                chip_span_in(&pixels_a, width, 0..chip_limit, ERROR_BG)?,
                (window_limit, chip_limit),
                "recording chip must remain completely uncovered at scale {scale}"
            );
        }
        Ok(())
    }

    #[test]
    fn focused_middle_window_scrolls_to_the_edge_of_the_indicators() -> TestResult {
        let output = output(1);
        let width = usize::try_from(OUTPUT_WIDTH)?;
        let chip_limit = width.saturating_sub(CLOCK_WIDTH);
        let recording_width = chip_width("RECORDING", 1);
        let window_limit = chip_limit.saturating_sub(recording_width);
        let base = switch_to_columns(State::new()).bar().clone().with_recording(true);

        for focused in [6usize, 10, 19] {
            let pixels = bar_pixels(&output, &base.clone().with_windows(twenty_windows(focused)))?;
            let (_, focused_end) = chip_span_in(&pixels, width, 0..chip_limit, CONTEXT_BG)?;
            assert_eq!(
                focused_end, window_limit,
                "focused window {focused} must end right before the recording chip"
            );
            assert_eq!(
                chip_span_in(&pixels, width, 0..chip_limit, ERROR_BG)?,
                (window_limit, chip_limit),
                "recording chip must stay pinned at the clock corner when window {focused} is focused"
            );
        }
        Ok(())
    }

    #[test]
    fn adjuster_and_navigation_stay_visible_with_a_bar_full_of_windows() -> TestResult {
        let output = output(1);
        let width = usize::try_from(OUTPUT_WIDTH)?;
        let chip_limit = width.saturating_sub(CLOCK_WIDTH);
        let base = switch_to_columns(State::new())
            .bar()
            .clone()
            .with_windows(twenty_windows(0));

        let plain = bar_pixels(&output, &base)?;
        let nav_width = chip_width("UP · Writing", 1);
        let adj_width = chip_width("Volume", 1);
        let rec_width = chip_width("RECORDING", 1);

        let with_adjuster = bar_pixels(&output, &base.clone().with_adjuster("Volume".into()))?;
        assert_ne!(plain, with_adjuster, "active adjuster must change bar pixels");
        assert_eq!(
            chip_span(&with_adjuster, width, LIVE_BG)?,
            (chip_limit.saturating_sub(adj_width), chip_limit),
            "active adjuster must keep its full width and end at the clock corner"
        );

        let with_navigation = bar_pixels(&output, &base.clone().with_navigation("UP · Writing".into()))?;
        assert_ne!(
            plain, with_navigation,
            "workspace navigation must change bar pixels"
        );
        assert_eq!(
            chip_span(&with_navigation, width, RESULT_BG)?,
            (chip_limit.saturating_sub(nav_width), chip_limit),
            "workspace navigation must keep its full width and end at the clock corner"
        );

        let with_all = bar_pixels(
            &output,
            &base
                .with_recording(true)
                .with_adjuster("Volume".into())
                .with_navigation("UP · Writing".into()),
        )?;
        let nav_start = chip_limit.saturating_sub(nav_width);
        let adj_start = nav_start.saturating_sub(adj_width);
        assert_eq!(
            chip_span(&with_all, width, RESULT_BG)?,
            (nav_start, chip_limit),
            "navigation chip must end at the clock corner"
        );
        assert_eq!(
            chip_span(&with_all, width, LIVE_BG)?,
            (adj_start, nav_start),
            "adjuster chip must sit directly left of navigation"
        );
        assert_eq!(
            chip_span_in(&with_all, width, 0..chip_limit, ERROR_BG)?,
            (adj_start.saturating_sub(rec_width), adj_start),
            "recording chip must sit directly left of adjuster"
        );
        Ok(())
    }

    #[test]
    fn mapping_ticker_keeps_scrolling_beside_fitting_indicators_and_yields_when_overflowing() -> TestResult {
        let output = output(1);
        let width = usize::try_from(OUTPUT_WIDTH)?;
        let chip_limit = width.saturating_sub(CLOCK_WIDTH);
        let scroll_step = tehuti_core::ticker::STEP.saturating_mul(12);
        let state = switch_to_columns(State::with_contexts(vec![tehuti_protocol::parse_context(
            "app_id = '*'\n[buttons]\n[ticker]\nenabled = true",
        )?]));
        let (advanced, _) = step(state.clone(), &Event::Tick { elapsed: scroll_step });

        let two = two_windows();
        let before = bar_pixels(
            &output,
            &state.bar().clone().with_windows(two.clone()).with_recording(true),
        )?;
        let after = bar_pixels(
            &output,
            &advanced.bar().clone().with_windows(two).with_recording(true),
        )?;
        assert_ne!(
            before, after,
            "mapping ticker must keep scrolling beside fitting windows and recording"
        );

        let full = bar_pixels(
            &output,
            &state
                .bar()
                .clone()
                .with_windows(twenty_windows(19))
                .with_recording(true),
        )?;
        let recording_width = chip_width("RECORDING", 1);
        assert_eq!(
            chip_span_in(&full, width, 0..chip_limit, ERROR_BG)?,
            (chip_limit.saturating_sub(recording_width), chip_limit),
            "recording chip must keep its full width and end at the clock corner when twenty windows overflow with ticker enabled"
        );
        Ok(())
    }

    #[test]
    fn speech_feedback_stays_at_the_clock_corner_with_recording_and_twenty_windows() -> TestResult {
        let output = output(1);
        let width = usize::try_from(OUTPUT_WIDTH)?;
        let chip_limit = width.saturating_sub(CLOCK_WIDTH);
        let mut state = switch_to_columns(State::new());
        let (speech, _) = state.capture(SpeechState::default(), SpeechInput::Available);
        let (speech, _) = state.capture(speech, SpeechInput::Press);
        let (_, _) = state.capture(
            speech,
            SpeechInput::Interim {
                session: 0,
                text: Text::new("listening now".into())?,
            },
        );
        assert!(
            state
                .bar()
                .segments()
                .iter()
                .any(|segment| segment.tone == Tone::Live),
            "interim speech must add a live feedback segment"
        );
        let pixels = bar_pixels(
            &output,
            &state
                .bar()
                .clone()
                .with_windows(twenty_windows(0))
                .with_recording(true),
        )?;
        let (_, live_end) = chip_span(&pixels, width, LIVE_BG)?;
        assert_eq!(
            live_end, chip_limit,
            "speech feedback must keep ending at the clock corner when recording is active"
        );
        Ok(())
    }

    #[test]
    fn narrow_output_keeps_indicators_inside_the_clock_corner() -> TestResult {
        let narrow_width = 400usize;
        let chip_limit = narrow_width.saturating_sub(CLOCK_WIDTH);
        let output = output_sized(400, 1);
        let base = switch_to_columns(State::new())
            .bar()
            .clone()
            .with_windows(twenty_windows(0));
        let plain = bar_pixels(&output, &base)?;
        let crowded = bar_pixels(
            &output,
            &base.with_recording(true).with_muted(true).with_mic_muted(true),
        )?;
        assert_ne!(
            plain, crowded,
            "indicators on a narrow output must still draw visibly"
        );
        assert_eq!(
            chip_span_in(&crowded, narrow_width, 0..chip_limit, ERROR_BG)?,
            (0, chip_limit),
            "indicators wider than the bar must fill up to the clock corner without overflowing"
        );
        assert_eq!(
            column_slice(&plain, narrow_width, chip_limit, narrow_width),
            column_slice(&crowded, narrow_width, chip_limit, narrow_width),
            "narrow output indicators must not overwrite the clock corner"
        );
        Ok(())
    }
}
