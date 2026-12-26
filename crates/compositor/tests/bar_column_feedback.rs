use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    utils::Transform,
};
use tehuti::bar::Buffer;
use tehuti_core::{
    Level, State,
    bar::{Bar, RESULT_LIFETIME, Tone},
    speech::{SpeechInput, SpeechState},
    step,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const LIVE_BG: [u8; 4] = [119, 88, 36, 255];
const RESULT_BG: [u8; 4] = [77, 96, 42, 255];
const ERROR_BG: [u8; 4] = [65, 53, 138, 255];
const CLOCK_WIDTH: usize = 104;
const OUTPUT_WIDTH: i32 = 1280;
const OUTPUT_HEIGHT: i32 = 720;

fn output_sized(logical_width: i32, scale: i32) -> Output {
    let output = Output::new(
        "bar-column-feedback-test".into(),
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

fn column_state_with_context(config: &str) -> Result<State, Box<dyn core::error::Error>> {
    let state = State::with_contexts(vec![tehuti_protocol::parse_context(config)?]);
    Ok(switch_to_columns(state))
}

fn twenty_windows(focused: usize) -> Vec<(String, bool)> {
    (0..20usize)
        .map(|index| (format!("Window {}", index.saturating_add(1)), index == focused))
        .collect()
}

fn two_windows() -> Vec<(String, bool)> {
    vec![("Notes".into(), true), ("Browser".into(), false)]
}

fn live_state(mut state: State, text: &str) -> Result<(State, SpeechState), Box<dyn core::error::Error>> {
    let (speech, _) = state.capture(SpeechState::default(), SpeechInput::Available);
    let (speech, _) = state.capture(speech, SpeechInput::Press);
    let (speech, _) = state.capture(
        speech,
        SpeechInput::Interim {
            session: 0,
            text: Text::new(text.into())?,
        },
    );
    Ok((state, speech))
}

fn result_state(text: &str, ticker: bool) -> Result<State, Box<dyn core::error::Error>> {
    let ticker_block = if ticker { "\n[ticker]\nenabled = true" } else { "" };
    let config = format!("app_id = '*'\n[buttons]\n[speech]\nreport = {{ notify = '{text}' }}{ticker_block}");
    let state = column_state_with_context(&config)?;
    let (state, _) = step(
        state,
        &Event::Speech {
            text: Text::new("report".into())?,
        },
    );
    assert!(
        state
            .bar()
            .segments()
            .iter()
            .any(|segment| segment.tone == Tone::Result && segment.text == text),
        "speech notify must produce a result segment"
    );
    Ok(state)
}

fn long_text(first: &str, last: &str) -> String {
    format!("{first} {}{last}", "middle ".repeat(20))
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

fn result_glyph_reference(
    output: &Output,
    unit: usize,
    width: usize,
    glyph: &str,
) -> Result<Vec<[u8; 4]>, Box<dyn core::error::Error>> {
    let state = result_state(glyph, false)?;
    let pixels = bar_pixels(output, state.bar())?;
    let (chip_start, _) = chip_span(&pixels, width, RESULT_BG)?;
    let text_start = chip_start.saturating_add(18usize.saturating_mul(unit));
    let advance = 16usize.saturating_mul(unit);
    Ok(column_slice(
        &pixels,
        width,
        text_start,
        text_start.saturating_add(advance),
    ))
}

fn assert_result_edge_glyphs(output: &Output, pixels: &[u8], chip_start: usize, scale: i32) -> TestResult {
    let unit = usize::try_from(scale)?;
    let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
    let advance = 16usize.saturating_mul(unit);
    let first_start = chip_start.saturating_add(18usize.saturating_mul(unit));
    let last_start = first_start.saturating_add(4usize.saturating_mul(advance));
    let first_glyph = column_slice(pixels, width, first_start, first_start.saturating_add(advance));
    let last_glyph = column_slice(pixels, width, last_start, last_start.saturating_add(advance));
    let first_ref = result_glyph_reference(output, unit, width, "S")?;
    let last_ref = result_glyph_reference(output, unit, width, "d")?;
    let ellipsis_ref = result_glyph_reference(output, unit, width, "…")?;

    assert_eq!(
        first_glyph, first_ref,
        "first character of short result must be drawn at scale {scale}"
    );
    assert_eq!(
        last_glyph, last_ref,
        "last character of short result must be drawn at scale {scale}"
    );
    assert_ne!(
        first_glyph, ellipsis_ref,
        "short result must not start with an ellipsis at scale {scale}"
    );
    assert_ne!(
        last_glyph, ellipsis_ref,
        "short result must not end with an ellipsis at scale {scale}"
    );
    Ok(())
}

fn assert_short_result_shows_first_and_last_character(scale: i32, ticker: bool) -> TestResult {
    let unit = usize::try_from(scale)?;
    let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
    let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
    let output = output(scale);
    let windows = twenty_windows(0);

    let base_result = bar_pixels(
        &output,
        &result_state("Saved", ticker)?
            .bar()
            .clone()
            .with_windows(windows.clone()),
    )?;
    let different_first = bar_pixels(
        &output,
        &result_state("Paved", ticker)?
            .bar()
            .clone()
            .with_windows(windows.clone()),
    )?;
    let different_last = bar_pixels(
        &output,
        &result_state("Saves", ticker)?.bar().clone().with_windows(windows),
    )?;

    let (chip_start, chip_end) = chip_span(&base_result, width, RESULT_BG)?;
    assert_eq!(
        chip_end, chip_limit,
        "result chip must end at the clock corner at scale {scale}"
    );
    assert_eq!(
        chip_end.saturating_sub(chip_start),
        5usize.saturating_mul(16).saturating_add(36).saturating_mul(unit),
        "short result must keep its own width at scale {scale}"
    );
    assert_result_edge_glyphs(&output, &base_result, chip_start, scale)?;
    assert_ne!(
        base_result, different_first,
        "changing the first character of the result must change pixels at scale {scale}"
    );
    assert_ne!(
        base_result, different_last,
        "changing the last character of the result must change pixels at scale {scale}"
    );
    Ok(())
}

fn assert_long_live_transcript_at_scale(scale: i32) -> TestResult {
    let unit = usize::try_from(scale)?;
    let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
    let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
    let output = output(scale);
    let windows = twenty_windows(0);
    let base = switch_to_columns(State::new());

    let plain = bar_pixels(&output, &base.bar().clone().with_windows(windows.clone()))?;
    let (north_state, _) = live_state(base.clone(), &long_text("alpha", "north"))?;
    let (south_state, _) = live_state(base, &long_text("alpha", "south"))?;
    let north_pixels = bar_pixels(&output, &north_state.bar().clone().with_windows(windows.clone()))?;
    let south_pixels = bar_pixels(&output, &south_state.bar().clone().with_windows(windows))?;

    assert_ne!(
        north_pixels, south_pixels,
        "long live transcripts differing only in their last word must draw different pixels at scale {scale}"
    );
    let (live_start, live_end) = chip_span(&north_pixels, width, LIVE_BG)?;
    assert_eq!(
        live_end, chip_limit,
        "live chip must end at the clock corner at scale {scale}"
    );
    assert!(
        live_end.saturating_sub(live_start) >= chip_limit / 2,
        "long live chip must have at least half the space before the clock corner at scale {scale}"
    );
    assert_eq!(
        column_slice(&plain, width, chip_limit, width),
        column_slice(&north_pixels, width, chip_limit, width),
        "live chip must not overwrite the clock corner at scale {scale}"
    );
    Ok(())
}

fn assert_short_live_transcript_at_scale(scale: i32) -> TestResult {
    let unit = usize::try_from(scale)?;
    let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
    let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
    let output = output(scale);
    let windows = twenty_windows(0);
    let base = switch_to_columns(State::new());

    let (north_state, _) = live_state(base.clone(), "open file north")?;
    let (south_state, _) = live_state(base, "open file south")?;
    let north = bar_pixels(&output, &north_state.bar().clone().with_windows(windows.clone()))?;
    let south = bar_pixels(&output, &south_state.bar().clone().with_windows(windows))?;

    assert_ne!(
        north, south,
        "short live transcripts differing only in their last word must draw different pixels at scale {scale}"
    );
    let (short_start, short_end) = chip_span(&north, width, LIVE_BG)?;
    assert_eq!(
        short_end, chip_limit,
        "short live chip must end at the clock corner at scale {scale}"
    );
    assert_eq!(
        short_end.saturating_sub(short_start),
        "open file north"
            .chars()
            .count()
            .saturating_mul(16)
            .saturating_add(36)
            .saturating_mul(unit),
        "short live transcript must keep its own width at scale {scale}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_live_transcript_is_visible_with_a_bar_full_of_windows() -> TestResult {
    for scale in [1i32, 2] {
        assert_long_live_transcript_at_scale(scale)?;
        assert_short_live_transcript_at_scale(scale)?;
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_result_is_visible_with_a_bar_full_of_windows() -> TestResult {
    for scale in [1i32, 2] {
        assert_short_result_shows_first_and_last_character(scale, false)?;
    }
    Ok(())
}

fn render_with_windows(
    buffer: &mut Buffer,
    output: &Output,
    state: &State,
    windows: &[(String, bool)],
) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    render(
        buffer,
        output,
        &state.bar().clone().with_windows(windows.to_vec()),
    )
}

fn assert_focused_chip_returns_at_scale(scale: i32) -> TestResult {
    let windows = twenty_windows(0);
    let config = "app_id = '*'\n[buttons]\n[speech]\nreport = { notify = 'Saved' }";
    let output = output(scale);
    let mut buffer = Buffer::default();
    let initial = column_state_with_context(config)?;
    let before = render_with_windows(&mut buffer, &output, &initial, &windows)?;

    let (mut during_live_state, speech) = live_state(initial.clone(), "open file north")?;
    let during_live = render_with_windows(&mut buffer, &output, &during_live_state, &windows)?;
    assert_ne!(
        during_live, before,
        "live transcript must scroll the bar while active at scale {scale}"
    );
    let (_, _) = during_live_state.capture(speech, SpeechInput::Cancel);
    let after_cancel = render_with_windows(&mut buffer, &output, &during_live_state, &windows)?;
    assert_eq!(
        after_cancel, before,
        "cancelling live feedback must restore the bar pixels at scale {scale}"
    );

    let (result_state, _) = step(
        initial,
        &Event::Speech {
            text: Text::new("report".into())?,
        },
    );
    let during_result = render_with_windows(&mut buffer, &output, &result_state, &windows)?;
    assert_ne!(
        during_result, before,
        "result feedback must scroll the bar while active at scale {scale}"
    );
    let (expired_state, _) = step(
        result_state,
        &Event::Tick {
            elapsed: RESULT_LIFETIME,
        },
    );
    let after_result = render_with_windows(&mut buffer, &output, &expired_state, &windows)?;
    assert_eq!(
        after_result, before,
        "expiring result feedback must restore the bar pixels at scale {scale}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn the_focused_window_chip_returns_after_the_feedback() -> TestResult {
    for scale in [1i32, 2] {
        assert_focused_chip_returns_at_scale(scale)?;
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn feedback_that_fits_leaves_the_columns_in_place() -> TestResult {
    let two = two_windows();
    let twenty = twenty_windows(0);

    for scale in [1i32, 2] {
        let unit = usize::try_from(scale)?;
        let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
        let output = output(scale);
        let plain_state = switch_to_columns(State::new());
        let short_result_state = result_state("Saved", false)?;

        let without = bar_pixels(&output, &plain_state.bar().clone().with_windows(two.clone()))?;
        let with_result = bar_pixels(
            &output,
            &short_result_state.bar().clone().with_windows(two.clone()),
        )?;
        let (result_start, _) = chip_span(&with_result, width, RESULT_BG)?;
        assert!(
            result_start > 0,
            "two window chips must precede a fitting result at scale {scale}"
        );
        assert_ne!(
            without, with_result,
            "short result must be drawn beside the two windows at scale {scale}"
        );
        assert_eq!(
            column_slice(&without, width, 0, result_start),
            column_slice(&with_result, width, 0, result_start),
            "window chips must keep the same pixels when a short result fits at scale {scale}"
        );

        let full_without = bar_pixels(&output, &plain_state.bar().clone().with_windows(twenty.clone()))?;
        let full_with_result = bar_pixels(
            &output,
            &short_result_state.bar().clone().with_windows(twenty.clone()),
        )?;
        assert_ne!(
            full_without, full_with_result,
            "the same short result must scroll into view when twenty windows fill the bar at scale {scale}"
        );
        let (_, full_result_end) = chip_span(&full_with_result, width, RESULT_BG)?;
        assert_eq!(
            full_result_end,
            width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit)),
            "overflowing short result must end at the clock corner at scale {scale}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_stays_visible_with_twenty_windows_and_an_active_ticker() -> TestResult {
        let long_north = long_text("alpha", "north");
        let long_south = long_text("alpha", "south");
        let windows = twenty_windows(0);

        for scale in [1i32, 2] {
            let unit = usize::try_from(scale)?;
            let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
            let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
            let output = output(scale);
            let base = column_state_with_context("app_id = '*'\n[buttons]\n[ticker]\nenabled = true")?;
            assert!(
                base.bar().ticker().is_some(),
                "ticker must be active for the ticker regression test"
            );

            let (north_state, _) = live_state(base.clone(), &long_north)?;
            let (south_state, _) = live_state(base, &long_south)?;
            let north = bar_pixels(&output, &north_state.bar().clone().with_windows(windows.clone()))?;
            let south = bar_pixels(&output, &south_state.bar().clone().with_windows(windows.clone()))?;
            assert_ne!(
                north, south,
                "long live transcript with active ticker must show differing last words at scale {scale}"
            );
            let (live_start, live_end) = chip_span(&north, width, LIVE_BG)?;
            assert_eq!(
                live_end, chip_limit,
                "live chip with active ticker must end at the clock corner at scale {scale}"
            );
            assert!(
                live_end.saturating_sub(live_start) >= chip_limit / 2,
                "live chip with active ticker must have at least half the space before the clock corner at scale {scale}"
            );

            assert_short_result_shows_first_and_last_character(scale, true)?;
        }
        Ok(())
    }

    #[test]
    fn error_feedback_is_visible_with_a_bar_full_of_windows() -> TestResult {
        let windows = twenty_windows(0);
        let output = output(1);
        let width = usize::try_from(OUTPUT_WIDTH)?;
        let chip_limit = width.saturating_sub(CLOCK_WIDTH);
        let base = switch_to_columns(State::new());
        let (errored, _) = step(
            base,
            &Event::Speech {
                text: Text::new("unmapped".into())?,
            },
        );
        let pixels = bar_pixels(&output, &errored.bar().clone().with_windows(windows))?;
        let (_, error_end) = chip_span(&pixels, width, ERROR_BG)?;
        assert_eq!(
            error_end, chip_limit,
            "error feedback chip must end at the clock corner when windows fill the bar"
        );
        Ok(())
    }

    #[test]
    fn persistent_indicators_do_not_scroll_away_from_the_focused_window() -> TestResult {
        let windows = twenty_windows(0);
        let output = output(1);
        let base = switch_to_columns(State::new());
        let plain = bar_pixels(&output, &base.bar().clone().with_windows(windows.clone()))?;
        let with_indicators = bar_pixels(
            &output,
            &base
                .bar()
                .clone()
                .with_windows(windows)
                .with_recording(true)
                .with_muted(true)
                .with_mic_muted(true),
        )?;
        assert_eq!(
            plain, with_indicators,
            "recording and mute indicators must not scroll away from the focused window"
        );
        Ok(())
    }

    #[test]
    fn focused_last_window_returns_after_feedback_ends() -> TestResult {
        let windows = twenty_windows(19);
        let output = output(1);
        let mut buffer = Buffer::default();
        let initial =
            column_state_with_context("app_id = '*'\n[buttons]\n[speech]\nreport = { notify = 'Saved' }")?;
        let before = render(
            &mut buffer,
            &output,
            &initial.bar().clone().with_windows(windows.clone()),
        )?;

        let (shown, _) = step(
            initial,
            &Event::Speech {
                text: Text::new("report".into())?,
            },
        );
        let during = render(
            &mut buffer,
            &output,
            &shown.bar().clone().with_windows(windows.clone()),
        )?;
        assert_ne!(
            during, before,
            "short result must shift the last focused window left to show the result"
        );
        let (expired, _) = step(
            shown,
            &Event::Tick {
                elapsed: RESULT_LIFETIME,
            },
        );
        let after = render(&mut buffer, &output, &expired.bar().clone().with_windows(windows))?;
        assert_eq!(
            after, before,
            "the last focused window must return to its previous position after feedback ends"
        );
        Ok(())
    }

    fn chip_width(text: &str, unit: usize) -> usize {
        text.chars()
            .count()
            .saturating_mul(16)
            .saturating_add(36)
            .saturating_mul(unit)
    }

    fn assert_recording_beside_long_feedback_at_scale(scale: i32) -> TestResult {
        let unit = usize::try_from(scale)?;
        let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
        let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
        let recording_width = chip_width("RECORDING", unit);
        let output = output(scale);
        let base = switch_to_columns(State::new());
        let long_north = long_text("alpha", "north");
        let long_south = long_text("alpha", "south");

        let (north_state, _) = live_state(base.clone(), &long_north)?;
        let (south_state, _) = live_state(base, &long_south)?;
        let two_north = bar_pixels(
            &output,
            &north_state
                .bar()
                .clone()
                .with_windows(two_windows())
                .with_recording(true),
        )?;
        let two_south = bar_pixels(
            &output,
            &south_state
                .bar()
                .clone()
                .with_windows(two_windows())
                .with_recording(true),
        )?;
        assert_ne!(
            two_north, two_south,
            "long live transcript beside RECORDING must show differing last words at scale {scale}"
        );
        assert_eq!(
            chip_span(&two_north, width, ERROR_BG)?,
            (0, recording_width),
            "RECORDING must stay fully visible beside a long live transcript at scale {scale}"
        );
        assert_eq!(
            chip_span(&two_north, width, LIVE_BG)?,
            (recording_width, chip_limit),
            "long live transcript must fill from RECORDING to the clock corner at scale {scale}"
        );

        let long_result = bar_pixels(
            &output,
            &result_state(&long_north, false)?
                .bar()
                .clone()
                .with_windows(two_windows())
                .with_recording(true),
        )?;
        assert_eq!(
            chip_span(&long_result, width, ERROR_BG)?,
            (0, recording_width),
            "RECORDING must stay fully visible beside a long result at scale {scale}"
        );
        assert_eq!(
            chip_span(&long_result, width, RESULT_BG)?,
            (recording_width, chip_limit),
            "long result must fill from RECORDING to the clock corner at scale {scale}"
        );
        Ok(())
    }

    fn assert_all_indicators_beside_long_live_at_scale(scale: i32) -> TestResult {
        let unit = usize::try_from(scale)?;
        let width = usize::try_from(OUTPUT_WIDTH)?.saturating_mul(unit);
        let chip_limit = width.saturating_sub(CLOCK_WIDTH.saturating_mul(unit));
        let indicators_width = chip_width("RECORDING", unit)
            .saturating_add(chip_width("Mute", unit))
            .saturating_add(chip_width("Microphone mute", unit));
        let output = output(scale);
        let base = switch_to_columns(State::new());
        let (north_state, _) = live_state(base.clone(), &long_text("alpha", "north"))?;
        let (south_state, _) = live_state(base, &long_text("alpha", "south"))?;

        let full_north = bar_pixels(
            &output,
            &north_state
                .bar()
                .clone()
                .with_windows(twenty_windows(0))
                .with_recording(true)
                .with_muted(true)
                .with_mic_muted(true),
        )?;
        let full_south = bar_pixels(
            &output,
            &south_state
                .bar()
                .clone()
                .with_windows(twenty_windows(0))
                .with_recording(true)
                .with_muted(true)
                .with_mic_muted(true),
        )?;
        assert_ne!(
            full_north, full_south,
            "long live transcript beside all indicators must show differing last words at scale {scale}"
        );
        assert_eq!(
            chip_span(&full_north, width, ERROR_BG)?,
            (0, indicators_width),
            "RECORDING and mute indicators must all stay visible with twenty windows at scale {scale}"
        );
        let (live_start, live_end) = chip_span(&full_north, width, LIVE_BG)?;
        assert_eq!(
            (live_start, live_end),
            (indicators_width, chip_limit),
            "long live transcript must fill from the mute indicators to the clock corner at scale {scale}"
        );
        assert!(
            live_end.saturating_sub(live_start) >= chip_limit / 2,
            "long live transcript beside all indicators must keep at least half the space at scale {scale}"
        );
        Ok(())
    }

    #[test]
    fn persistent_indicators_stay_visible_beside_long_feedback() -> TestResult {
        for scale in [1i32, 2] {
            assert_recording_beside_long_feedback_at_scale(scale)?;
            assert_all_indicators_beside_long_live_at_scale(scale)?;
        }

        let narrow_width = 640usize;
        let narrow_limit = narrow_width.saturating_sub(CLOCK_WIDTH);
        let narrow_output = output_sized(640, 1);
        let (narrow_state, _) = live_state(switch_to_columns(State::new()), &long_text("alpha", "north"))?;
        let narrow_pixels = bar_pixels(
            &narrow_output,
            &narrow_state
                .bar()
                .clone()
                .with_windows(twenty_windows(0))
                .with_recording(true)
                .with_muted(true)
                .with_mic_muted(true),
        )?;
        let (narrow_start, narrow_end) = chip_span(&narrow_pixels, narrow_width, LIVE_BG)?;
        assert_eq!(
            narrow_end, narrow_limit,
            "narrow bar live transcript must end at the clock corner"
        );
        assert!(
            narrow_end.saturating_sub(narrow_start) >= narrow_limit / 2,
            "narrow bar live transcript must keep at least half the space even when indicators exceed half"
        );
        Ok(())
    }

    #[test]
    fn fitting_feedback_keeps_the_ticker_scrolling_and_long_feedback_restores_it() -> TestResult {
        let output = output(1);
        let windows = two_windows();
        let scroll_step = tehuti_core::ticker::STEP.saturating_mul(12);

        let result = result_state("Saved", true)?;
        let (result_advanced, _) = step(result.clone(), &Event::Tick { elapsed: scroll_step });
        assert_ne!(
            bar_pixels(&output, &result.bar().clone().with_windows(windows.clone()))?,
            bar_pixels(
                &output,
                &result_advanced.bar().clone().with_windows(windows.clone())
            )?,
            "a short fitting result must leave the mapping ticker scrolling"
        );

        let base = column_state_with_context("app_id = '*'\n[buttons]\n[ticker]\nenabled = true")?;
        let (mut during, speech) = live_state(base, &long_text("alpha", "north"))?;
        let (_, _) = during.capture(speech, SpeechInput::Cancel);
        let (after_advanced, _) = step(during.clone(), &Event::Tick { elapsed: scroll_step });
        assert_ne!(
            bar_pixels(&output, &during.bar().clone().with_windows(windows.clone()))?,
            bar_pixels(&output, &after_advanced.bar().clone().with_windows(windows))?,
            "the mapping ticker must resume scrolling after long feedback ends"
        );
        Ok(())
    }
}
