use smithay::{
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    utils::Transform,
};
use tehuti::bar::Buffer;
use tehuti_core::{
    Level, State,
    bar::{Bar, Segment, Tone},
    speech::{SpeechInput, SpeechState},
    step,
};
use tehuti_protocol::{ButtonName, ButtonState, Event, Text};

type TestResult = Result<(), Box<dyn core::error::Error>>;

const LIVE_BG: [u8; 4] = [119, 88, 36, 255];
const RESULT_BG: [u8; 4] = [77, 96, 42, 255];

fn output(width: i32, height: i32, scale: i32) -> Output {
    let output = Output::new(
        "bar-live-test".into(),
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

fn bar_pixels(output: &Output, bar: &Bar) -> Result<Vec<u8>, Box<dyn core::error::Error>> {
    let mut buffer = Buffer::default();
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

fn live_bar(mut state: State, text: &str) -> Result<Bar, Box<dyn core::error::Error>> {
    let (speech, _) = state.capture(SpeechState::default(), SpeechInput::Available);
    let (speech, _) = state.capture(speech, SpeechInput::Press);
    let (_, _) = state.capture(
        speech,
        SpeechInput::Interim {
            session: 0,
            text: Text::new(text.into())?,
        },
    );
    Ok(state.bar().clone())
}

fn column_state() -> State {
    let mut state = State::new();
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

fn result_bar(text: &str) -> Result<Bar, Box<dyn core::error::Error>> {
    let config = format!("app_id = '*'\n[buttons]\n[speech]\nreport = {{ notify = '{text}' }}");
    let state = State::with_contexts(vec![tehuti_protocol::parse_context(&config)?]);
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
    Ok(state.bar().clone())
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

fn live_glyph_reference(
    output: &Output,
    width: usize,
    text_start: usize,
    advance: usize,
    glyph: &str,
) -> Result<Vec<[u8; 4]>, Box<dyn core::error::Error>> {
    let pixels = bar_pixels(output, &live_bar(State::new(), glyph)?)?;
    Ok(column_slice(
        &pixels,
        width,
        text_start,
        text_start.saturating_add(advance),
    ))
}

struct ChipMetrics {
    width: usize,
    chip_start: usize,
    chip_end: usize,
    text_start: usize,
    advance: usize,
    capacity: usize,
}

fn live_chip_metrics(pixels: &[u8], scale: i32) -> Result<ChipMetrics, Box<dyn core::error::Error>> {
    let unit = usize::try_from(scale)?;
    let width = 1280usize.saturating_mul(unit);
    let (chip_start, chip_end) = chip_span(pixels, width, LIVE_BG)?;
    let advance = 16usize.saturating_mul(unit);
    let text_start = chip_start.saturating_add(18usize.saturating_mul(unit));
    let text_end = chip_end.saturating_sub(4usize.saturating_mul(unit));
    let capacity = text_end
        .saturating_sub(text_start)
        .checked_div(advance)
        .unwrap_or_default();
    assert!(capacity >= 2, "live chip must hold at least two glyphs");
    Ok(ChipMetrics {
        width,
        chip_start,
        chip_end,
        text_start,
        advance,
        capacity,
    })
}

fn check_leading_ellipsis(output: &Output, pixels: &[u8], metrics: &ChipMetrics, scale: i32) -> TestResult {
    let first_end = metrics.text_start.saturating_add(metrics.advance);
    let first_glyph = column_slice(pixels, metrics.width, metrics.text_start, first_end);
    let ellipsis_ref = live_glyph_reference(output, metrics.width, metrics.text_start, metrics.advance, "…")?;
    let leading_ref = live_glyph_reference(output, metrics.width, metrics.text_start, metrics.advance, "a")?;
    assert_eq!(
        first_glyph, ellipsis_ref,
        "first glyph of a long live transcript must be an ellipsis at scale {scale}"
    );
    assert_ne!(
        first_glyph, leading_ref,
        "first glyph must not be the leading letter at scale {scale}"
    );
    let second_glyph = column_slice(
        pixels,
        metrics.width,
        first_end,
        first_end.saturating_add(metrics.advance),
    );
    assert!(
        second_glyph.iter().any(|pixel| *pixel != LIVE_BG),
        "truncation cuts inside a long word right after the ellipsis at scale {scale}"
    );
    Ok(())
}

fn check_live_ellipsis_and_tail(scale: i32, transcript: &str, other_end: &str) -> TestResult {
    let output = output(1280i32.saturating_mul(scale), 720i32.saturating_mul(scale), scale);
    let long_pixels = bar_pixels(&output, &live_bar(State::new(), transcript)?)?;
    let other_pixels = bar_pixels(&output, &live_bar(State::new(), other_end)?)?;
    let metrics = live_chip_metrics(&long_pixels, scale)?;

    check_leading_ellipsis(&output, &long_pixels, &metrics, scale)?;

    let last_left = metrics
        .text_start
        .saturating_add(metrics.capacity.saturating_sub(1).saturating_mul(metrics.advance));
    let last_right = last_left.saturating_add(metrics.advance);
    let last_glyph = column_slice(&long_pixels, metrics.width, last_left, last_right);
    let final_ref = live_glyph_reference(&output, metrics.width, metrics.text_start, metrics.advance, "Z")?;
    let other_last_glyph = column_slice(&other_pixels, metrics.width, last_left, last_right);
    let alt_final_ref =
        live_glyph_reference(&output, metrics.width, metrics.text_start, metrics.advance, "Q")?;
    assert_eq!(
        last_glyph, final_ref,
        "last glyph must be the transcript's final character at scale {scale}"
    );
    assert_eq!(
        other_last_glyph, alt_final_ref,
        "changing the final character must change the last glyph at scale {scale}"
    );
    assert!(
        column_slice(&long_pixels, metrics.width, last_right, metrics.chip_end)
            .iter()
            .all(|pixel| *pixel == LIVE_BG),
        "no glyph may follow the final character inside the chip at scale {scale}"
    );

    let result_pixels = bar_pixels(&output, &result_bar(transcript)?)?;
    let (result_start, result_end) = chip_span(&result_pixels, metrics.width, RESULT_BG)?;
    assert_eq!(
        (metrics.chip_start, metrics.chip_end),
        (result_start, result_end),
        "the live chip keeps the same place and width at scale {scale}"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_long_live_transcript_shows_its_newest_words() -> TestResult {
    let base_text = long_text("alpha", "north");
    let different_last = long_text("alpha", "south");
    let different_first = long_text("omega", "north");
    let longer_first = long_text("supercalifragilistic", "north");

    for scale in [1i32, 2] {
        let output = output(1280i32.saturating_mul(scale), 720i32.saturating_mul(scale), scale);
        let (state, _) = step(
            State::new(),
            &Event::Focus {
                app_id: Some("Claude".into()),
                title: String::new(),
            },
        );
        assert_eq!(state.bar().level(), Level::App);

        let base_pixels = bar_pixels(&output, &live_bar(state.clone(), &base_text)?)?;
        let last_pixels = bar_pixels(&output, &live_bar(state.clone(), &different_last)?)?;
        let first_pixels = bar_pixels(&output, &live_bar(state.clone(), &different_first)?)?;
        let longer_first_pixels = bar_pixels(&output, &live_bar(state, &longer_first)?)?;

        assert_ne!(
            base_pixels, last_pixels,
            "differing last words must draw different pixels at scale {scale}"
        );
        assert_eq!(
            base_pixels, first_pixels,
            "differing first words must draw the same pixels at scale {scale}"
        );
        assert_eq!(
            base_pixels, longer_first_pixels,
            "a longer dropped prefix must draw the same pixels at scale {scale}"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_long_live_transcript_shows_its_newest_words_in_column_mode() -> TestResult {
    let base_text = long_text("alpha", "north");
    let different_last = long_text("alpha", "south");
    let different_first = long_text("omega", "north");

    for scale in [1i32, 2] {
        let output = output(1280i32.saturating_mul(scale), 720i32.saturating_mul(scale), scale);
        let state = column_state();
        let windows = vec![("Notes".into(), true), ("Browser".into(), false)];

        let base_pixels = bar_pixels(
            &output,
            &live_bar(state.clone(), &base_text)?.with_windows(windows.clone()),
        )?;
        let last_pixels = bar_pixels(
            &output,
            &live_bar(state.clone(), &different_last)?.with_windows(windows.clone()),
        )?;
        let first_pixels = bar_pixels(&output, &live_bar(state, &different_first)?.with_windows(windows))?;

        assert_ne!(
            base_pixels, last_pixels,
            "column mode differing last words must draw different pixels at scale {scale}"
        );
        assert_eq!(
            base_pixels, first_pixels,
            "column mode differing first words must draw the same pixels at scale {scale}"
        );
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_long_live_transcript_starts_with_an_ellipsis() -> TestResult {
    let transcript = format!("alpha {}endZ", "abcdefghij".repeat(15));
    let other_end = format!("alpha {}endQ", "abcdefghij".repeat(15));
    for scale in [1i32, 2] {
        check_live_ellipsis_and_tail(scale, &transcript, &other_end)?;
    }
    Ok(())
}

#[test]
#[expect(
    clippy::tests_outside_test_module,
    reason = "the acceptance check uses the exact top-level name"
)]
fn a_long_result_keeps_its_first_words() -> TestResult {
    let base_text = long_text("alpha", "north");
    let different_last = long_text("alpha", "south");
    let different_first = long_text("omega", "north");
    let output = output(1280, 720, 1);

    let base_result = bar_pixels(&output, &result_bar(&base_text)?)?;
    let last_result = bar_pixels(&output, &result_bar(&different_last)?)?;
    let first_result = bar_pixels(&output, &result_bar(&different_first)?)?;

    assert_eq!(
        base_result, last_result,
        "two long results differing only in their last word must draw the same pixels"
    );
    assert_ne!(
        base_result, first_result,
        "two long results differing in their first word must draw different pixels"
    );

    let base_live = bar_pixels(&output, &live_bar(State::new(), &base_text)?)?;
    let last_live = bar_pixels(&output, &live_bar(State::new(), &different_last)?)?;
    assert_ne!(
        base_live, last_live,
        "the same pair as live transcripts shows the differing tail"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fitting_live_transcript_has_no_ellipsis() -> TestResult {
        let output = output(1280, 720, 1);
        let width = 1280usize;
        let short_pixels = bar_pixels(&output, &live_bar(State::new(), "hello world")?)?;

        let (chip_start, _) = chip_span(&short_pixels, width, LIVE_BG)?;
        let text_start = chip_start.saturating_add(18);
        let first_glyph = column_slice(&short_pixels, width, text_start, text_start.saturating_add(16));
        let letter_ref = live_glyph_reference(&output, width, text_start, 16, "h")?;
        let ellipsis_ref = live_glyph_reference(&output, width, text_start, 16, "…")?;

        assert_eq!(first_glyph, letter_ref);
        assert_ne!(first_glyph, ellipsis_ref);
        Ok(())
    }

    #[test]
    fn a_long_window_title_or_error_keeps_its_first_words() -> TestResult {
        let base_text = long_text("alpha", "north");
        let different_last = long_text("alpha", "south");
        let output = output(1280, 720, 1);

        let (title_first, _) = step(
            State::new(),
            &Event::Focus {
                app_id: Some("Editor".into()),
                title: base_text.clone(),
            },
        );
        let (title_second, _) = step(
            State::new(),
            &Event::Focus {
                app_id: Some("Editor".into()),
                title: different_last.clone(),
            },
        );
        assert_eq!(
            bar_pixels(&output, title_first.bar())?,
            bar_pixels(&output, title_second.bar())?,
            "long window titles keep their first words"
        );

        let error_first = Bar::new().with_feedback(Segment {
            text: base_text,
            tone: Tone::Error,
        });
        let error_second = Bar::new().with_feedback(Segment {
            text: different_last,
            tone: Tone::Error,
        });
        assert_eq!(
            bar_pixels(&output, &error_first)?,
            bar_pixels(&output, &error_second)?,
            "long errors keep their first words"
        );
        Ok(())
    }
}
